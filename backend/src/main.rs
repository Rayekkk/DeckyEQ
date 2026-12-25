// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! DeckyEQ - a live equalizer for handheld speakers: a PipeWire filter in front of the chosen output, with its own
//! limiter and stereo width in the native stage (`native/deckyeq_dsp.c`).
//!
//! Every RPC answers `{ok, error?, state?, ...}` (DeckyKit D2): `state` is the service's snapshot. The sound, the files
//! and the answers are those of DeckyEQ 1.x (Python), so settings, presets and the panel carry over; what differs is in
//! tests/diff/README.md.

mod failure;
mod graph;
mod model;
mod names;
mod plugin;
mod runtime;
mod service;
mod storage;

use std::path::PathBuf;
use std::rc::Rc;

use dk::json;
use dk::plugin::Plugin;
use dk::rpc::{Boundary, TypedMethods, on};

use crate::plugin::Eq;

fn plugin(eq: Rc<Eq>) -> Plugin {
    // A call waits for the start itself: Eq::wait, whose refusal tells the panel to ask again soon.
    let rpc = Boundary::new(None);
    let (start, unload) = (eq.clone(), eq.clone());
    Plugin::new()
        .rpc(&rpc, "get_status", &[], &[], on(&eq, Eq::get_status))
        .rpc(
            &rpc,
            "perform",
            &["action", "payload", "revision"],
            &[],
            on(&eq, Eq::perform),
        )
        .rpc(
            &rpc,
            "set_game",
            &["appid", "name"],
            &[],
            on(&eq, Eq::set_game),
        )
        .rpc(
            &rpc,
            "updates_check",
            &[],
            &[("channel", json!("stable"))],
            on(&eq, Eq::updates_check),
        )
        .rpc(
            &rpc,
            "updates_download",
            &["expected_version"],
            &[("channel", json!("stable"))],
            on(&eq, Eq::updates_download),
        )
        .on_main(move || async move { start.start().await })
        .on_unload(move || async move { unload.unload().await })
        // The loader runs this on every update too: end the audio like the unload; settings and presets stay.
        .on_uninstall(move || async move { eq.unload().await })
}

fn main() {
    dk::plugin::relay_if_asked(); // first: under Decky Loader main runs twice
    let plugin_dir = dk::plugin::plugin_dir().unwrap_or_default();
    let home = dk::user_home().unwrap_or_else(|_| PathBuf::from("/"));
    let eq = Eq::new(
        plugin_dir,
        home,
        dk::plugin::settings_dir().unwrap_or_default(),
    );
    plugin(Rc::new(eq)).run()
}

#[cfg(test)]
mod tests;
