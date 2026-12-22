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
mod names;
mod plugin;
mod py;
mod pyjson;
mod runtime;
mod service;
mod storage;
#[rustfmt::skip]
mod unicode_tables;

use std::path::PathBuf;
use std::rc::Rc;

use dk::plugin::Plugin;
use dk::rpc::{Boundary, Methods, ok};

use crate::plugin::{Eq, env_path};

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
