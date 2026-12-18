// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Unprivileged PipeWire filter lifecycle and live control readback (DeckyEQ 1.x `deckyeq/runtime.py`).
//!
//! The equalizer is a WirePlumber smart filter placed in front of one output. WirePlumber links whatever plays to that
//! output through it, so DeckyEQ never moves streams or changes the volume heard (`one_volume` only keeps Steam off the
//! filter's own volume); if the filter stops, playback continues on the output directly at the user's volume.
//!
//! The filter (`pipewire -c`) and the event monitor (`pactl subscribe`) are tied to the plugin with a parent-death
//! signal (`dk::sys::die_with_plugin`), so neither outlives it, even when it is killed. Everything runs on the plugin's
//! one thread; state lives in cells borrowed only between awaits, since the monitor waits for events while a change runs.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::Duration;

use dk::Error;
use dk::process::Env;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::graph::{
    self, Controls, LEGACY_SINK_NAME, LEVEL, MUTED, PLAYBACK_NAME, SINK_NAME, control_payload,
    controls, filter_config, neutral, read_controls, same_controls,
};
use crate::model::{eq_error, flat_eq, is_eq, is_value_error, node_gone, output_gone, tool_error};
use crate::storage::{atomic_json, safe_directory, scratch_json};
use crate::{py, pyjson};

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
/// Each pactl call that hands Steam's output back while the plugin is unloading.
const HANDOFF_SECONDS: f64 = 1.0;
/// Lets the last neutral write reach the audio before the filter ends.
const SETTLE_SECONDS: f64 = 0.05;
/// An edit may start from a readback this recent instead of a new pw-dump.
const BASELINE_SECONDS: f64 = 15.0;
/// Legacy volume restores kept for absent devices/ports; the oldest are dropped.
const MAX_PENDING: usize = 8;
/// asyncio's StreamReader limit: a longer line from the event monitor is an error (ValueError in Python).
const LINE_LIMIT: usize = 65536;
const UNREACHABLE: &str = "Could not communicate with the desktop audio service.";
/// The native audio stage in the plugin's folder, for this processor.
pub const STAGE: &str = if cfg!(target_arch = "aarch64") {
    "bin/deckyeq_dsp-aarch64.so"
} else {
    "bin/deckyeq_dsp.so"
};
const INVALID_DATA: &str = "The audio service returned invalid data.";

/// `time.monotonic()`: seconds, offset so that "never" (`-inf`) and "60 s ago at start" compare as on a running system.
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

/// `active_port(sink)`.
fn active_port(sink: &Value) -> String {
    let port = get(sink, "active_port").filter(|p| py::truthy(p));
    let port = match port {
        Some(Value::Object(p)) => p.get("name").cloned().unwrap_or(json!("")),
        Some(other) => other.clone(),
        None => json!(""),
    };
    port.as_str().unwrap_or_default().to_owned()
}

/// `normalize_sinks(items)`: real outputs only (not ours, not EasyEffects or other virtual processors).
pub fn normalize_sinks(items: &Value) -> Result<Vec<Value>, Error> {
    let items = match items {
        Value::Array(items) if items.len() <= 512 => items,
        _ => return Err(eq_error("Invalid audio output list.")),
    };
    let mut result = vec![];
    for sink in items.iter().filter(|s| s.is_object()) {
        let name = match get(sink, "name") {
            None => "",
            Some(Value::String(name)) => name.as_str(),
            Some(_) => continue,
        };
        if name == SINK_NAME || name == LEGACY_SINK_NAME {
            continue;
        }
        if !["alsa_output.", "bluez_output.", "bluez_sink."]
            .iter()
            .any(|p| name.starts_with(p))
        {
            continue;
        }
        let port = active_port(sink);
        let speaker = port.to_lowercase().contains("speaker") && !name.starts_with("bluez");
        let description = match get(sink, "description").filter(|d| py::truthy(d)) {
            Some(d) => py::str_of(d),
            None => name.to_owned(),
        };
        result.push(
            json!({"name": name, "description": description, "port": port, "speaker": speaker}),
        );
    }
    Ok(result)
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

/// `checked_level(value)`.
fn checked_level(values: Option<&Value>, mute: Option<&Value>) -> Result<Level, Error> {
    let Some(Value::Bool(mute)) = mute else {
        return Err(eq_error("The audio output returned an invalid volume."));
    };
    let invalid = || eq_error("The audio output returned invalid channel volumes.");
    let list = values
        .and_then(Value::as_array)
        .filter(|l| (1..=32).contains(&l.len()))
        .ok_or_else(invalid)?;
    let values = list
        .iter()
        .map(|v| {
            v.as_i64()
                .filter(|n| py::is_int(v) && (0..=10 * UNITY_VOLUME).contains(n))
        })
        .collect::<Option<Vec<i64>>>()
        .ok_or_else(invalid)?;
    Ok(Level {
        values,
        mute: *mute,
    })
}

fn level_json(level: &Level) -> Value {
    json!({"values": level.values, "mute": level.mute})
}

/// `sink_level(sink)`.
fn sink_level(sink: &Value) -> Result<Level, Error> {
    let empty = json!({});
    let volume = match get(sink, "volume").unwrap_or(&empty) {
        Value::Object(volume) => volume,
        _ => {
            return Err(eq_error(
                "The audio output returned invalid channel volumes.",
            ));
        }
    };
    let invalid_map = || eq_error("The audio output returned an invalid channel map.");
    let channels: Vec<Value> = match get(sink, "channel_map") {
        None => volume.keys().map(|k| json!(k)).collect(),
        Some(Value::String(s)) => s.split(',').map(|p| json!(py::strip(p))).collect(),
        Some(Value::Array(list)) => list.clone(),
        Some(_) => return Err(invalid_map()),
    };
    let names: Option<Vec<&str>> = channels.iter().map(Value::as_str).collect();
    let names = names.ok_or_else(invalid_map)?;
    let mut unique: Vec<&str> = names.clone();
    unique.sort_unstable();
    unique.dedup();
    if names.len() != volume.len()
        || unique.len() != volume.len()
        || !unique.iter().all(|c| volume.contains_key(*c))
    {
        return Err(invalid_map());
    }
    if volume.values().any(|e| !e.is_object()) {
        return Err(eq_error(
            "The audio output returned invalid channel volumes.",
        ));
    }
    let values = Value::Array(
        names
            .iter()
            .map(|c| volume[*c].get("value").cloned().unwrap_or(Value::Null))
            .collect(),
    );
    checked_level(Some(&values), get(sink, "mute"))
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
    sink_owner: Value,
    /// Our sink's pactl index: its own events need no reaction.
    sink_index: Option<u64>,
    /// pactl's entries for our sink and the target, from the last scan.
    own_sink: Option<Value>,
    target_sink: Option<Value>,
    /// The target's pactl index: its events (e.g. a port switch) need a quick reaction.
    target_index: Option<u64>,
    node: Option<Value>,
    target: Option<String>,
    last_controls: Option<Controls>,
    verified_at: f64,
    outputs: Vec<Value>,
    default: String,
    sink_present: bool,
    /// Legacy restores whose device or port is absent (see recover()).
    pending: Vec<Value>,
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

impl Runtime {
    pub fn new(directory: &Path, plugin_dir: &Path) -> Result<Self, Error> {
        let directory = safe_directory(directory)?;
        let tools: Vec<_> = TOOLS.iter().map(|t| (*t, dk::process::which(t))).collect();
        let root = {
            #[cfg(unix)]
            {
                nix::unistd::geteuid().is_root()
            }
            #[cfg(not(unix))]
            true
        };
        let supported =
            cfg!(target_os = "linux") && !root && tools.iter().all(|(_, p)| p.is_some());
        let reason = (!supported).then(|| {
            "Requires a non-root Decky session on Linux with system PipeWire and PulseAudio compatibility tools.".into()
        });
        Ok(Self {
            journal: directory.join("routing.json"),
            config: directory.join("deckyeq.conf"),
            directory,
            owner: py::uuid4_hex(),
            env: RefCell::new(environment()),
            tools,
            stage_library: dk::fs::realpath(plugin_dir).join(STAGE),
            supported,
            reason,
            closing: Cell::new(false),
            log: Rc::default(),
            st: RefCell::new(State {
                sink_owner: Value::Null,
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

    pub fn outputs(&self) -> Vec<Value> {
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

    /// `self.process is not None`.
    pub fn has_process(&self) -> bool {
        self.process.borrow().is_some()
    }

    /// `self.process.returncode`, None while it runs (or when there is none).
    pub fn returncode(&self) -> Option<i32> {
        let process = self.process.borrow().clone();
        process.and_then(|p| exited(&p.child))
    }

    pub fn running(&self) -> bool {
        self.has_process() && self.returncode().is_none() && self.st.borrow().node.is_some()
    }

    /// `run(tool, *args)`: the tool's output, bounded; a ToolError when it fails or does not answer.
    pub async fn run(&self, tool: &str, args: &[String]) -> Result<String, Error> {
        #[cfg(test)]
        if let Some(fake) = self.fake.borrow().clone() {
            return fake(tool, args);
        }
        let Some(executable) = self.tool(tool) else {
            return Err(eq_error(format!("System tool {tool} is unavailable.")));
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
        let mut child = command.spawn().map_err(|_| tool_error(UNREACHABLE))?;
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
            Ok::<_, Error>((out?, err?, status.map_err(|_| tool_error(UNREACHABLE))?))
        };
        let (out, err, status) = match tokio::time::timeout(Duration::from_secs(4), work).await {
            Ok(result) => result?,
            Err(_) => return Err(tool_error(UNREACHABLE)), // dropped: the tool is killed (kill_on_drop)
        };
        let errors = String::from_utf8_lossy(&err).into_owned();
        let errors: Vec<&str> = py::splitlines(&errors)
            .into_iter()
            .filter(|line| !registry_miss(py::strip(line)))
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
            let text = py::strip(&errors);
            let text = if text.is_empty() {
                "audio command failed"
            } else {
                text
            };
            return Err(tool_error(format!("{tool}: {}", py::head(text, 240))));
        }
        String::from_utf8(out).map_err(|_| tool_error(UNREACHABLE))
    }

    async fn run_args(&self, tool: &str, args: &[&str]) -> Result<String, Error> {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        self.run(tool, &args).await
    }

    /// `json_run(tool, *args, empty)`.
    async fn json_run(
        &self,
        tool: &str,
        args: &[&str],
        empty: Option<Value>,
    ) -> Result<Value, Error> {
        let text = self.run_args(tool, args).await?;
        if let Some(empty) = empty
            && py::strip(&text).is_empty()
        {
            return Ok(empty);
        }
        pyjson::loads(&text).map_err(|_| eq_error(INVALID_DATA))
    }

    /// Every sink pactl lists; its answer must be a list, entries that are not objects are left out.
    async fn list_sinks(&self) -> Result<Vec<Value>, Error> {
        match self
            .json_run("pactl", &["--format=json", "list", "sinks"], None)
            .await?
        {
            Value::Array(sinks) => Ok(sinks.into_iter().filter(Value::is_object).collect()),
            _ => Err(eq_error(INVALID_DATA)),
        }
    }

    /// `wait_for_change(timeout)`: sleep until pactl reports a sink, card or server change, or the timeout ends. False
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

    /// `abandon()`: end the filter and the event subscriber at once, without the ramp; WirePlumber then links the
    /// streams straight to the output, as after a crash.
    pub async fn abandon(&self) {
        self.closing.set(true);
        let target = self.st.borrow().target.clone();
        if let (Some(target), true, Some(pactl)) = (
            target.filter(|t| !t.is_empty()),
            self.supported,
            self.tool("pactl"),
        ) {
            // Like stop(): Steam's output goes back to the filter's own output, not to any fallback; bounded.
            let pactl = |args: Vec<String>| {
                let mut argv = vec![pactl.to_string_lossy().into_owned()];
                argv.extend(args);
                let options = dk::process::Options {
                    env: Some(self.env.borrow().clone()),
                    check: true,
                    ..Default::default()
                };
                async move {
                    dk::process::run(&argv, Duration::from_secs_f64(HANDOFF_SECONDS), options)
                        .await
                        .map(|o| o.stdout_text())
                }
            };
            if let Ok(default) = pactl(vec!["get-default-sink".into()]).await
                && py::strip(&default) == SINK_NAME
            {
                let _ = pactl(vec!["set-default-sink".into(), target]).await;
            }
            self.st.borrow_mut().target = None; // Once: Decky unloads again for _uninstall, within the same ~5 s.
        }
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

    /// `close_events()`: end the event subscriber.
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

    /// `scan()`: the outputs and Steam's default output; also learns our sink's and the target's indexes.
    pub async fn scan(&self) -> Result<(Vec<Value>, String), Error> {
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
        st.default = py::strip(&default).to_owned();
        st.sink_present = list.iter().any(|s| {
            get(s, "name").is_some_and(|n| n == &json!(SINK_NAME) || n == &json!(LEGACY_SINK_NAME))
        });
        let ours = named(SINK_NAME);
        let index = |s: &Option<Value>| {
            s.as_ref()
                .and_then(|s| get(s, "index"))
                .filter(|i| py::is_int(i))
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
            .cloned()
            .unwrap_or(Value::Null);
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
        if !level.mute {
            self.run_args("pactl", &["set-sink-mute", target, "0"])
                .await?;
        }
        Ok(())
    }

    /// `one_volume()`: keep Steam's volume the output's alone. Choosing DeckyEQ hands Steam to the output with the
    /// volume that was heard (EQ still applies there), and the filter's own volume stays at 100%.
    pub async fn one_volume(&self) -> Result<(), Error> {
        let (own, output) = {
            let st = self.st.borrow();
            match (&st.own_sink, &st.target_sink) {
                (Some(own), Some(output)) => (own.clone(), output.clone()),
                _ => return Ok(()),
            }
        };
        if !self.running() {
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
            // PulseAudio volumes are cubic, so the product of the two volumes is the volume heard.
            let factor =
                *own.values.iter().max().expect("1-32 values") as f64 / UNITY_VOLUME as f64;
            let values: Vec<Value> = output
                .values
                .iter()
                .map(|&v| {
                    json!((10 * UNITY_VOLUME).min((v as f64 * factor).round_ties_even() as i64))
                })
                .collect();
            let heard = checked_level(
                Some(&Value::Array(values)),
                Some(&json!(output.mute || own.mute)),
            )?;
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
            for (name, level) in &writes {
                self.put_level(name, level).await?;
            }
            self.run_args("pactl", &["set-default-sink", &target])
                .await?;
            self.st.borrow_mut().default = target;
        } else if own != unity {
            self.put_level(SINK_NAME, &unity).await?;
        }
        Ok(())
    }

    async fn set_level(&self, target: &str, level: &Level) -> Result<(), Error> {
        self.put_level(target, level).await?;
        let sinks = self.list_sinks().await?;
        match sinks
            .iter()
            .find(|s| get(s, "name") == Some(&json!(target)))
        {
            Some(sink) if sink_level(sink)? == *level => Ok(()),
            _ => Err(eq_error("The audio output did not confirm its new volume.")),
        }
    }

    /// `_restore_level(entry, sinks)`: true once handled (restored, or the user changed it since); false keeps it until
    /// its device and port return.
    async fn restore_level(&self, entry: &Value, sinks: &[Value]) -> Result<bool, Error> {
        let target = entry["target"].as_str().unwrap_or_default();
        let port = entry["port"].as_str().unwrap_or_default();
        let Some(sink) = sinks
            .iter()
            .find(|s| get(s, "name") == Some(&json!(target)))
        else {
            return Ok(false);
        };
        if !port.is_empty() && active_port(sink) != port {
            return Ok(false);
        }
        let actual = sink_level(sink)?;
        if entry["force"] != json!(true) && actual.values != vec![UNITY_VOLUME; actual.values.len()]
        {
            return Ok(true);
        }
        let level = level_of(&entry["level"])?;
        self.set_level(target, &level).await?;
        Ok(true)
    }

    /// `dump_node(node_id)`: our filter node, from the whole graph or from just that object.
    async fn dump_node(&self, node_id: Option<&str>) -> Result<Value, Error> {
        let objects = match node_id {
            // pw-dump <id> prints nothing, not [], once that object is gone (e.g. PipeWire restarted).
            Some(id) => self.json_run("pw-dump", &[id], Some(json!([]))).await?,
            None => self.json_run("pw-dump", &[], None).await?,
        };
        self.own_node(&objects)
            .ok_or_else(|| node_gone("DeckyEQ's live audio node is unavailable."))
    }

    // DeckyEQ 1.0 routed playback through a virtual sink with the hardware held at 100% and journalled what it owed.
    // That model is gone; recover() only settles a journal left by it.

    fn save_pending(&self) -> Result<(), Error> {
        let pending = self.st.borrow().pending.clone();
        atomic_json(&self.journal, &json!({"version": 3, "pending": pending}))
    }

    /// `_read_journal()`: (previous default, restore entries). Version 1/2 journals have no port.
    fn read_journal(&self) -> Result<(Value, Vec<Value>), Error> {
        let data = dk::fs::read_bytes(&self.journal, dk::fs::MAX_JSON_BYTES, Some(true))?;
        let saved = dk::json::parse(&data, None)?;
        let version = saved.get("version");
        if !saved.is_object()
            || !version.is_some_and(|v| [1, 2, 3].iter().any(|n| py::eq(v, &json!(n))))
        {
            return Err(eq_error("Invalid audio restoration journal."));
        }
        let previous = saved.get("previous").cloned().unwrap_or(Value::Null);
        if !previous.is_null() && !previous.is_string() {
            return Err(eq_error("Invalid saved default output."));
        }
        let empty = json!([]);
        let pending = match saved.get("pending").unwrap_or(&empty) {
            Value::Array(list) if list.len() <= MAX_PENDING => list,
            _ => return Err(eq_error("Invalid saved audio volumes.")),
        };
        let mut entries = pending.iter().map(entry).collect::<Result<Vec<_>, _>>()?;
        let volume = saved.get("volume").cloned().unwrap_or(Value::Null);
        let committed = saved
            .get("volume_committed")
            .cloned()
            .unwrap_or(json!(false));
        if py::truthy(&volume) {
            let (Value::Object(_), Value::Bool(committed)) = (&volume, &committed) else {
                return Err(eq_error("Invalid saved audio volume."));
            };
            let level = volume
                .get(if *committed { "last" } else { "original" })
                .cloned()
                .unwrap_or(Value::Null);
            entries.push(entry(
                &json!({"target": volume.get("target").cloned().unwrap_or(Value::Null),
                                       "port": volume.get("port").cloned().unwrap_or(json!("")),
                                       "force": !committed, "level": level}),
            )?);
        }
        let skip = entries.len().saturating_sub(MAX_PENDING);
        Ok((previous, entries.split_off(skip)))
    }

    /// `recover()`: settle a journal DeckyEQ 1.0 left.
    pub async fn recover(&self) -> Result<(), Error> {
        if !self.supported || !self.journal.exists() {
            return Ok(());
        }
        let (previous, entries) = match self.read_journal() {
            Ok(found) => found,
            Err(e) if e.is_os() || is_value_error(&e) => {
                // An unreadable journal must not block EQ forever; keep it for diagnosis.
                std::fs::rename(
                    &self.journal,
                    self.journal.with_file_name("routing.invalid.json"),
                )?;
                return Err(eq_error(
                    "The previous audio restore record was unreadable and was set aside.",
                ));
            }
            Err(e) => return Err(e),
        };
        let settle = async {
            self.scan().await?;
            let names: Vec<Value> = self.outputs().iter().map(|o| o["name"].clone()).collect();
            let sinks = self.list_sinks().await?;
            let mut remaining = vec![];
            for entry in entries {
                match self.restore_level(&entry, &sinks).await {
                    Ok(true) => {}
                    Ok(false) => remaining.push(entry),
                    Err(e) if e.name() == "ToolError" => remaining.push(entry), // try again later
                    Err(e) if is_eq(&e) => {} // not confirmed: drop it, do not retry forever
                    Err(e) => return Err(e),
                }
            }
            if self.default() == LEGACY_SINK_NAME && names.iter().any(|n| n == &previous) {
                self.run_args(
                    "pactl",
                    &["set-default-sink", previous.as_str().unwrap_or_default()],
                )
                .await?;
            }
            let changed = remaining.len() != self.st.borrow().pending.len()
                || remaining
                    .iter()
                    .zip(&self.st.borrow().pending)
                    .any(|(a, b)| !py::eq(a, b));
            let empty = remaining.is_empty();
            self.st.borrow_mut().pending = remaining;
            if !empty {
                if changed || !previous.is_null() {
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
        settle.await.map_err(|e| {
            if e.is_os() || is_value_error(&e) {
                eq_error("Could not restore audio routing from the previous session.")
            } else {
                e
            }
        })
    }

    /// `start(eq, target, boost, speakers_only)`: the filter in front of target; nothing else in the audio session
    /// changes. OutputGone: the target went away (or left its speaker port) meanwhile, so nothing runs.
    pub async fn start(
        &self,
        eq: &Value,
        target: &str,
        boost: f64,
        speakers_only: bool,
    ) -> Result<(), Error> {
        if !self.supported {
            return Err(eq_error(self.reason.clone().unwrap_or_default()));
        }
        if self.has_process() {
            self.stop(false).await?;
        }
        match self.recover().await {
            Err(e) if is_eq(&e) => {} // A DeckyEQ 1.0 journal must never block EQ.
            other => other?,
        }
        let start = now();
        loop {
            self.scan().await?;
            if self.closing.get() {
                return Err(eq_error("DeckyEQ is unloading."));
            }
            if !self.st.borrow().sink_present || now() - start >= STALE_SINK_SECONDS {
                break;
            }
            sleep(START_POLL_SECONDS).await;
        }
        if !self.outputs().iter().any(|o| o["name"] == target) {
            return Err(output_gone("Selected output is not connected."));
        }
        {
            let st = self.st.borrow();
            if st.sink_present && st.sink_owner != json!(self.owner) {
                return Err(eq_error(
                    "Another DeckyEQ audio node is already active. Reload Decky before enabling EQ.",
                ));
            }
        }
        if !self.stage_library.is_file() {
            return Err(eq_error(format!(
                "DeckyEQ's audio stage ({STAGE}) is missing. Reinstall the plugin."
            )));
        }
        self.st.borrow_mut().target = Some(target.to_owned());
        // Started neutral, then moved to the settings like any edit: no cut when WirePlumber links it in.
        let stage = self.stage_library.to_string_lossy();
        scratch_json(
            &self.config,
            &filter_config(&flat_eq(), target, &self.owner, &stage, 0.0)?,
        )?;
        if let Err(e) = self.spawn(eq, boost, speakers_only).await {
            self.stop(false).await?;
            return Err(e);
        }
        Ok(())
    }

    async fn spawn(&self, eq: &Value, boost: f64, speakers_only: bool) -> Result<(), Error> {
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
            filter.ok_or_else(|| Error::os(Some(2), "pipewire is not on the PATH"))?;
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
                let kept = py::tail(&text, 4096).to_owned();
                *text = kept;
            }
        });
        *self.process.borrow_mut() = Some(Rc::new(Filter {
            child: RefCell::new(child),
            pid,
            reader,
        }));
        let expected = controls(eq, boost)?;
        let start = neutral();
        let deadline = now() + START_SECONDS;
        loop {
            if self.closing.get() {
                return Err(eq_error("DeckyEQ is unloading."));
            }
            if self.returncode().is_some() {
                sleep(SETTLE_SECONDS).await; // Its last words may still be in the pipe.
                let log = private(&self.log_text());
                return Err(eq_error(format!(
                    "PipeWire could not start the equalizer: {}",
                    py::tail(&log, 240)
                )));
            }
            if now() >= deadline {
                self.scan().await?; // An output unplugged meanwhile is no WirePlumber problem.
                if !self
                    .outputs()
                    .iter()
                    .any(|o| Some(&o["name"]) == self.target().map(Value::String).as_ref())
                {
                    return Err(output_gone("Selected output is not connected."));
                }
                if self.st.borrow().linked {
                    return Err(tool_error("WirePlumber has not linked the equalizer yet."));
                }
                return Err(eq_error(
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
            .find(|o| target.as_deref().is_some_and(|t| o["name"] == t));
        match output {
            None => return Err(output_gone("Selected output is not connected.")),
            // Headphones plugged in while starting: never raised to the speaker EQ.
            Some(o) if speakers_only && o["speaker"] != json!(true) => {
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
                    && get(o, "id").is_some_and(py::is_int)
            })
            .collect();
        (nodes.len() == 1).then(|| nodes[0].clone())
    }

    /// `_linked(objects)`: WirePlumber has linked our filter's output to the target (smart filter active).
    fn linked(&self, objects: &Value) -> bool {
        let list = objects.as_array().map(Vec::as_slice).unwrap_or_default();
        let mut names: Vec<(Value, Value)> = vec![];
        for o in list
            .iter()
            .filter(|o| get(o, "type") == Some(&json!("PipeWire:Interface:Node")))
        {
            let id = get(o, "id").cloned().unwrap_or(Value::Null);
            let p = props(o).cloned().unwrap_or(json!({}));
            match names.iter_mut().find(|(k, _)| py::eq(k, &id)) {
                Some(entry) => entry.1 = p,
                None => names.push((id, p)),
            }
        }
        let lookup = |id: Option<&Value>| {
            let id = id.cloned().unwrap_or(Value::Null);
            names
                .iter()
                .find(|(k, _)| py::eq(k, &id))
                .map(|(_, p)| p.clone())
                .unwrap_or(json!({}))
        };
        let target = self.target().map(Value::String).unwrap_or(Value::Null);
        list.iter()
            .filter(|l| get(l, "type") == Some(&json!("PipeWire:Interface:Link")))
            .any(|link| {
                let info = get(link, "info").filter(|i| i.is_object());
                let source = lookup(info.and_then(|i| get(i, "output-node-id")));
                let sink = lookup(info.and_then(|i| get(i, "input-node-id")));
                get(&source, "node.name") == Some(&json!(PLAYBACK_NAME))
                    && get(&source, "deckyeq.owner") == Some(&json!(self.owner))
                    && get(&sink, "node.name") == Some(&target)
            })
    }

    /// `_confirmed(node, serial, expected)`: true when the readback matches; false while suspended.
    fn confirmed(&self, node: &Value, serial: &Value, expected: &Controls) -> Result<bool, Error> {
        if py::eq(&serial_of(node), serial) {
            if suspended(node) {
                return Ok(false);
            }
            if same_controls(&read_controls(node), expected) {
                return Ok(true);
            }
        }
        Err(eq_error(
            "PipeWire did not confirm the new EQ settings. The change was not saved.",
        ))
    }

    async fn set(&self, node_id: &str, values: &[(String, f64)]) -> Result<(), Error> {
        let payload = control_payload(values);
        self.run_args("pw-cli", &["set-param", node_id, "Props", &payload])
            .await
            .map(|_| ())
    }

    /// `apply(eq, max_age, boost)`: write controls and read them back. With max_age (the monitor's heartbeat), an
    /// unchanged setting whose last readback is younger than max_age is left alone.
    pub async fn apply(&self, eq: &Value, max_age: f64, boost: f64) -> Result<(), Error> {
        if !self.running() {
            return Ok(());
        }
        let expected = controls(eq, boost)?;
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
            let id = self.st.borrow().node.as_ref().map(|n| id_text(&n["id"]));
            let node = self.dump_node(id.as_deref()).await?;
            let actual = read_controls(&node);
            (node, actual)
        };
        let node_id = id_text(&node["id"]);
        let serial = serial_of(&node);
        if suspended(&node) {
            // No audio flows, so no level ramp is needed; the monitor verifies once audio resumes.
            if self.st.borrow().last_controls.as_ref() != Some(expected) {
                self.set(&node_id, expected).await?;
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
            return Err(eq_error(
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
        let low = py::min(old_level, new_level);
        if old_level > low {
            self.set(&node_id, &[(LEVEL.to_owned(), low)]).await?;
        }
        let filters: Controls = expected
            .iter()
            .filter(|(k, _)| k != LEVEL)
            .cloned()
            .collect();
        self.set(&node_id, &filters).await?;
        let staged: Controls = expected
            .iter()
            .map(|(k, v)| (k.clone(), if k == LEVEL { low } else { *v }))
            .collect();
        let mut actual_node = self.dump_node(Some(&node_id)).await?;
        let mut confirmed = self.confirmed(&actual_node, &serial, &staged)?;
        if new_level > low {
            self.set(&node_id, &[(LEVEL.to_owned(), new_level)]).await?;
            actual_node = self.dump_node(Some(&node_id)).await?;
            confirmed = self.confirmed(&actual_node, &serial, expected)?;
        }
        let mut st = self.st.borrow_mut();
        st.node = Some(actual_node);
        st.last_controls = Some(expected.clone());
        st.verified_at = if confirmed { now() } else { f64::NEG_INFINITY };
        Ok(())
    }

    /// `stop(mute)`: end the filter; WirePlumber then links its streams straight to the output. mute ends it at once,
    /// silenced by one write instead of the neutral ramp (the speaker EQ must not reach headphones).
    pub async fn stop(&self, mute: bool) -> Result<(), Error> {
        if mute && self.running() {
            // The stage glides the level ~10 ms, so muting does not click. Best effort.
            let id = self
                .st
                .borrow()
                .node
                .as_ref()
                .map(|n| id_text(&n["id"]))
                .unwrap_or_default();
            let _ = self
                .set(
                    &id,
                    &[(LEVEL.to_owned(), MUTED), ("stage:gain".to_owned(), 0.0)],
                )
                .await;
        }
        let target = self.st.borrow().target.clone().filter(|t| !t.is_empty());
        if let (Some(target), true) = (target, self.supported) {
            // If Steam's output is the filter itself, hand it to the filter's own output first.
            if let Ok(default) = self.run_args("pactl", &["get-default-sink"]).await
                && py::strip(&default) == SINK_NAME
            {
                let _ = self.run_args("pactl", &["set-default-sink", &target]).await;
            }
        }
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
        if let Some(process) = process {
            process.reader.abort();
        }
        *self.process.borrow_mut() = None;
        let mut st = self.st.borrow_mut();
        st.node = None;
        st.last_controls = None;
        st.target = None;
        Ok(())
    }

    #[cfg(test)]
    pub fn set_outputs_for_tests(&self, outputs: Value, default: &str) {
        let mut st = self.st.borrow_mut();
        st.outputs = outputs.as_array().cloned().unwrap_or_default();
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

fn props(o: &Value) -> Option<&Value> {
    get(o, "info")
        .filter(|i| i.is_object())
        .and_then(|i| get(i, "props"))
        .filter(|p| p.is_object())
}

fn serial_of(node: &Value) -> Value {
    get(node, "info")
        .and_then(|i| get(i, "props"))
        .and_then(|p| get(p, "object.serial"))
        .cloned()
        .unwrap_or(Value::Null)
}

fn id_text(id: &Value) -> String {
    py::str_of(id)
}

/// `_entry(value)`: a legacy restore entry.
fn entry(value: &Value) -> Result<Value, Error> {
    let fields = (
        get(value, "target"),
        get(value, "port"),
        get(value, "force"),
    );
    let (Some(Value::String(target)), Some(Value::String(port)), Some(Value::Bool(force))) = fields
    else {
        return Err(eq_error("Invalid saved audio volume."));
    };
    let level = level_of(get(value, "level").unwrap_or(&Value::Null))?;
    Ok(json!({"target": target, "port": port, "force": force, "level": level_json(&level)}))
}

fn level_of(value: &Value) -> Result<Level, Error> {
    if !value.is_object() {
        return Err(eq_error("The audio output returned an invalid volume."));
    }
    checked_level(get(value, "values"), get(value, "mute"))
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
            .map_err(|_| tool_error(UNREACHABLE))?;
        if n == 0 {
            if size > limit {
                return Err(eq_error("Audio service response exceeded its size limit."));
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
