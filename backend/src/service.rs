// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Serialized, cancellation-safe application service, independent of the panel.
//!
//! Every change is a transaction, one at a time: audio first, then the disk; a failure restores the previous sound.
//! The sound has its own lock, free while files are read or written, so a slow card never delays the monitor's
//! reaction to headphones. Always `changes` first, then `lock`.
//! A transaction runs as its own task, so a call the loader drops never stops it halfway.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use dk::Error;
use dk::plugin::{error, info, warn};
use dk::rpc::{UNEXPECTED, fail, ok, with};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use crate::failure::{NO_ANSWER, NODE_GONE, OUTPUT_GONE, is, shown};
use crate::graph::{SINK_NAME, headroom};
use crate::model::{
    EqSettings, FLAT, Game, LIMITS, MAX_GAMES, MAX_PRESETS, Preset, SCHEMA_VERSION, Sound, State,
    decode_import, in_range, is_appid, output_name,
};
use crate::names::{game_name, name};
use crate::runtime::{Output, Runtime, now, private, sleep, tail};
use crate::storage::{PresetFiles, RECOVERED, Store};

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
const UNLOADING: &str = "DeckyEQ is unloading.";

const GAME_CHANGED: &str = "The running game changed. Check the sound and try again.";

/// What the panel asks for: the action's name and its payload. The panel's payloads also carry `scope`, see
/// [`Service::perform`].
#[derive(Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
enum Action {
    /// Slider edits; the Volume boost is dragged like a slider, so it travels with them.
    Edit {
        eq: Value,
        boost: Option<f64>,
    },
    Enable {
        enabled: bool,
    },
    Output {
        target: String,
        speakers_only: bool,
    },
    Select {
        id: String,
    },
    SaveAs {
        name: String,
    },
    Save {},
    /// `id`: the preset the dialog was opened for.
    Rename {
        id: Option<String>,
        name: String,
    },
    Delete {
        id: Option<String>,
    },
    Revert {
        id: Option<String>,
    },
    Reset {},
    Import {
        path: String,
    },
    Export {
        #[serde(default)]
        all: bool,
        directory: Option<String>,
    },
    /// A sound of its own for the running game `appid`, or no longer.
    OwnSound {
        enabled: bool,
        appid: String,
    },
    ForgetGame {
        appid: String,
    },
    /// Reconnect EQ.
    Refresh {},
}

/// Where the sound is, for the panel and the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Off,
    Unavailable,
    Connecting,
    Active,
    /// Steam plays to another output.
    Standby,
    /// "Speakers only" is on and the output is on another port.
    Bypassed,
    /// The output is not connected.
    Waiting,
    Error,
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        self.serialize(f)
    }
}

/// The running game the panel reports.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct RunningGame {
    appid: String,
    name: String,
}

pub struct Service {
    store: RefCell<Store>,
    pub runtime: Rc<Runtime>,
    files: PresetFiles,
    version: String,
    data: RefCell<State>,
    /// The (phase, error) last logged: the log hears changes, not heartbeats.
    reported: RefCell<Option<(Phase, Option<String>)>>,
    revision: Cell<i64>,
    pub phase: Cell<Phase>,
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
    /// Pending save of slider edits and game switches; any other change saves at once.
    draft_task: RefCell<Option<JoinHandle<()>>>,
    /// Slider edits and game switches not yet on disk, also after a failed save.
    draft_dirty: Cell<bool>,
    /// Among them are the user's own edits, not only a game switch, which a restart does not need.
    edited: Cell<bool>,
    /// The last save failed: its reason is logged once, not at every retry.
    save_failed: Cell<bool>,
    game: RefCell<Option<RunningGame>>,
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
            phase: Cell::new(Phase::Off),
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
            edited: Cell::new(false),
            save_failed: Cell::new(false),
            game: RefCell::new(None),
            switched: Cell::new(0),
        }))
    }

    fn data(&self) -> State {
        self.data.borrow().clone()
    }

    fn set_phase(&self, phase: Phase, message: &str) {
        self.phase.set(phase);
        *self.message.borrow_mut() = message.into();
    }

    pub async fn start(self: &Rc<Self>) {
        // Serialized with close(): an unload during startup must not leave routing or a monitor behind.
        let _change = self.changes.lock().await;
        let _guard = self.lock.lock().await;
        if self.closed.get() {
            return;
        }
        if !self.data.borrow().scope.is_empty() {
            // A game's sound left active by a crash or reboot; the panel reports a running game within two seconds.
            let mut updated = self.data();
            updated.switch_scope("");
            *self.data.borrow_mut() = updated.clone();
            let _ = self.write(updated).await; // The next save writes it; the sound is right either way.
        }
        if self.runtime.supported {
            let result = dk::caught_async(async {
                self.recover().await;
                self.sync(&self.data(), 0.0).await?;
                if !self.data.borrow().enabled {
                    self.runtime.scan().await?; // The idle monitor rescans only on audio events.
                }
                Ok(())
            })
            .await;
            match result {
                Err(e) if is(&e, NO_ANSWER) => self.owe(), // e.g. at boot: the monitor retries
                Err(e) => {
                    // never leave the plugin without a monitor, nor a bug's half-started filter
                    if !e.is_refusal() {
                        error!("Starting the audio failed: {e}");
                        self.stop().await;
                    }
                    self.failed(&e);
                }
                Ok(()) => {}
            }
        } else {
            self.set_phase(
                Phase::Unavailable,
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

    /// Logs the audio state when it changes (never per heartbeat), without the message: it names the
    /// output, and headphones are often named after their owner.
    fn report(&self) {
        let seen = (self.phase.get(), self.error.borrow().clone());
        if self.reported.borrow().as_ref() != Some(&seen) {
            *self.reported.borrow_mut() = Some(seen.clone());
            match &seen.1 {
                Some(error) => warn!("Audio {}: {error}", seen.0),
                None => info!("Audio {}", seen.0),
            }
        }
    }

    /// After a failure: without the filter, playback continues directly, and nothing half-applied stays.
    async fn stop(&self) {
        let _ = dk::caught_async(self.runtime.stop(false)).await;
    }

    fn failed(&self, e: &Error) {
        *self.error.borrow_mut() = Some(shown(e));
        self.set_phase(
            Phase::Error,
            "Audio changes are paused. Check your output, then use Reconnect EQ.",
        );
        self.failures.set(self.failures.get() + 1);
        self.failed_at.set(now());
        let backoff = (8.0 * 2f64.powi(self.failures.get() as i32 - 1)).min(60.0);
        self.retry_at.set(self.failed_at.get() + backoff);
    }

    fn connecting(&self) {
        let data = self.data.borrow();
        if data.enabled
            && matches!(
                self.phase.get(),
                Phase::Off | Phase::Active | Phase::Standby
            )
            && !self.runtime.running()
        {
            // A start met a tool hiccup: say so, not a filter that is not there.
            let output = self.runtime.outputs();
            let output = output.iter().find(|o| o.name == data.target);
            // the raw name of a Bluetooth one is its address
            let name = output.map_or("the selected output", |o| &o.description);
            self.set_phase(Phase::Connecting, &format!("Connecting to {name}…"));
        }
    }

    /// A tool did not answer in a transaction. Keep the last confirmed sound playing and look again within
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
            // Also of a panic (a bug): not the end of monitoring.
            let result = dk::caught_async(self.watch_once()).await;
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
                let enabled = self.data.borrow().enabled;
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
                    self.stop().await;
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
            retry_in.clamp(0.5, VERIFY_SECONDS)
        } else if self.owed.get() {
            0.5
        } else {
            VERIFY_SECONDS
        };
        let changed = self.runtime.wait_for_change(wait).await || self.owed.get();
        self.owed.set(changed);
        // Settings a full disk refused are tried again, unless a change or its save is under way.
        let failed = self.draft_dirty.get() && self.draft_task.borrow().is_none();
        if failed && !self.closed.get() && self.changes.try_lock().is_ok() {
            self.save_soon();
        }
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
                    .apply(&data.sound.working, VERIFY_SECONDS, data.boost)
                    .await
                {
                    Err(e) if is(&e, NODE_GONE) => self.rebuild(&data).await?,
                    other => other?,
                }
                self.tool_errors.set(0);
                self.owed.set(false);
                return Ok(());
            }
            if changed && !self.data.borrow().enabled {
                self.runtime.scan().await?; // Keep the output list current while EQ is off.
            }
            self.sync(&self.data(), VERIFY_SECONDS).await?;
        }
        self.tool_errors.set(0);
        self.owed.set(false);
        Ok(())
    }

    /// PipeWire restarted under the filter (its node is gone): builds it again, no error.
    async fn rebuild(self: &Rc<Self>, data: &State) -> Result<(), Error> {
        match self.start_filter(data).await {
            Err(e) if is(&e, OUTPUT_GONE) => {} // Nothing runs now; sync finds where the output went.
            other => other?,
        }
        self.sync(data, 0.0).await
    }

    async fn start_filter(&self, data: &State) -> Result<(), Error> {
        self.runtime
            .start(
                &data.sound.working,
                &data.target,
                data.boost,
                data.speakers_only,
            )
            .await
    }

    /// Settles a journal left by DeckyEQ 1.0. Never fatal.
    async fn recover(&self) {
        let _ = self.runtime.recover().await; // It keeps what it could not settle and tries on the next event.
    }

    /// Brings the filter in line with data. Apart from one_volume, it never changes outputs,
    /// streams or volumes.
    async fn sync(self: &Rc<Self>, data: &State, max_age: f64) -> Result<(), Error> {
        let runtime = &self.runtime;
        if !runtime.supported {
            let reason = runtime.reason.clone().unwrap_or_default();
            if data.enabled {
                return Err(Error::refusal(reason));
            }
            self.set_phase(Phase::Unavailable, &reason);
            return Ok(());
        }
        if !data.enabled {
            if runtime.has_process() {
                runtime.stop(false).await?;
            }
            self.set_phase(Phase::Off, "EQ is off, so changes are not heard.");
            *self.error.borrow_mut() = None;
            self.retry_at.set(0.0);
            self.failures.set(0);
            return Ok(());
        }
        let (outputs, default) = runtime.scan().await?;
        self.answered.set(true);
        let target = outputs.iter().find(|o| o.name == data.target);
        let Some(output) = target.filter(|t| t.speaker || !data.speakers_only) else {
            if runtime.has_process() {
                // Its own output switched to headphones: silence the speaker EQ at once, no ramp.
                let mute = target.is_some() && runtime.target().as_ref() == Some(&data.target);
                runtime.stop(mute).await?;
            }
            self.idle(target.is_some());
            return Ok(());
        };
        if let Some(code) = runtime.returncode()
            && now() - runtime.started_at() < CRASH_SECONDS
        {
            // The filter ended on its own soon after it started: pause like any failure, the backoff retries.
            let log = private(&runtime.log_text());
            warn!(
                "The DeckyEQ filter exited with {code}: {}",
                tail(&log, 1024)
            );
            let reason = tail(log.trim(), 240).to_owned();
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
            if !runtime.running() || runtime.target().as_ref() != Some(&data.target) {
                self.start_filter(data).await
            } else {
                match runtime
                    .apply(&data.sound.working, max_age, data.boost)
                    .await
                {
                    // PipeWire restarted under the filter: build it again, no error.
                    Err(e) if is(&e, NODE_GONE) => self.start_filter(data).await,
                    other => other,
                }
            }
        };
        match started.await {
            Err(e) if is(&e, OUTPUT_GONE) => {
                // Unplugged, or headphones plugged in, while starting: nothing runs; the next event looks again.
                let outputs = runtime.outputs();
                let other_port = |o: &Output| o.name == data.target && !o.speaker;
                let bypassed = data.speakers_only && outputs.iter().any(other_port);
                self.idle(bypassed);
                return Ok(());
            }
            other => other?,
        }
        runtime.one_volume(false).await?;
        // Playback that Steam sends elsewhere does not pass the filter, so "standby" describes Steam's output.
        let playing = data.target == default || default == SINK_NAME;
        let description = &output.description;
        if playing {
            self.set_phase(Phase::Active, &format!("EQ on {description}"));
        } else {
            self.set_phase(
                Phase::Standby,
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

    /// Nothing plays through DeckyEQ.
    fn idle(&self, bypassed: bool) {
        match bypassed {
            true => self.set_phase(
                Phase::Bypassed,
                "Speakers only is on, so EQ is off on this output.",
            ),
            false => self.set_phase(
                Phase::Waiting,
                "The selected output is not connected. Choose another under Output.",
            ),
        }
        *self.error.borrow_mut() = None;
        self.retry_at.set(0.0);
        self.failures.set(0);
    }

    /// What the panel shows.
    pub fn snapshot(&self) -> Value {
        let data = self.data.borrow();
        let selected = data.selected_preset().ok();
        let headroom = headroom(&data.sound.working);
        let games = data.games.iter();
        let games: Map<String, Value> = games
            .map(|game| {
                let mut shown = json!({"name": game.name});
                if game.off {
                    shown["off"] = json!(true);
                }
                (game.appid.clone(), shown)
            })
            .collect();
        let presets: Vec<Value> = data.all_presets().map(Preset::json).collect();
        json!({"version": self.version, "revision": self.revision.get(),
               "state": {"version": SCHEMA_VERSION, "enabled": data.enabled, "target": data.target,
                         "speakers_only": data.speakers_only, "boost": data.boost,
                         "selected": data.sound.selected, "working": data.sound.working,
                         "scope": data.scope, "games": games},
               "game": *self.game.borrow(), "presets": presets,
               "dirty": selected.is_none_or(|p| p.eq != data.sound.working),
               "audio": {"supported": self.runtime.supported, "phase": self.phase.get(),
                         "message": *self.message.borrow(), "error": *self.error.borrow(),
                         "game_error": *self.game_error.borrow(), "outputs": self.runtime.outputs(),
                         "default": self.runtime.default(), "compensation": headroom.compensation,
                         "effective_preamp": headroom.effective_preamp},
               "warning": self.store.borrow().warning, "home": self.files.home.to_string_lossy(),
               "export_directory": self.files.default_directory.to_string_lossy()})
    }

    /// The panel saw a game start or end (`appid` "").
    pub async fn set_game(self: &Rc<Self>, appid: String, title: &str) -> Result<Value, Error> {
        let game = if appid.is_empty() {
            None
        } else if is_appid(&appid) {
            let name = game_name(title, false).unwrap_or_else(|_| format!("App {appid}"));
            Some(RunningGame { appid, name })
        } else {
            return Ok(fail("Invalid game.", None));
        };
        if self.closed.get() {
            return Ok(fail(UNLOADING, None));
        }
        let this = self.clone();
        let result = tokio::task::spawn_local(async move { this.switch_game(game).await })
            .await
            .map_err(|_| dk::panicked())?;
        self.report();
        Ok(result)
    }

    async fn switch_game(self: &Rc<Self>, game: Option<RunningGame>) -> Value {
        let _change = self.changes.lock().await;
        if self.closed.get() {
            return fail(UNLOADING, None);
        }
        // The game's own sound, or the everyday one.
        let own = game
            .as_ref()
            .filter(|g| self.data.borrow().game(&g.appid).is_some_and(|g| !g.off));
        let scope = own.map(|g| g.appid.clone()).unwrap_or_default();
        if self.data.borrow().scope != scope {
            let mut updated = self.data();
            updated.switch_scope(&scope);
            // The sound is right also when it cannot be saved: like a slider edit, it is written soon after.
            if let Err(e) = self.commit(updated, false).await {
                // Shown with "could not be applied"; the panel retries every 30 s: log the reason once.
                if self.data.borrow().scope.is_empty() {
                    *self.game.borrow_mut() = game;
                }
                let error = shown(&e);
                if self.game_error.borrow().as_ref() != Some(&error) {
                    let which = if scope.is_empty() { "none" } else { &scope };
                    warn!("Could not switch to the sound for game {which}: {error}");
                }
                *self.game_error.borrow_mut() = Some(error.clone());
                return fail(error, Some(self.snapshot()));
            }
            self.switched.set(self.revision.get());
            let sound = if scope.is_empty() {
                "the everyday sound"
            } else {
                "its own sound"
            };
            let which = game.as_ref().map_or("none", |g| &g.appid);
            info!("Game {which}: {sound}");
        }
        *self.game.borrow_mut() = game;
        *self.game_error.borrow_mut() = None;
        ok(Some(self.snapshot()))
    }

    /// A change from the panel, made in the state of `revision`.
    pub async fn perform(
        self: &Rc<Self>,
        name: String,
        payload: Map<String, Value>,
        revision: i64,
    ) -> Result<Value, Error> {
        // The sound the panel showed when the user acted.
        let scope = payload.get("scope").cloned();
        let action = Action::deserialize(json!({"action": name, "payload": payload}))
            .map_err(|e| Error::other(e.to_string()))?;
        if self.closed.get() {
            return Ok(fail(UNLOADING, None));
        }
        let quiet = matches!(action, Action::Edit { .. });
        let this = self.clone();
        let result = tokio::task::spawn_local(async move {
            let _change = this.changes.lock().await;
            let result = dk::caught_async(this.act(action, scope, revision)).await;
            (result, this.snapshot())
        });
        let (result, state) = result.await.map_err(|_| dk::panicked())?;
        self.report();
        Ok(match result {
            Ok(extra) => {
                if !quiet {
                    info!("Action {name} done");
                }
                with(ok(Some(state)), &extra)
            }
            // Reported to the panel, never a raw error to the loader.
            Err(e) if e.is_refusal() => {
                warn!("Action {name} refused: {}", e.message());
                fail(e.message(), Some(state))
            }
            Err(e) => {
                // A bug: its text may name a path, so only the log has it.
                error!("Action {name} failed: {e}");
                fail(UNEXPECTED, Some(state))
            }
        })
    }

    /// The caller holds `changes`. Returns what the answer has beside the state.
    async fn act(
        self: &Rc<Self>,
        action: Action,
        scope: Option<Value>,
        revision: i64,
    ) -> Result<Map<String, Value>, Error> {
        if self.closed.get() {
            return Err(Error::refusal(UNLOADING));
        }
        if revision < self.switched.get() {
            return Err(Error::refusal(
                "The game's sound was switched. Your change was not applied; try again.",
            ));
        }
        if revision != self.revision.get() {
            return Err(Error::refusal(
                "Settings changed meanwhile. Check them and try again.",
            ));
        }
        // A game that started or ended since has switched the sound.
        if scope.is_some_and(|scope| scope != self.data.borrow().scope.as_str()) {
            return Err(Error::refusal(GAME_CHANGED));
        }
        let (key, value) = match action {
            Action::Refresh {} => {
                self.reconnect().await?;
                return Ok(Map::new());
            }
            Action::Export { all, directory } => {
                ("path", json!(self.export(all, directory).await?))
            }
            action => {
                // A draft edit keeps the previous settings backup; library changes refresh it.
                let backup = !matches!(action, Action::Edit { .. });
                let mut updated = self.data();
                let note = self.change(&mut updated, action).await?;
                self.commit(updated, backup).await?;
                // The user has seen the notice about recovered settings.
                let warning = &mut self.store.borrow_mut().warning;
                warning.take_if(|w| w == RECOVERED);
                ("message", json!(note))
            }
        };
        Ok(Map::from_iter([(key.to_owned(), value)]))
    }

    async fn reconnect(self: &Rc<Self>) -> Result<(), Error> {
        let _guard = self.lock.lock().await;
        let Err(e) = dk::caught_async(self.sync(&self.data(), 0.0)).await else {
            return Ok(());
        };
        if is(&e, NO_ANSWER) {
            self.owe();
            return Err(e);
        }
        if !e.is_refusal() {
            error!("Reconnecting EQ failed: {e}");
        }
        self.stop().await;
        self.failed(&e);
        Err(Error::refusal(shown(&e)))
    }

    /// Applies the new settings to audio, then to disk; any failure restores the previous
    /// sound. Slider edits and game switches (backup false) are saved DRAFT_SAVE_SECONDS after the last one. The
    /// caller holds `changes`.
    async fn commit(self: &Rc<Self>, updated: State, backup: bool) -> Result<(), Error> {
        let old = self.data();
        if updated == old {
            return Ok(());
        }
        // Editing a library entry must not touch audio.
        let supported = self.runtime.supported;
        let routing = supported
            && (updated.enabled, updated.speakers_only, &updated.target)
                != (old.enabled, old.speakers_only, &old.target);
        let tone =
            supported && (updated.boost, &updated.sound.working) != (old.boost, &old.sound.working);
        let mut guard = Some(self.lock.lock().await);
        let phase = self.phase.get();
        // While audio is paused, still connecting, or not passing the filter, a draft edit is only kept.
        let kept = !routing
            && (now() < self.retry_at.get()
                || !self.runtime.running()
                    && (self.owed.get() || matches!(phase, Phase::Bypassed | Phase::Waiting)));
        let unsaved = self.draft_dirty.get();
        let applied = async {
            if tone
                && !routing
                && matches!(phase, Phase::Active | Phase::Standby)
                && self.runtime.running()
            {
                let eq = &updated.sound.working;
                match self.runtime.apply(eq, 0.0, updated.boost).await {
                    Err(e) if is(&e, NODE_GONE) => self.rebuild(&updated).await?, // a slider edit needs no rescan
                    other => other?,
                }
            } else if (routing || tone) && !kept {
                self.sync(&updated, 0.0).await?;
            }
            if backup {
                // Already the settings for the monitor, which may look at the outputs during the write, and for an
                // unload, which then writes them itself.
                *self.data.borrow_mut() = updated.clone();
                self.draft_dirty.set(true);
                guard = None;
                self.write(updated.clone()).await?;
                self.saved();
            }
            Ok(())
        };
        if let Err(e) = dk::caught_async(applied).await {
            let _guard = match guard {
                Some(guard) => guard,
                None => self.lock.lock().await,
            };
            *self.data.borrow_mut() = old.clone();
            self.draft_dirty.set(unsaved);
            if backup && !e.is_refusal() {
                self.save_soon(); // A bug may have struck after the file was written: it gets the old settings back.
            }
            if !e.is_refusal() {
                error!("Applying the change failed: {e}");
            }
            let rollback = if is(&e, NO_ANSWER) {
                self.owe(); // A rollback would only time out again under the lock: the monitor does it.
                Ok(())
            } else if routing || tone {
                dk::caught_async(self.sync(&old, 0.0)).await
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
                    self.stop().await;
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
        if !backup && updated.scope == old.scope {
            self.edited.set(true); // Not a game switch.
        }
        *self.data.borrow_mut() = updated;
        self.revision.set(self.revision.get() + 1);
        self.cancel_draft();
        self.draft_dirty.set(false);
        if !backup {
            self.save_soon();
        }
        Ok(())
    }

    /// Saves the settings DRAFT_SAVE_SECONDS from now, unless something else saves them first.
    fn save_soon(self: &Rc<Self>) {
        self.cancel_draft();
        self.draft_dirty.set(true);
        let this = self.clone();
        *self.draft_task.borrow_mut() = Some(tokio::task::spawn_local(async move {
            sleep(DRAFT_SAVE_SECONDS).await;
            let _change = this.changes.lock().await;
            this.draft_task.borrow_mut().take(); // never aborts itself: only forgets the handle
            let saved = this.write(this.data()).await;
            this.draft_saved(saved);
        }));
    }

    fn cancel_draft(&self) {
        if let Some(task) = self.draft_task.borrow_mut().take() {
            task.abort();
        }
    }

    /// Writes the settings off the plugin's thread: on a slow card the panel and the monitor go on meanwhile.
    async fn write(&self, data: State) -> Result<(), Error> {
        let store = self.store.borrow().clone();
        dk::blocking(move || store.save(&data)).await
    }

    /// Saves the slider edits at once, for an unload.
    fn save_draft(&self) {
        let store = self.store.borrow().clone();
        let saved = dk::caught(|| store.save(&self.data())); // the filter still has to end
        self.draft_saved(saved);
    }

    fn draft_saved(&self, saved: Result<(), Error>) {
        if let Err(e) = saved {
            if !self.save_failed.replace(true) {
                warn!("Saving the settings failed: {}", e.message());
            }
            if self.edited.get() {
                let warning = format!("{DRAFT_WARNING}{}", shown(&e));
                self.store.borrow_mut().warning = Some(warning);
            }
            return; // Still dirty: the monitor's next pass, the next edit or close() tries again.
        }
        self.draft_dirty.set(false);
        self.saved();
    }

    /// Everything is on disk: nothing is left to warn about.
    fn saved(&self) {
        self.edited.set(false);
        self.save_failed.set(false);
        let warning = &mut self.store.borrow_mut().warning;
        warning.take_if(|w| w.starts_with(DRAFT_WARNING));
    }

    async fn export(&self, all: bool, directory: Option<String>) -> Result<String, Error> {
        let data = self.data();
        let title = match all {
            true => "DeckyEQ-presets".to_owned(),
            false => data.selected_preset()?.name.clone(),
        };
        let document = data.export(all)?;
        let files = self.files.clone();
        // Off the plugin's thread: a folder on a stalled mount must not freeze it (status and unload included).
        dk::blocking(move || files.write(&document, &title, directory.as_deref())).await
    }

    /// Makes the change in a copy of the settings; a note for the user, if there is one.
    async fn change(&self, state: &mut State, action: Action) -> Result<Option<String>, Error> {
        match action {
            Action::Refresh {} | Action::Export { .. } => {} // change no settings, see act()
            Action::Edit { eq, boost } => {
                state.sound.working = EqSettings::read(Some(&eq), false)?;
                if boost.is_some() {
                    state.boost = in_range(boost, LIMITS.boost, "Volume boost")?;
                    state.boost_before = None; // Moved by the user: theirs from now on.
                }
            }
            Action::Enable { enabled } => {
                state.enabled = enabled;
                if enabled && state.target.is_empty() {
                    state.target = self.first_output(state.speakers_only).await?;
                }
            }
            Action::Output {
                target,
                speakers_only,
            } => {
                state.target = output_name(Some(&target))?;
                state.speakers_only = speakers_only;
            }
            Action::Select { id } => {
                let preset = state.preset(&id)?.clone();
                state.sound = Sound {
                    selected: preset.id,
                    working: preset.eq,
                };
                // A built-in tuned with a Volume boost brings it along, until another preset is chosen. The boost is
                // shared, so a game's own sound leaves it alone.
                let everyday = state.scope.is_empty();
                match preset.builtin.and_then(|b| b.boost) {
                    Some(tuned) if tuned != state.boost && everyday => {
                        state.boost_before = Some(state.boost);
                        state.boost = tuned;
                        return Ok(Some(format!("Volume boost set to {tuned} dB")));
                    }
                    Some(tuned) if tuned != state.boost => {
                        return Ok(Some(format!(
                            "This preset is tuned for Volume boost {tuned} dB. Yours is shared by every game and stays at {} dB.",
                            state.boost
                        )));
                    }
                    None if everyday => {
                        if let Some(before) = state.boost_before.take() {
                            state.boost = before;
                            return Ok(Some(format!("Volume boost back to {before} dB")));
                        }
                    }
                    _ => {}
                }
            }
            Action::SaveAs { name } => {
                state.sound.selected = state.create_preset(&name, state.sound.working.clone())?;
                if state.scope.is_empty() {
                    state.boost_before = None; // Saved with the boost it plays at: the user's own now.
                }
            }
            Action::Save {} => {
                let index = user_preset(
                    state,
                    "Built-in presets are read-only. Use Save as new… to keep your changes.",
                )?;
                let new = state.sound.working.clone();
                let old = std::mem::replace(&mut state.presets[index].eq, new.clone());
                // Game and everyday sounds that play the preset as it was follow it; edited ones stay.
                let games = state.games.iter_mut().map(|g| &mut g.sound);
                for sound in games.chain(&mut state.outside) {
                    if sound.selected == state.sound.selected && sound.working == old {
                        sound.working = new.clone();
                    }
                }
            }
            Action::Rename { id, name: title } => {
                confirmed(state, id)?;
                let title = name(&title, false)?;
                let index = user_preset(state, "Built-in presets cannot be renamed.")?;
                if state.name_taken(&title, Some(&state.sound.selected)) {
                    return Err(Error::refusal("A preset already uses that name."));
                }
                state.presets[index].name = title;
            }
            Action::Delete { id } => {
                confirmed(state, id)?;
                let index = user_preset(state, "Built-in presets cannot be deleted.")?;
                let id = state.presets.remove(index).id;
                state.sound = State::default().sound;
                // Game and everyday sounds that came from it keep their sound, now as an edited Flat.
                let games = state.games.iter_mut().map(|g| &mut g.sound);
                for sound in games.chain(&mut state.outside) {
                    if sound.selected == id {
                        sound.selected = FLAT.into();
                    }
                }
            }
            Action::Revert { id } => {
                confirmed(state, id)?;
                state.sound.working = state.selected_preset()?.eq.clone();
            }
            Action::Reset {} => state.sound.working = EqSettings::flat(),
            Action::OwnSound { enabled, appid } => {
                let game = self.game.borrow().clone();
                let game = game
                    .filter(|g| g.appid == appid)
                    .ok_or_else(|| Error::refusal(GAME_CHANGED))?;
                let own = state.game(&appid).is_some();
                if enabled {
                    if !own {
                        if state.games.len() >= MAX_GAMES {
                            return Err(Error::refusal(format!(
                                "At most {MAX_GAMES} games can have their own sound. Forget one first."
                            )));
                        }
                        // Starts as the sound playing now; changes from here on apply to this game only.
                        let sound = state.sound.clone();
                        state.games.push(Game::new(game.appid, game.name, sound));
                    }
                    state.switch_scope(&appid);
                } else if state.scope == appid {
                    state.switch_scope("");
                }
                if let Some(game) = state.games.iter_mut().find(|g| g.appid == appid) {
                    game.off = !enabled;
                }
            }
            Action::ForgetGame { appid } => {
                if state.game(&appid).is_none() {
                    return Err(Error::refusal("That game has no sound of its own."));
                }
                state.forget(&appid);
            }
            Action::Import { path } => {
                let files = self.files.clone();
                let text = dk::blocking(move || files.read(&path)).await?;
                let entries = decode_import(&text)?;
                let (n, room) = (entries.len(), MAX_PRESETS - state.presets.len());
                if n > room && room > 0 {
                    return Err(Error::refusal(format!(
                        "This file has {n} presets; there is room for {room}."
                    )));
                }
                for (name, eq) in entries {
                    state.create_preset(&name, eq)?;
                }
                let s = if n == 1 { "" } else { "s" };
                return Ok(Some(format!(
                    "Imported {n} preset{s}. Select one to hear it."
                )));
            }
        }
        Ok(None)
    }

    /// The output for the first time EQ is turned on: Steam's, or else the speakers.
    async fn first_output(&self, speakers_only: bool) -> Result<String, Error> {
        if !self.runtime.supported {
            return Err(Error::refusal(
                self.runtime.reason.clone().unwrap_or_default(),
            ));
        }
        let (outputs, default) = self.runtime.scan().await?;
        let steams = |o: &&Output| o.name == default && (o.speaker || !speakers_only);
        let target = outputs
            .iter()
            .find(steams)
            .or_else(|| outputs.iter().find(|o| o.speaker))
            .ok_or_else(|| Error::refusal("Choose a connected audio output in Output first."))?;
        output_name(Some(&target.name))
    }

    /// Closes at once for the loader's stop: keeps unsaved edits, ends the audio.
    pub async fn abandon(&self) {
        self.closed.set(true);
        self.cancel_draft();
        if self.draft_dirty.get() {
            self.save_draft();
        }
        // A change or a monitor pass in progress moves the volume itself: cut short it would leave the output louder, and
        // next to the runtime's own hand-over it would lower the output twice.
        let _guard = tokio::time::timeout(self.runtime.handoff, self.lock.lock()).await;
        self.runtime.abandon().await;
        if let Some(monitor) = self.monitor.borrow_mut().take() {
            monitor.abort();
        }
    }

    /// Ends everything between transactions, keeping slider edits made meanwhile.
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
        self.stop().await;
        self.runtime.close_events().await;
    }
}

/// The index of the selected preset, which must be the user's; `builtin` is the refusal for the others.
fn user_preset(state: &State, builtin: &str) -> Result<usize, Error> {
    let id = &state.sound.selected;
    let index = state.presets.iter().position(|p| p.id == *id);
    index.ok_or_else(|| Error::refusal(builtin))
}

/// A confirmation dialog must not apply to a preset selected after it opened.
fn confirmed(state: &State, id: Option<String>) -> Result<(), Error> {
    if id.is_some_and(|id| id != state.sound.selected) {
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
mod attempts;
#[cfg(all(test, unix))]
mod session_tests;
