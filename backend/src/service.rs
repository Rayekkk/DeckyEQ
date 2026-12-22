// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Serialized, cancellation-safe application service, independent of the panel (DeckyEQ 1.x `deckyeq/service.py`).
//!
//! Every change is a transaction, one at a time: audio first, then the disk; a failure restores the previous sound.
//! The sound has its own lock, free while files are read or written, so a slow card never delays the monitor's
//! reaction to headphones. Always `changes` first, then `lock`.
//! A transaction runs as its own task, so a call the loader drops never stops it halfway.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use dk::Error;
use dk::plugin::{error, info, warn};
use dk::rpc::UNEXPECTED;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::failure::{NO_ANSWER, NODE_GONE, OUTPUT_GONE, is, shown};
use crate::graph::{SINK_NAME, headroom_json};
use crate::model::{
    self, FACTORY_IDS, MAX_GAMES, MAX_PRESETS, create_preset, decode_import, export_document,
    flat_eq, is_appid, presets, selected_preset, switch_scope, validate_eq, validate_state,
};
use crate::names::{folded, game_name, name};
use crate::py;
use crate::runtime::{Runtime, now, private, sleep};
use crate::storage::{PresetFiles, Store};

/// Monitor heartbeat: re-reads the filter's controls; edits always read back.
const VERIFY_SECONDS: f64 = 15.0;
/// Slider edits reach the disk this long after the last one (not per step).
const DRAFT_SAVE_SECONDS: f64 = 1.0;
const DRAFT_WARNING: &str = "Your latest edits could not be saved: ";
/// After an unexpected monitor error, so a repeating failure cannot spin the loop.
const ERROR_PAUSE_SECONDS: f64 = 2.0;
/// Heartbeat tool hiccups (e.g. pw-dump timing out while a game loads) tolerated in a row.
const TOOL_RETRIES: u32 = 3;
/// Failures are forgotten only after the filter has run this long without one.
const STABLE_SECONDS: f64 = 60.0;
/// A filter that ends sooner after its start is crashing; later (e.g. PipeWire restarted) it is rebuilt.
const CRASH_SECONDS: f64 = 10.0;
const AUDIO_KEYS: [&str; 5] = ["enabled", "working", "target", "speakers_only", "boost"];
/// The RPC action names handled through `handle`; renaming one must not silently change the panel's contract.
pub const HANDLERS: [&str; 13] = [
    "edit",
    "enable",
    "output",
    "select",
    "save_as",
    "save",
    "rename",
    "delete",
    "revert",
    "reset",
    "import",
    "own_sound",
    "forget_game",
];
const UNLOADING: &str = "DeckyEQ is unloading.";

/// `future` in its own task, so its panic is an error; it is aborted with the caller, as an inline await would end.
async fn caught<T: 'static>(
    future: impl std::future::Future<Output = T> + 'static,
) -> Result<T, Error> {
    let mut task = tokio::task::JoinSet::new();
    task.spawn_local(future);
    task.join_next()
        .await
        .expect("a task was spawned")
        .map_err(|_| dk::panicked())
}

pub struct Service {
    store: RefCell<Store>,
    pub runtime: Rc<Runtime>,
    files: PresetFiles,
    version: String,
    data: RefCell<Value>,
    /// The (phase, error) last logged: the log hears changes, not heartbeats.
    reported: RefCell<Option<(String, Option<String>)>>,
    revision: Cell<i64>,
    pub phase: RefCell<String>,
    message: RefCell<String>,
    error: RefCell<Option<String>>,
    /// The unexpected error the monitor logged last: a repeating one is logged once.
    monitor_bug: RefCell<Option<String>>,
    /// Why the running game's sound could not be switched; the toast stays short.
    game_error: RefCell<Option<String>>,
    /// Held through a change to the settings: an action, a game switch, a save of slider edits.
    changes: tokio::sync::Mutex<()>,
    /// Held while the filter is started, changed or stopped.
    lock: tokio::sync::Mutex<()>,
    monitor: RefCell<Option<JoinHandle<()>>>,
    closed: Cell<bool>,
    retry_at: Cell<f64>,
    failures: Cell<u32>,
    failed_at: Cell<f64>,
    tool_errors: Cell<u32>,
    /// An event's rescan failed on a tool hiccup: do it at the next chance.
    owed: Cell<bool>,
    /// The audio session has answered a rescan; until then (at boot) an outage is "Connecting…".
    answered: Cell<bool>,
    /// Pending save of slider edits; any other change saves at once.
    draft_task: RefCell<Option<JoinHandle<()>>>,
    /// Slider edits not yet on disk, also after a failed save.
    draft_dirty: Cell<bool>,
    /// The running game the panel reports: {"appid", "name"}, or None.
    game: RefCell<Option<Value>>,
    /// The revision the last game switch produced: older edits are refused for it.
    switched: Cell<i64>,
}

impl Service {
    pub fn new(
        mut store: Store,
        runtime: Rc<Runtime>,
        files: PresetFiles,
        version: String,
    ) -> Result<Rc<Self>, Error> {
        let data = store.load()?;
        if let Some(warning) = &store.warning {
            warn!("{warning}");
        }
        Ok(Rc::new(Self {
            store: RefCell::new(store),
            runtime,
            files,
            version,
            data: RefCell::new(data),
            reported: RefCell::new(None),
            revision: Cell::new(0),
            phase: RefCell::new("off".into()),
            message: RefCell::new("EQ is off, so changes are not heard.".into()),
            error: RefCell::new(None),
            monitor_bug: RefCell::new(None),
            game_error: RefCell::new(None),
            changes: tokio::sync::Mutex::new(()),
            lock: tokio::sync::Mutex::new(()),
            monitor: RefCell::new(None),
            closed: Cell::new(false),
            retry_at: Cell::new(0.0),
            failures: Cell::new(0),
            failed_at: Cell::new(-STABLE_SECONDS),
            tool_errors: Cell::new(0),
            owed: Cell::new(false),
            answered: Cell::new(false),
            draft_task: RefCell::new(None),
            draft_dirty: Cell::new(false),
            game: RefCell::new(None),
            switched: Cell::new(0),
        }))
    }

    fn data(&self) -> Value {
        self.data.borrow().clone()
    }

    fn set_phase(&self, phase: &str, message: &str) {
        *self.phase.borrow_mut() = phase.into();
        *self.message.borrow_mut() = message.into();
    }

    pub async fn start(self: &Rc<Self>) {
        // Serialized with close(): an unload during startup must not leave routing or a monitor behind.
        let _change = self.changes.lock().await;
        let _guard = self.lock.lock().await;
        if self.closed.get() {
            return;
        }
        if py::truthy(&self.data.borrow()["scope"]) {
            // A game's sound left active by a crash or reboot; the panel reports a running game within two seconds.
            let mut updated = self.data();
            switch_scope(&mut updated, "");
            *self.data.borrow_mut() = updated.clone();
            let _ = self.write(updated).await; // The next save writes it; the sound is right either way.
        }
        if self.runtime.supported {
            let result = async {
                self.recover().await;
                self.sync(&self.data(), 0.0).await?;
                if self.data.borrow()["enabled"] != json!(true) {
                    self.runtime.scan().await?; // The idle monitor rescans only on audio events.
                }
                Ok::<(), Error>(())
            }
            .await;
            match result {
                Err(e) if is(&e, NO_ANSWER) => self.owe(), // e.g. at boot: the monitor retries
                Err(e) => self.failed(&e), // never leave the plugin without a monitor
                Ok(()) => {}
            }
        } else {
            self.set_phase(
                "unavailable",
                self.runtime.reason.as_deref().unwrap_or_default(),
            );
        }
        self.report();
        if !self.closed.get() {
            let this = self.clone();
            *self.monitor.borrow_mut() =
                Some(tokio::task::spawn_local(async move { this.watch().await }));
        }
    }

    /// `_report()`: log the audio state when it changes (never per heartbeat), without the message: it names the
    /// output, and headphones are often named after their owner.
    fn report(&self) {
        let seen = (self.phase.borrow().clone(), self.error.borrow().clone());
        if self.reported.borrow().as_ref() != Some(&seen) {
            *self.reported.borrow_mut() = Some(seen.clone());
            match &seen.1 {
                Some(error) => warn!("Audio {}: {error}", seen.0),
                None => info!("Audio {}", seen.0),
            }
        }
    }

    fn failed(&self, e: &Error) {
        *self.error.borrow_mut() = Some(shown(e));
        self.set_phase(
            "error",
            "Audio changes are paused. Check your output, then use Reconnect EQ.",
        );
        self.failures.set(self.failures.get() + 1);
        self.failed_at.set(now());
        let backoff = py::min(60.0, 8.0 * 2f64.powi(self.failures.get() as i32 - 1));
        self.retry_at.set(self.failed_at.get() + backoff);
    }

    fn connecting(&self) {
        let enabled = self.data.borrow()["enabled"] == json!(true);
        let phase = self.phase.borrow().clone();
        if enabled
            && ["off", "active", "standby"].contains(&phase.as_str())
            && !self.runtime.running()
        {
            // A start met a tool hiccup: say so, not a filter that is not there.
            let target = self.data.borrow()["target"].clone();
            let output = self
                .runtime
                .outputs()
                .into_iter()
                .find(|o| o["name"] == target);
            let name = match output {
                Some(o) => py::str_of(&o["description"]),
                None => "the selected output".to_owned(), // the raw name of a Bluetooth one is its address
            };
            self.set_phase("connecting", &format!("Connecting to {name}…"));
        }
    }

    /// `_owe()`: a tool did not answer in a transaction. Keep the last confirmed sound playing and look again within
    /// half a second, instead of more timeouts under the lock.
    fn owe(self: &Rc<Self>) {
        self.owed.set(true);
        self.connecting();
        let running = self
            .monitor
            .borrow()
            .as_ref()
            .is_some_and(|m| !m.is_finished());
        if running {
            // It may be in a wait of up to VERIFY_SECONDS; we hold the lock, so it is between transactions.
            if let Some(monitor) = self.monitor.borrow_mut().take() {
                monitor.abort();
            }
            let this = self.clone();
            *self.monitor.borrow_mut() =
                Some(tokio::task::spawn_local(async move { this.watch().await }));
        }
    }

    async fn watch(self: Rc<Self>) {
        while !self.closed.get() {
            // A panic in a pass (a bug) is an unexpected error, as `except Exception` in 1.2.0, not the end of monitoring.
            let this = self.clone();
            let result = caught(async move { this.watch_once().await })
                .await
                .and_then(|r| r);
            if let Err(e) = result {
                // Unexpected tool output must pause audio, never end monitoring.
                if !e.is_refusal() {
                    let text = e.to_string();
                    let known = self.error.borrow().is_some()
                        && self.monitor_bug.borrow().as_ref() == Some(&text);
                    if !known {
                        error!("The DeckyEQ audio monitor failed: {text}");
                    }
                    *self.monitor_bug.borrow_mut() = Some(text);
                }
                let enabled = self.data.borrow()["enabled"] == json!(true);
                if is(&e, NO_ANSWER)
                    && (self.tool_errors.get() < TOOL_RETRIES || !enabled || !self.answered.get())
                {
                    // A tool that did not answer says nothing about the sound: keep it playing, look again shortly.
                    self.tool_errors.set(self.tool_errors.get() + 1);
                    self.connecting();
                    sleep(ERROR_PAUSE_SECONDS).await;
                    self.report();
                    continue;
                }
                self.tool_errors.set(0);
                self.owed.set(false); // The backoff decides when to look again.
                {
                    let _guard = self.lock.lock().await;
                    let runtime = self.runtime.clone();
                    let _ = caught(async move { runtime.stop(false).await }).await; // Without the filter, playback continues directly.
                    self.failed(&e);
                }
                sleep(ERROR_PAUSE_SECONDS).await;
                self.report();
                continue;
            }
            self.report();
        }
    }

    async fn watch_once(self: &Rc<Self>) -> Result<(), Error> {
        let retry_in = self.retry_at.get() - now();
        let wait = if retry_in > 0.0 {
            py::max(0.5, py::min(VERIFY_SECONDS, retry_in))
        } else if self.owed.get() {
            0.5
        } else {
            VERIFY_SECONDS
        };
        let changed = self.runtime.wait_for_change(wait).await || self.owed.get();
        self.owed.set(changed);
        {
            let _guard = self.lock.lock().await;
            if self.closed.get() || !self.runtime.supported {
                return Ok(());
            }
            if changed && !self.runtime.has_process() {
                self.recover().await; // A device owed a DeckyEQ 1.0 restore may have returned.
            }
            if now() < self.retry_at.get() {
                return Ok(());
            }
            if !changed && self.runtime.running() {
                // Heartbeat: outputs only change with an event, so just re-verify the filter.
                let data = self.data();
                match self
                    .runtime
                    .apply(
                        &data["working"],
                        VERIFY_SECONDS,
                        py::number(&data["boost"]).unwrap_or(0.0),
                    )
                    .await
                {
                    Err(e) if is(&e, NODE_GONE) => self.rebuild(&data).await?,
                    other => other?,
                }
                self.tool_errors.set(0);
                self.owed.set(false);
                return Ok(());
            }
            if changed && self.data.borrow()["enabled"] != json!(true) {
                self.runtime.scan().await?; // Keep the output list current while EQ is off.
            }
            self.sync(&self.data(), VERIFY_SECONDS).await?;
        }
        self.tool_errors.set(0);
        self.owed.set(false);
        Ok(())
    }

    /// `_rebuild(data)`: PipeWire restarted under the filter (its node is gone): build it again, no error.
    async fn rebuild(self: &Rc<Self>, data: &Value) -> Result<(), Error> {
        match self.start_filter(data).await {
            Err(e) if is(&e, OUTPUT_GONE) => {} // Nothing runs now; sync finds where the output went.
            other => other?,
        }
        self.sync(data, 0.0).await
    }

    async fn start_filter(&self, data: &Value) -> Result<(), Error> {
        let target = data["target"].as_str().unwrap_or_default();
        let boost = py::number(&data["boost"]).unwrap_or(0.0);
        self.runtime
            .start(
                &data["working"],
                target,
                boost,
                data["speakers_only"] == json!(true),
            )
            .await
    }

    /// `_recover()`: settle a journal left by DeckyEQ 1.0. Never fatal.
    async fn recover(&self) {
        let _ = self.runtime.recover().await; // It keeps what it could not settle and tries on the next event.
    }

    /// `_sync(data, max_age)`: bring the filter in line with data. Apart from one_volume, it never changes outputs,
    /// streams or volumes.
    async fn sync(self: &Rc<Self>, data: &Value, max_age: f64) -> Result<(), Error> {
        let runtime = &self.runtime;
        let enabled = data["enabled"] == json!(true);
        if !runtime.supported {
            let reason = runtime.reason.clone().unwrap_or_default();
            if enabled {
                return Err(Error::refusal(reason));
            }
            self.set_phase("unavailable", &reason);
            return Ok(());
        }
        if !enabled {
            if runtime.has_process() {
                runtime.stop(false).await?;
            }
            self.set_phase("off", "EQ is off, so changes are not heard.");
            *self.error.borrow_mut() = None;
            self.retry_at.set(0.0);
            self.failures.set(0);
            return Ok(());
        }
        let (outputs, default) = runtime.scan().await?;
        self.answered.set(true);
        let target = outputs
            .iter()
            .find(|o| o["name"] == data["target"])
            .cloned();
        let speakers_only = data["speakers_only"] == json!(true);
        if target
            .as_ref()
            .is_none_or(|t| speakers_only && t["speaker"] != json!(true))
        {
            if runtime.has_process() {
                // Its own output switched to headphones: silence the speaker EQ at once, no ramp.
                let mute =
                    target.is_some() && runtime.target().is_some_and(|t| data["target"] == t);
                runtime.stop(mute).await?;
            }
            self.idle(target.is_some());
            return Ok(());
        }
        let target = target.expect("checked above");
        if let Some(code) = runtime.returncode()
            && now() - runtime.started_at() < CRASH_SECONDS
        {
            // The filter ended on its own soon after it started: pause like any failure, the backoff retries.
            let log = private(&runtime.log_text());
            warn!(
                "The DeckyEQ filter exited with {code}: {}",
                py::tail(&log, 1024)
            );
            let reason = py::tail(py::strip(&log), 240).to_owned();
            let reason = if reason.is_empty() {
                format!("exit code {code}")
            } else {
                reason
            };
            runtime.stop(false).await?;
            self.failed(&Error::refusal(format!("The equalizer stopped: {reason}")));
            return Ok(());
        }
        let started = async {
            if !runtime.running() || runtime.target().is_none_or(|t| data["target"] != t) {
                self.start_filter(data).await
            } else {
                let boost = py::number(&data["boost"]).unwrap_or(0.0);
                match runtime.apply(&data["working"], max_age, boost).await {
                    // PipeWire restarted under the filter: build it again, no error.
                    Err(e) if is(&e, NODE_GONE) => self.start_filter(data).await,
                    other => other,
                }
            }
        };
        match started.await {
            Err(e) if is(&e, OUTPUT_GONE) => {
                // Unplugged, or headphones plugged in, while starting: nothing runs; the next event looks again.
                let bypassed = speakers_only
                    && runtime
                        .outputs()
                        .iter()
                        .any(|o| o["name"] == data["target"] && o["speaker"] != json!(true));
                self.idle(bypassed);
                return Ok(());
            }
            other => other?,
        }
        runtime.one_volume().await?;
        // Playback that Steam sends elsewhere does not pass the filter, so "standby" describes Steam's output.
        let playing = data["target"] == default || default == SINK_NAME;
        let description = py::str_of(&target["description"]);
        if playing {
            self.set_phase("active", &format!("EQ on {description}"));
        } else {
            self.set_phase(
                "standby",
                &format!("Steam is playing to another output. EQ applies to {description}."),
            );
        }
        *self.error.borrow_mut() = None;
        self.retry_at.set(0.0);
        if now() - self.failed_at.get() > STABLE_SECONDS {
            self.failures.set(0); // A filter that keeps dying keeps its backoff.
        }
        Ok(())
    }

    /// `_idle(bypassed)`: nothing plays through DeckyEQ.
    fn idle(&self, bypassed: bool) {
        match bypassed {
            true => self.set_phase(
                "bypassed",
                "Speakers only is on, so EQ is off on this output.",
            ),
            false => self.set_phase(
                "waiting",
                "The selected output is not connected. Choose another under Output.",
            ),
        }
        *self.error.borrow_mut() = None;
        self.retry_at.set(0.0);
        self.failures.set(0);
    }

    /// `snapshot()`: what the panel shows.
    pub fn snapshot(&self) -> Value {
        let data = self.data.borrow();
        let selected = selected_preset(&data, None).unwrap_or(Value::Null);
        let mut state: serde_json::Map<String, Value> = data
            .as_object()
            .expect("settings")
            .iter()
            .filter(|(k, _)| *k != "presets" && *k != "outside")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let games: serde_json::Map<String, Value> = data["games"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(appid, game)| (appid.clone(), json!({"name": game["name"].clone()})))
            .collect();
        state.insert("games".into(), Value::Object(games));
        let mut audio = json!({"supported": self.runtime.supported, "phase": *self.phase.borrow(),
                               "message": *self.message.borrow(), "error": *self.error.borrow(),
                               "game_error": *self.game_error.borrow(), "outputs": self.runtime.outputs(),
                               "default": self.runtime.default()});
        audio
            .as_object_mut()
            .expect("an object")
            .extend(headroom_json(&data["working"]));
        json!({"version": self.version, "revision": self.revision.get(), "state": state,
               "game": *self.game.borrow(), "presets": presets(&data),
               "dirty": !py::eq(&data["working"], &selected["eq"]), "audio": audio,
               "warning": self.store.borrow().warning.clone(), "home": self.files.home.to_string_lossy(),
               "export_directory": self.files.default_directory.to_string_lossy()})
    }

    /// `set_game(appid, title)`: the panel saw a game start or end.
    pub async fn set_game(self: &Rc<Self>, appid: &Value, title: &Value) -> Result<Value, Error> {
        let game = if appid.is_null() || appid == &json!("") || py::eq(appid, &json!(0)) {
            None
        } else {
            let appid = py::str_of(appid);
            if !is_appid(&appid) {
                return Ok(json!({"ok": false, "error": "Invalid game."}));
            }
            let name = game_name(title.as_str().unwrap_or_default(), false)
                .unwrap_or_else(|_| format!("App {appid}"));
            Some(json!({"appid": appid, "name": name}))
        };
        if self.closed.get() {
            return Ok(json!({"ok": false, "error": UNLOADING}));
        }
        let this = self.clone();
        let result = tokio::task::spawn_local(async move { this.switch_game(game).await })
            .await
            .map_err(|_| dk::panicked())?;
        self.report();
        Ok(result)
    }

    async fn switch_game(self: &Rc<Self>, game: Option<Value>) -> Value {
        let _change = self.changes.lock().await;
        if self.closed.get() {
            return json!({"ok": false, "error": UNLOADING});
        }
        let appid = game
            .as_ref()
            .map(|g| g["appid"].as_str().unwrap_or_default().to_owned());
        let scope = appid
            .clone()
            .filter(|a| self.data.borrow()["games"].get(a).is_some())
            .unwrap_or_default();
        if self.data.borrow()["scope"] != scope {
            let mut updated = self.data();
            switch_scope(&mut updated, &scope);
            let committed = match validate_state(&updated) {
                Ok(valid) => self.commit(valid, true).await,
                Err(e) => Err(e),
            };
            if let Err(e) = committed {
                // Shown with "could not be applied"; the panel retries every 30 s: log the reason once.
                if !py::truthy(&self.data.borrow()["scope"]) {
                    *self.game.borrow_mut() = game.clone();
                }
                if self.game_error.borrow().as_deref() != Some(shown(&e).as_str()) {
                    let which = if scope.is_empty() { "none" } else { &scope };
                    warn!(
                        "Could not switch to the sound for game {which}: {}",
                        e.message()
                    );
                }
                *self.game_error.borrow_mut() = Some(shown(&e));
                return json!({"ok": false, "error": shown(&e), "state": self.snapshot()});
            }
            self.switched.set(self.revision.get());
            let sound = if scope.is_empty() {
                "the everyday sound"
            } else {
                "its own sound"
            };
            info!("Game {}: {sound}", appid.as_deref().unwrap_or("none"));
        }
        *self.game.borrow_mut() = game;
        *self.game_error.borrow_mut() = None;
        json!({"ok": true, "state": self.snapshot()})
    }

    /// `action(action, payload, revision)`: a change from the panel.
    pub async fn action(
        self: &Rc<Self>,
        action: &Value,
        payload: &Value,
        revision: &Value,
    ) -> Result<Value, Error> {
        if self.closed.get() {
            return Ok(json!({"ok": false, "error": UNLOADING}));
        }
        let (this, act, load, rev) = (
            self.clone(),
            action.clone(),
            payload.clone(),
            revision.clone(),
        );
        let result =
            tokio::task::spawn_local(async move { this.transaction(&act, &load, &rev).await })
                .await
                .map_err(|_| dk::panicked())?;
        let name = py::head(&py::str_of(action), 32).to_owned();
        if result["ok"] != json!(true) {
            warn!("Action {name} refused: {}", py::str_of(&result["error"]));
        } else if action != "edit" {
            info!("Action {name} done");
        }
        self.report();
        Ok(result)
    }

    async fn transaction(
        self: &Rc<Self>,
        action: &Value,
        payload: &Value,
        revision: &Value,
    ) -> Value {
        let _change = self.changes.lock().await;
        match self.act(action, payload, revision).await {
            Ok(answer) => answer,
            // Reported to the panel, never a raw error to the loader.
            Err(e) if e.is_refusal() => {
                json!({"ok": false, "error": e.message(), "state": self.snapshot()})
            }
            Err(e) => {
                // A bug: its text may name a path, so only the log has it.
                error!(
                    "DeckyEQ action {} failed: {e}",
                    py::head(&py::str_of(action), 32)
                );
                json!({"ok": false, "error": UNEXPECTED, "state": self.snapshot()})
            }
        }
    }

    async fn act(
        self: &Rc<Self>,
        action: &Value,
        payload: &Value,
        revision: &Value,
    ) -> Result<Value, Error> {
        if self.closed.get() {
            return Err(Error::refusal(UNLOADING));
        }
        let revision = if py::is_int(revision) {
            revision.as_i64()
        } else {
            None
        };
        if revision.is_some_and(|r| r < self.switched.get()) {
            return Err(Error::refusal(
                "The game's sound was switched. Your change was not applied; try again.",
            ));
        }
        if revision != Some(self.revision.get()) {
            return Err(Error::refusal(
                "Settings changed meanwhile. Check them and try again.",
            ));
        }
        let Some(fields) = payload.as_object() else {
            return Err(Error::refusal("Invalid request."));
        };
        // The sound the panel showed when the user acted; a game that started or ended since has switched it.
        if let Some(scope) = fields.get("scope")
            && !py::eq(scope, &self.data.borrow()["scope"])
        {
            return Err(Error::refusal(
                "The running game changed. Check the sound and try again.",
            ));
        }
        if action == "refresh" {
            let _guard = self.lock.lock().await;
            if let Err(e) = self.sync(&self.data(), 0.0).await {
                if is(&e, NO_ANSWER) {
                    self.owe();
                    return Err(e);
                }
                if !e.is_refusal() {
                    error!("Reconnecting EQ failed: {e}");
                }
                let _ = self.runtime.stop(false).await; // Like the monitor: no half-applied filter stays.
                self.failed(&e);
                return Err(Error::refusal(shown(&e)));
            }
            return Ok(json!({"ok": true, "state": self.snapshot()}));
        }
        if action == "export" {
            let path = self.export(payload).await?;
            return Ok(json!({"ok": true, "state": self.snapshot(), "path": path}));
        }
        let name = match action {
            Value::String(name) if HANDLERS.contains(&name.as_str()) => name.clone(),
            _ => return Err(Error::refusal("Unknown DeckyEQ action.")),
        };
        let mut updated = self.data();
        let note = self.handle(&name, &mut updated, payload).await?;
        // A draft edit keeps the previous settings backup; library changes refresh it.
        self.commit(validate_state(&updated)?, name != "edit")
            .await?;
        Ok(json!({"ok": true, "state": self.snapshot(), "message": note}))
    }

    /// `_commit(updated, backup)`: apply a validated state to audio, then to disk; any failure restores the previous
    /// sound. Slider edits (backup false) are saved DRAFT_SAVE_SECONDS after the last one. The caller holds `changes`.
    async fn commit(self: &Rc<Self>, updated: Value, backup: bool) -> Result<(), Error> {
        let old = self.data();
        if py::eq(&updated, &old) {
            return Ok(());
        }
        // Editing a library entry must not touch audio.
        let audio: Vec<&str> = match self.runtime.supported {
            true => AUDIO_KEYS
                .iter()
                .copied()
                .filter(|k| !py::eq(&updated[*k], &old[*k]))
                .collect(),
            false => vec![],
        };
        let mut guard = Some(self.lock.lock().await);
        let draft_only =
            !audio.is_empty() && audio.iter().all(|k| *k == "working" || *k == "boost");
        let phase = self.phase.borrow().clone();
        // While audio is paused, still connecting, or not passing the filter, a draft edit is only kept.
        let kept = draft_only
            && (now() < self.retry_at.get()
                || !self.runtime.running()
                    && (self.owed.get() || phase == "bypassed" || phase == "waiting"));
        let applied = async {
            if draft_only && (phase == "active" || phase == "standby") && self.runtime.running() {
                let boost = py::number(&updated["boost"]).unwrap_or(0.0);
                match self.runtime.apply(&updated["working"], 0.0, boost).await {
                    Err(e) if is(&e, NODE_GONE) => self.rebuild(&updated).await?, // a slider edit needs no rescan
                    other => other?,
                }
            } else if !audio.is_empty() && !kept {
                self.sync(&updated, 0.0).await?;
            }
            if backup {
                // Already the settings for the monitor, which may look at the outputs during the write, and for an
                // unload, which then writes them itself.
                *self.data.borrow_mut() = updated.clone();
                let unsaved = self.draft_dirty.replace(true);
                guard = None;
                let written = self.write(updated.clone()).await;
                guard = Some(self.lock.lock().await);
                if let Err(e) = written {
                    *self.data.borrow_mut() = old.clone();
                    self.draft_dirty.set(unsaved);
                    return Err(e);
                }
                let mut store = self.store.borrow_mut();
                if store
                    .warning
                    .as_deref()
                    .is_some_and(|w| w.starts_with(DRAFT_WARNING))
                {
                    store.warning = None;
                }
            }
            Ok::<(), Error>(())
        };
        if let Err(e) = applied.await {
            if !e.is_refusal() {
                error!("Applying the change failed: {e}");
            }
            let rollback = if is(&e, NO_ANSWER) {
                self.owe(); // A rollback would only time out again under the lock: the monitor does it.
                Ok(())
            } else if !audio.is_empty() {
                self.sync(&old, 0.0).await
            } else {
                Ok(())
            };
            match rollback {
                Ok(()) => {}
                Err(r) if is(&r, NO_ANSWER) => self.owe(),
                Err(r) => {
                    if !r.is_refusal() {
                        error!("Restoring the previous sound failed: {r}");
                    }
                    let runtime = self.runtime.clone();
                    let _ = caught(async move { runtime.stop(false).await }).await; // Without the filter, playback continues directly.
                    self.failed(&Error::refusal(format!(
                        "{} Rollback: {}",
                        shown(&e),
                        shown(&r)
                    )));
                }
            }
            return Err(Error::refusal(shown(&e)));
        }
        drop(guard);
        *self.data.borrow_mut() = updated;
        self.revision.set(self.revision.get() + 1);
        self.cancel_draft();
        self.draft_dirty.set(!backup);
        if !backup {
            let this = self.clone();
            *self.draft_task.borrow_mut() = Some(tokio::task::spawn_local(async move {
                sleep(DRAFT_SAVE_SECONDS).await;
                let _change = this.changes.lock().await;
                this.draft_task.borrow_mut().take(); // never aborts itself: only forgets the handle
                let saved = this.write(this.data()).await;
                this.draft_saved(saved);
            }));
        }
        Ok(())
    }

    fn cancel_draft(&self) {
        if let Some(task) = self.draft_task.borrow_mut().take() {
            task.abort();
        }
    }

    /// Writes the settings off the plugin's thread: on a slow card the panel and the monitor go on meanwhile.
    async fn write(&self, data: Value) -> Result<(), Error> {
        let store = self.store.borrow().clone();
        dk::blocking(move || store.save(&data)).await
    }

    /// Saves the slider edits at once, for an unload.
    fn save_draft(&self) {
        // Bound first: an `if let` scrutinee's borrow lasts through its block, and the block borrows mutably.
        let saved = self.store.borrow().save(&self.data());
        self.draft_saved(saved);
    }

    fn draft_saved(&self, saved: Result<(), Error>) {
        if let Err(e) = saved {
            let warning = format!("{DRAFT_WARNING}{}", shown(&e));
            if self.store.borrow().warning.as_deref() != Some(warning.as_str()) {
                warn!("{DRAFT_WARNING}{}", e.message()); // Each later slider edit tries again: log once.
            }
            self.store.borrow_mut().warning = Some(warning);
            return; // Still dirty: the next edit or close() tries again.
        }
        self.draft_dirty.set(false);
        let mut store = self.store.borrow_mut();
        if store
            .warning
            .as_deref()
            .is_some_and(|w| w.starts_with(DRAFT_WARNING))
        {
            store.warning = None;
        }
    }

    async fn export(&self, payload: &Value) -> Result<String, Error> {
        let all = match payload.get("all") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(Error::refusal("Invalid export mode.")),
        };
        let data = self.data();
        let title = match all {
            true => "DeckyEQ-presets".to_owned(),
            false => selected_preset(&data, None)?["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        };
        let document = export_document(&data, all)?;
        let (files, directory) = (self.files.clone(), payload.get("directory").cloned());
        // Off the plugin's thread: a folder on a stalled mount must not freeze it (status and unload included).
        tokio::task::spawn_blocking(move || files.write(&document, &title, directory.as_ref()))
            .await
            .map_err(|_| dk::panicked())?
    }

    /// The action handlers edit a copy of the settings and may return a note for the user.
    async fn handle(
        &self,
        action: &str,
        state: &mut Value,
        payload: &Value,
    ) -> Result<Value, Error> {
        let field = |key: &str| payload.get(key);
        match action {
            "edit" => {
                state["working"] = validate_eq(field("eq"), false)?;
                if let Some(boost) = field("boost") {
                    // Dragged like a slider, so it travels with slider edits.
                    let (low, high) = model::span("boost");
                    state["boost"] =
                        json!(model::number(Some(boost), &low, &high, "Volume boost")?);
                }
            }
            "enable" => {
                let Some(Value::Bool(enabled)) = field("enabled") else {
                    return Err(Error::refusal("Invalid enable setting."));
                };
                state["enabled"] = json!(enabled);
                if *enabled && !py::truthy(&state["target"]) {
                    if !self.runtime.supported {
                        return Err(Error::refusal(
                            self.runtime.reason.clone().unwrap_or_default(),
                        ));
                    }
                    let (outputs, default) = self.runtime.scan().await?;
                    let speakers_only = state["speakers_only"] == json!(true);
                    let target = outputs
                        .iter()
                        .find(|o| {
                            o["name"] == default && (o["speaker"] == json!(true) || !speakers_only)
                        })
                        .or_else(|| outputs.iter().find(|o| o["speaker"] == json!(true)));
                    let Some(target) = target else {
                        return Err(Error::refusal(
                            "Choose a connected audio output in Output first.",
                        ));
                    };
                    state["target"] = target["name"].clone();
                }
            }
            "output" => {
                let Some(Value::Bool(speakers_only)) = field("speakers_only") else {
                    return Err(Error::refusal("Invalid speaker port setting."));
                };
                state["target"] = field("target").cloned().unwrap_or(Value::Null);
                state["speakers_only"] = json!(speakers_only);
            }
            "select" => {
                let preset = selected_preset(state, field("id"))?;
                state["selected"] = preset["id"].clone();
                state["working"] = preset["eq"].clone();
                if let Some(boost) = preset.get("boost") {
                    state["boost"] = boost.clone(); // A built-in tuned with a Volume boost brings it along.
                }
            }
            "save_as" => {
                let working = state["working"].clone();
                state["selected"] = create_preset(state, field("name"), &working)?["id"].clone();
            }
            "save" => {
                let working = state["working"].clone();
                let index = user_preset(
                    state,
                    "Built-in presets are read-only. Use Save as new… to keep your changes.",
                )?;
                state["presets"][index]["eq"] = working;
            }
            "rename" => {
                confirmed(state, payload)?;
                let title = name(
                    field("name").and_then(Value::as_str).unwrap_or_default(),
                    false,
                )?;
                let index = user_preset(state, "Built-in presets cannot be renamed.")?;
                let id = state["presets"][index]["id"].clone();
                let taken = folded(&title);
                if presets(state).iter().any(|p| {
                    folded(p["name"].as_str().unwrap_or_default()) == taken && p["id"] != id
                }) {
                    return Err(Error::refusal("A preset already uses that name."));
                }
                state["presets"][index]["name"] = json!(title);
            }
            "delete" => {
                confirmed(state, payload)?;
                let index = user_preset(state, "Built-in presets cannot be deleted.")?;
                let id = state["presets"][index]["id"].clone();
                state["presets"]
                    .as_array_mut()
                    .expect("presets")
                    .remove(index);
                state["selected"] = json!("flat");
                state["working"] = flat_eq();
                // Game and everyday sounds that came from it keep their sound, now as an edited Flat.
                for game in state["games"]
                    .as_object_mut()
                    .into_iter()
                    .flat_map(|g| g.values_mut())
                {
                    if game["selected"] == id {
                        game["selected"] = json!("flat");
                    }
                }
                if py::truthy(&state["outside"]) && state["outside"]["selected"] == id {
                    state["outside"]["selected"] = json!("flat");
                }
            }
            "own_sound" => {
                let Some(Value::Bool(enabled)) = field("enabled") else {
                    return Err(Error::refusal("Invalid game sound setting."));
                };
                let game = self.game.borrow().clone();
                let Some(game) =
                    game.filter(|g| field("appid").is_some_and(|a| py::eq(a, &g["appid"])))
                else {
                    return Err(Error::refusal(
                        "The running game changed. Check the sound and try again.",
                    ));
                };
                let appid = game["appid"].as_str().unwrap_or_default().to_owned();
                if *enabled {
                    if state["games"].get(&appid).is_none() {
                        if state["games"].as_object().map_or(0, |g| g.len()) >= MAX_GAMES {
                            return Err(Error::refusal(format!(
                                "At most {MAX_GAMES} games can have their own sound. Forget one first."
                            )));
                        }
                        // Starts as the sound playing now; changes from here on apply to this game only.
                        let sound = json!({"name": game["name"].clone(), "selected": state["selected"].clone(),
                                           "working": state["working"].clone()});
                        state["games"]
                            .as_object_mut()
                            .expect("games")
                            .insert(appid.clone(), sound);
                    }
                    switch_scope(state, &appid);
                } else if state["games"].get(&appid).is_some() {
                    switch_scope(state, "");
                    state["games"]
                        .as_object_mut()
                        .expect("games")
                        .shift_remove(&appid);
                }
            }
            "forget_game" => {
                let appid = match field("appid") {
                    Some(Value::String(a)) if state["games"].get(a).is_some() => a.clone(),
                    _ => return Err(Error::refusal("That game has no sound of its own.")),
                };
                if state["scope"] == appid.as_str() {
                    switch_scope(state, "");
                }
                state["games"]
                    .as_object_mut()
                    .expect("games")
                    .shift_remove(&appid);
            }
            "revert" => {
                confirmed(state, payload)?;
                state["working"] = selected_preset(state, None)?["eq"].clone();
            }
            "reset" => state["working"] = flat_eq(),
            "import" => {
                let (files, path) = (self.files.clone(), field("path").cloned());
                let text = tokio::task::spawn_blocking(move || files.read(path.as_ref()))
                    .await
                    .map_err(|_| dk::panicked())??;
                let entries = decode_import(&text)?;
                let room = MAX_PRESETS - state["presets"].as_array().map_or(0, Vec::len);
                if entries.len() > room {
                    return Err(Error::refusal(if room > 0 {
                        format!(
                            "This file has {} presets; there is room for {room}.",
                            entries.len()
                        )
                    } else {
                        "The preset library is full. Delete some presets first.".into()
                    }));
                }
                for (name, eq) in &entries {
                    create_preset(state, Some(&json!(name)), eq)?;
                }
                let n = entries.len();
                return Ok(json!(format!(
                    "Imported {n} preset{}. Select one to hear it.",
                    if n != 1 { "s" } else { "" }
                )));
            }
            _ => unreachable!("listed in HANDLERS"),
        }
        Ok(Value::Null)
    }

    /// `abandon()`: close for the loader's stop at once: keeps unsaved edits, ends the audio.
    pub async fn abandon(&self) {
        self.closed.set(true);
        self.cancel_draft();
        if self.draft_dirty.get() {
            self.save_draft();
        }
        if let Some(monitor) = self.monitor.borrow_mut().take() {
            monitor.abort();
        }
        self.runtime.abandon().await;
    }

    /// `close()`: end everything between transactions, keeping slider edits made meanwhile.
    pub async fn close(&self) {
        self.closed.set(true);
        self.runtime.closing.set(true);
        // Keep unsaved slider edits before the lock: the loader kills us ~5 s after unloading, maybe mid-start.
        self.cancel_draft();
        if self.draft_dirty.get() {
            self.save_draft();
        }
        let _change = self.changes.lock().await;
        let _guard = self.lock.lock().await;
        self.cancel_draft();
        if self.draft_dirty.get() {
            self.save_draft();
        }
        let monitor = self.monitor.borrow_mut().take();
        if let Some(monitor) = monitor {
            monitor.abort();
            let _ = monitor.await;
        }
        let _ = self.runtime.stop(false).await;
        self.runtime.close_events().await;
    }
}

/// `_user_preset(state, factory_error)`: the index of the selected user preset.
fn user_preset(state: &Value, factory_error: &str) -> Result<usize, Error> {
    let selected = &state["selected"];
    if FACTORY_IDS.iter().any(|id| selected == id) {
        return Err(Error::refusal(factory_error));
    }
    state["presets"]
        .as_array()
        .and_then(|list| list.iter().position(|p| &p["id"] == selected))
        .ok_or_else(|| Error::refusal("Preset no longer exists. Try again."))
}

/// `_confirmed(state, payload)`: a confirmation dialog must not apply to a preset selected after it opened.
fn confirmed(state: &Value, payload: &Value) -> Result<(), Error> {
    if let Some(id) = payload.get("id")
        && !py::eq(id, &state["selected"])
    {
        return Err(Error::refusal(
            "The selected preset changed. Check it and try again.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

// The filter is a real process there, ended with signals.
#[cfg(all(test, unix))]
mod session_tests;
