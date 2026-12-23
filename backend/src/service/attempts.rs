// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//
// Every request that changes something, with everything that can go wrong at every step of it: a tool that does not
// answer or talks nonsense, a bug, a full disk, an output that leaves meanwhile. Afterwards nothing is in progress,
// the sound is that of the settings (or there is no filter), the disk agrees with the memory, and trying again works.
use std::pin::Pin;
use std::sync::Arc;

use dk::fs::fault;

use super::session_tests::{Audio, HEADSET, PRIVATE, SPEAKER, Session, Trouble, local, open};
use super::*;
use crate::graph::{LEVEL, MUTED, get};
use crate::runtime::UNITY_VOLUME;
use crate::tests::bass;

#[derive(Clone, Copy, Debug)]
enum Step {
    Act(&'static str, fn(&Session) -> Value),
    /// A game starts, or ends ("").
    Game(&'static str),
    /// The monitor's pass after an audio event.
    Event,
}
use Step::{Act, Event, Game};

/// What was done before, the request, and what happened outside right before it.
type Attempt = (&'static [Step], Step, fn(&mut Audio));
/// How the filter ends, and what happened outside right before it. None: Decky unloads the plugin.
type Ending = (Option<Step>, fn(&mut Audio));

const ON: Step = Act("enable", |_| json!({"enabled": true}));
const OFF: Step = Act("enable", |_| json!({"enabled": false}));
const SPEAKERS: Step = Act(
    "output",
    |_| json!({"target": SPEAKER, "speakers_only": true}),
);
const SOFTER: Step = Act("edit", |_| json!({"eq": bass(-2.0)}));
const LOUDER: Step = Act("edit", |_| json!({"eq": bass(9.0), "boost": 6}));
const WARM: Step = Act("save_as", |_| json!({"name": "Warm"}));
const OWN: Step = Act("own_sound", |_| json!({"enabled": true, "appid": "730"}));
const OWN_OFF: Step = Act("own_sound", |_| json!({"enabled": false, "appid": "730"}));
const GO_2: Step = Act("select", |_| json!({"id": "legion-go-2"}));
const FLAT_PRESET: Step = Act("select", |_| json!({"id": "flat"}));
const FORGET: Step = Act("forget_game", |_| json!({"appid": "730"}));
const RESET: Step = Act("reset", |_| json!({}));
const REFRESH: Step = Act("refresh", |_| json!({}));

const SOUND: [Attempt; 11] = [
    (&[ON, LOUDER], SOFTER, same),
    (&[ON, SOFTER], LOUDER, same),
    (&[ON, SOFTER], RESET, same),
    (&[ON], GO_2, same),
    (&[ON, LOUDER, GO_2], FLAT_PRESET, same), // The Volume boost goes back from 9 to 6 dB.
    (
        &[ON, WARM, LOUDER],
        Act("revert", |s| json!({"id": selected(s)})),
        same,
    ),
    (
        &[ON, SOFTER, WARM],
        Act("delete", |s| json!({"id": selected(s)})),
        same,
    ),
    (&[ON], REFRESH, same),
    // Steam's output was set to DeckyEQ, with a volume of its own.
    (&[ON], REFRESH, steam_plays_to_us),
    (&[ON], REFRESH, headphones),
    (&[ON, SOFTER], REFRESH, crashed),
];

const ROUTING: [Attempt; 7] = [
    (&[], ON, same),
    (&[SPEAKERS, LOUDER], ON, same),
    (&[ON, LOUDER], OFF, same),
    (&[ON], OFF, steam_plays_to_us),
    (
        &[ON, LOUDER],
        Act(
            "output",
            |_| json!({"target": HEADSET, "speakers_only": false}),
        ),
        same,
    ),
    (
        &[ON],
        Act(
            "output",
            |_| json!({"target": HEADSET, "speakers_only": true}),
        ),
        same,
    ),
    (
        &[
            Act(
                "output",
                |_| json!({"target": HEADSET, "speakers_only": false}),
            ),
            ON,
        ],
        SPEAKERS,
        same,
    ),
];

const GAMES: [Attempt; 7] = [
    (&[ON, Game("730")], OWN, same),
    (&[ON, Game("730"), OWN, SOFTER], OWN_OFF, same),
    (&[ON, Game("730"), OWN, SOFTER, OWN_OFF], OWN, same),
    (&[ON, Game("730"), OWN, LOUDER], FORGET, same),
    (&[ON, Game("730"), OWN, LOUDER, Game("")], FORGET, same),
    (&[ON, Game("730"), OWN, LOUDER], Game(""), same),
    (&[ON, Game("730"), OWN, LOUDER, Game("")], Game("730"), same),
];

const LIBRARY: [Attempt; 5] = [
    (&[ON, SOFTER], WARM, same),
    (&[ON, WARM, SOFTER], Act("save", |_| json!({})), same),
    (
        &[ON, WARM],
        Act("rename", |s| json!({"id": selected(s), "name": "Cold"})),
        same,
    ),
    (&[ON], Act("import", |s| json!({"path": s.bank()})), same),
    (&[ON], Act("export", |_| json!({"all": false})), same),
];

/// The monitor after headphones or the output itself came or went.
const EVENTS: [Attempt; 4] = [
    (&[ON, LOUDER], Event, headphones),
    (&[ON, LOUDER], Event, |audio| {
        audio.sinks.retain(|s| s["name"] != SPEAKER);
    }),
    (&[ON, LOUDER, OFF], Event, same),
    (&[ON, LOUDER], Event, |audio| audio.gone = true),
];

fn same(_: &mut Audio) {}

fn headphones(audio: &mut Audio) {
    audio.sink(SPEAKER)["active_port"] = json!("headphones");
}

fn steam_plays_to_us(audio: &mut Audio) {
    audio.default = SINK_NAME.into();
}

fn crashed(audio: &mut Audio) {
    audio.gone = true;
}

fn selected(s: &Session) -> String {
    s.service.data().sound.selected
}

impl Session {
    async fn take(&self, step: Step) -> Value {
        match step {
            Act(action, payload) => self.ask(action, payload(self)).await,
            Game(appid) => self.play(appid).await,
            Event => {
                self.service.owed.set(true);
                let this = self.service.clone();
                let monitor = tokio::task::spawn_local(async move { this.watch().await });
                // A pass that failed waits for its backoff or for the next hiccup, one that went well for an event.
                let s = &self.service;
                self.until("a pass", || {
                    !s.owed.get() || s.retry_at.get() > now() || s.tool_errors.get() > 0
                })
                .await;
                self.until("the lock", || s.lock.try_lock().is_ok()).await;
                monitor.abort();
                let _ = monitor.await;
                s.tool_errors.set(0);
                json!({"ok": s.error.borrow().is_none() && !s.owed.get()})
            }
        }
    }

    /// Ready for the last step of `attempt`.
    async fn ready(attempt: Attempt) -> Self {
        let s = open(|_| {});
        // It never crashes here, so it need not look for the test's sign to; its process ids are kept for the end.
        let filter = format!("echo $$ >> '{}'; exec sleep 600", s.filters().display());
        *s.service.runtime.fake_filter.borrow_mut() = Some(filter);
        *s.events.borrow_mut() = Some(Box::new(s.service.runtime.events_for_tests()));
        for step in attempt.0 {
            let answer = s.take(*step).await;
            assert_eq!(answer["ok"], json!(true), "{step:?}: {answer}");
        }
        s.on_disk().await;
        attempt.2(&mut s.audio.borrow_mut());
        s
    }

    /// A preset file in the home folder.
    fn bank(&self) -> String {
        let mut state = State::default();
        for name in ["One", "Two"] {
            state.create_preset(name, EqSettings::flat()).unwrap();
        }
        let home = &self.service.files.home;
        std::fs::create_dir_all(home).unwrap();
        let path = home.join("bank.json");
        std::fs::write(&path, state.export(true).unwrap().to_string()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    /// The file holds what the memory does, at the latest once the slider edits are saved.
    async fn on_disk(&self) {
        let s = &self.service;
        self.until("saved", || !s.draft_dirty.get()).await;
        assert_eq!(self.saved(), self.data());
    }

    /// Nothing is in progress, and the filter plays the settings or is gone.
    async fn at_rest(&self) {
        let s = &self.service;
        // Not at once: the slider edits may be on their way to the disk.
        self.until("rest", || {
            s.changes.try_lock().is_ok() && s.lock.try_lock().is_ok()
        })
        .await;
        let data = self.data();
        match s.runtime.has_process() {
            true => {
                assert_eq!(data["enabled"], json!(true));
                assert_eq!(json!(s.runtime.target()), data["target"]);
                assert!(self.plays(&data["working"]), "another sound");
            }
            false => assert_eq!(s.runtime.target(), None),
        }
        assert!(
            !self
                .audio
                .borrow()
                .sinks
                .iter()
                .any(|s| s["mute"] == json!(true))
        );
    }

    /// A pass of the monitor, once whatever kept it waiting is over.
    async fn later(&self) {
        self.service.retry_at.set(0.0);
        self.service.owed.set(true);
        self.service.watch_once().await.unwrap();
    }

    /// Settings and sound, with the random ids of presets named by their place.
    fn outcome(&self) -> (String, Phase, String) {
        let mut text = self.data().to_string();
        for (i, preset) in self.service.data().presets.iter().enumerate() {
            text = text.replace(&preset.id, &format!("preset {i}"));
        }
        let mut default = self.audio.borrow().default.clone();
        if default == SINK_NAME && !self.service.runtime.has_process() {
            // Not handed over in time: with DeckyEQ gone, the session goes back to the speakers itself.
            default = SPEAKER.into();
        }
        (text, self.phase(), default)
    }

    fn filters(&self) -> std::path::PathBuf {
        self.dir.path().join("filters")
    }

    async fn end(self) {
        self.service.close().await;
        assert!(!self.service.runtime.has_process());
        // None of them plays on, also none the plugin forgot; one that ended may wait to be reaped.
        let filters = std::fs::read_to_string(self.filters()).unwrap_or_default();
        self.until("no filter left", || {
            filters.lines().all(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
                stat.map_or(true, |s| s.contains(") Z "))
            })
        })
        .await;
    }
}

/// `attempt` without trouble: how often it calls a tool, and how it ends.
async fn untroubled(attempt: Attempt) -> (usize, (String, Phase, String)) {
    let s = Session::ready(attempt).await;
    let before = s.audio.borrow().calls;
    let answer = s.take(attempt.1).await;
    assert_eq!(answer["ok"], json!(true), "{:?}: {answer}", attempt.1);
    s.at_rest().await;
    s.on_disk().await;
    let calls = s.audio.borrow().calls - before;
    let outcome = s.outcome();
    s.end().await;
    (calls, outcome)
}

/// Runs the attempts `of`, many at a time: they mostly wait.
fn together(of: impl std::future::Future<Output = Vec<Pin<Box<dyn Future<Output = ()>>>>>) {
    local(async {
        let few = Rc::new(tokio::sync::Semaphore::new(100));
        let mut all = tokio::task::JoinSet::new();
        for attempt in of.await {
            let few = few.clone();
            all.spawn_local(async move {
                let _turn = few.acquire().await;
                attempt.await;
            });
        }
        while let Some(done) = all.join_next().await {
            done.unwrap();
        }
    });
}

async fn answered(s: &Session, attempt: Attempt, what: &str) -> bool {
    let before = s.data();
    let answer = s.take(attempt.1).await;
    let ok = answer["ok"] == json!(true);
    if !ok {
        assert_eq!(s.data(), before, "{what}: refused, yet changed");
    }
    assert!(
        !s.service.snapshot().to_string().contains(PRIVATE),
        "{what}"
    );
    assert!(!answer.to_string().contains(PRIVATE), "{what}");
    let muted =
        s.service.runtime.has_process() && get(&s.audio.borrow().controls, LEVEL) == Some(MUTED);
    assert!(!muted, "{what}: silent");
    ok
}

/// After trouble: at rest, and the same request then ends as it does without any.
async fn recovered(s: Session, attempt: Attempt, ok: bool, good: &(String, Phase, String)) {
    s.audio.borrow_mut().at = None;
    s.later().await;
    s.at_rest().await;
    s.on_disk().await;
    if !ok {
        let again = s.take(attempt.1).await;
        assert_eq!(again["ok"], json!(true), "again: {again}");
        s.at_rest().await;
        s.on_disk().await;
    }
    assert_eq!(&s.outcome(), good);
    s.end().await;
}

fn every_call_in_trouble(attempts: &'static [Attempt]) {
    use Trouble::{Late, Nonsense, PanicAfter, PanicBefore, Silence};
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for &attempt in attempts {
            let (calls, good) = untroubled(attempt).await;
            for call in 0..calls {
                for trouble in [Silence, Late, Nonsense, PanicBefore, PanicAfter] {
                    let good = good.clone();
                    all.push(Box::pin(async move {
                        let what = format!("{:?}, {trouble:?} at call {call}", attempt.1);
                        let s = Session::ready(attempt).await;
                        let at = s.audio.borrow().calls + call;
                        s.audio.borrow_mut().at = Some((at, trouble));
                        let ok = answered(&s, attempt, &what).await;
                        if !matches!(trouble, Silence | Late) {
                            s.at_rest().await; // Otherwise the monitor finishes it, half a second later.
                        }
                        recovered(s, attempt, ok, &good).await;
                    }));
                }
            }
        }
        all
    });
}

#[test]
fn a_change_of_the_sound_survives_every_trouble() {
    every_call_in_trouble(&SOUND);
}

#[test]
fn a_change_of_the_output_survives_every_trouble() {
    every_call_in_trouble(&ROUTING);
}

#[test]
fn a_change_of_the_game_survives_every_trouble() {
    every_call_in_trouble(&GAMES);
}

#[test]
fn an_audio_event_survives_every_trouble() {
    every_call_in_trouble(&EVENTS);
}

/// What the card does during the first write: fails at a step of it, or a bug strikes before or after it.
#[derive(Clone, Copy, Debug)]
enum Card {
    Full(usize),
    PanicBefore,
    PanicAfter,
}

impl Card {
    fn insert(self, s: &Session) {
        let struck = std::sync::atomic::AtomicBool::new(false);
        s.service.store.borrow_mut().card = Some(Arc::new(move |written| {
            use std::sync::atomic::Ordering::Relaxed;
            match (self, written) {
                (Card::Full(step), false) if !struck.load(Relaxed) => {
                    fault::fail_at_step(step, fault::ENOSPC);
                }
                (Card::Full(_), true) => {
                    struck.store(true, Relaxed);
                    fault::clear();
                }
                (Card::PanicBefore, false) | (Card::PanicAfter, true) => {
                    assert!(struck.swap(true, Relaxed), "{PRIVATE}");
                }
                _ => {}
            }
        }));
    }
}

#[test]
fn a_full_disk_or_a_bug_while_saving_loses_nothing() {
    let attempts = SOUND.iter().chain(&ROUTING).chain(&GAMES).chain(&LIBRARY);
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for &attempt in attempts {
            let (_, good) = untroubled(attempt).await;
            // The steps of the file and of its last-good copy.
            let cards = (0..10).map(Card::Full);
            for card in cards.chain([Card::PanicBefore, Card::PanicAfter]) {
                let good = good.clone();
                all.push(Box::pin(async move {
                    let what = format!("{:?}, {card:?}", attempt.1);
                    let s = Session::ready(attempt).await;
                    card.insert(&s);
                    let ok = answered(&s, attempt, &what).await;
                    s.at_rest().await;
                    if s.service.draft_dirty.get() {
                        // The edit stays, and the next try saves it.
                        s.until("tried", || s.service.draft_task.borrow().is_none())
                            .await;
                        let _change = s.service.changes.lock().await;
                        if s.service.draft_dirty.get() {
                            s.service.save_draft();
                        }
                    }
                    assert_eq!(s.service.store.borrow().warning, None, "{what}");
                    recovered(s, attempt, ok, &good).await;
                }));
            }
        }
        all
    });
}

#[test]
fn an_output_that_leaves_or_a_game_that_starts_in_the_middle_is_followed() {
    use Trouble::{Headphones, Unplugged};
    let attempts = SOUND.iter().chain(&ROUTING).chain(&GAMES);
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for &attempt in attempts {
            let (calls, _) = untroubled(attempt).await;
            for call in 0..calls {
                for trouble in [Unplugged, Headphones] {
                    all.push(Box::pin(async move {
                        let what = format!("{:?}, {trouble:?} at call {call}", attempt.1);
                        let s = Session::ready(attempt).await;
                        let speaker = s.audio.borrow_mut().sink(SPEAKER).clone();
                        let at = s.audio.borrow().calls + call;
                        s.audio.borrow_mut().at = Some((at, trouble));
                        answered(&s, attempt, &what).await;
                        // The event that comes with it, then the output's return.
                        s.later().await;
                        s.at_rest().await;
                        {
                            let mut audio = s.audio.borrow_mut();
                            audio.sinks.retain(|s| s["name"] != SPEAKER);
                            audio.sinks.insert(0, speaker);
                        }
                        s.later().await;
                        s.at_rest().await;
                        s.on_disk().await;
                        s.end().await;
                    }));
                }
            }
            all.push(Box::pin(async move {
                let s = Session::ready(attempt).await;
                let game = if s.service.data().scope.is_empty() {
                    "730"
                } else {
                    ""
                };
                tokio::join!(s.take(attempt.1), s.play(game));
                s.at_rest().await;
                s.on_disk().await;
                s.end().await;
            }));
        }
        all
    });
}

/// DeckyEQ was chosen in Steam with a volume of its own.
fn chosen(s: &Session, own: i64, muted: bool) {
    let mut audio = s.audio.borrow_mut();
    audio.default = SINK_NAME.into();
    let sink = audio.sink(SINK_NAME);
    for channel in ["front-left", "front-right"] {
        sink["volume"][channel]["value"] = json!(own);
    }
    sink["mute"] = json!(muted);
}

#[test]
fn the_volume_heard_moves_to_the_output_once_whatever_fails() {
    use Trouble::{Late, Nonsense, PanicAfter, PanicBefore, Silence};
    const ON_SPEAKERS: Attempt = (&[ON], Event, same);
    // The volume and mute of DeckyEQ, and what the speakers may end at from their 45864. Above 100% DeckyEQ is lowered
    // first, so a pass cut short after that leaves the speakers as they were: quieter, never louder.
    let cases: [(i64, bool, &[i64]); 4] = [
        (UNITY_VOLUME / 2, false, &[22932]),
        (UNITY_VOLUME / 2, true, &[22932]),
        (UNITY_VOLUME * 3 / 2, false, &[68796, 45864]),
        (UNITY_VOLUME * 3 / 2, true, &[68796]),
    ];
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for (own, muted, ends) in cases {
            let s = Session::ready(ON_SPEAKERS).await;
            chosen(&s, own, muted);
            s.audio.borrow_mut().asked.clear();
            s.later().await;
            assert_eq!(s.level(0), ends[0]);
            let asked: std::collections::BTreeSet<_> =
                s.audio.borrow_mut().asked.drain(..).collect();
            s.end().await;
            let troubles = [Silence, Late, Nonsense, PanicBefore, PanicAfter];
            for (call, trouble) in asked
                .iter()
                .flat_map(|call| troubles.map(|trouble| (call, trouble)))
                // What a write answers is not read.
                .filter(|(call, trouble)| *trouble != Nonsense || !call[0].starts_with("set-"))
            {
                for passes in [1, 3] {
                    let call = call.clone();
                    all.push(Box::pin(async move {
                        let what = format!("{own} {muted}: {call:?}, {trouble:?}, {passes} times");
                        let s = Session::ready(ON_SPEAKERS).await;
                        chosen(&s, own, muted);
                        s.audio.borrow_mut().always = vec![(call, trouble)];
                        for _ in 0..passes {
                            s.service.retry_at.set(0.0);
                            s.take(Event).await;
                        }
                        s.audio.borrow_mut().always.clear();
                        s.later().await;
                        // An answer that stays useless ends the filter with no volume known to hand over.
                        let ended = trouble == Nonsense && s.level(0) == 45864;
                        assert!(
                            ended || ends.contains(&s.level(0)),
                            "{what}: {}",
                            s.level(0)
                        );
                        let mute = s.audio.borrow().sinks[0]["mute"] == json!(true);
                        assert!(ended || mute == muted, "{what}: muted {mute}");
                        assert_eq!(s.audio.borrow().default, SPEAKER, "{what}");
                        let own = s.audio.borrow_mut().sink(SINK_NAME)["volume"].clone();
                        assert_eq!(own["front-left"]["value"], json!(UNITY_VOLUME), "{what}");
                        s.end().await;
                    }));
                }
            }
        }
        all
    });
}

#[test]
fn a_filter_that_ends_never_makes_the_sound_louder_whatever_fails_once() {
    use Trouble::{Late, Nonsense, PanicAfter, PanicBefore, Silence};
    const HEADSET_NEXT: Step = Act(
        "output",
        |_| json!({"target": HEADSET, "speakers_only": false}),
    );
    // DeckyEQ was chosen in Steam, and the filter ends before the monitor saw it.
    let ways: [Ending; 4] = [
        (Some(OFF), same),
        (Some(HEADSET_NEXT), same),
        (Some(Event), headphones),
        (None, same),
    ];
    let end = async |s: &Session, step: Option<Step>| match step {
        Some(step) => drop(s.take(step).await),
        None => {
            s.service.abandon().await;
            s.until("ended", || s.service.runtime.returncode().is_some())
                .await;
        }
    };
    let volumes = [UNITY_VOLUME / 2, UNITY_VOLUME * 3 / 2]
        .into_iter()
        .flat_map(|own| [(own, false), (own, true)]);
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for ((own, muted), (step, before)) in
            volumes.flat_map(|volume| ways.map(|way| (volume, way)))
        {
            let ready = async move || {
                let s = Session::ready((&[SPEAKERS, ON], Event, before)).await;
                chosen(&s, own, muted);
                let runtime = &s.service.runtime;
                let heard = s.audio.borrow().heard(runtime);
                let mut audio = s.audio.borrow_mut();
                audio.asked.clear();
                audio.loudest = 0;
                drop(audio);
                (s, heard)
            };
            let what = format!("{own} {muted}: {step:?}");
            let (s, heard) = ready().await;
            assert_eq!(heard, if muted { 0 } else { 45864 * own / UNITY_VOLUME });
            end(&s, step).await;
            assert!(
                !muted || s.audio.borrow().sinks[0]["mute"] == json!(true),
                "{what}"
            );
            assert_eq!(s.level(0), 45864 * own / UNITY_VOLUME, "{what}");
            assert_eq!(s.audio.borrow().default, SPEAKER, "{what}");
            let loudest = s.audio.borrow().loudest;
            assert!(loudest <= heard, "{what}: {loudest}");
            assert_eq!(s.audio.borrow().heard(&s.service.runtime), heard, "{what}");
            let asked = std::mem::take(&mut s.audio.borrow_mut().asked);
            s.end().await;
            // A bug in the middle of the last stop kills the filter at once, and nothing starts it again.
            let last_stop = match step {
                Some(Event) => asked
                    .iter()
                    .position(|args| args.first().is_some_and(|a| a == "set-param")),
                Some(_) => None,
                None => Some(0),
            };
            for (call, args) in asked.into_iter().enumerate() {
                for trouble in [Silence, Late, Nonsense, PanicBefore, PanicAfter] {
                    let panics = matches!(trouble, PanicBefore | PanicAfter);
                    // What a write answers is not read, and any answer may be the name of an output.
                    let unread =
                        |arg: &String| arg.starts_with("set-") || arg == "get-default-sink";
                    let read = !args.first().is_some_and(unread);
                    if trouble == Nonsense && !read
                        || panics && last_stop.is_some_and(|stop| call >= stop)
                    {
                        continue;
                    }
                    let what = format!("{what}, {trouble:?} at {args:?}");
                    all.push(Box::pin(async move {
                        let (s, heard) = ready().await;
                        let at = s.audio.borrow().calls + call;
                        s.audio.borrow_mut().at = Some((at, trouble));
                        end(&s, step).await;
                        if step.is_some() {
                            s.later().await;
                        }
                        let after = s.audio.borrow().heard(&s.service.runtime);
                        let loudest = s.audio.borrow().loudest;
                        assert!(after <= heard, "{what}: {after} after {heard}");
                        // A bug in the middle of the end itself takes the filter along before its volume is moved.
                        assert!(panics || loudest <= heard, "{what}: {loudest}");
                        s.end().await;
                    }));
                }
            }
        }
        all
    });
}

#[test]
fn an_unload_in_the_middle_of_a_pass_or_a_change_moves_the_volume_once() {
    const MIDDLES: [Attempt; 4] = [
        (&[SPEAKERS, ON], Event, headphones),
        (&[ON], Event, same),
        (&[ON], REFRESH, same),
        (&[ON], OFF, same),
    ];
    together(async {
        let mut all: Vec<Pin<Box<dyn Future<Output = ()>>>> = vec![];
        for attempt in MIDDLES {
            for muted in [false, true] {
                for turns in 0..40 {
                    all.push(Box::pin(async move {
                        let step = attempt.1;
                        let what = format!("{step:?}, muted {muted}, after {turns} turns");
                        let s = Session::ready(attempt).await;
                        chosen(&s, UNITY_VOLUME / 2, muted);
                        s.audio.borrow_mut().loudest = 0;
                        let unload = async {
                            for _ in 0..turns {
                                tokio::task::yield_now().await;
                            }
                            s.service.abandon().await;
                        };
                        if let Event = step {
                            let this = s.service.clone();
                            let pass = tokio::task::spawn_local(async move {
                                let _guard = this.lock.lock().await;
                                let _ = this.sync(&this.data(), VERIFY_SECONDS).await;
                            });
                            *s.service.monitor.borrow_mut() = Some(pass);
                            unload.await;
                        } else {
                            tokio::join!(s.take(step), unload);
                        }
                        let runtime = &s.service.runtime;
                        s.until("ended", || {
                            !runtime.has_process() || runtime.returncode().is_some()
                        })
                        .await;
                        assert_eq!(s.level(0), 22932, "{what}");
                        let mute = s.audio.borrow().sinks[0]["mute"] == json!(true);
                        assert_eq!(mute, muted, "{what}");
                        assert_eq!(s.audio.borrow().default, SPEAKER, "{what}");
                        let loudest = s.audio.borrow().loudest;
                        assert!(
                            loudest <= if muted { 0 } else { 22932 },
                            "{what}: {loudest}"
                        );
                        s.end().await;
                    }));
                }
            }
        }
        all
    });
}

/// The tool does not answer these from now on.
fn silent<const N: usize>(s: &Session, calls: [&[&str]; N]) {
    let calls = calls.map(|call| call.iter().map(|&arg| arg.to_owned()).collect());
    s.audio.borrow_mut().always = calls.map(|call| (call, Trouble::Silence)).into();
}

/// DeckyEQ chosen at half volume, and a pass that fails right after the speakers got theirs.
async fn cut_short(s: &Session) {
    chosen(s, UNITY_VOLUME / 2, false);
    silent(s, [&["set-sink-mute", SPEAKER, "0"]]);
    s.service.owed.set(true);
    s.service.watch_once().await.unwrap_err();
    s.audio.borrow_mut().always.clear();
    assert_eq!(s.level(0), 22932);
}

#[test]
fn a_volume_chosen_after_a_failed_pass_counts() {
    local(async {
        // DeckyEQ is lowered further in Steam: that is heard.
        let s = Session::ready((&[ON], Event, same)).await;
        let speakers = s.audio.borrow().sinks[0].clone();
        cut_short(&s).await;
        chosen(&s, UNITY_VOLUME / 4, false);
        s.later().await;
        assert_eq!(s.level(0), 22932 / 4);

        // PipeWire restarted, with the speakers as they were or as they were left.
        for restored in [true, false] {
            s.audio.borrow_mut().sinks[0] = speakers.clone();
            cut_short(&s).await;
            s.audio.borrow_mut().gone = true;
            if restored {
                s.audio.borrow_mut().sinks[0] = speakers.clone();
            }
            s.later().await;
            assert_eq!(s.level(0), 22932, "{restored}");
        }

        // Steam went back to the speakers: choosing DeckyEQ at the same volume again lowers them again.
        s.audio.borrow_mut().sinks[0] = speakers.clone();
        cut_short(&s).await;
        s.audio.borrow_mut().default = SPEAKER.into();
        s.later().await;
        chosen(&s, UNITY_VOLUME / 2, false);
        s.later().await;
        assert_eq!(s.level(0), 22932 / 2);

        // So does choosing it again when only Steam could not be handed to the speakers.
        s.audio.borrow_mut().sinks[0] = speakers.clone();
        chosen(&s, UNITY_VOLUME / 2, false);
        silent(&s, [&["set-default-sink", SPEAKER]]);
        s.service.owed.set(true);
        s.service.watch_once().await.unwrap_err();
        s.audio.borrow_mut().always.clear();
        assert_eq!(s.level(0), 22932);
        chosen(&s, UNITY_VOLUME / 2, false);
        s.later().await;
        assert_eq!(s.level(0), 22932 / 2);

        // And when DeckyEQ is back at 100%, but not unmuted.
        s.audio.borrow_mut().sinks[0] = speakers.clone();
        chosen(&s, UNITY_VOLUME / 2, false);
        silent(&s, [&["set-sink-mute", SINK_NAME, "0"]]);
        s.service.owed.set(true);
        s.service.watch_once().await.unwrap_err();
        s.audio.borrow_mut().always.clear();
        assert_eq!(s.level(0), 22932);
        chosen(&s, UNITY_VOLUME / 2, false);
        s.later().await;
        assert_eq!(s.level(0), 22932 / 2);

        // The headset fails the same way after the speakers, and Steam stays on DeckyEQ: back on them, they have it.
        let headset = s.audio.borrow().sinks[1].clone();
        let output = json!({"target": HEADSET, "speakers_only": false});
        s.audio.borrow_mut().sinks[0] = speakers.clone();
        cut_short(&s).await;
        let kept: [&[&str]; 3] = [
            &["set-default-sink", SPEAKER],
            &["set-default-sink", HEADSET],
            &["set-sink-mute", HEADSET, "0"],
        ];
        silent(&s, kept);
        assert_eq!(s.ask("output", output.clone()).await["ok"], json!(false));
        assert_eq!((s.level(0), s.level(1)), (22932, 22932));
        silent(&s, [kept[1]]);
        s.later().await;
        assert_eq!((s.level(0), s.level(1)), (22932, 22932));
        assert_eq!(s.audio.borrow().default, SPEAKER);

        // Another output gets the volume of DeckyEQ too, also one that is as loud as the speakers were left.
        for (level, end) in [(45864, 22932), (22932, 11466)] {
            s.act("output", json!({"target": SPEAKER, "speakers_only": true}))
                .await;
            s.audio.borrow_mut().sinks = vec![speakers.clone(), headset.clone()];
            for channel in ["front-left", "front-right"] {
                s.audio.borrow_mut().sinks[1]["volume"][channel]["value"] = json!(level);
            }
            cut_short(&s).await;
            silent(&s, [kept[0]]);
            s.act("output", output.clone()).await;
            s.audio.borrow_mut().always.clear();
            assert_eq!((s.level(0), s.level(1)), (22932, end));
            assert_eq!(s.audio.borrow().default, HEADSET);
        }
        s.end().await;
    });
}
