// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! "Add takewhale to PATH" for the macOS dmg and the Linux AppImage (#127). Windows installers edit
//! PATH themselves and the deb installs `/usr/bin/takewhale`, so there the status is `none`.
//!
//! macOS: `/usr/local/bin/takewhale` is a symlink to the sidecar in the app bundle, made through an
//! administrator prompt. AppImage: the sidecar lives in a mount that vanishes when the app exits,
//! so it is copied to `~/.local/share/takewhale/bin/takewhale` and `~/.local/bin/takewhale` links to
//! that copy. Dotfiles are never edited, and anything that is not our symlink is never replaced.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::engine::{Engine, EngineError};

const MAC_LINK: &str = "/usr/local/bin/takewhale";

/// Which install route this build of the app has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Windows, deb or a dev build: nothing to offer.
    None,
    /// The dmg: symlink in `/usr/local/bin`.
    Macos,
    /// The AppImage: copy out of the mount, symlink in `~/.local/bin`.
    Appimage,
}

/// Where the command stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Nothing at the link yet.
    Missing,
    /// Linked to this app's CLI, same version.
    Linked,
    /// Linked, but the copied CLI is not this app's version.
    Update,
    /// Our link points at something gone (the app moved, the copy was deleted).
    Broken,
    /// Something else is at the link; it is left alone.
    Blocked,
}

/// What the Settings row shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathStatus {
    /// Install route.
    pub kind: Kind,
    /// Current state.
    pub state: State,
    /// The link the command would create.
    pub link: String,
    /// False when the link's folder is not in `PATH` (AppImage only).
    pub bin_dir_on_path: bool,
    /// The line to put in a shell profile when `bin_dir_on_path` is false.
    pub path_line: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Absent,
    Ours,
    Dangling,
    Foreign,
    NotSymlink,
}

fn detect(is_macos: bool, appimage: Option<&OsStr>, exe: &Path) -> Kind {
    if appimage.is_some_and(|a| !a.is_empty()) {
        Kind::Appimage
    } else if is_macos && exe.to_string_lossy().contains(".app/Contents/MacOS/") {
        Kind::Macos
    } else {
        Kind::None
    }
}

fn on_path(dir: &Path, path_var: &OsStr) -> bool {
    std::env::split_paths(path_var).any(|p| p == dir)
}

/// What is at `link`, compared with the file it should point to.
fn link_state(link: &Path, ours: &Path) -> Link {
    let Ok(meta) = std::fs::symlink_metadata(link) else {
        return Link::Absent;
    };
    if !meta.file_type().is_symlink() {
        return Link::NotSymlink;
    }
    match std::fs::read_link(link) {
        Ok(t) if t == ours => Link::Ours,
        Ok(t) if link.parent().unwrap_or(Path::new("")).join(&t).exists() => Link::Foreign,
        Ok(_) => Link::Dangling,
        Err(_) => Link::Foreign,
    }
}

/// `copy_current`: the copied CLI exists and reports this app's version (AppImage only).
fn state_for(kind: Kind, link: Link, copy_current: bool) -> State {
    match link {
        Link::Absent => State::Missing,
        Link::Dangling => State::Broken,
        Link::Foreign | Link::NotSymlink => State::Blocked,
        Link::Ours if kind == Kind::Appimage && !copy_current => State::Update,
        Link::Ours => State::Linked,
    }
}

/// Arguments for `osascript`: the script text is fixed; the two paths ride in as `argv` and reach
/// the root shell as `$1` and `$2`. The shell itself refuses (exit 3) when the link is a real file,
/// so nothing can slip in between our check and the `ln`.
fn osascript_args(src: &Path, link: &str) -> Vec<String> {
    let script = [
        "on run argv",
        "set s to \"mkdir -p /usr/local/bin && { [ -e \\\"$2\\\" ] && [ ! -L \\\"$2\\\" ] && exit 3; ln -sfn \\\"$1\\\" \\\"$2\\\"; }\"",
        "do shell script \"/bin/sh -c \" & quoted form of s & \" sh \" & quoted form of item 1 of argv & \" \" & quoted form of item 2 of argv with administrator privileges",
        "end run",
    ];
    let mut args: Vec<String> = script
        .iter()
        .flat_map(|l| ["-e".to_owned(), (*l).to_owned()])
        .collect();
    args.push(src.to_string_lossy().into_owned());
    args.push(link.to_owned());
    args
}

fn appimage_paths(home: &Path) -> (PathBuf, PathBuf) {
    (
        home.join(".local/share/takewhale/bin/takewhale"),
        home.join(".local/bin/takewhale"),
    )
}

fn version_of(bin: &Path) -> Option<String> {
    let out = std::process::Command::new(bin)
        .arg("--version")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn io_err(e: &io::Error) -> EngineError {
    EngineError::Spawn(e.to_string())
}

fn blocked(link: &str) -> EngineError {
    EngineError::Cli {
        code: "path_blocked".into(),
        message: format!("Something else is already at {link}. Remove it first, then try again."),
        details: None,
    }
}

#[cfg(unix)]
fn symlink(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(src, dst)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("symlinks need macOS or Linux"))
}

#[cfg(unix)]
fn make_executable(p: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Only an absolute `HOME`: a relative one would put the copy and the link under the working folder.
fn home_from(home: Option<std::ffi::OsString>) -> Result<PathBuf, EngineError> {
    home.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| EngineError::Spawn("HOME is not set to a full path".into()))
}

fn home_dir() -> Result<PathBuf, EngineError> {
    home_from(std::env::var_os("HOME"))
}

/// The app must sit in /Applications: a dmg mount or a translocated copy disappears, and the link
/// to it would point into a folder someone else could write to.
fn app_location_ok(src: &Path) -> Result<(), EngineError> {
    if src.starts_with("/Applications/") {
        return Ok(());
    }
    Err(EngineError::Cli {
        code: "move_to_applications".into(),
        message: "Move Takewhale to Applications first.".into(),
        details: None,
    })
}

/// What a failed `osascript` run means: cancelled prompt, the shell's "real file there" (exit 3), or other.
fn osascript_failure(stderr: &str) -> EngineError {
    let err = stderr.trim();
    if err.contains("User canceled") {
        return EngineError::Cli {
            code: "cancelled".into(),
            message: err.to_owned(),
            details: None,
        };
    }
    if err.ends_with("(3)") {
        return blocked(MAC_LINK);
    }
    EngineError::Cli {
        code: "error".into(),
        message: err.to_owned(),
        details: None,
    }
}

fn status(bin: &Path) -> Result<PathStatus, EngineError> {
    let exe = std::env::current_exe().map_err(|e| io_err(&e))?;
    let kind = detect(
        cfg!(target_os = "macos"),
        std::env::var_os("APPIMAGE").as_deref(),
        &exe,
    );
    let (link_path, link, copy_current) = match kind {
        Kind::None => {
            return Ok(PathStatus {
                kind,
                state: State::Missing,
                link: String::new(),
                bin_dir_on_path: true,
                path_line: None,
            });
        }
        Kind::Macos => {
            let src = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
            (
                PathBuf::from(MAC_LINK),
                link_state(Path::new(MAC_LINK), &src),
                true,
            )
        }
        Kind::Appimage => {
            let (copy, link) = appimage_paths(&home_dir()?);
            let current = version_of(&copy).is_some_and(|v| Some(v) == version_of(bin));
            let state = link_state(&link, &copy);
            (link, state, current)
        }
    };
    let dir_ok = kind != Kind::Appimage
        || link_path
            .parent()
            .zip(std::env::var_os("PATH"))
            .is_some_and(|(d, p)| on_path(d, &p));
    Ok(PathStatus {
        kind,
        state: state_for(kind, link, copy_current),
        link: link_path.to_string_lossy().into_owned(),
        bin_dir_on_path: dir_ok,
        path_line: (!dir_ok).then(|| "export PATH=\"$HOME/.local/bin:$PATH\"".to_owned()),
    })
}

/// Copy the CLI out of the AppImage mount and point `~/.local/bin/takewhale` at the copy.
fn install_appimage(sidecar: &Path, home: &Path) -> Result<(), EngineError> {
    let (copy, link) = appimage_paths(home);
    let link_str = link.to_string_lossy().into_owned();
    let existing = link_state(&link, &copy);
    if matches!(existing, Link::Foreign | Link::NotSymlink) {
        return Err(blocked(&link_str));
    }
    for dir in [copy.parent(), link.parent()].into_iter().flatten() {
        std::fs::create_dir_all(dir).map_err(|e| io_err(&e))?;
    }
    let tmp = copy.with_extension("new");
    std::fs::copy(sidecar, &tmp).map_err(|e| io_err(&e))?;
    make_executable(&tmp).map_err(|e| io_err(&e))?;
    std::fs::rename(&tmp, &copy).map_err(|e| io_err(&e))?;
    if existing != Link::Absent {
        std::fs::remove_file(&link).map_err(|e| io_err(&e))?;
    }
    symlink(&copy, &link).map_err(|e| io_err(&e))
}

fn install(bin: &Path) -> Result<PathStatus, EngineError> {
    let current = status(bin)?;
    match current.kind {
        Kind::None => {}
        Kind::Appimage => install_appimage(bin, &home_dir()?)?,
        Kind::Macos => {
            let src = std::fs::canonicalize(bin).map_err(|e| io_err(&e))?;
            app_location_ok(&src)?;
            if matches!(
                link_state(Path::new(MAC_LINK), &src),
                Link::Foreign | Link::NotSymlink
            ) {
                return Err(blocked(MAC_LINK));
            }
            let out = std::process::Command::new("osascript")
                .args(osascript_args(&src, MAC_LINK))
                .output()
                .map_err(|e| io_err(&e))?;
            if !out.status.success() {
                return Err(osascript_failure(&String::from_utf8_lossy(&out.stderr)));
            }
        }
    }
    status(bin)
}

fn join_err(e: &tokio::task::JoinError) -> EngineError {
    EngineError::Spawn(e.to_string())
}

/// Where the "add to PATH" command stands for this install.
#[tauri::command]
pub async fn path_status(engine: tauri::State<'_, Engine>) -> Result<PathStatus, EngineError> {
    let bin = engine.bin().to_path_buf();
    tokio::task::spawn_blocking(move || status(&bin))
        .await
        .map_err(|e| join_err(&e))?
}

/// Create (or refresh) the `takewhale` command on PATH.
#[tauri::command]
pub async fn path_install(engine: tauri::State<'_, Engine>) -> Result<PathStatus, EngineError> {
    let bin = engine.bin().to_path_buf();
    tokio::task::spawn_blocking(move || install(&bin))
        .await
        .map_err(|e| join_err(&e))?
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_route_from_env_and_exe() {
        let mac = Path::new("/Applications/Takewhale.app/Contents/MacOS/takewhale-desktop");
        let bin = Path::new("/usr/bin/takewhale-desktop");
        assert_eq!(detect(true, None, mac), Kind::Macos);
        assert_eq!(detect(false, None, mac), Kind::None);
        assert_eq!(detect(true, None, bin), Kind::None);
        assert_eq!(
            detect(false, Some(OsStr::new("/x/a.AppImage")), bin),
            Kind::Appimage
        );
        assert_eq!(detect(false, Some(OsStr::new("")), bin), Kind::None);
    }

    #[test]
    fn path_contains_check_is_exact() {
        let var = std::env::join_paths(["/usr/bin", "/home/me/.local/bin"]).unwrap();
        assert!(on_path(Path::new("/home/me/.local/bin"), &var));
        assert!(!on_path(Path::new("/home/me/.local"), &var));
        assert!(!on_path(Path::new("/home/me/.local/bin"), OsStr::new("")));
    }

    #[test]
    fn states_follow_the_link_and_the_copy_version() {
        use {Kind::*, Link::*, State::*};
        assert_eq!(state_for(Macos, Absent, true), Missing);
        assert_eq!(state_for(Macos, Ours, true), Linked);
        assert_eq!(state_for(Macos, Dangling, true), Broken);
        assert_eq!(state_for(Macos, Foreign, true), Blocked);
        assert_eq!(state_for(Appimage, NotSymlink, false), Blocked);
        assert_eq!(state_for(Appimage, Ours, true), Linked);
        assert_eq!(state_for(Appimage, Ours, false), Update);
    }

    #[test]
    fn osascript_gets_the_paths_as_arguments_not_in_the_script() {
        let src = Path::new("/Applications/Take Whale's.app/Contents/MacOS/takewhale");
        let args = osascript_args(src, MAC_LINK);
        let (script, rest) = args.split_at(args.len() - 2);
        assert_eq!(rest, [src.to_str().unwrap(), MAC_LINK]);
        assert!(
            script
                .iter()
                .all(|a| a == "-e" || !a.contains("Applications"))
        );
        assert!(
            script
                .iter()
                .any(|a| a.contains("quoted form of item 1 of argv"))
        );
        assert!(
            script
                .iter()
                .any(|a| a.contains("with administrator privileges"))
        );
    }

    #[test]
    fn the_root_shell_refuses_a_real_file_itself() {
        let args = osascript_args(
            Path::new("/Applications/M.app/Contents/MacOS/takewhale"),
            MAC_LINK,
        );
        let script = args.join("\n");
        assert!(script.contains("[ -e \\\"$2\\\" ] && [ ! -L \\\"$2\\\" ] && exit 3"));
        assert!(script.contains("ln -sfn \\\"$1\\\" \\\"$2\\\""));
    }

    #[test]
    fn osascript_failures_map_to_cancel_blocked_or_error() {
        let code = |s: &str| osascript_failure(s).code().to_owned();
        assert_eq!(code("execution error: User canceled. (-128)"), "cancelled");
        assert_eq!(code("execution error: Error (3)\n"), "path_blocked");
        assert_eq!(code("execution error: boom (1)"), "error");
    }

    #[test]
    fn only_an_app_in_applications_may_be_linked() {
        assert!(
            app_location_ok(Path::new(
                "/Applications/Takewhale.app/Contents/MacOS/takewhale"
            ))
            .is_ok()
        );
        for p in [
            "/Volumes/Takewhale/Takewhale.app/Contents/MacOS/takewhale",
            "/private/var/folders/x/AppTranslocation/ABC/d/Takewhale.app/Contents/MacOS/takewhale",
            "/Applications-evil/M.app/Contents/MacOS/takewhale",
            "/Users/me/Downloads/Takewhale.app/Contents/MacOS/takewhale",
        ] {
            assert_eq!(
                app_location_ok(Path::new(p)).unwrap_err().code(),
                "move_to_applications",
                "{p}"
            );
        }
    }

    #[test]
    fn home_must_be_an_absolute_path() {
        let abs = if cfg!(windows) {
            "C:\\Users\\me"
        } else {
            "/home/me"
        };
        assert!(home_from(Some(abs.into())).is_ok());
        for bad in [None, Some("".into()), Some("relative/home".into())] {
            assert!(home_from(bad).is_err());
        }
    }

    #[test]
    fn a_regular_file_at_the_link_is_never_replaced() {
        let home = tempfile::tempdir().unwrap();
        let (copy, link) = appimage_paths(home.path());
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(&link, b"mine").unwrap();
        let sidecar = home.path().join("sidecar");
        std::fs::write(&sidecar, b"cli").unwrap();
        let err = install_appimage(&sidecar, home.path()).unwrap_err();
        assert_eq!(err.code(), "path_blocked");
        assert_eq!(std::fs::read(&link).unwrap(), b"mine");
        assert!(!copy.exists());
    }

    #[cfg(unix)]
    #[test]
    fn appimage_install_copies_links_and_refreshes() {
        let home = tempfile::tempdir().unwrap();
        let (copy, link) = appimage_paths(home.path());
        let sidecar = home.path().join("sidecar");
        std::fs::write(&sidecar, b"v1").unwrap();
        install_appimage(&sidecar, home.path()).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"v1");
        assert_eq!(std::fs::read_link(&link).unwrap(), copy);
        assert_eq!(link_state(&link, &copy), Link::Ours);
        std::fs::write(&sidecar, b"v2").unwrap();
        install_appimage(&sidecar, home.path()).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), b"v2");
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(link_state(&link, &copy), Link::Ours);
        let other = home.path().join("other");
        std::fs::write(&other, b"x").unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert_eq!(link_state(&link, &copy), Link::Foreign);
        std::fs::remove_file(&other).unwrap();
        assert_eq!(link_state(&link, &copy), Link::Dangling);
    }
}
