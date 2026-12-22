// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Unprivileged PipeWire filter lifecycle and live control readback.
//!
//! The equalizer is a WirePlumber smart filter placed in front of one output. WirePlumber links whatever plays to that
//! output through it, so DeckyEQ never moves streams or changes the volume heard (`one_volume` only keeps Steam off the
//! filter's own volume); if the filter stops, playback continues on the output directly at the user's volume.
//!
//! The filter (`pipewire -c`) and the event monitor (`pactl subscribe`) are tied to the plugin with a parent-death
//! signal (`dk::sys::die_with_plugin`), so neither outlives it, even when it is killed. Everything runs on the plugin's
//! one thread; state lives in cells borrowed only between awaits, since the monitor waits for events while a change runs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use dk::Error;
use dk::process::Env;
use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::failure::{NO_ANSWER, is, no_answer, node_gone, output_gone};
use crate::graph::{
    self, Controls, LEGACY_SINK_NAME, LEVEL, MUTED, PLAYBACK_NAME, SINK_NAME, control_payload,
    controls, filter_config, neutral, read_controls, same_controls,
};
use crate::model::EqSettings;
use crate::storage::{atomic_json, safe_directory, scratch_json};

pub const TOOLS: [&str; 4] = ["pipewire", "pw-cli", "pw-dump", "pactl"];
/// PulseAudio's native 100% volume, independent of locale.
pub const UNITY_VOLUME: i64 = 65536;
/// Fallback monitor interval when pactl subscribe is unavailable.
const POLL_SECONDS: f64 = 1.5;
/// One output switch emits a burst of events; act once it settles,
const EVENT_QUIET: f64 = 0.15;
/// or after this long at most, however busy the event stream is.
const EVENT_DRAIN_SECONDS: f64 = 1.0;
/// Further changes of the target (a held volume key) settle this briefly; its first one and a card change wait for nothing.
const TARGET_QUIET: f64 = 0.1;
/// PipeWire must expose the filter's controls within this time.
const START_SECONDS: f64 = 6.0;
const START_POLL_SECONDS: f64 = 0.12;
const TERMINATE_SECONDS: f64 = 3.0;
/// A listed DeckyEQ sink may be our last filter or a copy Decky is unloading (killed after ~5 s).
const STALE_SINK_SECONDS: f64 = 6.0;
/// Each step that hands Steam's output back while the plugin is unloading, and the wait for a change in progress before
/// them: six at most, and main.py gives the unload 4 s.
const HANDOFF_SECONDS: f64 = 0.5;
/// Lets the last neutral write reach the audio before the filter ends.
const SETTLE_SECONDS: f64 = 0.05;
/// An edit may start from a readback this recent instead of a new pw-dump.
const BASELINE_SECONDS: f64 = 15.0;
/// Legacy volume restores kept for absent devices/ports; the oldest are dropped.
const MAX_PENDING: usize = 8;
/// A longer line from the event monitor ends the subscription.
const LINE_LIMIT: usize = 65536;
const UNREACHABLE: &str = "Could not communicate with the desktop audio service.";
/// The native audio stage in the plugin's folder, for this processor.
pub const STAGE: &str = if cfg!(target_arch = "aarch64") {
    "bin/deckyeq_dsp-aarch64.so"
} else {
    "bin/deckyeq_dsp.so"
};
const INVALID_DATA: &str = "The audio service returned invalid data.";

/// Seconds of a steady clock, offset so that "never" (`-inf`) and "60 s ago at start" compare as on a running system.
pub fn now() -> f64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_secs_f64() + 100_000.0
}

pub async fn sleep(seconds: f64) {
    tokio::time::sleep(Duration::from_secs_f64(seconds.max(0.0))).await;
}

/// The user's audio session, without Decky's bundled libraries; untranslated pactl events and messages, JSON numbers
/// with a decimal point and device names in UTF-8.
fn environment() -> Env {
    dk::process::session_env(&[("LC_ALL", "C.UTF-8")])
}

/// Text for the panel (e.g. PipeWire's own errors) with the home folder, which names the user, as ~.
pub fn private(text: &str) -> String {
    let env = dk::process::session_env(&[]);
    let home = env
        .get(std::ffi::OsStr::new("HOME"))
        .map(|h| h.to_string_lossy().into_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| std::env::var("HOME").unwrap_or_default());
    let home = home.trim_end_matches(['/', '\\']);
    if home.is_empty() {
        text.to_owned()
    } else {
        text.replace(home, "~")
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|m| m.get(key))
}

/// The name of the sink's active port, "" without one. pactl gives the name or an object with it.
fn active_port(sink: &Value) -> &str {
    let port = get(sink, "active_port");
    port.and_then(|p| get(p, "name").or(Some(p)))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Text at most `n` characters long, from its start.
fn head(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(i, _)| &text[..i])
}

/// Text at most `n` characters long, from its end.
pub fn tail(text: &str, n: usize) -> &str {
    let from = text.char_indices().rev().nth(n.saturating_sub(1));
    from.map_or(text, |(i, _)| &text[i..])
}

/// An audio output, as the panel lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Output {
    pub name: String,
    pub description: String,
    pub port: String,
    pub speaker: bool,
}

/// Real outputs only (not ours, not EasyEffects or other virtual processors).
fn normalize_sinks(items: &Value) -> Result<Vec<Output>, Error> {
    let items = items
        .as_array()
        .filter(|items| items.len() <= 512)
        .ok_or_else(|| Error::refusal("Invalid audio output list."))?;
    let outputs = items.iter().filter_map(|sink| {
        let name = get(sink, "name")?.as_str()?;
        let real = ["alsa_output.", "bluez_output.", "bluez_sink."];
        if !real.iter().any(|prefix| name.starts_with(prefix)) {
            return None;
        }
        let port = active_port(sink);
        let description = get(sink, "description").and_then(Value::as_str);
        Some(Output {
            name: name.to_owned(),
            description: description
                .filter(|d| !d.is_empty())
                .unwrap_or(name)
                .to_owned(),
            port: port.to_owned(),
            speaker: port.to_lowercase().contains("speaker") && !name.starts_with("bluez"),
        })
    });
    Ok(outputs.collect())
}

/// A suspended filter keeps reporting the Props it last processed with, but keeps later writes.
fn suspended(node: &Value) -> bool {
    get(node, "info").and_then(|i| get(i, "state")) == Some(&json!("suspended"))
}

/// A sink's volume: its channel values and mute.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub values: Vec<i64>,
    pub mute: bool,
}

/// Volumes as numbers of PulseAudio, one for each of 1 to 32 channels.
fn checked_level(values: &[Option<i64>], mute: Option<&Value>) -> Result<Level, Error> {
    let mute = mute
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::refusal("The audio output returned an invalid volume."))?;
    let volume = |v: &Option<i64>| v.filter(|n| (0..=10 * UNITY_VOLUME).contains(n));
    let values: Option<Vec<i64>> = values.iter().map(volume).collect();
    let values = values
        .filter(|values| (1..=32).contains(&values.len()))
        .ok_or_else(invalid_volumes)?;
    Ok(Level { values, mute })
}

fn invalid_volumes() -> Error {
    Error::refusal("The audio output returned invalid channel volumes.")
}

/// The volume of a sink as pactl lists it.
fn sink_level(sink: &Value) -> Result<Level, Error> {
    let none = Map::new();
    let volume = match get(sink, "volume") {
        None => &none,
        Some(volume) => volume.as_object().ok_or_else(invalid_volumes)?,
    };
    let channels: Option<Vec<&str>> = match get(sink, "channel_map") {
        None => Some(volume.keys().map(String::as_str).collect()),
        Some(Value::String(s)) => Some(s.split(',').map(str::trim).collect()),
        Some(Value::Array(list)) => list.iter().map(Value::as_str).collect(),
        Some(_) => None,
    };
    let channels = channels
        .filter(|names| {
            let mut unique = names.clone();
            unique.sort_unstable();
            unique.dedup();
            names.len() == volume.len()
                && unique.len() == volume.len()
                && unique.iter().all(|name| volume.contains_key(*name))
        })
        .ok_or_else(|| Error::refusal("The audio output returned an invalid channel map."))?;
    if volume.values().any(|entry| !entry.is_object()) {
        return Err(invalid_volumes());
    }
    let value = |channel: &&str| volume[*channel].get("value").and_then(Value::as_i64);
    let values: Vec<_> = channels.iter().map(value).collect();
    checked_level(&values, get(sink, "mute"))
}

/// A volume DeckyEQ 1.0 still owes an output.
#[derive(Clone, Debug, PartialEq)]
struct Restore {
    target: String,
    /// The port the volume belongs to, "" for any.
    port: String,
    /// Also when the output is no longer at 100%, where 1.0 held it.
    force: bool,
    level: Level,
}

impl Restore {
    fn read(value: &Value) -> Result<Self, Error> {
        let text = |key: &str| get(value, key).and_then(Value::as_str);
        let force = get(value, "force").and_then(Value::as_bool);
        let (Some(target), Some(port), Some(force)) = (text("target"), text("port"), force) else {
            return Err(Error::refusal("Invalid saved audio volume."));
        };
        Ok(Self {
            target: target.to_owned(),
            port: port.to_owned(),
            force,
            level: Self::level(get(value, "level"))?,
        })
    }

    fn level(value: Option<&Value>) -> Result<Level, Error> {
        let value = value.unwrap_or(&Value::Null);
        let values = get(value, "values").and_then(Value::as_array);
        let values: Vec<_> = values.into_iter().flatten().map(Value::as_i64).collect();
        checked_level(&values, get(value, "mute"))
    }

    fn json(&self) -> Value {
        json!({"target": self.target, "port": self.port, "force": self.force,
               "level": {"values": self.level.values, "mute": self.level.mute}})
    }
}

/// The journal DeckyEQ 1.0 left: Steam's output before it, and the volumes it owes.
struct Journal {
    previous: Option<String>,
    pending: Vec<Restore>,
}

impl Journal {
    fn read(path: &Path) -> Result<Self, Error> {
        let data = dk::fs::read_bytes(path, dk::fs::MAX_JSON_BYTES, Some(true))?;
        let saved = dk::json::parse(&data, None)?;
        if !matches!(get(&saved, "version").and_then(Value::as_i64), Some(1..=3)) {
            return Err(Error::refusal("Invalid audio restoration journal."));
        }
        let previous = match get(&saved, "previous") {
            None | Some(Value::Null) => None,
            Some(Value::String(name)) => Some(name.clone()),
            Some(_) => return Err(Error::refusal("Invalid saved default output.")),
        };
        let mut pending = match get(&saved, "pending") {
            None => vec![],
            Some(Value::Array(list)) if list.len() <= MAX_PENDING => {
                list.iter().map(Restore::read).collect::<Result<_, _>>()?
            }
            Some(_) => return Err(Error::refusal("Invalid saved audio volumes.")),
        };
        // Versions 1 and 2 hold one volume, without its port.
        if let Some(volume) = get(&saved, "volume").filter(|v| !v.is_null()) {
            let committed = match get(&saved, "volume_committed") {
                None => Some(false),
                Some(committed) => committed.as_bool(),
            };
            let target = get(volume, "target").and_then(Value::as_str);
            let port = match get(volume, "port") {
                None => Some(""),
                Some(port) => port.as_str(),
            };
            let (Some(committed), Some(target), Some(port)) = (committed, target, port) else {
                return Err(Error::refusal("Invalid saved audio volume."));
            };
            pending.push(Restore {
                target: target.to_owned(),
                port: port.to_owned(),
                force: !committed,
                level: Restore::level(get(volume, if committed { "last" } else { "original" }))?,
            });
        }
        let skip = pending.len().saturating_sub(MAX_PENDING);
        Ok(Self {
            previous,
            pending: pending.split_off(skip),
        })
    }
}

/// A line of `pactl subscribe`.
enum Line {
    Text(Vec<u8>),
    TooLong,
}

/// `Event '<kind>' on <sink|server|card> #<n>` at the start of a line.
fn audio_event(line: &[u8]) -> Option<(String, String, u64)> {
    let rest = line.strip_prefix(b"Event '")?;
    let kind_len = rest.iter().take_while(|b| b.is_ascii_lowercase()).count();
    if kind_len == 0 {
        return None;
    }
    let (kind, rest) = rest.split_at(kind_len);
    let rest = rest.strip_prefix(b"' on ")?;
    let facility = ["sink", "server", "card"]
        .into_iter()
        .find(|f| rest.starts_with(f.as_bytes()))?;
    let rest = rest[facility.len()..].strip_prefix(b" #")?;
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let index = std::str::from_utf8(&rest[..digits])
        .ok()?
        .parse()
        .unwrap_or(u64::MAX);
    Some((
        String::from_utf8_lossy(kind).into_owned(),
        facility.to_owned(),
        index,
    ))
}

struct Subscriber {
    child: RefCell<Child>,
    lines: tokio::sync::Mutex<mpsc::UnboundedReceiver<Line>>,
    reader: tokio::task::JoinHandle<()>,
}

/// The running filter process.
struct Filter {
    child: RefCell<Child>,
    pid: i32,
    reader: tokio::task::JoinHandle<()>,
}

fn exited(child: &RefCell<Child>) -> Option<i32> {
    match child.borrow_mut().try_wait() {
        Ok(Some(status)) => Some(code(&status)),
        Ok(None) => None,
        Err(_) => Some(-1),
    }
}

fn code(status: &std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return -signal;
        }
    }
    status.code().unwrap_or(-1)
}

/// Waits until the child has exited, at most `seconds`; true when it has.
async fn wait_exit(child: &RefCell<Child>, seconds: f64) -> bool {
    let deadline = now() + seconds;
    loop {
        if exited(child).is_some() {
            return true;
        }
        if now() >= deadline {
            return false;
        }
        sleep(0.01).await;
    }
}

fn signal(pid: i32, group: bool, kill: bool) {
    #[cfg(unix)]
    {
        use nix::sys::signal::{Signal, kill as send, killpg};
        let pid = nix::unistd::Pid::from_raw(pid);
        let sig = if kill {
            Signal::SIGKILL
        } else {
            Signal::SIGTERM
        };
        let _ = if group {
            killpg(pid, sig)
        } else {
            send(pid, sig)
        };
    }
    #[cfg(not(unix))]
    let _ = (pid, group, kill);
}

#[derive(Default)]
struct State {
    /// deckyeq.owner of the listed DeckyEQ sink, when pactl reports it.
    sink_owner: Option<String>,
    /// Our sink's pactl index: its own events need no reaction.
    sink_index: Option<u64>,
    /// pactl's entries for our sink and the target, from the last scan.
    own_sink: Option<Value>,
    target_sink: Option<Value>,
    /// Outputs that one_volume() is giving the filter's own volume: that volume, and the output's with it.
    handed: HashMap<String, (Vec<i64>, Vec<i64>)>,
    /// The target's pactl index: its events (e.g. a port switch) need a quick reaction.
    target_index: Option<u64>,
    node: Option<Value>,
    target: Option<String>,
    last_controls: Option<Controls>,
    verified_at: f64,
    outputs: Vec<Output>,
    default: String,
    sink_present: bool,
    /// Volumes owed to an absent device or port (see recover()).
    pending: Vec<Restore>,
    /// When the running filter became ready.
    started_at: f64,
    /// The last event of the target: a burst of them is one rescan.
    target_at: f64,
    /// WirePlumber has linked our filter in this session, so it is new enough to.
    linked: bool,
}

/// Answers a tool's call in the tests instead of running it.
#[cfg(test)]
pub type Fake = Rc<dyn Fn(&str, &[String]) -> Result<String, Error>>;

pub struct Runtime {
    pub directory: PathBuf,
    journal: PathBuf,
    config: PathBuf,
    pub owner: String,
    env: RefCell<Env>,
    tools: Vec<(&'static str, Option<PathBuf>)>,
    pub stage_library: PathBuf,
    pub supported: bool,
    pub reason: Option<String>,
    /// Set on unload: a start stops waiting for an old DeckyEQ sink to go.
    pub closing: Cell<bool>,
    /// [`HANDOFF_SECONDS`], but longer in tests that are not about time.
    pub handoff: Duration,
    log: Rc<RefCell<String>>,
    st: RefCell<State>,
    process: RefCell<Option<Rc<Filter>>>,
    subscriber: RefCell<Option<Rc<Subscriber>>>,
    #[cfg(test)]
    pub fake: RefCell<Option<Fake>>,
    /// A shell script run as the filter in the tests.
    #[cfg(test)]
    pub fake_filter: RefCell<Option<String>>,
}

/// The tests give their own tools: they never reach the audio of the machine they run on.
fn installed(tool: &str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    dk::process::which(tool)
}

impl Runtime {
    pub fn new(directory: &Path, plugin_dir: &Path) -> Result<Self, Error> {
        let directory = safe_directory(directory)?;
        let tools: Vec<_> = TOOLS.iter().map(|t| (*t, installed(t))).collect();
        let supported = cfg!(target_os = "linux")
            && !dk::fs::is_root()
            && tools.iter().all(|(_, p)| p.is_some());
        let reason = (!supported).then(|| {
            "Requires a non-root Decky session on Linux with system PipeWire and PulseAudio compatibility tools.".into()
        });
        Ok(Self {
            journal: directory.join("routing.json"),
            config: directory.join("deckyeq.conf"),
            directory,
            owner: dk::fs::token(16),
            env: RefCell::new(environment()),
            tools,
            stage_library: dk::fs::realpath(plugin_dir).join(STAGE),
            supported,
            reason,
            closing: Cell::new(false),
            handoff: Duration::from_secs_f64(HANDOFF_SECONDS),
            log: Rc::default(),
            st: RefCell::new(State {
                verified_at: f64::NEG_INFINITY, // Not 0: the monotonic clock starts near 0 at boot.
                started_at: f64::NEG_INFINITY,
                target_at: f64::NEG_INFINITY,
                ..Default::default()
            }),
            process: RefCell::new(None),
            subscriber: RefCell::new(None),
            #[cfg(test)]
            fake: RefCell::new(None),
            #[cfg(test)]
            fake_filter: RefCell::new(None),
        })
    }

    fn tool(&self, name: &str) -> Option<PathBuf> {
        self.tools
            .iter()
            .find(|(t, _)| *t == name)
            .and_then(|(_, p)| p.clone())
    }

    pub fn outputs(&self) -> Vec<Output> {
        self.st.borrow().outputs.clone()
    }

    pub fn default(&self) -> String {
        self.st.borrow().default.clone()
    }

    pub fn target(&self) -> Option<String> {
        self.st.borrow().target.clone()
    }

    pub fn log_text(&self) -> String {
        self.log.borrow().clone()
    }

    pub fn started_at(&self) -> f64 {
        self.st.borrow().started_at
    }

    /// Whether there is a filter, also one that has ended.
    pub fn has_process(&self) -> bool {
        self.process.borrow().is_some()
    }

    /// How the filter ended; none while it runs, or without one.
    pub fn returncode(&self) -> Option<i32> {
        let process = self.process.borrow().clone();
        process.and_then(|p| exited(&p.child))
    }

    pub fn running(&self) -> bool {
        self.has_process() && self.returncode().is_none() && self.st.borrow().node.is_some()
    }

    /// The tool's output, bounded; [`NO_ANSWER`] when it fails or does not answer.
    pub async fn run(&self, tool: &str, args: &[String]) -> Result<String, Error> {
        #[cfg(test)]
        let fake = self.fake.borrow().clone();
        #[cfg(test)]
        if let Some(fake) = fake {
            let answer = fake(tool, args);
            // Something else may run before the answer is read, as with a real tool; the list takes the longest.
            for _ in 0..if args.iter().any(|a| a == "list") {
                5
            } else {
                1
            } {
                tokio::task::yield_now().await;
            }
            return answer;
        }
        let Some(executable) = self.tool(tool) else {
            return Err(Error::refusal(format!(
                "System tool {tool} is unavailable."
            )));
        };
        if !self
            .env
            .borrow()
            .contains_key(std::ffi::OsStr::new("XDG_RUNTIME_DIR"))
        {
            *self.env.borrow_mut() = environment(); // The user session may come up after the plugin.
        }
        let mut command = Command::new(&executable);
        command
            .args(args)
            .env_clear()
            .envs(self.env.borrow().clone())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| no_answer(UNREACHABLE))?;
        let (mut out, mut err) = (
            child.stdout.take().expect("piped"),
            child.stderr.take().expect("piped"),
        );
        let work = async {
            let (out, err, status) = tokio::join!(
                bounded(&mut out, 8 << 20),
                bounded(&mut err, 65536),
                child.wait()
            );
            Ok::<_, Error>((out?, err?, status.map_err(|_| no_answer(UNREACHABLE))?))
        };
        let (out, err, status) = match tokio::time::timeout(Duration::from_secs(4), work).await {
            Ok(result) => result?,
            Err(_) => return Err(no_answer(UNREACHABLE)), // dropped: the tool is killed (kill_on_drop)
        };
        let errors = String::from_utf8_lossy(&err).into_owned();
        let errors: Vec<&str> = errors
            .lines()
            .filter(|line| !registry_miss(line.trim()))
            .collect();
        let errors = errors.join("\n");
        let code = code(&status);
        let lower = errors.to_lowercase();
        if code != 0
            || (tool == "pw-cli"
                && ["error", "failed", "unknown global"]
                    .iter()
                    .any(|w| lower.contains(w)))
        {
            let text = errors.trim();
            let text = if text.is_empty() {
                "audio command failed"
            } else {
                text
            };
            return Err(no_answer(format!("{tool}: {}", head(text, 240))));
        }
        String::from_utf8(out).map_err(|_| no_answer(UNREACHABLE))
    }

    async fn run_args(&self, tool: &str, args: &[&str]) -> Result<String, Error> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        self.run(tool, &args).await
    }

    /// The JSON a tool prints; `empty` for no output at all.
    async fn json_run(
        &self,
        tool: &str,
        args: &[&str],
        empty: Option<Value>,
    ) -> Result<Value, Error> {
        let text = self.run_args(tool, args).await?;
        if let Some(empty) = empty
            && text.trim().is_empty()
        {
            return Ok(empty);
        }
        serde_json::from_str(&text).map_err(|_| Error::refusal(INVALID_DATA))
    }

    /// Every sink pactl lists; its answer must be a list, entries that are not objects are left out.
    async fn list_sinks(&self) -> Result<Vec<Value>, Error> {
        match self
            .json_run("pactl", &["--format=json", "list", "sinks"], None)
            .await?
        {
            Value::Array(sinks) => Ok(sinks.into_iter().filter(Value::is_object).collect()),
            _ => Err(Error::refusal(INVALID_DATA)),
        }
    }

    /// Sleeps until pactl reports a sink, card or server change, or the timeout ends. False
    /// on timeout. Without a working subscription, polls every POLL_SECONDS.
    pub async fn wait_for_change(&self, timeout: f64) -> bool {
        let mut subscriber = self.subscriber.borrow().clone();
        if subscriber
            .as_ref()
            .is_none_or(|s| exited(&s.child).is_some())
        {
            subscriber = None;
            *self.subscriber.borrow_mut() = None;
            if self.supported {
                // Like the filter: it ends with the plugin even if it is killed.
                subscriber = self.subscribe().map(Rc::new);
                self.subscriber.borrow_mut().clone_from(&subscriber);
            }
        }
        let Some(subscriber) = subscriber else {
            sleep(if self.supported {
                POLL_SECONDS
            } else {
                timeout
            })
            .await;
            return true;
        };
        let mut lines = subscriber.lines.lock().await;
        let deadline = now() + timeout;
        let event = loop {
            let line = match tokio::time::timeout(
                Duration::from_secs_f64((deadline - now()).max(0.0)),
                lines.recv(),
            )
            .await
            {
                Err(_) => return false,
                Ok(line) => line,
            };
            let line = match line {
                None => {
                    // The subscription ended; poll until the next call resubscribes.
                    drop(lines);
                    self.close_events().await;
                    sleep(POLL_SECONDS).await;
                    return true;
                }
                Some(Line::TooLong) => {
                    drop(lines);
                    self.close_events().await;
                    return true;
                }
                Some(Line::Text(line)) => line,
            };
            // Our own sink changes with every edit and suspend; those need no rescan. Its removal does.
            if let Some(event) = audio_event(&line) {
                let own = self.st.borrow().sink_index;
                if !(event.0 == "change" && event.1 == "sink" && own.is_some_and(|i| i == event.2))
                {
                    break event;
                }
            }
        };
        let target = |e: &Option<(String, String, u64)>| {
            let index = self.st.borrow().target_index;
            e.as_ref()
                .is_some_and(|e| e.1 == "sink" && index.is_some_and(|i| i == e.2))
        };
        let event = Some(event);
        let fast = target(&event);
        if fast {
            let first = now() - self.st.borrow().target_at > TARGET_QUIET;
            self.st.borrow_mut().target_at = now();
            if first {
                return true;
            }
        }
        let quiet = if fast { TARGET_QUIET } else { EVENT_QUIET };
        let (drained, mut settled) = (now() + EVENT_DRAIN_SECONDS, now() + quiet);
        let card = event.as_ref().is_some_and(|e| e.1 == "card");
        while !card && now() < drained.min(settled) {
            let wait = Duration::from_secs_f64((drained.min(settled) - now()).max(0.0));
            let line = match tokio::time::timeout(wait, lines.recv()).await {
                Err(_) => break,
                Ok(None) => break,
                Ok(Some(Line::TooLong)) => {
                    drop(lines);
                    self.close_events().await;
                    return true;
                }
                Ok(Some(Line::Text(line))) => line,
            };
            let later = audio_event(&line);
            if later.as_ref().is_some_and(|e| e.1 == "card") {
                break;
            }
            if target(&later) {
                self.st.borrow_mut().target_at = now();
            }
            if !fast || target(&later) {
                settled = now() + quiet;
            }
        }
        true
    }

    fn subscribe(&self) -> Option<Subscriber> {
        let pactl = self.tool("pactl")?;
        let mut command = Command::new(pactl);
        command
            .arg("subscribe")
            .env_clear()
            .envs(self.env.borrow().clone())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        dk::sys::die_with_plugin(&mut command);
        let mut child = command.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let reader = tokio::task::spawn_local(async move {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = vec![];
                match (&mut reader)
                    .take(LINE_LIMIT as u64 + 1)
                    .read_until(b'\n', &mut line)
                    .await
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) if line.len() > LINE_LIMIT => {
                        let _ = tx.send(Line::TooLong);
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Line::Text(line)).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Some(Subscriber {
            child: RefCell::new(child),
            lines: tokio::sync::Mutex::new(rx),
            reader,
        })
    }

    /// Ends the filter and the event subscriber at once, without the ramp; WirePlumber then links the
    /// streams straight to the output, as after a crash.
    pub async fn abandon(&self) {
        self.closing.set(true);
        // Bounded: Decky kills the plugin about 5 s after it asks it to end.
        self.hand_back(self.handoff).await;
        self.st.borrow_mut().target = None; // Once: Decky unloads again for _uninstall, within the same ~5 s.
        let process = self.process.borrow().clone();
        if let Some(process) = process
            && exited(&process.child).is_none()
        {
            signal(process.pid, false, false);
        }
        let subscriber = self.subscriber.borrow().clone();
        if let Some(subscriber) = subscriber
            && exited(&subscriber.child).is_none()
            && let Some(pid) = subscriber.child.borrow().id()
        {
            signal(pid as i32, false, false);
        }
    }

    /// Ends the event subscriber.
    pub async fn close_events(&self) {
        let subscriber = self.subscriber.borrow_mut().take();
        if let Some(subscriber) = subscriber
            && exited(&subscriber.child).is_none()
        {
            let _ = subscriber.child.borrow_mut().start_kill();
            wait_exit(&subscriber.child, TERMINATE_SECONDS).await;
            subscriber.reader.abort();
        }
    }

    /// The outputs and Steam's default output; also learns our sink's and the target's indexes.
    pub async fn scan(&self) -> Result<(Vec<Output>, String), Error> {
        let (sinks, default) = tokio::join!(
            self.json_run("pactl", &["--format=json", "list", "sinks"], None),
            self.run_args("pactl", &["get-default-sink"])
        );
        let (sinks, default) = (sinks?, default?);
        let outputs = normalize_sinks(&sinks)?;
        let list: Vec<&Value> = sinks
            .as_array()
            .map(|l| l.iter().filter(|s| s.is_object()).collect())
            .unwrap_or_default();
        let named = |name: &str| {
            list.iter()
                .find(|s| get(s, "name") == Some(&json!(name)))
                .map(|s| (*s).clone())
        };
        let mut st = self.st.borrow_mut();
        st.outputs = outputs;
        st.default = default.trim().to_owned();
        st.sink_present = list.iter().any(|s| {
            get(s, "name").is_some_and(|n| n == &json!(SINK_NAME) || n == &json!(LEGACY_SINK_NAME))
        });
        let ours = named(SINK_NAME);
        let index = |s: &Option<Value>| {
            s.as_ref()
                .and_then(|s| get(s, "index"))
                .and_then(Value::as_u64)
        };
        st.sink_index = index(&ours);
        let target = st
            .target
            .clone()
            .filter(|t| !t.is_empty())
            .and_then(|t| named(&t));
        st.target_index = index(&target);
        st.sink_owner = ours
            .as_ref()
            .and_then(|o| get(o, "properties"))
            .and_then(|p| get(p, "deckyeq.owner"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        st.own_sink = ours;
        st.target_sink = target;
        Ok((st.outputs.clone(), st.default.clone()))
    }

    async fn put_level(&self, target: &str, level: &Level) -> Result<(), Error> {
        if level.mute {
            self.run_args("pactl", &["set-sink-mute", target, "1"])
                .await?;
        }
        let mut args = vec!["set-sink-volume".to_owned(), target.to_owned()];
        args.extend(level.values.iter().map(i64::to_string));
        self.run("pactl", &args).await?;
        if target == SINK_NAME {
            self.st.borrow_mut().handed.clear(); // From here on a volume of the filter is a new choice.
        }
        if !level.mute {
            self.run_args("pactl", &["set-sink-mute", target, "0"])
                .await?;
        }
        Ok(())
    }

    /// Keeps Steam's volume the output's alone. Choosing DeckyEQ hands Steam to the output with the
    /// volume that was heard (EQ still applies there), and the filter's own volume stays at 100%. `ending`: the filter
    /// is about to stop. Known limit: the filter's loudest channel counts for all, so a balance set on it is lost and the
    /// quieter side gets louder.
    pub async fn one_volume(&self, ending: bool) -> Result<(), Error> {
        let (own, output) = {
            let st = self.st.borrow();
            match (&st.own_sink, &st.target_sink) {
                (Some(own), Some(output)) => (own.clone(), output.clone()),
                _ => return Ok(()),
            }
        };
        if !ending && !self.running() {
            return Ok(());
        }
        let (own, output) = (sink_level(&own)?, sink_level(&output)?);
        let unity = Level {
            values: vec![UNITY_VOLUME; own.values.len()],
            mute: false,
        };
        let (default, target) = {
            let st = self.st.borrow();
            (st.default.clone(), st.target.clone().unwrap_or_default())
        };
        if default == SINK_NAME {
            // An attempt cut short may have set the output already: its volume has the filter's in it then.
            let handed = self.st.borrow().handed.get(&target)
                == Some(&(own.values.clone(), output.values.clone()));
            // PulseAudio volumes are cubic, so the product of the two volumes is the volume heard.
            let factor = match handed {
                true => 1.0,
                false => {
                    *own.values.iter().max().expect("1-32 values") as f64 / UNITY_VOLUME as f64
                }
            };
            let heard =
                |v: &i64| (10 * UNITY_VOLUME).min((*v as f64 * factor).round_ties_even() as i64);
            let heard = Level {
                values: output.values.iter().map(heard).collect(),
                mute: output.mute || own.mute,
            };
            let volumes = (own.values.clone(), heard.values.clone());
            self.st.borrow_mut().handed.insert(target.clone(), volumes);
            let mut writes = vec![];
            if heard != output {
                writes.push((target.clone(), heard));
            }
            if own != unity {
                writes.push((SINK_NAME.to_owned(), unity));
            }
            // Never louder in between: a muted filter is unmuted only once the output is muted.
            if factor > 1.0 && !own.mute {
                writes.reverse();
            }
            // A filter that ends is reset last: if Steam does not leave it, the next output gets its volume.
            let last = writes.pop_if(|(name, _)| ending && name == SINK_NAME);
            for (name, level) in &writes {
                self.put_level(name, level).await?;
            }
            self.run_args("pactl", &["set-default-sink", &target])
                .await?;
            self.st.borrow_mut().default = target;
            if let Some((name, level)) = &last {
                self.put_level(name, level).await?;
            }
        } else {
            self.st.borrow_mut().handed.clear();
            if own != unity {
                self.put_level(SINK_NAME, &unity).await?;
            }
        }
        Ok(())
    }

    /// If Steam's output is the filter itself, which ends: hands it to the filter's own output, not to any fallback, and
    /// as loud as it was heard. Best effort; `limit` is for each step. Known limit: when that output was unplugged, the
    /// one the session picks instead keeps its own volume and mute.
    async fn hand_back(&self, limit: Duration) {
        let target = self.st.borrow().target.clone().filter(|t| !t.is_empty());
        let (Some(target), true) = (target, self.supported) else {
            return;
        };
        let pactl = async |args: &[&str]| {
            let answer = tokio::time::timeout(limit, self.run_args("pactl", args)).await;
            answer.unwrap_or_else(|_| Err(no_answer(UNREACHABLE)))
        };
        // Asked twice, like the steps below: one hiccup must not make the sound louder.
        let default = match pactl(&["get-default-sink"]).await {
            Err(_) => pactl(&["get-default-sink"]).await,
            answer => answer,
        };
        if !default.is_ok_and(|name| name.trim() == SINK_NAME) {
            return;
        }
        self.st.borrow_mut().default = SINK_NAME.into();
        for _ in 0..2 {
            let given = tokio::time::timeout(limit, async {
                self.scan().await?;
                self.one_volume(true).await
            });
            if given.await.is_ok_and(|given| given.is_ok()) {
                break;
            }
        }
        if self.default() == SINK_NAME {
            let _ = pactl(&["set-default-sink", &target]).await;
        }
    }

    async fn set_level(&self, target: &str, level: &Level) -> Result<(), Error> {
        self.put_level(target, level).await?;
        let sinks = self.list_sinks().await?;
        match sinks
            .iter()
            .find(|s| get(s, "name") == Some(&json!(target)))
        {
            Some(sink) if sink_level(sink)? == *level => Ok(()),
            _ => Err(Error::refusal(
                "The audio output did not confirm its new volume.",
            )),
        }
    }

    /// True once handled (restored, or the user changed it since); false keeps it until
    /// its device and port return.
    async fn restore_level(&self, owed: &Restore, sinks: &[Value]) -> Result<bool, Error> {
        let Some(sink) = sinks
            .iter()
            .find(|s| get(s, "name") == Some(&json!(owed.target)))
        else {
            return Ok(false);
        };
        if !owed.port.is_empty() && active_port(sink) != owed.port {
            return Ok(false);
        }
        let actual = sink_level(sink)?;
        if owed.force || actual.values.iter().all(|&v| v == UNITY_VOLUME) {
            self.set_level(&owed.target, &owed.level).await?;
        }
        Ok(true)
    }

    /// Our filter node, from the whole graph or from just that object.
    async fn dump_node(&self, id: Option<u64>) -> Result<Value, Error> {
        let objects = match id {
            // pw-dump <id> prints nothing, not [], once that object is gone (e.g. PipeWire restarted).
            Some(id) => {
                self.json_run("pw-dump", &[&id.to_string()], Some(json!([])))
                    .await?
            }
            None => self.json_run("pw-dump", &[], None).await?,
        };
        self.own_node(&objects)
            .ok_or_else(|| node_gone("DeckyEQ's live audio node is unavailable."))
    }

    // DeckyEQ 1.0 routed playback through a virtual sink with the hardware held at 100% and journalled what it owed.
    // That model is gone; recover() only settles a journal left by it.

    fn save_pending(&self) -> Result<(), Error> {
        let pending: Vec<Value> = self.st.borrow().pending.iter().map(Restore::json).collect();
        atomic_json(&self.journal, &json!({"version": 3, "pending": pending}))
    }

    /// Settles a journal DeckyEQ 1.0 left.
    pub async fn recover(&self) -> Result<(), Error> {
        if !self.supported || !self.journal.exists() {
            return Ok(());
        }
        let Journal { previous, pending } = match Journal::read(&self.journal) {
            Ok(found) => found,
            Err(_) => {
                // An unreadable journal must not block EQ forever; keep it for diagnosis.
                std::fs::rename(
                    &self.journal,
                    self.journal.with_file_name("routing.invalid.json"),
                )?;
                return Err(Error::refusal(
                    "The previous audio restore record was unreadable and was set aside.",
                ));
            }
        };
        let settle = async {
            self.scan().await?;
            let sinks = self.list_sinks().await?;
            let mut remaining = vec![];
            for owed in pending {
                match self.restore_level(&owed, &sinks).await {
                    Ok(true) => {}
                    Ok(false) => remaining.push(owed),
                    Err(e) if is(&e, NO_ANSWER) => remaining.push(owed), // try again later
                    Err(e) if e.is_refusal() => {} // not confirmed: drop it, do not retry forever
                    Err(e) => return Err(e),
                }
            }
            if let Some(previous) = &previous
                && self.default() == LEGACY_SINK_NAME
                && self.outputs().iter().any(|o| o.name == *previous)
            {
                self.run_args("pactl", &["set-default-sink", previous])
                    .await?;
            }
            let changed = remaining != self.st.borrow().pending;
            let empty = remaining.is_empty();
            self.st.borrow_mut().pending = remaining;
            if !empty {
                if changed || previous.is_some() {
                    self.save_pending()?; // Do not rewrite an unchanged journal on every event.
                }
            } else {
                match std::fs::remove_file(&self.journal) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
            }
            Ok::<(), Error>(())
        };
        settle.await.map_err(|_| {
            Error::refusal("Could not restore audio routing from the previous session.")
        })
    }

    /// Starts the filter in front of target; nothing else in the audio session changes. [`OUTPUT_GONE`]: the target
    /// went away (or left its speaker port) meanwhile, so nothing runs.
    pub async fn start(
        &self,
        eq: &EqSettings,
        target: &str,
        boost: f64,
        speakers_only: bool,
    ) -> Result<(), Error> {
        if !self.supported {
            return Err(Error::refusal(self.reason.clone().unwrap_or_default()));
        }
        if self.has_process() {
            self.stop(false).await?;
        }
        let _ = self.recover().await; // A DeckyEQ 1.0 journal must never block EQ.
        let start = now();
        loop {
            self.scan().await?;
            if self.closing.get() {
                return Err(Error::refusal("DeckyEQ is unloading."));
            }
            if !self.st.borrow().sink_present || now() - start >= STALE_SINK_SECONDS {
                break;
            }
            sleep(START_POLL_SECONDS).await;
        }
        if !self.outputs().iter().any(|o| o.name == target) {
            return Err(output_gone("Selected output is not connected."));
        }
        {
            let st = self.st.borrow();
            if st.sink_present && st.sink_owner.as_ref() != Some(&self.owner) {
                return Err(Error::refusal(
                    "Another DeckyEQ audio node is already active. Reload Decky before enabling EQ.",
                ));
            }
        }
        if !self.stage_library.is_file() {
            return Err(Error::refusal(format!(
                "DeckyEQ's audio stage ({STAGE}) is missing. Reinstall the plugin."
            )));
        }
        self.st.borrow_mut().target = Some(target.to_owned());
        // Started neutral, then moved to the settings like any edit: no cut when WirePlumber links it in.
        let stage = self.stage_library.to_string_lossy();
        scratch_json(
            &self.config,
            &filter_config(&EqSettings::flat(), target, &self.owner, &stage, 0.0),
        )?;
        if let Err(e) = self.spawn(eq, boost, speakers_only).await {
            self.stop(false).await?;
            return Err(e);
        }
        Ok(())
    }

    async fn spawn(&self, eq: &EqSettings, boost: f64, speakers_only: bool) -> Result<(), Error> {
        self.log.borrow_mut().clear();
        let mut env = self.env.borrow().clone();
        // Do not inherit user filter fragments into our private client graph.
        env.insert(
            "PIPEWIRE_CONFIG_DIR".into(),
            self.directory.clone().into_os_string(),
        );
        env.insert("PIPEWIRE_CONFIG_PREFIX".into(), "".into());
        env.remove(std::ffi::OsStr::new("PIPEWIRE_CONFIG_NAME"));
        let config = self.config.file_name().expect("deckyeq.conf");
        let filter = self.tool("pipewire").map(|p| (p, config.to_owned()));
        #[cfg(test)]
        let filter = match self.fake_filter.borrow().clone() {
            Some(script) => Some(("/bin/sh".into(), script.into())),
            None => filter,
        };
        let (pipewire, config) =
            filter.ok_or_else(|| Error::os(Some(dk::ENOENT), "pipewire is not on the PATH"))?;
        let mut command = Command::new(pipewire);
        command
            .arg("-c")
            .arg(config)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        command.process_group(0);
        dk::sys::die_with_plugin(&mut command); // Ends with the plugin even if it is killed.
        let mut child = command.spawn()?;
        let pid = child.id().map_or(0, |p| p as i32);
        let stderr = child.stderr.take();
        let log = self.log.clone();
        let reader = tokio::task::spawn_local(async move {
            let Some(mut stderr) = stderr else { return };
            let mut buffer = vec![0; 4096];
            while let Ok(n) = stderr.read(&mut buffer).await {
                if n == 0 {
                    break;
                }
                let mut text = log.borrow_mut();
                text.push_str(&String::from_utf8_lossy(&buffer[..n]));
                let kept = tail(&text, 4096).to_owned();
                *text = kept;
            }
        });
        *self.process.borrow_mut() = Some(Rc::new(Filter {
            child: RefCell::new(child),
            pid,
            reader,
        }));
        let expected = controls(eq, boost);
        let start = neutral();
        let deadline = now() + START_SECONDS;
        loop {
            if self.closing.get() {
                return Err(Error::refusal("DeckyEQ is unloading."));
            }
            if self.returncode().is_some() {
                sleep(SETTLE_SECONDS).await; // Its last words may still be in the pipe.
                let log = private(&self.log_text());
                return Err(Error::refusal(format!(
                    "PipeWire could not start the equalizer: {}",
                    tail(&log, 240)
                )));
            }
            if now() >= deadline {
                self.scan().await?; // An output unplugged meanwhile is no WirePlumber problem.
                if !self
                    .outputs()
                    .iter()
                    .any(|o| Some(&o.name) == self.target().as_ref())
                {
                    return Err(output_gone("Selected output is not connected."));
                }
                if self.st.borrow().linked {
                    return Err(no_answer("WirePlumber has not linked the equalizer yet."));
                }
                return Err(Error::refusal(
                    "WirePlumber did not insert the equalizer in front of the output. DeckyEQ needs WirePlumber 0.5 or newer (SteamOS 3.7+).",
                ));
            }
            let objects = self.json_run("pw-dump", &[], None).await?;
            if let Some(node) = self.own_node(&objects)
                && same_controls(&read_controls(&node), &start)
                && self.linked(&objects)
            {
                let mut st = self.st.borrow_mut();
                st.node = Some(node);
                st.linked = true;
                break;
            }
            sleep(START_POLL_SECONDS).await;
        }
        {
            let mut st = self.st.borrow_mut();
            st.last_controls = Some(start);
            st.verified_at = now();
            st.started_at = st.verified_at;
        }
        self.scan().await?; // Learn our new sink's index, and the output's port now.
        let target = self.target();
        let output = self
            .outputs()
            .into_iter()
            .find(|o| Some(&o.name) == target.as_ref());
        match output {
            None => return Err(output_gone("Selected output is not connected.")),
            // Headphones plugged in while starting: never raised to the speaker EQ.
            Some(o) if speakers_only && !o.speaker => {
                return Err(output_gone(
                    "Speakers only is on, so EQ is off on this output.",
                ));
            }
            Some(_) => {}
        }
        self.write(&expected, true).await
    }

    fn own_node(&self, objects: &Value) -> Option<Value> {
        let list = objects.as_array()?;
        let nodes: Vec<&Value> = list
            .iter()
            .filter(|o| {
                let props = props(o);
                get(o, "type") == Some(&json!("PipeWire:Interface:Node"))
                    && props.and_then(|p| get(p, "node.name")) == Some(&json!(SINK_NAME))
                    && props.and_then(|p| get(p, "deckyeq.owner")) == Some(&json!(self.owner))
                    && node_id(o).is_some()
            })
            .collect();
        (nodes.len() == 1).then(|| nodes[0].clone())
    }

    /// Whether WirePlumber has linked our filter's output to the target (smart filter active).
    fn linked(&self, objects: &Value) -> bool {
        let of_type = |kind: &'static str| {
            let objects = objects.as_array().into_iter().flatten();
            objects.filter(move |o| get(o, "type") == Some(&json!(kind)))
        };
        // The properties of the node at one end of the link.
        let end = |link: &Value, key: &str| {
            let id = get(link, "info").and_then(|i| get(i, key))?.as_u64()?;
            let mut nodes = of_type("PipeWire:Interface:Node");
            nodes.rfind(|n| node_id(n) == Some(id)).and_then(props)
        };
        let target = self.target().map(Value::String);
        of_type("PipeWire:Interface:Link").any(|link| {
            let source = end(link, "output-node-id");
            let sink = end(link, "input-node-id");
            source.is_some_and(|p| {
                get(p, "node.name") == Some(&json!(PLAYBACK_NAME))
                    && get(p, "deckyeq.owner") == Some(&json!(self.owner))
            }) && target.is_some()
                && sink.and_then(|p| get(p, "node.name")) == target.as_ref()
        })
    }

    /// True when the readback matches; false while suspended.
    fn confirmed(
        &self,
        node: &Value,
        serial: Option<&Value>,
        expected: &Controls,
    ) -> Result<bool, Error> {
        if serial_of(node) == serial {
            if suspended(node) {
                return Ok(false);
            }
            if same_controls(&read_controls(node), expected) {
                return Ok(true);
            }
        }
        Err(Error::refusal(
            "PipeWire did not confirm the new EQ settings. The change was not saved.",
        ))
    }

    async fn set(&self, node: u64, values: &[(String, f64)]) -> Result<(), Error> {
        let payload = control_payload(values);
        self.run_args(
            "pw-cli",
            &["set-param", &node.to_string(), "Props", &payload],
        )
        .await
        .map(|_| ())
    }

    /// Writes the controls and reads them back. With max_age (the monitor's heartbeat), an
    /// unchanged setting whose last readback is younger than max_age is left alone.
    pub async fn apply(&self, eq: &EqSettings, max_age: f64, boost: f64) -> Result<(), Error> {
        if !self.running() {
            return Ok(());
        }
        let expected = controls(eq, boost);
        let (cached, fresh, same, quiet) = {
            let st = self.st.borrow();
            let age = now() - st.verified_at;
            let cached = st.last_controls.is_some() && st.node.is_some() && st.sink_present;
            let quiet = !st.node.as_ref().is_some_and(suspended);
            (
                cached,
                age < BASELINE_SECONDS,
                st.last_controls.as_ref() == Some(&expected) && age < max_age,
                quiet,
            )
        };
        if cached && same {
            return Ok(());
        }
        // A failed or cancelled write leaves the node unknown: the next apply must read it back.
        let guard = Forget(self, true);
        let result = self.write(&expected, cached && fresh && quiet).await;
        if result.is_ok() {
            guard.disarm();
        }
        result
    }

    async fn write(&self, expected: &Controls, use_cache: bool) -> Result<(), Error> {
        let (node, actual) = if use_cache {
            // Start from the last readback; the writes below are still read back before confirming.
            let st = self.st.borrow();
            (
                st.node.clone().expect("cached"),
                st.last_controls.clone().expect("cached"),
            )
        } else {
            let id = self.st.borrow().node.as_ref().and_then(node_id);
            let node = self.dump_node(id).await?;
            let actual = read_controls(&node);
            (node, actual)
        };
        let id = node_id(&node).expect("own_node checked it");
        let serial = serial_of(&node).cloned();
        if suspended(&node) {
            // No audio flows, so no level ramp is needed; the monitor verifies once audio resumes.
            if self.st.borrow().last_controls.as_ref() != Some(expected) {
                self.set(id, expected).await?;
            }
            let mut st = self.st.borrow_mut();
            (st.node, st.last_controls, st.verified_at) =
                (Some(node), Some(expected.clone()), f64::NEG_INFINITY);
            return Ok(());
        }
        if expected
            .iter()
            .any(|(k, _)| graph::get(&actual, k).is_none())
        {
            return Err(Error::refusal(
                "The audio node no longer exposes the expected EQ controls.",
            ));
        }
        if same_controls(&actual, expected) {
            let mut st = self.st.borrow_mut();
            (st.node, st.last_controls, st.verified_at) =
                (Some(node), Some(expected.clone()), now());
            return Ok(());
        }
        // Lower the level before changing filters and raise it only after they are confirmed, so a partial write never
        // plays new boosts at the old level. The filters change in one write: PipeWire 1.6 clears a biquad's history on
        // every change of it, so intermediate steps would only add more clicks.
        let old_level = graph::get(&actual, LEVEL).expect("checked above");
        let new_level = graph::get(expected, LEVEL).expect("a level");
        let low = old_level.min(new_level);
        if old_level > low {
            self.set(id, &[(LEVEL.to_owned(), low)]).await?;
        }
        let filters: Controls = expected
            .iter()
            .filter(|(k, _)| k != LEVEL)
            .cloned()
            .collect();
        self.set(id, &filters).await?;
        let staged: Controls = expected
            .iter()
            .map(|(k, v)| (k.clone(), if k == LEVEL { low } else { *v }))
            .collect();
        let mut actual_node = self.dump_node(Some(id)).await?;
        let mut confirmed = self.confirmed(&actual_node, serial.as_ref(), &staged)?;
        if new_level > low {
            self.set(id, &[(LEVEL.to_owned(), new_level)]).await?;
            actual_node = self.dump_node(Some(id)).await?;
            confirmed = self.confirmed(&actual_node, serial.as_ref(), expected)?;
        }
        let mut st = self.st.borrow_mut();
        st.node = Some(actual_node);
        st.last_controls = Some(expected.clone());
        st.verified_at = if confirmed { now() } else { f64::NEG_INFINITY };
        Ok(())
    }

    /// Ends the filter; WirePlumber then links its streams straight to the output. mute ends it at once,
    /// silenced by one write instead of the neutral ramp (the speaker EQ must not reach headphones).
    pub async fn stop(&self, mute: bool) -> Result<(), Error> {
        let _ended = Ended(self);
        if mute && self.running() {
            // The stage glides the level ~10 ms, so muting does not click. Best effort.
            let id = self.st.borrow().node.as_ref().and_then(node_id);
            if let Some(id) = id {
                let silent = [(LEVEL.to_owned(), MUTED), ("stage:gain".to_owned(), 0.0)];
                let _ = self.set(id, &silent).await;
            }
        }
        self.hand_back(Duration::MAX).await; // Each call has its own limit.
        if self.running() && !mute {
            // Back to neutral first, so playing on without the filter sounds the same. Best effort.
            if self.write(&neutral(), false).await.is_ok() {
                sleep(SETTLE_SECONDS).await;
            }
        }
        let process = self.process.borrow().clone();
        if let Some(process) = &process
            && exited(&process.child).is_none()
        {
            signal(process.pid, false, false);
            if !wait_exit(&process.child, TERMINATE_SECONDS).await {
                // The filter leads its own process group; kill the group so nothing can linger.
                if exited(&process.child).is_none() {
                    signal(process.pid, true, true);
                }
                wait_exit(&process.child, TERMINATE_SECONDS).await;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn set_outputs_for_tests(&self, outputs: Vec<Output>, default: &str) {
        let mut st = self.st.borrow_mut();
        st.outputs = outputs;
        st.default = default.to_owned();
    }
}

/// Resets the readback cache unless disarmed: a write that failed or was cancelled leaves the node unknown.
struct Forget<'a>(&'a Runtime, bool);

impl Forget<'_> {
    fn disarm(mut self) {
        self.1 = false;
    }
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        if self.1
            && let Ok(mut st) = self.0.st.try_borrow_mut()
        {
            st.last_controls = None;
            st.verified_at = f64::NEG_INFINITY;
        }
    }
}

/// Forgets the filter at the end of a stop, and kills it when a bug cut the stop short: it could be muted by then.
struct Ended<'a>(&'a Runtime);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        if let Some(process) = self.0.process.take() {
            if exited(&process.child).is_none() {
                signal(process.pid, true, true);
            }
            process.reader.abort();
        }
        let mut st = self.0.st.borrow_mut();
        (st.node, st.last_controls, st.target) = (None, None, None);
    }
}

fn props(o: &Value) -> Option<&Value> {
    get(o, "info")
        .filter(|i| i.is_object())
        .and_then(|i| get(i, "props"))
        .filter(|p| p.is_object())
}

fn serial_of(node: &Value) -> Option<&Value> {
    props(node).and_then(|p| get(p, "object.serial"))
}

fn node_id(node: &Value) -> Option<u64> {
    get(node, "id").and_then(Value::as_u64)
}

/// Reads a pipe to its end, keeping at most `limit` bytes; past it, drains on (an unread pipe never lets the tool be
/// reaped) and fails.
async fn bounded(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let mut kept = vec![];
    let mut size = 0;
    let mut buffer = vec![0; 65536];
    loop {
        let n = stream
            .read(&mut buffer)
            .await
            .map_err(|_| no_answer(UNREACHABLE))?;
        if n == 0 {
            if size > limit {
                return Err(Error::refusal(
                    "Audio service response exceeded its size limit.",
                ));
            }
            return Ok(kept);
        }
        size += n;
        if size <= limit {
            kept.extend_from_slice(&buffer[..n]);
        }
    }
}

/// pw-cli's complaint about an object that went away meanwhile, which is no failure of the write.
fn registry_miss(line: &str) -> bool {
    // remote \d+: error id:\d+ seq:\d+ res:-2 \(No such file or directory\): (no global \d+|unknown resource \d+ op:\d+)
    fn number(s: &str) -> Option<&str> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| &s[n..])
    }
    let check = || -> Option<()> {
        let s = number(line.strip_prefix("remote ")?)?;
        let s = number(s.strip_prefix(": error id:")?)?;
        let s = number(s.strip_prefix(" seq:")?)?;
        let s = s.strip_prefix(" res:-2 (No such file or directory): ")?;
        if let Some(rest) = s.strip_prefix("no global ") {
            return number(rest).filter(|r| r.is_empty()).map(|_| ());
        }
        let s = number(s.strip_prefix("unknown resource ")?)?;
        number(s.strip_prefix(" op:")?)
            .filter(|r| r.is_empty())
            .map(|_| ())
    };
    check().is_some()
}

#[cfg(test)]
mod tests;
