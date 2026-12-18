// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Private settings on dk::fs and explicit, bounded preset file exchange inside the home folder (DeckyEQ 1.x
//! `deckyeq/storage.py`).

use std::path::{Component, Path, PathBuf};

use dk::Error;
use dk::fs::{Content, Json, Status, WriteOptions};
use serde_json::Value;

use crate::model::{MAX_IMPORT_BYTES, eq_error, initial_state, portable_state, validate_state};
use crate::py;

/// 64 presets and 200 game sounds stay under 1 MiB.
pub const MAX_SETTINGS_BYTES: usize = 4 * 1024 * 1024;
/// DeckyEQ 1.0-1.1: the previous good settings.
const LEGACY_BACKUP: &str = "settings.last-good.json";
const RECOVERED: &str = "Recovered the last good settings. Check your most recent edits.";

/// `os.path.abspath(path)`: absolute, `.` and `..` resolved by name.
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

/// `safe_directory(path)`: only the plugin's own folder must not be a link (links above it are the system's or the
/// user's choice); made 0700, its missing parents with the default mode, as `Path.mkdir(parents=True)` does.
pub fn safe_directory(path: &Path) -> Result<PathBuf, Error> {
    let path = abspath(path);
    if is_symlink(&path) {
        return Err(eq_error(
            "A settings or export directory is a symbolic link.",
        ));
    }
    for part in path.ancestors() {
        if part.exists() && !part.is_dir() {
            return Err(eq_error("A directory path points to a file."));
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
    #[cfg_attr(not(unix), allow(unused_mut))]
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

/// `atomic_json(path, value)`: a private JSON file with no last-good copy (the 1.0 journal).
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
    validate_state(value)
        .map(|_| ())
        .map_err(|e| e.message().to_owned())
}

/// The settings file and its last-good copy.
#[derive(Clone)]
pub struct Store {
    pub path: PathBuf,
    backup: PathBuf,
    /// Shown in the panel until the next save.
    pub warning: Option<String>,
    /// Runs at the start of every save, on its thread: a slow card for the tests.
    #[cfg(test)]
    pub slow: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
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
            slow: None,
        })
    }

    pub fn load(&mut self) -> Result<Value, Error> {
        let loaded = match dk::fs::load_json(&self.path, Value::Null, &settings_options(&check)) {
            Ok(loaded) => loaded,
            Err(e) if e.is_os() => {
                // E.g. no permission: start from the last good copy without writing anything, as 1.1 did.
                let unreadable =
                    || eq_error("Settings could not be read. Existing files were preserved.");
                let saved = dk::fs::read_bytes(&self.backup, MAX_SETTINGS_BYTES, Some(true))
                    .and_then(|data| dk::json::parse(&data, Some(&check)))
                    .map_err(|_| unreadable())?;
                self.warning = Some(RECOVERED.into());
                return validate_state(&saved);
            }
            Err(e) => return Err(e),
        };
        match loaded.status {
            Status::Missing => Ok(initial_state()),
            Status::Lost => Err(eq_error(
                "Settings could not be read. Existing files were preserved; restore a valid backup before editing.",
            )),
            status => {
                if status == Status::Recovered {
                    self.warning = Some(RECOVERED.into());
                }
                // As validated: settings from 1.0 come back in the current format.
                validate_state(&loaded.value)
            }
        }
    }

    pub fn save(&self, state: &Value) -> Result<(), Error> {
        #[cfg(test)]
        if let Some(slow) = &self.slow {
            slow();
        }
        let state = validate_state(state)?;
        // The file, then its last-good copy; a failed write never changes live state. No path in the message.
        dk::fs::write_json(
            &self.path,
            &portable_state(&state),
            &settings_options(&check),
        )
        .map(|_| ())
        .map_err(|_| eq_error("Settings could not be saved. Check free space."))
    }
}

/// Preset files the user imports and exports, inside the home folder.
#[derive(Clone)]
pub struct PresetFiles {
    pub home: PathBuf,
    pub default_directory: PathBuf,
}

/// `Path(path).resolve()` (not strict): every link followed.
fn resolve(path: &Path) -> PathBuf {
    dk::fs::realpath(&abspath(path))
}

/// `PurePath.relative_to`: whether `path` is `base` or below it, component by component.
fn below(path: &Path, base: &Path) -> bool {
    path.starts_with(base)
}

/// `PurePosixPath(path).parents` with the path itself first (`..` kept, as pathlib keeps it).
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
        }
    }

    fn inside_home(&self, path: Option<&Value>) -> Result<PathBuf, Error> {
        let raw = match path {
            Some(Value::String(p)) if !p.is_empty() && p.chars().count() <= 4096 => p,
            _ => return Err(eq_error("Choose a path in your home directory.")),
        };
        if !raw.starts_with('/') {
            return Err(eq_error("An absolute file path is required."));
        }
        if raw.contains('\0') {
            // resolve() raises ValueError on a null byte, which 1.2.0 answers as a path outside home.
            return Err(eq_error("Choose a path inside your home directory."));
        }
        let candidate = resolve(Path::new(raw));
        if !below(&candidate, &self.home) {
            return Err(eq_error("Choose a path inside your home directory."));
        }
        for part in lexical_chain(raw) {
            // Links inside the home folder are refused; links above it (such as /home itself) are not.
            if is_symlink(&part)
                && part
                    .parent()
                    .is_some_and(|p| below(&resolve(p), &self.home))
            {
                return Err(eq_error(
                    "Symbolic link paths are not supported for preset exchange.",
                ));
            }
        }
        Ok(candidate)
    }

    /// `read(path)`: the text of a preset file. Short messages without the path, which names the user.
    pub fn read(&self, path: Option<&Value>) -> Result<String, Error> {
        let path = self.inside_home(path)?;
        let suffix = suffix(&path);
        if suffix.to_lowercase() != ".json" {
            return Err(eq_error("Choose a .json preset file."));
        }
        let raw = dk::fs::read_bytes(&path, MAX_IMPORT_BYTES, Some(true)).map_err(|e| {
            match e.name() {
                "FileNotFoundError" | "NotADirectoryError" => {
                    eq_error("That file is no longer there. Choose another one.")
                }
                dk::fs::UNSAFE_PATH => eq_error("Choose a regular preset file."),
                _ if e.is_os() => eq_error("That file cannot be read. Choose another one."),
                _ => eq_error(format!(
                    "Preset files must be no larger than {} KiB.",
                    MAX_IMPORT_BYTES / 1024
                )),
            }
        })?;
        let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw);
        String::from_utf8(raw.to_vec()).map_err(|_| eq_error("Preset files must use UTF-8 text."))
    }

    /// `write(document, title, directory)`: a new file (never replacing one) in the folder, its path.
    pub fn write(
        &self,
        document: &Value,
        title: &str,
        directory: Option<&Value>,
    ) -> Result<String, Error> {
        let fallback = Value::String(self.default_directory.to_string_lossy().into_owned());
        let directory = directory.filter(|d| py::truthy(d)).unwrap_or(&fallback);
        let folder = self.inside_home(Some(directory))?;
        let slug = slug(title);
        let payload = format!("{}\n", dk::json::dumps(document, Some(2)));
        let cannot = || eq_error("Cannot save there. Choose another folder.");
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
        Err(eq_error(
            "Too many exports with this name. Choose another folder.",
        ))
    }
}

/// `Path.suffix` (Python 3.14): from the last dot of the name, unless the name starts with its only dot.
fn suffix(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.rfind('.') {
        Some(0) | None => String::new(),
        Some(i) => name[i..].to_owned(),
    }
}

/// A file name from a preset name: letters, digits, emoji and other safe characters kept; each run of spaces and
/// characters unsafe in file names (Linux, FAT, NTFS: / \ : * ? " < > |, control and format characters) becomes one
/// `-`; private-use and unassigned characters dropped; no leading dot or `-`; cut to 60 characters between two
/// characters as drawn (never inside an emoji or a letter with its marks), else "preset". 1.2.0 kept only A-Z, a-z,
/// 0-9, _ and -. 60 characters are at most 240 bytes, so the longest name ("-1000.json" added) stays under the
/// 255-byte limit. Not normalised to NFC: Steam's keyboard already writes NFC, and Linux keeps the bytes as given.
fn slug(title: &str) -> String {
    // ZWJ joins emoji (👨‍👩‍👧); other format characters (bidi overrides) could disguise the name.
    let unsafe_char = |c: char| {
        "/\\:*?\"<>|".contains(c) || py::is_space(c) || (py::control_or_format(c) && c != ZWJ)
    };
    let mut out: Vec<char> = vec![];
    let mut run = false;
    for c in title.chars() {
        if !unsafe_char(c) {
            if c == ZWJ || !py::hides(c) {
                out.push(c);
                run = false;
            }
        } else if !run {
            out.push('-');
            run = true;
        }
    }
    // a joiner or mark left without the characters it joins would draw as nothing (`/‍/` gave `‍.json`)
    loop {
        let start = out
            .iter()
            .position(|c| !['-', '.'].contains(c))
            .unwrap_or(out.len());
        out.drain(..start);
        while out.last() == Some(&'-') {
            out.pop();
        }
        let kept = attached(&out);
        if kept.len() == out.len() {
            break;
        }
        out = kept;
    }
    let end = cut(&out, 60);
    let slug: String = out[..end].iter().collect();
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "preset".into()
    } else {
        slug.into()
    }
}

const ZWJ: char = '\u{200d}';

/// A character drawn on its own: not our `-`, a joiner or a mark.
fn base(c: char) -> bool {
    c != '-' && c != ZWJ && !py::mark(c)
}

/// The characters with each mark (variation selectors too) kept only after the character it belongs to, and each
/// ZWJ only between two such characters.
fn attached(chars: &[char]) -> Vec<char> {
    let mut out: Vec<char> = vec![];
    for (i, &c) in chars.iter().enumerate() {
        let after = out.last().is_some_and(|&p| base(p) || py::mark(p));
        let keep = match c {
            ZWJ => after && chars.get(i + 1).is_some_and(|&n| base(n)),
            c if py::mark(c) => after,
            _ => true,
        };
        if keep {
            out.push(c);
        }
    }
    out
}

/// The longest cut of at most n characters that does not split a character as drawn: a letter with its marks, an
/// emoji with its variation selector, skin tone or ZWJ sequence, or a flag's pair of regional indicators.
/// shortcut: Hangul jamo sequences and emoji tag sequences are not kept together, when names in those need it.
fn cut(chars: &[char], n: usize) -> usize {
    let regional = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    let joins = |c: char| c == ZWJ || py::mark(c) || ('\u{1f3fb}'..='\u{1f3ff}').contains(&c);
    let boundary = |k: usize| {
        let (a, b) = (chars[k - 1], chars[k]);
        if joins(b) || a == ZWJ {
            return false;
        }
        if regional(a) && regional(b) {
            let run = chars[..k]
                .iter()
                .rev()
                .take_while(|&&c| regional(c))
                .count();
            return run % 2 == 0;
        }
        true
    };
    if chars.len() <= n {
        return chars.len();
    }
    (1..=n).rev().find(|&k| boundary(k)).unwrap_or(0)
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

    #[test]
    fn the_filter_config_is_replaced_and_stays_private() {
        let dir = crate::py::Scratch::new();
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
        let dir = crate::py::Scratch::new();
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
        let dir = crate::py::Scratch::new();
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
        let dir = crate::py::Scratch::new();
        let mut state = initial_state();
        state["working"]["bass"] = serde_json::json!(3.0);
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

    #[test]
    fn settings_that_cannot_be_read_come_from_the_last_good_copy_and_stay() {
        let dir = crate::py::Scratch::new();
        let mut state = initial_state();
        state["working"]["bass"] = serde_json::json!(3.0);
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
        let dir = crate::py::Scratch::new();
        let mut store = settings(dir.path());
        store.save(&initial_state()).unwrap();
        std::fs::remove_file(&store.backup).unwrap();
        let other = dir.path().join("other");
        std::fs::rename(&store.path, &other).unwrap();
        std::os::unix::fs::symlink(&other, &store.path).unwrap();
        assert!(store.load().is_err());
        let mut state = initial_state();
        state["working"]["bass"] = serde_json::json!(3.0);
        let before = std::fs::read_to_string(&other).unwrap();
        assert!(store.save(&state).is_err());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), before);
    }

    #[test]
    fn the_largest_library_is_still_readable() {
        let dir = crate::py::Scratch::new();
        let mut state = initial_state();
        let mut eq = crate::model::flat_eq();
        for band in eq["bands"].as_array_mut().unwrap() {
            *band = serde_json::json!({"type": "highshelf", "frequency": 12345.678, "gain": -11.123, "q": 0.234});
        }
        let name = "😀".repeat(60);
        for _ in 0..crate::model::MAX_PRESETS {
            crate::model::create_preset(&mut state, Some(&serde_json::json!("n")), &eq).unwrap();
        }
        for i in 0..crate::model::MAX_GAMES {
            state["games"][format!("{i:020}")] =
                serde_json::json!({"name": name, "selected": "flat", "working": eq});
        }
        settings(dir.path()).save(&state).unwrap();
        assert_eq!(settings(dir.path()).load().unwrap(), state);
    }

    #[cfg(unix)]
    #[test]
    fn preset_files_stay_inside_the_home_folder() {
        use serde_json::json;
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = crate::py::Scratch::new();
        let root = dk::fs::realpath(dir.path());
        std::fs::create_dir_all(root.join("home/sub")).unwrap();
        std::fs::create_dir(root.join("other")).unwrap();
        // Links above the home folder are the system's: /home itself may be one.
        symlink(root.join("home"), root.join("link")).unwrap();
        let files = PresetFiles::new(&root.join("link"));
        let path = |p: &str| json!(root.join(p).to_str().unwrap());
        let read = |p: &Value| files.read(Some(p)).map_err(|e| e.message().to_owned());
        let refused = |p: &Value, text: &str| assert_eq!(read(p), Err(text.into()), "{p}");

        let good = path("home/sub/good.json");
        std::fs::write(good.as_str().unwrap(), "\u{feff}{}").unwrap();
        assert_eq!(read(&good).unwrap(), "{}");
        assert_eq!(read(&path("link/sub/good.json")).unwrap(), "{}");

        std::fs::write(root.join("other/x.json"), "{}").unwrap();
        let outside = "Choose a path inside your home directory.";
        refused(&path("other/x.json"), outside);
        refused(&path("home/../other/x.json"), outside);
        refused(&json!("/etc/passwd"), outside);
        refused(&json!("home/x.json"), "An absolute file path is required.");
        let invalid = "Choose a path in your home directory.";
        refused(&Value::Null, invalid);
        refused(
            &path(&format!("home/sub{}/good.json", "/.".repeat(2048))),
            invalid,
        );
        symlink(root.join("other"), root.join("home/out")).unwrap();
        refused(&path("home/out/x.json"), outside);
        symlink(root.join("home/sub"), root.join("home/in")).unwrap();
        let linked = "Symbolic link paths are not supported for preset exchange.";
        refused(&path("home/in/good.json"), linked);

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
        let write = |d: &Value| files.write(&json!({}), "Warm", Some(d));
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
        let e = proc.write(&json!({}), "Warm", Some(&json!("/proc")));
        assert_eq!(
            e.unwrap_err().message(),
            "Cannot save there. Choose another folder."
        );
    }

    #[test]
    fn slugs_keep_unicode() {
        let cases = [
            ("Głośniki", "Głośniki"),
            ("Bässe & Höhen", "Bässe-&-Höhen"),
            ("ヘッドホン 低音", "ヘッドホン-低音"),
            ("Наушники", "Наушники"),
            ("Warm 🎧", "Warm-🎧"),
            ("👨\u{200d}👩\u{200d}👧", "👨\u{200d}👩\u{200d}👧"),
            ("Mix v1.2 (ÉQ) – 日本", "Mix-v1.2-(ÉQ)-–-日本"),
            ("My  preset: Ünïcode!", "My-preset-Ünïcode!"),
            ("a/b\\c:d*e?f\"g<h>i|j", "a-b-c-d-e-f-g-h-i-j"),
            (
                "tab\tnew\nline\0nul\u{7f}\u{202e}rtl",
                "tab-new-line-nul-rtl",
            ),
            ("a - b", "a---b"),
            ("snake_case-x", "snake_case-x"),
            ("..hidden", "hidden"),
            (" .-. x", "x"),
            ("***", "preset"),
            ("..", "preset"),
            ("\u{3000}", "preset"),
            ("", "preset"),
        ];
        for (title, expected) in cases {
            assert_eq!(slug(title), expected, "{title:?}");
        }
        // Cut by characters, never inside one, and without a trailing `-`.
        assert_eq!(slug(&"ł".repeat(70)), "ł".repeat(60));
        assert_eq!(slug(&format!("{} b", "a".repeat(59))), "a".repeat(59));
        for long in [
            "😀".repeat(80),
            "日本".repeat(50),
            format!("x{}", "🏳\u{fe0f}\u{200d}🌈".repeat(30)),
        ] {
            let name = format!("{}-1000.json", slug(&long));
            assert!(slug(&long).chars().count() <= 60);
            assert!(name.len() <= 255, "{} bytes", name.len());
        }
    }

    #[test]
    fn slugs_are_cut_between_characters_as_drawn() {
        let rainbow = "🏳\u{fe0f}\u{200d}🌈";
        let poland = "🇵🇱";
        let cases = [
            // ZWJ sequences: 1 + 15 * 4 = 61 characters, cut after the 14th flag, not before its ZWJ or selector
            (
                format!("x{}", rainbow.repeat(15)),
                format!("x{}", rainbow.repeat(14)),
            ),
            (
                format!("xy{}", rainbow.repeat(15)),
                format!("xy{}", rainbow.repeat(14)),
            ),
            // regional indicator pairs: never half a flag
            (poland.repeat(31), poland.repeat(30)),
            (
                format!("x{}", poland.repeat(30)),
                format!("x{}", poland.repeat(29)),
            ),
            // a single indicator in the title is a character like any other
            (
                format!("{}🇵xy", "a".repeat(59)),
                format!("{}🇵", "a".repeat(59)),
            ),
            // a letter with its combining mark, an emoji with its skin tone
            ("e\u{301}".repeat(31), "e\u{301}".repeat(30)),
            (
                format!("x{}", "e\u{301}".repeat(30)),
                format!("x{}", "e\u{301}".repeat(29)),
            ),
            (
                format!("x{}", "👍🏽".repeat(30)),
                format!("x{}", "👍🏽".repeat(29)),
            ),
            // a spacing mark (Devanagari) stays with its letter
            (
                format!("x{}", "का".repeat(30)),
                format!("x{}", "का".repeat(29)),
            ),
        ];
        for (title, expected) in cases {
            assert_eq!(slug(&title), expected, "{title:?}");
        }
    }

    #[test]
    fn slugs_never_start_or_end_with_an_invisible_character() {
        let cases = [
            ("/\u{200d}/", "preset"),
            (".\u{200d}.x", "x"),
            ("-\u{200d}-.\u{301}x", "x"),
            ("a\u{200d}", "a"),
            ("\u{200d}a", "a"),
            ("a\u{200d} b", "a-b"),
            ("a\u{200d}\u{200d}b", "a\u{200d}b"),
            ("/\u{fe0f}x", "x"),
            ("\u{fe0f}\u{34f}", "preset"),
            ("❤\u{fe0f}", "❤\u{fe0f}"),
            ("👨\u{200d}👩\u{200d}👧", "👨\u{200d}👩\u{200d}👧"),
            // private-use and unassigned code points go
            ("a\u{e000}b\u{378}c", "abc"),
            ("\u{f0000}", "preset"),
            ("a\u{e000} b", "a-b"),
        ];
        for (title, expected) in cases {
            assert_eq!(slug(title), expected, "{title:?}");
        }
    }

    #[test]
    fn paths_as_python() {
        assert_eq!(suffix(Path::new("/a/b.JSON")), ".JSON");
        assert_eq!(suffix(Path::new("/a/.json")), "");
        assert_eq!(suffix(Path::new("/a/b.")), ".");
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
