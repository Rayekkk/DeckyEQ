// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Private settings on dk::fs and explicit, bounded preset file exchange inside the home folder.

use std::path::{Component, Path, PathBuf};

use dk::Error;
use dk::fs::{Content, Json, Status, WriteOptions};
use serde_json::Value;

use crate::model::{MAX_IMPORT_BYTES, State};
use crate::names::slug;

/// 64 presets and 200 game sounds stay under 1 MiB.
pub const MAX_SETTINGS_BYTES: usize = 4 * 1024 * 1024;
/// DeckyEQ 1.0-1.1: the previous good settings.
const LEGACY_BACKUP: &str = "settings.last-good.json";
/// Linux's "Not a directory".
const ENOTDIR: i32 = 20;
pub const RECOVERED: &str = "Recovered the last good settings. Check your most recent edits.";

/// Absolute, `.` and `..` resolved by name.
fn abspath(path: &Path) -> PathBuf {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Only the plugin's own folder must not be a link (links above it are the system's or the
/// user's choice); made 0700, its missing parents with the default mode.
pub fn safe_directory(path: &Path) -> Result<PathBuf, Error> {
    let path = abspath(path);
    if is_symlink(&path) {
        return Err(Error::refusal(
            "A settings or export directory is a symbolic link.",
        ));
    }
    for part in path.ancestors() {
        if part.exists() && !part.is_dir() {
            return Err(Error::refusal("A directory path points to a file."));
        }
    }
    make_dirs(&path)?;
    Ok(path)
}

fn make_dirs(path: &Path) -> Result<(), Error> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        make_dirs_default(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut, reason = "only unix sets the mode"))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        other => Ok(other?),
    }
}

fn make_dirs_default(path: &Path) -> Result<(), Error> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        make_dirs_default(parent)?;
    }
    match std::fs::create_dir(path) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        other => Ok(other?),
    }
}

/// The filter's private config, written anew for every start. Not flushed to the card: nobody reads it after a reboot,
/// and a slow card must not delay the filter when an output changes.
pub fn scratch_json(path: &Path, value: &Value) -> Result<(), Error> {
    safe_directory(path.parent().unwrap_or(Path::new("/")))?;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let text = format!("{}\n", dk::json::dumps(value, Some(2)));
    put_new(path, text.as_bytes())?;
    Ok(())
}

/// A private JSON file with no last-good copy (the 1.0 journal).
pub fn atomic_json(path: &Path, value: &Value) -> Result<(), Error> {
    safe_directory(path.parent().unwrap_or(Path::new("/")))?;
    let text = format!("{}\n", dk::json::dumps(value, Some(2)));
    let options = WriteOptions {
        mode: Some(0o600),
        no_links: Some(true),
        ..Default::default()
    };
    dk::fs::write_atomic(path, Content::Bytes(text.as_bytes()), &options)?;
    Ok(())
}

fn settings_options(validate: &dyn Fn(&Value) -> Result<(), String>) -> Json<'_> {
    Json {
        limit: MAX_SETTINGS_BYTES,
        validate: Some(validate),
        no_links: Some(true),
        ..Default::default()
    }
}

fn check(value: &Value) -> Result<(), String> {
    State::read(value)
        .map(|_| ())
        .map_err(|e| e.message().to_owned())
}

/// The settings file and its last-good copy.
#[derive(Clone)]
pub struct Store {
    pub path: PathBuf,
    backup: PathBuf,
    /// Shown in the panel until the next change made there, or until the edits it is about are saved.
    pub warning: Option<String>,
    /// Runs before (false) and after (true) every write, on its thread: a slow, full or failing card for the tests.
    #[cfg(test)]
    pub card: Option<std::sync::Arc<dyn Fn(bool) + Send + Sync>>,
}

impl Store {
    pub fn new(directory: &Path) -> Result<Self, Error> {
        let directory = safe_directory(directory)?;
        let path = directory.join("settings.json");
        let mut backup = path.clone().into_os_string();
        backup.push(dk::fs::LAST_GOOD);
        let backup = PathBuf::from(backup);
        let legacy = directory.join(LEGACY_BACKUP);
        if legacy.is_file() && !is_symlink(&legacy) && std::fs::symlink_metadata(&backup).is_err() {
            // One save behind, so a recovery from it still asks the user to check their latest edits.
            let _ = std::fs::rename(&legacy, &backup);
        }
        Ok(Self {
            path,
            backup,
            warning: None,
            #[cfg(test)]
            card: None,
        })
    }

    pub fn load(&mut self) -> Result<State, Error> {
        let loaded = match dk::fs::load_json(&self.path, Value::Null, &settings_options(&check)) {
            Ok(loaded) => loaded,
            Err(e) if e.is_os() => {
                // E.g. no permission: start from the last good copy without writing anything, as 1.1 did.
                let unreadable =
                    || Error::refusal("Settings could not be read. Existing files were preserved.");
                let saved = dk::fs::read_bytes(&self.backup, MAX_SETTINGS_BYTES, Some(true))
                    .and_then(|data| dk::json::parse(&data, Some(&check)))
                    .map_err(|_| unreadable())?;
                self.warning = Some(RECOVERED.into());
                return State::read(&saved);
            }
            Err(e) => return Err(e),
        };
        match loaded.status {
            Status::Missing => Ok(State::default()),
            Status::Lost => Err(Error::refusal(
                "Settings could not be read. Existing files were preserved; restore a valid backup before editing.",
            )),
            status => {
                if status == Status::Recovered {
                    self.warning = Some(RECOVERED.into());
                }
                // As validated: settings from 1.0 come back in the current format.
                State::read(&loaded.value)
            }
        }
    }

    pub fn save(&self, state: &State) -> Result<(), Error> {
        #[cfg(test)]
        self.card.iter().for_each(|card| card(false));
        // The file, then its last-good copy; a failed write never changes live state. No path in the message.
        let written = dk::fs::write_json(&self.path, &state.portable(), &settings_options(&check));
        #[cfg(test)]
        self.card.iter().for_each(|card| card(true));
        written
            .map(|_| ())
            .map_err(|_| Error::refusal("Settings could not be saved. Check free space."))
    }
}

/// Where SteamOS mounts microSD cards and USB drives.
const REMOVABLE: &str = "/run/media";
const OUTSIDE: &str = "Choose a place in your home folder, or on a microSD card or USB drive.";

/// Preset files the user imports and exports, inside the home folder or on a card or drive.
#[derive(Clone)]
pub struct PresetFiles {
    pub home: PathBuf,
    pub default_directory: PathBuf,
    removable: PathBuf,
}

/// Every link followed, also when the file itself does not exist.
fn resolve(path: &Path) -> PathBuf {
    dk::fs::realpath(&abspath(path))
}

/// The path and every folder above it as written, `..` kept: each may be a link.
fn lexical_chain(raw: &str) -> Vec<PathBuf> {
    let parts: Vec<&str> = raw
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    let mut chain = vec![];
    for n in (0..=parts.len()).rev() {
        chain.push(PathBuf::from(format!("/{}", parts[..n].join("/"))));
    }
    chain
}

impl PresetFiles {
    pub fn new(home: &Path) -> Self {
        let home = resolve(home);
        let default_directory = home.join("Documents").join("DeckyEQ");
        Self {
            home,
            default_directory,
            removable: PathBuf::from(REMOVABLE),
        }
    }

    fn allowed(&self, raw: &str) -> Result<PathBuf, Error> {
        if raw.is_empty() || raw.chars().count() > 4096 {
            return Err(Error::refusal("Choose a path in your home directory."));
        }
        if !raw.starts_with('/') {
            return Err(Error::refusal("An absolute file path is required."));
        }
        if raw.contains('\0') {
            return Err(Error::refusal(OUTSIDE));
        }
        let inside = |p: &Path| p.starts_with(&self.home) || p.starts_with(&self.removable);
        let candidate = resolve(Path::new(raw));
        if !inside(&candidate) {
            return Err(Error::refusal(OUTSIDE));
        }
        for part in lexical_chain(raw) {
            // Links inside these folders are refused; links above them (such as /home itself) are not.
            if is_symlink(&part) && part.parent().is_some_and(|p| inside(&resolve(p))) {
                return Err(Error::refusal(
                    "Symbolic link paths are not supported for preset exchange.",
                ));
            }
        }
        Ok(candidate)
    }

    /// The text of a preset file. Short messages without the path, which names the user.
    pub fn read(&self, path: &str) -> Result<String, Error> {
        let path = self.allowed(path)?;
        if !is_json(&path) {
            return Err(Error::refusal("Choose a .json preset file."));
        }
        let raw = dk::fs::read_bytes(&path, MAX_IMPORT_BYTES, Some(true)).map_err(|e| {
            match e.errno() {
                Some(dk::ENOENT | ENOTDIR) => {
                    Error::refusal("That file is no longer there. Choose another one.")
                }
                _ if e.name() == dk::fs::UNSAFE_PATH => {
                    Error::refusal("Choose a regular preset file.")
                }
                _ if e.is_os() => Error::refusal("That file cannot be read. Choose another one."),
                _ => Error::refusal(format!(
                    "Preset files must be no larger than {} KiB.",
                    MAX_IMPORT_BYTES / 1024
                )),
            }
        })?;
        let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw);
        String::from_utf8(raw.to_vec())
            .map_err(|_| Error::refusal("Preset files must use UTF-8 text."))
    }

    /// Writes a new file (never replacing one) in `directory`, or in the usual folder; its path.
    pub fn write(
        &self,
        document: &Value,
        title: &str,
        directory: Option<&str>,
    ) -> Result<String, Error> {
        let usual = self.default_directory.to_string_lossy();
        let folder = self.allowed(directory.filter(|d| !d.is_empty()).unwrap_or(&usual))?;
        let slug = slug(title);
        let payload = format!("{}\n", dk::json::dumps(document, Some(2)));
        let cannot = || Error::refusal("Cannot save there. Choose another folder.");
        safe_directory(&folder).map_err(|e| if e.is_os() { cannot() } else { e })?;
        for index in 1..=1000 {
            let name = if index == 1 {
                format!("{slug}.json")
            } else {
                format!("{slug}-{index}.json")
            };
            let path = folder.join(name);
            match create_new(&path, payload.as_bytes()) {
                Ok(()) => return Ok(path.to_string_lossy().into_owned()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(cannot()),
            }
        }
        Err(Error::refusal(
            "Too many exports with this name. Choose another folder.",
        ))
    }
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

/// O_EXCL and O_NOFOLLOW, 0600: an export never replaces a file; written and synced, removed when that fails.
fn create_new(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let synced = put_new(path, data)?.sync_all();
    if synced.is_err() {
        let _ = std::fs::remove_file(path);
    }
    synced
}

/// A new private file with `data`; nothing is left of one that could not be written whole.
fn put_new(path: &Path, data: &[u8]) -> std::io::Result<std::fs::File> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(nix::libc::O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    if let Err(e) = file.write_all(data) {
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Band, EqSettings, FilterKind, Game, Sound};

    /// In a process of its own, whose files cannot grow past a block.
    #[cfg(unix)]
    #[test]
    fn an_export_that_does_not_fit_leaves_no_file() {
        const SMALL: &str = "DECKYEQ_TEST_SMALL_DISK";
        if std::env::var_os(SMALL).is_none() {
            let run = std::process::Command::new("sh")
                .args(["-c", "trap '' XFSZ; ulimit -f 1; exec \"$0\" \"$@\""])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "storage::tests::an_export_that_does_not_fit_leaves_no_file",
                ])
                .env(SMALL, "1")
                .env("LLVM_PROFILE_FILE", "/dev/null") // A coverage profile would not fit either.
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}");
            return;
        }
        let dir = crate::tests::Scratch::new();
        let write = |size: usize| create_new(&dir.path().join("p.json"), &vec![b'x'; size]);
        assert!(write(4096).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        write(100).unwrap();
    }

    #[test]
    fn the_filter_config_is_replaced_and_stays_private() {
        let dir = crate::tests::Scratch::new();
        let path = dir.path().join("runtime").join("deckyeq.conf");
        for n in [1, 2] {
            scratch_json(&path, &serde_json::json!({"n": n})).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert_eq!(text, format!("{{\n  \"n\": {n}\n}}\n"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            // A link in its place is replaced, never written through.
            let other = dir.path().join("other");
            std::fs::write(&other, "mine").unwrap();
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            scratch_json(&path, &serde_json::json!({})).unwrap();
            assert_eq!(std::fs::read_to_string(&other).unwrap(), "mine");
        }
    }

    #[test]
    fn folders_made_by_many_at_once_are_no_error_but_a_missing_one_is() {
        let dir = crate::tests::Scratch::new();
        for round in 0..50 {
            let folder = dir.path().join(format!("{round}/a/b/c"));
            let together = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        together.wait();
                        safe_directory(&folder).unwrap();
                    });
                }
            });
            assert!(folder.is_dir());
        }
        assert!(safe_directory(&dir.path().join("x".repeat(300))).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_becomes_private_and_is_never_written_through_a_link() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = crate::tests::Scratch::new();
        let (path, link) = (dir.path().join("file"), dir.path().join("link"));
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o644)).unwrap();
        symlink(&path, &link).unwrap();
        assert!(atomic_json(&link, &serde_json::json!({})).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        atomic_json(&path, &serde_json::json!({})).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}\n");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    fn settings(dir: &Path) -> Store {
        Store::new(&dir.join("settings")).unwrap()
    }

    #[test]
    fn broken_settings_come_back_from_the_last_good_copy_or_are_left_alone() {
        let dir = crate::tests::Scratch::new();
        let mut state = State::default();
        state.sound.working.bass = 3.0;
        settings(dir.path()).save(&state).unwrap();
        let mut store = settings(dir.path());
        assert_eq!(
            (store.load().unwrap(), store.warning),
            (state.clone(), None)
        );
        for broken in ["", "{", "\0\0\0\0", r#"{"version": 99}"#] {
            std::fs::write(settings(dir.path()).path, broken).unwrap();
            let mut store = settings(dir.path());
            assert_eq!(store.load().unwrap(), state, "{broken:?}");
            assert_eq!(store.warning.as_deref(), Some(RECOVERED));
            store.save(&state).unwrap();
        }
        // Neither can be read: refused, never replaced by defaults.
        let store = settings(dir.path());
        std::fs::write(&store.path, "{").unwrap();
        std::fs::write(&store.backup, "[").unwrap();
        let e = settings(dir.path()).load().unwrap_err();
        assert!(e.message().contains("Existing files were preserved"), "{e}");
        let kept: Vec<_> = std::fs::read_dir(dir.path().join("settings"))
            .unwrap()
            .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap())
            .collect();
        assert!(kept.iter().any(|t| t == "{"), "{kept:?}");
        assert!(kept.iter().any(|t| t == "["), "{kept:?}");
    }

    /// Written by the releases themselves; 1.1.1 writes the very file of 1.2.0, 1.1.0 only other spaces.
    const RELEASES: [&str; 2] = [
        include_str!("../../tests/fixtures/settings-1.0.json"),
        include_str!("../../tests/fixtures/settings-1.2.json"),
    ];

    /// `text` as the settings file, read, changed by `change` and written: the file it became.
    fn rewritten(text: &str, change: fn(&mut State)) -> Value {
        let dir = crate::tests::Scratch::new();
        let mut store = settings(dir.path());
        std::fs::write(&store.path, text).unwrap();
        let mut state = store.load().unwrap();
        assert_eq!(store.warning, None);
        change(&mut state);
        store.save(&state).unwrap();
        serde_json::from_slice(&std::fs::read(&store.path).unwrap()).unwrap()
    }

    #[test]
    fn the_settings_of_every_release_are_read_and_written_back_whole() {
        for text in RELEASES {
            let before: Value = serde_json::from_str(text).unwrap();
            assert_eq!(rewritten(text, |_| {}), before);
            let mut changed = before.clone();
            changed["working"]["bass"] = 2.5.into();
            assert_eq!(rewritten(text, |s| s.sound.working.bass = 2.5), changed);
        }
        // What only later releases have.
        let state = State::read(&serde_json::from_str(RELEASES[1]).unwrap()).unwrap();
        assert_eq!((state.boost, state.scope.as_str()), (6.5, "1145360"));
        assert_eq!((state.games.len(), state.presets.len()), (2, 2));
        assert_eq!(state.outside.unwrap().working.width, 1.3);
        assert!(!state.presets[1].eq.limiter);
    }

    #[test]
    fn hand_written_settings_keep_what_this_version_does_not_know() {
        let mut file: Value = serde_json::from_str(RELEASES[1]).unwrap();
        for owner in ["", "/presets/0", "/games/730"] {
            let map = file.pointer_mut(owner).unwrap().as_object_mut().unwrap();
            map.insert("note".into(), serde_json::json!({"by": ["hand", 1, null]}));
        }
        let whole = file.clone();
        assert_eq!(rewritten(&file.to_string(), |_| {}), whole);
        // Whole numbers are numbers, and a byte order mark or other spaces do not matter.
        file["boost"] = 6.into();
        file["working"]["bands"][0]["gain"] = 3.into();
        file["working"]["width"] = 1.into();
        let written = rewritten(&format!("\u{feff}\n{file:#}"), |_| {});
        assert_eq!(written["boost"], 6.0);
        assert_eq!(written["working"]["bands"][0]["gain"], 3.0);
        assert_eq!(written["working"].get("width"), None); // the usual width is left out, for 1.0
        assert_eq!(written["note"], whole["note"]);
    }

    #[test]
    fn settings_that_cannot_be_read_come_from_the_last_good_copy_and_stay() {
        let dir = crate::tests::Scratch::new();
        let mut state = State::default();
        state.sound.working.bass = 3.0;
        let mut store = settings(dir.path());
        store.save(&state).unwrap();
        // A folder in its place: an error of the system, not damaged content.
        std::fs::remove_file(&store.path).unwrap();
        std::fs::create_dir(&store.path).unwrap();
        assert_eq!(store.load().unwrap(), state);
        assert_eq!(store.warning.as_deref(), Some(RECOVERED));
        assert!(store.path.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn linked_settings_are_neither_read_nor_written() {
        let dir = crate::tests::Scratch::new();
        let mut store = settings(dir.path());
        store.save(&State::default()).unwrap();
        std::fs::remove_file(&store.backup).unwrap();
        let other = dir.path().join("other");
        std::fs::rename(&store.path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &store.path).unwrap();
        assert!(store.load().is_err());
        let mut state = State::default();
        state.sound.working.bass = 3.0;
        let before = std::fs::read_to_string(&other).unwrap();
        assert!(store.save(&state).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), before);
    }

    #[test]
    fn the_largest_library_is_still_readable() {
        let dir = crate::tests::Scratch::new();
        let mut state = State::default();
        let mut eq = EqSettings::flat();
        eq.bands.fill(Band {
            kind: FilterKind::Highshelf,
            frequency: 12345.678,
            gain: -11.123,
            q: 0.234,
        });
        let name = "😀".repeat(60);
        for _ in 0..crate::model::MAX_PRESETS {
            state.create_preset("n", eq.clone()).unwrap();
        }
        for i in 0..crate::model::MAX_GAMES {
            let sound = Sound {
                selected: "flat".into(),
                working: eq.clone(),
            };
            let game = Game::new(format!("{i:020}"), name.clone(), sound);
            state.games.push(game);
        }
        settings(dir.path()).save(&state).unwrap();
        assert_eq!(settings(dir.path()).load().unwrap(), state);
    }

    #[cfg(unix)]
    #[test]
    fn preset_files_stay_inside_the_home_folder() {
        use serde_json::json;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = crate::tests::Scratch::new();
        let root = dk::fs::realpath(dir.path());
        std::fs::create_dir_all(root.join("home/sub")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        // Links above the home folder are the system's: /home itself may be one.
        symlink(root.join("home"), root.join("link")).unwrap();
        let mut files = PresetFiles::new(&root.join("link"));
        assert_eq!(files.removable, Path::new("/run/media"));
        files.removable = root.join("media");
        let path = |p: &str| root.join(p).to_str().unwrap().to_owned();
        let read = |p: &str| files.read(p).map_err(|e| e.message().to_owned());
        let refused = |p: &str, text: &str| assert_eq!(read(p), Err(text.into()), "{p}");

        let good = path("home/sub/good.json");
        std::fs::write(&good, "\u{feff}{}").unwrap();
        assert_eq!(read(&good).unwrap(), "{}");
        assert_eq!(read(&path("link/sub/good.json")).unwrap(), "{}");

        std::fs::write(root.join("other/x.json"), "{}").unwrap();
        let outside = "Choose a place in your home folder, or on a microSD card or USB drive.";
        refused(&path("other/x.json"), outside);
        refused(&path("home/../other/x.json"), outside);
        refused("/etc/passwd", outside);
        refused("home/x.json", "An absolute file path is required.");
        let invalid = "Choose a path in your home directory.";
        refused("", invalid);
        // As long as a path may be, and one longer.
        refused(&"x".repeat(4096), "An absolute file path is required.");
        refused(&"x".repeat(4097), invalid);
        refused(
            &path(&format!("home/sub{}/good.json", "/.".repeat(2048))),
            invalid,
        );
        symlink(root.join("other"), root.join("home/out")).unwrap();
        refused(&path("home/out/x.json"), outside);
        symlink(root.join("home/sub"), root.join("home/in")).unwrap();
        let linked = "Symbolic link paths are not supported for preset exchange.";
        refused(&path("home/in/good.json"), linked);

        // A microSD card or USB drive: the same checks, and not its neighbours.
        std::fs::create_dir_all(root.join("media/deck/CARD")).unwrap();
        std::fs::create_dir(root.join("media2")).unwrap();
        let card = files.write(&json!({}), "Warm", Some(&path("media/deck/CARD")));
        assert_eq!(read(&card.unwrap()).unwrap(), "{}\n");
        refused(&path("media/deck/CARD/../../../other/x.json"), outside);
        refused(&path("media2/x.json"), outside);
        symlink(root.join("other"), root.join("media/deck/CARD/out")).unwrap();
        refused(&path("media/deck/CARD/out/x.json"), outside);
        symlink(root.join("media/deck/CARD"), root.join("media/link")).unwrap();
        refused(&path("media/link/Warm.json"), linked);
        symlink(root.join("media/deck/CARD"), root.join("home/card")).unwrap();
        refused(&path("home/card/Warm.json"), linked);

        refused(
            &path("home/none.json"),
            "That file is no longer there. Choose another one.",
        );
        refused(
            &path(&format!("home/{}.json", "x".repeat(300))),
            "That file cannot be read. Choose another one.",
        );
        refused(&path("home/sub"), "Choose a .json preset file.");
        std::fs::create_dir(root.join("home/dir.json")).unwrap();
        refused(&path("home/dir.json"), "Choose a regular preset file.");
        nix::unistd::mkfifo(
            &root.join("home/fifo.json"),
            nix::sys::stat::Mode::from_bits_truncate(0o600),
        )
        .unwrap();
        refused(&path("home/fifo.json"), "Choose a regular preset file."); // and no wait for a writer
        std::fs::write(root.join("home/bytes.json"), b"\xff\xfe").unwrap();
        refused(
            &path("home/bytes.json"),
            "Preset files must use UTF-8 text.",
        );
        std::fs::write(root.join("home/big.json"), vec![b' '; MAX_IMPORT_BYTES + 1]).unwrap();
        refused(
            &path("home/big.json"),
            "Preset files must be no larger than 256 KiB.",
        );

        // An export never replaces a file and is private.
        let write = |d: &str| files.write(&json!({}), "Warm", Some(d));
        let first = write(&path("home/sub")).unwrap();
        std::fs::write(&first, "mine").unwrap();
        let second = write(&path("home/sub")).unwrap();
        assert!(second.ends_with("/Warm-2.json"), "{second}");
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "mine");
        let mode = std::fs::metadata(&second).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(write(&path("other")).is_err());
        assert!(write(&path("home/out")).is_err());
        assert_eq!(std::fs::read_dir(root.join("other")).unwrap().count(), 1);
        let default = files.write(&json!({}), "Warm", None).unwrap();
        assert!(
            default.ends_with("/home/Documents/DeckyEQ/Warm.json"),
            "{default}"
        );
        // Nobody can make a file in /proc, not even root.
        let proc = PresetFiles::new(Path::new("/proc"));
        let e = proc.write(&json!({}), "Warm", Some("/proc"));
        assert_eq!(
            e.unwrap_err().message(),
            "Cannot save there. Choose another folder."
        );
    }

    #[test]
    fn preset_files_are_known_by_their_extension_and_paths_taken_apart_as_written() {
        assert!(is_json(Path::new("/a/b.JSON")));
        for other in ["/a/.json", "/a/b.", "/a/json", "/a/b.json.txt"] {
            assert!(!is_json(Path::new(other)), "{other}");
        }
        assert_eq!(
            lexical_chain("/home/deck/../x"),
            [
                "/home/deck/../x",
                "/home/deck/..",
                "/home/deck",
                "/home",
                "/"
            ]
            .map(PathBuf::from)
        );
    }
}
