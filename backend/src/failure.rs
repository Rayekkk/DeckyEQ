// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! The failures of the audio session that DeckyEQ handles apart from others. Their texts are written for users, like
//! every refusal's.

use dk::Error;

/// A system audio tool could not be run or did not answer: the sound itself is unknown, not wrong.
pub const NO_ANSWER: &str = "NoAnswer";
/// Our filter's node vanished (e.g. PipeWire restarted) while its process lives: start it again.
pub const NODE_GONE: &str = "NodeGone";
/// The output left (unplugged, or off its speaker port) while the filter started: wait for it, no error.
pub const OUTPUT_GONE: &str = "OutputGone";

pub fn no_answer(message: impl Into<String>) -> Error {
    Error::new(NO_ANSWER, message).into_refusal()
}

pub fn node_gone(message: impl Into<String>) -> Error {
    Error::new(NODE_GONE, message).into_refusal()
}

pub fn output_gone(message: impl Into<String>) -> Error {
    Error::new(OUTPUT_GONE, message).into_refusal()
}

pub fn is(e: &Error, name: &str) -> bool {
    e.name() == name
}

/// What the panel shows for `e`: the text of an unexpected error may name a path, so only the log has it.
pub fn shown(e: &Error) -> String {
    match e.is_refusal() || e.is_os() {
        true => e.shown(),
        false => dk::rpc::UNEXPECTED.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_errors_written_for_users_are_shown_as_they_are() {
        for own in [
            Error::refusal("Try again."),
            no_answer("Try again."),
            node_gone("Try again."),
            output_gone("Try again."),
        ] {
            assert!(own.is_refusal(), "{own}");
            assert_eq!(shown(&own), "Try again.");
        }
        let denied = Error::os(Some(13), "/home/deck/private");
        assert_eq!(shown(&denied), "Permission denied");
        for bug in [
            dk::panicked(),
            Error::other("/home/deck/private"),
            dk::json::damaged("/home/deck/private"),
        ] {
            assert_eq!(shown(&bug), dk::rpc::UNEXPECTED, "{bug}");
        }
    }
}
