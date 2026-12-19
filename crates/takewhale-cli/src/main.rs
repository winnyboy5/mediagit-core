// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

#![allow(missing_docs)] // binary crate — documentation is in book/ not rustdoc

mod author;
mod auto_gc;
mod chunks_lock;
mod commands;
mod encryption;
mod ignore_rules;
mod media_meta;
mod partial_fetch;
use takewhale_cli::output; // shared with lib: one machine-mode static
mod phash_index;
mod progress;
mod repo;
mod worktree_guard;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use clap_complete::{Shell, generate};
use commands::*;
use std::io;
use takewhale_observability::LogFormat;

#[derive(Parser)]
#[command(name = "takewhale")]
#[command(version, about = "Git for Media Files - Optimize Your Media Workflows")]
#[command(
    long_about = "Takewhale is a standalone version control system for media and binary files.
It adapts familiar version-control workflows to large assets — it is not built on Git and is
not Git-compatible; repositories, objects and the wire protocol are its own."
)]
#[command(propagate_version = true)]
#[command(author = "Takewhale Contributors")]
#[command(arg_required_else_help = false)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Enable verbose output
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Suppress output
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Colored output (always|auto|never)
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    color: String,

    /// Repository path
    #[arg(short = 'C', long, global = true, value_name = "PATH")]
    repository: Option<String>,

    /// Log output format (pretty|full|compact|json). Env: TAKEWHALE_LOG_FORMAT.
    // D4: this was hardcoded to `pretty`, so `takewhale-observability`'s JSON
    // renderer -- written, tested and shipped in this workspace -- could not be
    // selected by either binary. `TAKEWHALE_LOG_FORMAT` sets the same thing.
    // `TAKEWHALE_LOG` / `RUST_LOG` still control the filter, not the format.
    #[arg(long, global = true, value_name = "FORMAT")]
    log_format: Option<String>,

    /// Machine-readable mode for GUI/automation: one JSON envelope on stdout,
    /// NDJSON progress on stderr, prompts fail with `needs_input`.
    /// Supported by every subcommand except `completions`.
    #[arg(long, global = true)]
    machine: bool,

    /// With --machine: read secrets (encryption passphrase, auth password,
    /// recovery code) from stdin, one line per prompt in prompt order, instead
    /// of failing with `needs_input`. Never read from argv or the environment.
    #[arg(long, global = true, requires = "machine")]
    secret_stdin: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new Takewhale repository
    Init(InitCmd),

    /// Clone a repository into a new directory
    Clone(CloneCmd),

    /// Stage file contents for commit
    Add(AddCmd),

    /// Record changes to the repository
    Commit(CommitCmd),

    /// Get and set repository configuration
    Config(ConfigCmd),

    /// Update remote references
    Push(PushCmd),

    /// Fetch and integrate remote changes
    Pull(PullCmd),

    /// Fetch remote changes without merging
    Fetch(FetchCmd),

    /// Download a single file from a remote repository by path
    Download(DownloadCmd),

    /// Inspect media file metadata (image/video/audio/PSD/3D)
    Media(MediaCmd),

    /// Manage remote repositories
    Remote(RemoteCmd),

    /// Manage branches
    Branch(BranchCmd),

    /// Manage tags
    Tag(TagCmd),

    /// Manage server-enforced file locks
    Lock(LockCmd),

    /// Manage authentication with a Takewhale server
    Auth(AuthCmd),

    /// Manage at-rest encryption for this repository
    Key(EncryptionKeyCmd),

    /// Merge branches
    Merge(MergeCmd),

    /// Rebase commits
    Rebase(RebaseCmd),

    /// Apply changes from existing commits
    #[command(name = "cherry-pick")]
    CherryPick(CherryPickCmd),

    /// Stash changes in working directory
    Stash(StashCmd),

    /// Find commit that introduced a bug using binary search
    Bisect(BisectCmd),

    /// Show commit history
    Log(LogCmd),

    /// Show changes between commits
    Diff(DiffCmd),

    /// Show object information
    Show(ShowCmd),

    /// Show working tree status
    Status(StatusCmd),

    /// List every file in the working folder with its status
    LsFiles(LsFilesCmd),

    /// Clean up repository and optimize storage
    Gc(GcCmd),

    /// Check repository integrity
    Fsck(FsckCmd),

    /// Verify commits and signatures
    Verify(VerifyCmd),

    /// Show repository statistics
    Stats(StatsCmd),

    /// Show reference logs (reflog)
    Reflog(ReflogCmd),

    /// Reset current HEAD to specified state
    Reset(ResetCmd),

    /// Put files back to a saved version, throwing away unsaved changes
    Restore(RestoreCmd),

    /// Revert commits by creating inverse commits
    Revert(RevertCmd),

    /// Manage sparse checkout (partial working tree)
    #[command(name = "sparse-checkout")]
    SparseCheckout(SparseCheckoutCmd),

    /// Show version information
    Version,

    /// Print the clap tree as JSON (parity_contract_test reads it)
    #[command(name = "__cli-tree", hide = true)]
    CliTree,

    /// Generate shell completions
    Completions {
        /// Shell to generate completions for
        #[arg(value_enum)]
        shell: Shell,
    },
}

/// Preprocess CLI arguments for git-compatibility shims:
///
/// 1. `takewhale checkout [-b] <ref>` → `takewhale branch switch [-c] <ref>`
/// 2. `takewhale log -5` → `takewhale log -n 5`
fn preprocess_args(args: Vec<String>) -> Vec<String> {
    // Find the first non-flag positional arg (the subcommand), skipping the binary name.
    // Value-taking global flags (-C, --repository, --color) each consume the next token too.
    let subcmd_pos = {
        let value_flags: &[&str] = &["-C", "--repository", "--color"];
        let mut i = 1usize;
        let mut found = None;
        while i < args.len() {
            let arg = args[i].as_str();
            if value_flags.contains(&arg) {
                i += 2; // skip flag + value
                continue;
            }
            if !arg.starts_with('-') {
                found = Some(i);
                break;
            }
            i += 1;
        }
        found
    };

    if let Some(pos) = subcmd_pos {
        let subcmd = args[pos].as_str();

        // 1. `checkout` / `co` → `branch switch`
        if subcmd == "checkout" || subcmd == "co" {
            let mut result = Vec::with_capacity(args.len() + 2);
            result.extend_from_slice(&args[..pos]); // binary name + any leading flags
            result.push("branch".to_string());
            result.push("switch".to_string());
            for arg in &args[pos + 1..] {
                // git uses -b / --branch to create-and-switch; branch switch uses -c / --create
                if arg == "-b" || arg == "--branch" {
                    result.push("-c".to_string());
                } else {
                    result.push(arg.clone());
                }
            }
            return result;
        }

        // 2. `log -N` / `reflog -N` shorthand → `log -n N` / `reflog -n N`
        if subcmd == "log" || subcmd == "reflog" {
            let cmd_idx = pos;
            let mut result = Vec::with_capacity(args.len() + 2);
            for (i, arg) in args.into_iter().enumerate() {
                if i > cmd_idx
                    && let Some(rest) = arg.strip_prefix('-')
                    && !rest.is_empty()
                    && rest.chars().all(|c| c.is_ascii_digit())
                {
                    result.push("-n".to_string());
                    result.push(rest.to_string());
                    continue;
                }
                result.push(arg);
            }
            return result;
        }

        // 3. Bare subcommands: `branch`, `tag`, `remote` and `lock` with no
        //    positional become `<cmd> list`. A non-verb positional (BUG-006)
        //    becomes `tag create <name>`, `lock create <path>` or
        //    `remote list <word>` (which clap rejects). `branch` leaves
        //    unknown words to clap (BUG-CLI-B2, below).
        let default_action: Option<&'static str> = match subcmd {
            "branch" | "tag" | "lock" => Some("create"),
            "remote" => Some("list"),
            _ => None,
        };
        if let Some(positional_action) = default_action {
            // Known verbs come from clap itself (names AND aliases), so an
            // alias like `tag rm` is never mistaken for a tag name. A
            // hardcoded list here once drifted and missed `ls`/`rm`.
            let is_verb = |s: &str| {
                s == "help"
                    || Cli::command()
                        .find_subcommand(subcmd)
                        .is_some_and(|c| c.find_subcommand(s).is_some())
            };
            // Check if -h/--help appears before any positional argument
            let has_help = args[pos + 1..]
                .iter()
                .take_while(|a| a.starts_with('-'))
                .any(|a| a == "-h" || a == "--help");

            let next_positional = args[pos + 1..]
                .iter()
                .find(|a| !a.starts_with('-'))
                .map(|s| s.as_str());
            let inject: Option<&str> = match next_positional {
                None if has_help => None, // --help → don't inject, let clap show real help
                None => Some("list"),
                Some(s) if is_verb(s) => None,
                // BUG-CLI-B2: an unrecognized word after `branch` used to be
                // silently routed to `create` (so `branch unprotect` created
                // a branch named "unprotect"). `branch`'s own after_help
                // says `branch <name>` isn't valid, so leave unknown words
                // untouched here and let clap reject them as an unrecognized
                // subcommand instead of guessing. `tag`/`remote` keep the
                // create/list sugar.
                Some(_) if subcmd == "branch" => None,
                Some(_) => Some(positional_action),
            };
            if let Some(verb) = inject {
                let mut result = Vec::with_capacity(args.len() + 1);
                result.extend_from_slice(&args[..pos + 1]); // include the subcommand
                result.push(verb.to_string());
                result.extend(args[pos + 1..].iter().cloned());
                return result;
            }
        }
    }

    args
}

/// The filter the CLI should log at, or `None` to stay silent.
///
/// `TAKEWHALE_LOG` wins over `RUST_LOG` so a user can turn on Takewhale's own
/// diagnostics without also lighting up every other crate that reads RUST_LOG.
/// A blank or whitespace-only value counts as unset - `TAKEWHALE_LOG=` is how a
/// shell script "clears" a variable, and treating that as a request to log
/// would spray output into a harness that parses this CLI's stdout.
fn tracing_filter_from_env() -> Option<String> {
    ["TAKEWHALE_LOG", "RUST_LOG"]
        .iter()
        .find_map(|k| std::env::var(k).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tracing_env_tests {
    use super::tracing_filter_from_env;

    /// Serialised: these mutate process-wide env, and cargo runs tests in
    /// parallel threads within one process.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_env(pairs: &[(&str, Option<&str>)], f: impl FnOnce()) {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved: Vec<_> = pairs
            .iter()
            .map(|(k, _)| (*k, std::env::var(k).ok()))
            .collect();
        // takewhale_test_utils wrappers, not raw `unsafe`: this crate forbids
        // unsafe_code, and the helper exists precisely to contain edition-2024's
        // now-unsafe env mutators. Its doc requires callers to serialise access,
        // which ENV_LOCK above does.
        for (k, v) in pairs {
            match v {
                Some(val) => takewhale_test_utils::set_var(k, val),
                None => takewhale_test_utils::remove_var(k),
            }
        }
        f();
        for (k, v) in saved {
            match v {
                Some(val) => takewhale_test_utils::set_var(k, val),
                None => takewhale_test_utils::remove_var(k),
            }
        }
    }

    #[test]
    fn silent_when_neither_var_is_set() {
        with_env(&[("TAKEWHALE_LOG", None), ("RUST_LOG", None)], || {
            assert_eq!(
                tracing_filter_from_env(),
                None,
                "the CLI must stay silent by default; the QA harness parses this output"
            );
        });
    }

    /// `FOO=` is how a script clears a variable. Treating it as "log everything"
    /// would push unexpected output into a harness that parses stdout/stderr.
    #[test]
    fn blank_value_counts_as_unset() {
        with_env(
            &[("TAKEWHALE_LOG", Some("   ")), ("RUST_LOG", None)],
            || {
                assert_eq!(tracing_filter_from_env(), None);
            },
        );
    }

    #[test]
    fn takewhale_log_is_used_when_set() {
        with_env(
            &[("TAKEWHALE_LOG", Some("debug")), ("RUST_LOG", None)],
            || {
                assert_eq!(tracing_filter_from_env().as_deref(), Some("debug"));
            },
        );
    }

    #[test]
    fn rust_log_is_the_fallback() {
        with_env(
            &[("TAKEWHALE_LOG", None), ("RUST_LOG", Some("info"))],
            || {
                assert_eq!(tracing_filter_from_env().as_deref(), Some("info"));
            },
        );
    }

    /// The precedence that matters: turning on Takewhale's diagnostics must not
    /// require inheriting whatever RUST_LOG some other tool set.
    #[test]
    fn takewhale_log_wins_over_rust_log() {
        with_env(
            &[
                ("TAKEWHALE_LOG", Some("trace")),
                ("RUST_LOG", Some("error")),
            ],
            || {
                assert_eq!(tracing_filter_from_env().as_deref(), Some("trace"));
            },
        );
    }
}

/// Exit on a clap error. Under `--machine` a usage error is still one stdout
/// envelope (the flag is read from raw args: parsing failed); `--help` and
/// `--version` are not errors and keep clap's plain output.
fn usage_exit(e: clap::Error, args: &[String]) -> ! {
    if e.use_stderr() && args.iter().any(|a| a == "--machine") {
        output::emit_err("invalid_args", e.render().to_string().trim());
        std::process::exit(2);
    }
    e.exit()
}

fn main() {
    // reqwest is built with `rustls-no-provider`, and google-cloud-auth still
    // links aws-lc-rs, so rustls 0.23 sees two providers and refuses to pick
    // one ("Could not automatically determine the process-level
    // CryptoProvider"). Install ring before any TLS use, matching the server's
    // main(). `_ =` swallows the "already installed" error if a test harness
    // raced us.
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Preprocess args to support git-style -N shorthand (e.g., log -5 → log -n 5)
    let args = preprocess_args(std::env::args().collect());
    // Parse CLI args on the main thread (lightweight, no async needed)
    let matches = Cli::command()
        .try_get_matches_from(&args)
        .unwrap_or_else(|e| usage_exit(e, &args));
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| usage_exit(e, &args));
    let verbose = cli.verbose;

    if cli.machine {
        output::set_machine_mode(true);
        output::set_secret_stdin(cli.secret_stdin);
        console::set_colors_enabled(false);
        console::set_colors_enabled_stderr(false);
        let sub = matches.subcommand_name().unwrap_or("(none)");
        if !matches!(
            sub,
            "status"
                | "ls-files"
                | "version"
                | "log"
                | "show"
                | "branch"
                | "tag"
                | "add"
                | "commit"
                | "init"
                | "media"
                | "remote"
                | "lock"
                | "fetch"
                | "pull"
                | "push"
                | "clone"
                | "merge"
                | "diff"
                | "stash"
                | "reset"
                | "restore"
                | "revert"
                | "download"
                | "auth"
                | "key"
                | "stats"
                | "gc"
                | "fsck"
                | "verify"
                | "config"
                | "sparse-checkout"
                | "rebase"
                | "cherry-pick"
                | "bisect"
                | "reflog"
        ) {
            output::emit_err(
                "json_unsupported",
                &format!("{sub} has no machine output yet"),
            );
            std::process::exit(2);
        }
    }

    // Run async work on a thread with 32MB stack to handle deeply nested
    // async futures on the single-threaded tokio runtime. The add pipeline
    // composes JoinSet → process_single_file → write_chunked_from_file →
    // Oid::from_file_async with large state-machine frames (ChunkerConfig,
    // 64KB hash buffer, mmap handles, HashMap clones) that share one stack.
    // Observed overflow on Windows at 8MB with 3×>70MB PSDs during parallel
    // add. 32MB is comfortably above the measured peak and still cheap.
    const STACK_SIZE: usize = 32 * 1024 * 1024; // 32MB

    let builder = std::thread::Builder::new()
        .name("takewhale-main".into())
        .stack_size(STACK_SIZE);

    let handler = builder
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("Failed to create tokio runtime")
                .block_on(async_main(cli))
        })
        .expect("Failed to spawn main thread");

    match handler.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            if let Some(f) = takewhale_cli::friendly::friendly(&e) {
                if output::machine_mode() {
                    output::emit_err_details(f.code, &f.message, Some(&f.details));
                    std::process::exit(1);
                }
                output::error(&format!("Error: {}", f.message));
                // A locked or denied file is fully explained by the headline, which names
                // it; its Details are only OS error codes. Every other error keeps them:
                // they carry context the headline lacks (remote saved but fetch failed, ...).
                let headline_says_it_all = f.names_file;
                if verbose || !headline_says_it_all {
                    eprintln!("  Details: {}", f.details);
                } else {
                    eprintln!("  Run again with --verbose for the technical details.");
                }
                std::process::exit(1);
            }
            if output::machine_mode() {
                let code = output::error_code(&e);
                output::emit_err(code, &takewhale_cli::friendly::scrubbed_chain(&e));
                std::process::exit(if code == "json_unsupported" { 2 } else { 1 });
            }
            output::error(&format!(
                "Error: {}",
                takewhale_cli::friendly::scrubbed_chain(&e)
            ));
            std::process::exit(1);
        }
        Err(_) => {
            if output::machine_mode() {
                output::emit_err("internal", "takewhale panicked");
            }
            eprintln!("Fatal: takewhale panicked");
            std::process::exit(2);
        }
    }
}

/// UX-2: tell the user what state they may be in when they interrupt.
///
/// The CLI previously had no signal handling at all, so Ctrl-C was a bare
/// process kill: whatever was half-written stayed half-written, with no
/// message and no guidance.
///
/// This does not *cancel* the in-flight operation — that would mean threading
/// cancellation through every command, and a half-cancelled operation is not
/// obviously safer than a completed one. What makes interruption survivable is
/// that the repository's mutable files (index, refs, reflog, upload journal)
/// are now replaced atomically, so an interrupt leaves either the old file or
/// the new one, never a torn mix. This handler's job is to say so, name the
/// recovery commands, and exit with the conventional 128+SIGINT code.
///
/// Caveat: it fires on the async runtime, so a command blocked in long
/// synchronous work (a large hashing loop) may not surface it until that work
/// yields. Interrupting is still safe there — it is just less talkative.
fn spawn_interrupt_handler() {
    tokio::spawn(async {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!();
            output::warning("Interrupted.");
            eprintln!(
                "  Repository files are written atomically, so nothing is left half-written,\n  \
                 but an operation may be only partly applied.\n  \
                 Check with:  takewhale status     (working tree and any operation in progress)\n  \
                 Verify with: takewhale fsck       (object integrity)"
            );
            // 128 + SIGINT(2), the conventional shell exit code.
            std::process::exit(130);
        }
    });
}

#[allow(unsafe_code)] // audited: single-threaded startup, see SAFETY comment at the set_var call site below
async fn async_main(cli: Cli) -> Result<()> {
    // Suppress INFO logs for machine-readable output modes (--json, --prometheus)
    // to avoid mixing log lines with structured data even when stderr is redirected
    let machine_readable = matches!(
        &cli.command,
        Some(Commands::Stats(cmd)) if cmd.json || cmd.prometheus
    );

    // Initialize structured logging
    if !cli.quiet && !machine_readable {
        // An explicit TAKEWHALE_LOG/RUST_LOG wins over the hardcoded level.
        //
        // `LogConfig::get_effective_level()` already falls back to RUST_LOG —
        // but only when `level` is None, and this call site always passed
        // `.with_level(...)`, so that fallback was unreachable from the CLI and
        // there was no way to raise the CLI above `info`.
        //
        // That mattered: a client that hangs mid-operation could not be asked
        // for detail. The pre-bulk hang (see project-client-prebulk-hang) had
        // to be diagnosed from TCP tables and thread wait-states across four
        // campaigns because `debug!` in takewhale-protocol was unreachable.
        // `TAKEWHALE_LOG=debug` now surfaces it.
        //
        // Deliberately NOT a second subscriber: installing one here made a
        // later `init_tracing_with_config` panic with "a global default trace
        // dispatcher has already been set". One subscriber, one place.
        // `pretty` stays the default: a human at a terminal is the CLI's
        // normal caller. `--log-format json` is for the other one -- a build
        // agent or render-farm job whose output is being collected.
        // The flag wins over the env var, matching how `TAKEWHALE_LOG` is
        // resolved a few lines down. Read directly rather than via clap's
        // `env` feature, which this crate does not enable.
        let requested = cli.log_format.clone().or_else(|| {
            std::env::var("TAKEWHALE_LOG_FORMAT")
                .ok()
                .filter(|v| !v.trim().is_empty())
        });
        let format = match requested.as_deref() {
            Some(raw) => LogFormat::parse(raw.trim()).unwrap_or_else(|e| {
                // Not a silent fallback to pretty: a script that asked for
                // json and quietly got pretty produces a log nothing can
                // parse, and finds out downstream.
                eprintln!("error: {e}");
                std::process::exit(2);
            }),
            None => LogFormat::Pretty,
        };
        let mut config = takewhale_observability::LogConfig::new().with_format(format);
        if let Some(filter) = tracing_filter_from_env() {
            config = config.with_level(&filter);
        } else {
            config = config.with_level(if cli.verbose { "info" } else { "warn" });
        }
        takewhale_observability::init_tracing_with_config(config).ok(); // Ignore errors if already initialized
    }

    // Handle color output
    match cli.color.as_str() {
        "never" => console::set_colors_enabled(false),
        "always" => console::set_colors_enabled(true),
        "auto" => {
            // Auto-detect based on terminal capabilities
        }
        _ => {
            eprintln!("Invalid color option: {}", cli.color);
            std::process::exit(1);
        }
    }

    // Set repository path if provided via -C flag.
    // Change working directory so that:
    //   - relative path arguments (e.g. `takewhale -C /repo add file.mp4`) resolve correctly
    //   - `init` without a positional path creates the repo in the -C directory
    if let Some(repo_path) = &cli.repository {
        std::env::set_current_dir(repo_path)
            .with_context(|| format!("Cannot change to directory '{}'", repo_path))?;
        // Set TAKEWHALE_REPO to the resolved absolute path so find_repo_root() works
        // even when called from code that doesn't inspect current_dir() directly.
        if let Ok(cwd) = std::env::current_dir() {
            // SAFETY: runs during CLI startup on the dedicated single-threaded
            // runtime (see the `new_current_thread` runtime built on its own
            // std::thread earlier in main) — before any other thread exists that
            // could read the environment concurrently. No data race is possible.
            unsafe { std::env::set_var("TAKEWHALE_REPO", cwd) };
        }
    }

    // UX-2: arm interrupt handling once startup is done, before any command
    // touches the repository.
    //
    // Placed after the `-C` block deliberately: that block's `set_var` is
    // sound only while no other thread exists to read the environment
    // concurrently, and this spawns one.
    spawn_interrupt_handler();

    // DC-7/D3: name the repository whose at-rest key this process may need.
    // The unlock itself happens in `repo::create_storage_backend`, on the
    // first command that actually builds storage.
    //
    // Ordering is still the whole correctness argument. `SmartCompressor::new()`
    // captures the process key at construction, and every ODB builds one when
    // it is created — so the key must be in place before that. Deferring it to
    // `create_storage_backend` keeps it there: that is where every local ODB's
    // storage comes from, and it runs before the ODB exists.
    //
    // The root is resolved *here* rather than at unlock time on purpose: this
    // runs before any command has had a chance to create a nested repository,
    // so it is the outer, encrypted repo that gets armed — which is what makes
    // `clone`/`init` of a nested repo hit the key-scope guard.
    //
    // Skipped for `key` itself: `key status` must be able to report on a repo
    // it cannot unlock, and `key init` must not be gated on the key it is
    // about to create. Outside a repository (or in one with no key) this is a
    // silent no-op — encryption is opt-in and unconfigured repos must behave
    // exactly as they did before DC-7.
    if !matches!(cli.command, Some(Commands::Key(_)))
        && let Ok(root) = repo::find_repo_root()
    {
        encryption::arm_process_key(root.clone());
        // #154: a partial clone fetches large files from its remote on demand.
        // Not for clone or init, which make a repository rather than use one.
        if !matches!(
            cli.command,
            Some(Commands::Clone(_)) | Some(Commands::Init(_))
        ) {
            partial_fetch::arm(&root)?;
        }
    }

    // Execute command
    match cli.command {
        Some(Commands::Init(cmd)) => cmd.execute().await,
        Some(Commands::Clone(cmd)) => cmd.execute().await,
        Some(Commands::Add(cmd)) => cmd.execute().await,
        Some(Commands::Commit(cmd)) => cmd.execute().await,
        Some(Commands::Config(cmd)) => cmd.execute().await,
        Some(Commands::Push(cmd)) => cmd.execute().await,
        Some(Commands::Pull(cmd)) => cmd.execute().await,
        Some(Commands::Fetch(cmd)) => cmd.execute().await,
        Some(Commands::Download(cmd)) => cmd.execute().await,
        Some(Commands::Media(cmd)) => cmd.execute().await,
        Some(Commands::Remote(cmd)) => cmd.execute().await,
        Some(Commands::Branch(cmd)) => cmd.execute().await,
        Some(Commands::Tag(cmd)) => {
            let repo_path = repo::find_repo_root()?;
            cmd.execute(repo_path).await
        }
        Some(Commands::Lock(cmd)) => cmd.execute().await,
        Some(Commands::Auth(cmd)) => cmd.execute().await,
        Some(Commands::Key(cmd)) => cmd.execute().await,
        Some(Commands::Merge(cmd)) => cmd.execute().await,
        Some(Commands::Rebase(cmd)) => cmd.execute().await,
        Some(Commands::CherryPick(cmd)) => cmd.execute().await,
        Some(Commands::Stash(cmd)) => cmd.execute().await,
        Some(Commands::Bisect(cmd)) => cmd.execute().await,
        Some(Commands::Log(cmd)) => cmd.execute().await,
        Some(Commands::Diff(cmd)) => cmd.execute().await,
        Some(Commands::Show(cmd)) => cmd.execute().await,
        Some(Commands::Status(cmd)) => cmd.execute().await,
        Some(Commands::LsFiles(cmd)) => cmd.execute().await,
        Some(Commands::Gc(cmd)) => cmd.execute().await,
        Some(Commands::Fsck(cmd)) => cmd.execute().await,
        Some(Commands::Verify(cmd)) => cmd.execute().await,
        Some(Commands::Stats(cmd)) => cmd.execute().await,
        Some(Commands::Reflog(cmd)) => cmd.execute().await,
        Some(Commands::Reset(cmd)) => cmd.execute().await,
        Some(Commands::Restore(cmd)) => cmd.execute().await,
        Some(Commands::Revert(cmd)) => cmd.execute().await,
        Some(Commands::SparseCheckout(cmd)) => cmd.execute().await,
        Some(Commands::Version) => {
            if output::machine_mode() {
                return output::emit_ok(&serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "contract": output::MACHINE_CONTRACT_VERSION,
                }));
            }
            print_version();
            Ok(())
        }
        Some(Commands::CliTree) => {
            println!("{}", cli_tree(&Cli::command()));
            Ok(())
        }
        Some(Commands::Completions { shell }) => {
            generate_completions(shell)?;
            Ok(())
        }
        None => {
            output::header("Takewhale - Git for Media Files");
            println!();
            println!("Usage: takewhale [OPTIONS] <COMMAND>");
            println!();
            println!("Available commands:");
            println!("  init         Initialize a new Takewhale repository");
            println!("  clone        Clone a repository into a new directory");
            println!("  add          Stage file contents for commit");
            println!("  commit       Record changes to the repository");
            println!("  config       Get and set repository configuration");
            println!("  push         Update remote references");
            println!("  pull         Fetch and integrate remote changes");
            println!("  fetch        Fetch remote changes without merging");
            println!("  download     Download a single file from a remote repository by path");
            println!("  media        Inspect media file metadata (image/video/audio/PSD/3D)");
            println!("  remote       Manage remote repositories");
            println!("  branch       Manage branches");
            println!("  tag          Manage tags");
            println!("  merge        Merge branches");
            println!("  rebase       Rebase commits");
            println!("  cherry-pick  Apply changes from existing commits");
            println!("  stash        Stash changes in working directory");
            println!("  bisect       Find commit that introduced a bug using binary search");
            println!("  log          Show commit history");
            println!("  diff         Show changes between commits");
            println!("  show         Show object information");
            println!("  status       Show working tree status");
            println!("  ls-files     List every file in the working folder with its status");
            println!("  reflog       Show history of ref updates");
            println!("  reset        Reset current HEAD to a given state");
            println!("  restore      Put files back to a saved version");
            println!("  revert       Revert existing commits");
            println!("  lock         Lock files against concurrent edits");
            println!("  auth         Manage server credentials");
            println!("  key          Manage at-rest encryption for this repository");
            println!("  gc           Clean up repository");
            println!("  fsck         Check repository integrity");
            println!("  verify       Verify commits and signatures");
            println!("  stats        Show repository statistics");
            println!("  sparse-checkout  Manage sparse checkout (partial working tree)");
            println!();
            println!("Run 'takewhale <COMMAND> --help' for command-specific help");
            Ok(())
        }
    }
}

fn print_version() {
    println!("takewhale {}", env!("CARGO_PKG_VERSION"));
    println!("rust-version: {}", env!("CARGO_PKG_RUST_VERSION"));
    println!("license: {}", env!("CARGO_PKG_LICENSE"));
}

/// The clap tree as JSON: `{name, hidden, args: [{id, value_name, long, short, positional,
/// takes_value, possible_values, help, hidden, global}], subcommands: [...]}`.
fn cli_tree(cmd: &clap::Command) -> serde_json::Value {
    let args: Vec<_> = cmd
        .get_arguments()
        .map(|a| {
            serde_json::json!({
                "id": a.get_id().as_str(),
                "value_name": a.get_value_names().and_then(|v| v.first()).map(|v| v.to_string()),
                "long": a.get_long(),
                "short": a.get_short().map(String::from),
                "positional": a.is_positional(),
                "takes_value": a.get_action().takes_values(),
                "possible_values": a.get_possible_values().iter().map(|v| v.get_name().to_string()).collect::<Vec<_>>(),
                "help": a.get_help().map(|h| h.to_string()),
                "hidden": a.is_hide_set(),
                "global": a.is_global_set(),
            })
        })
        .collect();
    serde_json::json!({
        "name": cmd.get_name(),
        "hidden": cmd.is_hide_set(),
        "args": args,
        "subcommands": cmd.get_subcommands().map(cli_tree).collect::<Vec<_>>(),
    })
}

fn generate_completions(shell: Shell) -> Result<()> {
    let mut cmd = Cli::command();
    generate(shell, &mut cmd, "takewhale", &mut io::stdout());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pre(args: &[&str]) -> Vec<String> {
        preprocess_args(args.iter().map(|s| s.to_string()).collect())
    }

    /// Subcommand aliases (`tag rm`, `tag ls`, `lock ls`) are verbs, not
    /// names: the create-sugar must not wrap them (`tag rm v1` once became
    /// `tag create rm v1`). A bare name still gets the sugar.
    #[test]
    fn shorthand_leaves_aliases_alone() {
        assert_eq!(pre(&["m", "tag", "rm", "v1"]), ["m", "tag", "rm", "v1"]);
        assert_eq!(pre(&["m", "tag", "ls"]), ["m", "tag", "ls"]);
        assert_eq!(pre(&["m", "lock", "ls"]), ["m", "lock", "ls"]);
        assert_eq!(pre(&["m", "tag", "v1"]), ["m", "tag", "create", "v1"]);
        assert_eq!(pre(&["m", "tag"]), ["m", "tag", "list"]);
        assert!(Cli::try_parse_from(pre(&["m", "tag", "rm", "v1"])).is_ok());
    }

    /// `--server` is a subcommand-local flag (declared on `LoginOpts`), not
    /// a value-taking *global* flag, so `preprocess_args` needs no change
    /// for it to parse correctly (see the `preprocess_args` doc comment).
    #[test]
    fn auth_login_with_server_flag_parses() {
        let cli = Cli::try_parse_from([
            "takewhale",
            "auth",
            "login",
            "--server",
            "https://example.com:3000",
        ]);
        assert!(cli.is_ok(), "{:?}", cli.err());
    }

    /// UX-8: bare `takewhale` prints a hand-maintained command list, and it had
    /// silently fallen five commands behind the actual CLI (`lock`, `auth`,
    /// `reflog`, `reset`, `revert` were all missing, so a user reading the
    /// default output would not know they existed).
    ///
    /// Adding the missing five fixes today; this test fixes the *class*, by
    /// failing the moment a new subcommand is added without being listed.
    /// The listing is `println!`s rather than clap's own help, so nothing
    /// else keeps the two in step.
    #[test]
    fn no_args_listing_covers_every_subcommand() {
        let source = include_str!("main.rs");

        // The block of `println!("  <name>  ...")` lines in the `None` arm.
        let listed: Vec<String> = source
            .lines()
            .filter_map(|l| l.trim().strip_prefix("println!(\"  "))
            .filter_map(|rest| rest.split_whitespace().next())
            .map(|name| name.to_string())
            .collect();
        assert!(
            listed.len() > 10,
            "failed to locate the command listing; got {listed:?}"
        );

        let cmd = Cli::command();
        let mut missing = Vec::new();
        for sub in cmd.get_subcommands() {
            let name = sub.get_name();
            // Plumbing, not workflow: `help` and `completions` are clap's,
            // and `version` is reachable as `--version`, which clap already
            // advertises in its own help output.
            if matches!(name, "help" | "completions" | "version") || sub.is_hide_set() {
                continue;
            }
            if !listed.iter().any(|l| l == name) {
                missing.push(name.to_string());
            }
        }
        assert!(
            missing.is_empty(),
            "bare `takewhale` does not list these commands, so users cannot \
                discover them: {missing:?}"
        );
    }
}
