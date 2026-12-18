// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! DeckyEQ - a live equalizer for handheld speakers: a PipeWire filter in front of the chosen output, with its own
//! limiter and stereo width in the native stage (`native/deckyeq_dsp.c`).
//!
//! Every RPC answers `{ok, error?, state?, ...}` (DeckyKit D2): `state` is the service's snapshot. Every answer, file and
//! program call is the one DeckyEQ 1.x (Python) gave, so settings, presets and the panel carry over.

mod graph;
mod model;
mod py;
mod pyjson;
mod runtime;
mod service;
mod storage;
#[rustfmt::skip]
mod unicode_tables;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use dk::Error;
use dk::plugin::{Plugin, error, info};
use dk::rpc::{Boundary, Methods, fail, ok, with};
use dk::update::{Config, Updates};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::runtime::Runtime;
use crate::service::Service;
use crate::storage::{PresetFiles, Store};

const REPOSITORY: &str = "Rayekkk/DeckyEQ";
const STARTING: &str = "DeckyEQ is still starting. Try again.";

/// The plugin's version from its package.json (as 1.x read it); the version it was built as when that cannot be read.
fn package_version(plugin_dir: &Path) -> String {
    std::fs::read(plugin_dir.join("package.json"))
        .ok()
        .and_then(|d| serde_json::from_slice::<Value>(&d).ok())
        .and_then(|v| v["version"].as_str().map(str::to_owned))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The plugin between calls (`self` of main.py's Plugin).
struct Eq {
    plugin_dir: PathBuf,
    home: PathBuf,
    settings: PathBuf,
    version: String,
    updates: Updates,
    service: RefCell<Option<Rc<Service>>>,
    /// `_ready` exists: a start has begun.
    started: Cell<bool>,
    ready: Cell<bool>,
    ready_notify: Notify,
    startup_error: RefCell<Option<String>>,
    unloading: Cell<bool>,
}

impl Eq {
    fn new(plugin_dir: PathBuf, home: PathBuf, settings: PathBuf) -> Self {
        let version = package_version(&plugin_dir);
        let current = std::env::var("DECKY_PLUGIN_VERSION")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or(version.clone());
        // Installed 1.x updaters accept only what this one also requires: the release workflow's asset of a plugin
        // that never asks for root, with the native stage.
        let mut config = Config::new(REPOSITORY, "DeckyEQ", "DeckyEQ", &current, &home);
        config.package_name = Some("deckyeq".into());
        config.required.push(runtime::STAGE.into());
        config.flags = Some(vec![]);
        config.uploader = Some("github-actions[bot]".into());
        Self {
            updates: Updates::new(config),
            plugin_dir,
            home,
            settings,
            version,
            service: RefCell::new(None),
            started: Cell::new(false),
            ready: Cell::new(false),
            ready_notify: Notify::new(),
            startup_error: RefCell::new(None),
            unloading: Cell::new(false),
        }
    }

    /// `_main`: settle a DeckyEQ 1.0 journal, load the settings, start the audio.
    async fn start(self: &Rc<Self>) {
        self.started.set(true);
        // In its own task: a panic (a bug) fails the start like any other error, so calls never wait for it.
        let this = self.clone();
        let result = tokio::task::spawn_local(async move { this.start_steps().await })
            .await
            .map_err(service::panicked)
            .and_then(|r| r);
        if let Err(e) = result {
            // Shown in the panel: DeckyEQ's own messages name no path; any other error (an OSError holds one) its type.
            let known = model::is_eq(&e) || e.name() == "RuntimeError";
            *self.startup_error.borrow_mut() = Some(match known {
                true => e.message().to_owned(),
                false => format!(
                    "DeckyEQ could not start ({}). Details are in the Decky log.",
                    e.name()
                ),
            });
            error!("DeckyEQ startup failed: {e}");
        }
        self.ready.set(true);
        self.ready_notify.notify_waiters();
    }

    async fn start_steps(&self) -> Result<(), Error> {
        #[cfg(unix)]
        if nix::unistd::geteuid().is_root() {
            // Settings and presets written as root would lock the user out of them later.
            return Err(Error::new(
                "RuntimeError",
                "DeckyEQ must not run as root. Reinstall it so Decky starts it as your user.",
            ));
        }
        let runtime_dir =
            env_path("DECKY_PLUGIN_RUNTIME_DIR").unwrap_or_else(|| self.settings.join("runtime"));
        let runtime = Rc::new(Runtime::new(&runtime_dir, &self.plugin_dir)?);
        if let Err(e) = runtime.recover().await {
            // Settle a DeckyEQ 1.0 crash journal even if the settings cannot be loaded.
            error!("DeckyEQ audio recovery failed: {e}");
        }
        let files = PresetFiles::new(&self.home);
        if self.unloading.get() {
            // The calls say so instead of failing on no service; no audio is started.
            *self.startup_error.borrow_mut() = Some("DeckyEQ is unloading.".into());
            return Ok(());
        }
        let service = Service::new(
            Store::new(&self.settings)?,
            runtime,
            files,
            self.version.clone(),
        )?;
        *self.service.borrow_mut() = Some(service.clone());
        service.start().await;
        if self.unloading.get() {
            service.close().await; // The plugin was unloaded while it was starting.
            return Ok(());
        }
        info!(
            "DeckyEQ {} loaded pid={} uid={} audio={}",
            self.version,
            std::process::id(),
            uid(),
            service.phase.borrow()
        );
        Ok(())
    }

    /// `_wait()`: the service once started, else the refusal; a refusal with `starting` asks to try again soon.
    async fn wait(&self) -> Result<Rc<Service>, Value> {
        // The loader can deliver a panel call before the start begins.
        for _ in 0..100 {
            if self.started.get() {
                if !self.ready.get() {
                    let notified = self.ready_notify.notified();
                    if !self.ready.get()
                        && tokio::time::timeout(Duration::from_secs(30), notified)
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
                if let Some(error) = self.startup_error.borrow().clone() {
                    return Err(fail(error, None));
                }
                return match self.service.borrow().clone() {
                    Some(service) => Ok(service),
                    None => break,
                };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err(with(
            fail(STARTING, None),
            json!({"starting": true}).as_object().expect("an object"),
        ))
    }

    /// `_unload`: end the audio at once; unsaved slider edits are kept.
    async fn unload(&self) {
        self.unloading.set(true);
        self.updates.close();
        let service = self.service.borrow().clone();
        if let Some(service) = service {
            service.abandon().await;
        }
    }
}

fn uid() -> i64 {
    #[cfg(unix)]
    return i64::from(nix::unistd::getuid().as_raw());
    #[cfg(not(unix))]
    -1
}

fn plugin(eq: Rc<Eq>) -> Plugin {
    let rpc = Boundary::new(None);
    let at = |eq: &Rc<Eq>| eq.clone();
    Plugin::new()
        .rpc(&rpc, "get_status", &[], &[], {
            let eq = at(&eq);
            move |[]| {
                let eq = eq.clone();
                async move {
                    Ok(match eq.wait().await {
                        Ok(service) => ok(Some(service.snapshot())),
                        Err(refusal) => refusal,
                    })
                }
            }
        })
        .rpc(&rpc, "perform", &["action", "payload", "revision"], &[], {
            let eq = at(&eq);
            move |[action, payload, revision]| {
                let eq = eq.clone();
                async move {
                    match eq.wait().await {
                        Ok(service) => service.action(&action, &payload, &revision).await,
                        Err(refusal) => Ok(refusal),
                    }
                }
            }
        })
        .rpc(&rpc, "set_game", &["appid", "name"], &[], {
            let eq = at(&eq);
            move |[appid, name]| {
                let eq = eq.clone();
                async move {
                    match eq.wait().await {
                        Ok(service) => service.set_game(&appid, &name).await,
                        Err(refusal) => Ok(refusal),
                    }
                }
            }
        })
        .rpc(&rpc, "updates_check", &[], &[], {
            let eq = at(&eq);
            // Called by the button and by the panel's own daily check.
            move |[]| {
                let eq = eq.clone();
                async move { Ok(eq.updates.check(true).await) }
            }
        })
        .rpc(&rpc, "updates_download", &["expected_version"], &[], {
            let eq = at(&eq);
            move |[expected]| {
                let eq = eq.clone();
                async move { Ok(eq.updates.download(&py::str_of(&expected)).await) }
            }
        })
        .on_main({
            let eq = at(&eq);
            move || async move { eq.start().await }
        })
        .on_unload({
            let eq = at(&eq);
            move || async move { eq.unload().await }
        })
        // The loader runs this on every update too: end the audio like the unload; settings and presets stay.
        .on_uninstall(move || async move { eq.unload().await })
}

fn main() {
    let plugin_dir = dk::plugin::plugin_dir().unwrap_or_default();
    let home = env_path("DECKY_USER_HOME")
        .or_else(|| env_path("HOME"))
        .unwrap_or_else(|| PathBuf::from("/"));
    let eq = Eq::new(
        plugin_dir,
        home,
        dk::plugin::settings_dir().unwrap_or_default(),
    );
    plugin(Rc::new(eq)).run()
}

#[cfg(test)]
mod tests;
