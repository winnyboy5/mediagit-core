// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! #128 / #129: user-wide author identity and the single resolver shared by
//! commit, merge and tag. Every command runs with HOME/USERPROFILE pointed at a
//! temp dir so the real user home is never read or written.

use assert_cmd::Command;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// No identity from the environment; `home` is the only user-wide source.
fn cmd(home: &Path, dir: &Path) -> Command {
    let mut c = Command::cargo_bin("takewhale").unwrap();
    c.env("HOME", home)
        .env("USERPROFILE", home)
        .env("TAKEWHALE_NO_KEYRING", "1")
        .env("USER", "someone")
        .env("USERNAME", "someone")
        .env_remove("TAKEWHALE_AUTHOR_NAME")
        .env_remove("TAKEWHALE_AUTHOR_EMAIL")
        .current_dir(dir);
    c
}

fn with_env_id(mut c: Command) -> Command {
    c.env("TAKEWHALE_AUTHOR_NAME", "Env P")
        .env("TAKEWHALE_AUTHOR_EMAIL", "env@x.io");
    c
}

fn set_global(home: &Path, dir: &Path, name: &str, email: &str) {
    cmd(home, dir)
        .args(["config", "set", "--global", "author.name", name])
        .assert()
        .success();
    cmd(home, dir)
        .args(["config", "set", "--global", "author.email", email])
        .assert()
        .success();
}

fn stage(home: &Path, dir: &Path, file: &str) {
    fs::write(dir.join(file), file).unwrap();
    cmd(home, dir).args(["add", file]).assert().success();
}

fn log_text(home: &Path, dir: &Path) -> String {
    let out = cmd(home, dir)
        .arg("log")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    String::from_utf8_lossy(&out).into_owned()
}

fn repo() -> (TempDir, TempDir) {
    let home = TempDir::new().unwrap();
    let dir = TempDir::new().unwrap();
    cmd(home.path(), dir.path())
        .args(["init", "-q"])
        .assert()
        .success();
    (home, dir)
}

#[test]
fn commit_uses_the_user_wide_identity_and_precedence_holds() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    set_global(h, d, "Global P", "global@x.io");
    assert!(
        fs::read_to_string(h.join(".takewhaleconfig"))
            .unwrap()
            .contains("Global P")
    );

    // user config alone is enough
    stage(h, d, "a.txt");
    cmd(h, d).args(["commit", "-m", "one"]).assert().success();
    assert!(log_text(h, d).contains("Global P"));

    // repo config beats user config
    cmd(h, d)
        .args(["config", "set", "author.name", "Repo P"])
        .assert()
        .success();
    stage(h, d, "b.txt");
    cmd(h, d).args(["commit", "-m", "two"]).assert().success();
    assert!(log_text(h, d).contains("Repo P"));

    // env beats repo config
    stage(h, d, "c.txt");
    with_env_id(cmd(h, d))
        .args(["commit", "-m", "three"])
        .assert()
        .success();
    assert!(log_text(h, d).contains("Env P"));

    // --author beats env
    stage(h, d, "d.txt");
    with_env_id(cmd(h, d))
        .args(["commit", "-m", "four", "--author", "Flag P <flag@x.io>"])
        .assert()
        .success();
    assert!(log_text(h, d).contains("Flag P"));
}

#[test]
fn global_refuses_other_keys_in_human_and_machine_mode() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    cmd(h, d)
        .args(["config", "set", "--global", "core.editor", "x"])
        .assert()
        .failure();
    let out = cmd(h, d)
        .args(["--machine", "config", "set", "--global", "core.editor", "x"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["error"]["code"], "invalid_args", "{v}");
    assert!(
        v["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--global supports only"),
        "{v}"
    );
    assert!(!h.join(".takewhaleconfig").exists());
}

#[test]
fn commit_merge_and_tag_refuse_without_identity_and_suggest_global() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    let id = |c: Command| with_env_id(c);

    // history with a diverged branch, authored via env
    stage(h, d, "base.txt");
    id(cmd(h, d))
        .args(["commit", "-m", "base"])
        .assert()
        .success();
    id(cmd(h, d))
        .args(["branch", "create", "feature"])
        .assert()
        .success();
    id(cmd(h, d))
        .args(["branch", "switch", "feature"])
        .assert()
        .success();
    stage(h, d, "f.txt");
    id(cmd(h, d)).args(["commit", "-m", "f"]).assert().success();
    id(cmd(h, d))
        .args(["branch", "switch", "refs/heads/main"])
        .assert()
        .success();
    stage(h, d, "m.txt");
    id(cmd(h, d)).args(["commit", "-m", "m"]).assert().success();

    // no identity anywhere: all three refuse with the coded error
    for args in [
        vec!["merge", "feature"],
        vec!["tag", "create", "v1", "-m", "rel"],
    ] {
        let o = cmd(h, d)
            .args(&args)
            .assert()
            .failure()
            .get_output()
            .stderr
            .clone();
        let t = String::from_utf8_lossy(&o);
        assert!(
            t.contains("author identity is not configured"),
            "{args:?}: {t}"
        );
        assert!(t.contains("--global"), "{args:?}: {t}");
        assert!(!t.contains("someone"), "{args:?}: {t}");
    }
    stage(h, d, "n.txt");
    cmd(h, d).args(["commit", "-m", "n"]).assert().failure();

    // machine mode carries the code
    let out = cmd(h, d)
        .args(["--machine", "tag", "create", "v1", "-m", "rel"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], "author_missing", "{v}");

    // and the user-wide identity unblocks both merge and tag
    set_global(h, d, "Global P", "global@x.io");
    cmd(h, d).args(["commit", "-m", "n"]).assert().success();
    cmd(h, d).args(["merge", "feature"]).assert().success();
    cmd(h, d)
        .args(["tag", "create", "v1", "-m", "rel"])
        .assert()
        .success();
    cmd(h, d)
        .args(["tag", "show", "v1"])
        .assert()
        .success()
        .stdout(predicates::str::contains("Global P"));
}

#[test]
fn revert_uses_the_resolver_and_refuses_without_identity() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    stage(h, d, "a.txt");
    with_env_id(cmd(h, d))
        .args(["commit", "-m", "a"])
        .assert()
        .success();
    stage(h, d, "b.txt");
    with_env_id(cmd(h, d))
        .args(["commit", "-m", "b"])
        .assert()
        .success();

    let o = cmd(h, d)
        .args(["revert", "HEAD"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let t = String::from_utf8_lossy(&o);
    assert!(t.contains("author identity is not configured"), "{t}");

    set_global(h, d, "Global P", "global@x.io");
    cmd(h, d).args(["revert", "HEAD"]).assert().success();
    let log = log_text(h, d);
    assert!(
        log.contains("Global P") && !log.contains("takewhale@local"),
        "{log}"
    );
}

#[test]
fn global_list_and_unset_cover_only_author_keys() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    set_global(h, d, "Global P", "global@x.io");

    let out = cmd(h, d)
        .args(["config", "list", "--global"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let t = String::from_utf8_lossy(&out);
    assert!(
        t.contains("author.name") && t.contains("Global P") && !t.contains("core."),
        "{t}"
    );

    cmd(h, d)
        .args(["config", "unset", "--global", "author.name"])
        .assert()
        .success();
    cmd(h, d)
        .args(["config", "get", "--global", "author.name"])
        .assert()
        .failure();
    cmd(h, d)
        .args(["config", "get", "--global", "author.email"])
        .assert()
        .success();

    // other keys: same refusal in human and machine mode
    cmd(h, d)
        .args(["config", "unset", "--global", "core.editor"])
        .assert()
        .failure();
    let out = cmd(h, d)
        .args(["--machine", "config", "unset", "--global", "core.editor"])
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], "invalid_args", "{v}");
}

/// Per-field resolution: repo config gives the name, user config the email.
#[test]
fn name_from_repo_and_email_from_user_config_are_combined() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    cmd(h, d)
        .args(["config", "set", "--global", "author.email", "global@x.io"])
        .assert()
        .success();
    cmd(h, d)
        .args(["config", "set", "author.name", "Repo P"])
        .assert()
        .success();
    stage(h, d, "a.txt");
    cmd(h, d).args(["commit", "-m", "a"]).assert().success();
    let log = log_text(h, d);
    assert!(
        log.contains("Repo P") && log.contains("global@x.io"),
        "{log}"
    );
}

/// A malformed user config is ignored (warned about), then `author_missing`.
#[test]
fn malformed_user_config_is_treated_as_empty() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    // A valid repo name, so only a working user-config read can supply the
    // email: if user config support were reverted this would fail the same
    // way, but the warning below would be missing.
    cmd(h, d)
        .args(["config", "set", "author.name", "Repo P"])
        .assert()
        .success();
    fs::write(h.join(".takewhaleconfig"), "[author\nemail = ").unwrap();
    stage(h, d, "a.txt");
    let o = cmd(h, d)
        .args(["commit", "-m", "a"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    let t = String::from_utf8_lossy(&o);
    assert!(t.contains("author identity is not configured"), "{t}");
    assert!(
        t.contains("ignoring") && t.contains(".takewhaleconfig"),
        "{t}"
    );
}

/// A valid user file alongside the same repo name does supply the email.
#[test]
fn well_formed_user_config_completes_a_partial_repo_identity() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    cmd(h, d)
        .args(["config", "set", "author.name", "Repo P"])
        .assert()
        .success();
    fs::write(h.join(".takewhaleconfig"), "[author]\nemail = \"u@x.io\"\n").unwrap();
    stage(h, d, "a.txt");
    cmd(h, d).args(["commit", "-m", "a"]).assert().success();
}

/// C1: the user config is one file in HOME, never a `.takewhale/` dir, so a
/// repository under HOME is found, a plain folder under HOME is still "not a
/// repository", and `init` in HOME works.
#[test]
fn user_config_does_not_turn_home_into_a_repository() {
    let home = TempDir::new().unwrap();
    let h = home.path();
    cmd(h, h)
        .args(["config", "set", "--global", "author.name", "G"])
        .assert()
        .success();
    assert!(h.join(".takewhaleconfig").is_file());
    assert!(!h.join(".takewhale").exists());

    // plain folder under HOME is not a repository
    let plain = h.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let o = cmd(h, &plain)
        .arg("status")
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(
        String::from_utf8_lossy(&o).to_lowercase().contains("not a"),
        "{}",
        String::from_utf8_lossy(&o)
    );

    // a repository under HOME works
    let proj = h.join("proj");
    fs::create_dir_all(&proj).unwrap();
    cmd(h, &proj).args(["init", "-q"]).assert().success();
    cmd(h, &proj).arg("status").assert().success();

    // init in HOME itself works
    cmd(h, h).args(["init", "-q"]).assert().success();
}

/// Only an absolute HOME / USERPROFILE decides where the file goes.
#[test]
fn relative_or_empty_home_is_ignored() {
    let good = TempDir::new().unwrap();
    let dir = TempDir::new().unwrap();
    let mut c = cmd(good.path(), dir.path());
    c.env("HOME", "relative/dir");
    c.args(["config", "set", "--global", "author.name", "G"])
        .assert()
        .success();
    assert!(good.path().join(".takewhaleconfig").is_file());
    assert!(!dir.path().join("relative").exists());

    let mut c = cmd(good.path(), dir.path());
    c.env("HOME", "").env("USERPROFILE", "");
    c.args(["config", "set", "--global", "author.name", "G"])
        .assert()
        .failure();
}

/// Re-review #129: env is resolved per field too. Name from the env, email from
/// the user config (nothing in the repo config), combine into one identity.
#[test]
fn env_name_and_user_config_email_combine_per_field() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    cmd(h, d)
        .args(["config", "set", "--global", "author.email", "global@x.io"])
        .assert()
        .success();
    stage(h, d, "a.txt");
    cmd(h, d)
        .env("TAKEWHALE_AUTHOR_NAME", "Env N")
        .args(["commit", "-m", "a"])
        .assert()
        .success();
    let log = log_text(h, d);
    assert!(
        log.contains("Env N") && log.contains("global@x.io"),
        "{log}"
    );
}

/// Re-review #129: a blank env value is "unset", not an empty name; the next
/// source (here the user config) supplies the field.
#[test]
fn blank_env_value_falls_through_to_the_next_source() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    set_global(h, d, "Global P", "global@x.io");
    stage(h, d, "a.txt");
    cmd(h, d)
        .env("TAKEWHALE_AUTHOR_NAME", "   ")
        .args(["commit", "-m", "a"])
        .assert()
        .success();
    let log = log_text(h, d);
    assert!(log.contains("Global P"), "{log}");
}

/// Re-review #129: `tag --tagger` wins for the name only; the email still comes
/// from the shared resolver (user config here).
#[test]
fn tag_tagger_flag_combines_with_configured_email() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    set_global(h, d, "Global P", "global@x.io");
    stage(h, d, "a.txt");
    cmd(h, d).args(["commit", "-m", "a"]).assert().success();
    cmd(h, d)
        .args(["tag", "create", "v1", "-m", "rel", "--tagger", "Flag T"])
        .assert()
        .success();
    let out = cmd(h, d)
        .args(["tag", "show", "v1"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let t = String::from_utf8_lossy(&out);
    assert!(
        t.contains("Flag T") && t.contains("global@x.io") && !t.contains("Global P"),
        "{t}"
    );
}

fn no_identity_error(o: &[u8]) {
    let t = String::from_utf8_lossy(o);
    assert!(t.contains("author identity is not configured"), "{t}");
    assert!(!t.contains("someone"), "{t}");
}

/// Re-review #129: the other two merge-commit paths (fast-forward `--squash`
/// and `merge --continue` after a conflict) refuse without an identity too,
/// leave the branch where it was, and use the user-wide identity once set.
#[test]
fn squash_and_continue_merges_refuse_without_identity() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    let id = |c: Command| with_env_id(c);
    let head = |h: &Path, d: &Path| {
        let o = cmd(h, d)
            .args(["log", "-n", "1"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        String::from_utf8_lossy(&o).into_owned()
    };

    fs::write(d.join("same.txt"), "base\n").unwrap();
    cmd(h, d).args(["add", "same.txt"]).assert().success();
    id(cmd(h, d))
        .args(["commit", "-m", "base"])
        .assert()
        .success();
    for b in ["ffb", "side"] {
        id(cmd(h, d))
            .args(["branch", "create", b])
            .assert()
            .success();
    }

    // ffb gets one commit ahead of main: a squash merge of it is FF-eligible.
    id(cmd(h, d))
        .args(["branch", "switch", "ffb"])
        .assert()
        .success();
    stage(h, d, "ff.txt");
    id(cmd(h, d))
        .args(["commit", "-m", "ff"])
        .assert()
        .success();

    // side changes same.txt one way ...
    id(cmd(h, d))
        .args(["branch", "switch", "side"])
        .assert()
        .success();
    fs::write(d.join("same.txt"), "side\n").unwrap();
    cmd(h, d).args(["add", "same.txt"]).assert().success();
    id(cmd(h, d))
        .args(["commit", "-m", "side"])
        .assert()
        .success();
    id(cmd(h, d))
        .args(["branch", "switch", "refs/heads/main"])
        .assert()
        .success();

    // 1. squash (FF path) without identity
    let before = head(h, d);
    let o = cmd(h, d)
        .args(["merge", "--squash", "ffb"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    no_identity_error(&o);
    assert_eq!(head(h, d), before, "squash moved HEAD without an identity");

    // ... main changes same.txt the other way, merge stops on the conflict
    fs::write(d.join("same.txt"), "main\n").unwrap();
    cmd(h, d).args(["add", "same.txt"]).assert().success();
    id(cmd(h, d))
        .args(["commit", "-m", "main"])
        .assert()
        .success();
    let _ = id(cmd(h, d)).args(["merge", "side"]).assert();
    assert!(
        d.join(".takewhale/MERGE_HEAD").exists(),
        "expected a merge stopped on a conflict"
    );
    fs::write(d.join("same.txt"), "resolved\n").unwrap();
    cmd(h, d).args(["add", "same.txt"]).assert().success();

    // 2. merge --continue without identity
    let before = head(h, d);
    let o = cmd(h, d)
        .args(["merge", "--continue"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    no_identity_error(&o);
    assert_eq!(
        head(h, d),
        before,
        "--continue committed without an identity"
    );

    // the user-wide identity unblocks it and authors the merge commit
    set_global(h, d, "Global P", "global@x.io");
    cmd(h, d).args(["merge", "--continue"]).assert().success();
    assert!(head(h, d).contains("Global P"), "{}", head(h, d));
}

/// Re-review #128: `--global` refuses keys that are real repo keys too (not only
/// unknown ones), so no storage setting or remote secret lands in the user file.
#[test]
fn global_refuses_real_repo_keys() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    for (key, val) in [
        ("storage.sync", "true"),
        ("remotes.origin.url", "http://example.invalid/r"),
    ] {
        let out = cmd(h, d)
            .args(["--machine", "config", "set", "--global", key, val])
            .assert()
            .failure()
            .get_output()
            .stdout
            .clone();
        let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["error"]["code"], "invalid_args", "{key}: {v}");
        cmd(h, d)
            .args(["config", "get", "--global", key])
            .assert()
            .failure();
    }
    assert!(!h.join(".takewhaleconfig").exists());
}

/// Re-review #129: a blank `--tagger` / `--email` must not be recorded as the
/// tagger (the resolver treats blank as unset everywhere else, and `commit
/// --author` refuses a blank name). Either refusing or falling through to the
/// configured value is fine; writing an empty name or email is not.
#[test]
fn tag_blank_tagger_or_email_flag_is_not_recorded() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    set_global(h, d, "Global P", "global@x.io");
    stage(h, d, "a.txt");
    cmd(h, d).args(["commit", "-m", "a"]).assert().success();
    for (tag, flag, val) in [("v1", "--tagger", ""), ("v2", "--email", "   ")] {
        let ok = cmd(h, d)
            .args(["tag", "create", tag, "-m", "rel", flag, val])
            .output()
            .unwrap()
            .status
            .success();
        if !ok {
            continue;
        }
        let out = cmd(h, d)
            .args(["tag", "show", tag])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let t = String::from_utf8_lossy(&out);
        let line = t.lines().find(|l| l.starts_with("Tagger:")).unwrap_or("");
        assert!(
            line.contains("Global P") && line.contains("<global@x.io>"),
            "{flag} {val:?} recorded a blank tagger field: {line:?}"
        );
    }
}

/// Re-review #128: the user config has one size limit. A file between the
/// identity lookup's 64 KiB and the config command's 1 MiB must not be shown
/// by `config get --global` yet ignored by `commit` (whose error then tells
/// the user to run `config set --global`, which cannot fix it).
#[test]
fn user_config_size_limit_agrees_between_config_and_commit() {
    let (home, dir) = repo();
    let (h, d) = (home.path(), dir.path());
    let mut text = String::from("[author]\nname = \"Big P\"\nemail = \"big@x.io\"\n");
    text.push_str(&"# padding\n".repeat(10_000)); // ~100 KiB
    fs::write(h.join(".takewhaleconfig"), text).unwrap();
    let get_ok = cmd(h, d)
        .args(["config", "get", "--global", "author.name"])
        .output()
        .unwrap()
        .status
        .success();
    stage(h, d, "a.txt");
    let commit_ok = cmd(h, d)
        .args(["commit", "-m", "a"])
        .output()
        .unwrap()
        .status
        .success();
    assert_eq!(
        get_ok, commit_ok,
        "config get --global succeeded={get_ok} but commit succeeded={commit_ok}"
    );
}
