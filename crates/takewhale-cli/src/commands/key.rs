// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Manage this repository's at-rest encryption key (DC-7/D2).
//!
//! Thin CLI over [`crate::encryption`], which owns the on-disk format and the
//! master-key precedence. Nothing here prints, logs, or returns key material —
//! not the repo key, not the master key, not a prefix of either.

use crate::encryption;
use crate::output;
use crate::repo::find_repo_root;
use anyhow::Result;
use clap::{Parser, Subcommand};
use serde::Serialize;
use std::path::PathBuf;
use takewhale_security::Zeroizing;

/// `--machine` data for `key`. Only `key init` ever carries `recovery_code`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(export, export_to = "../../../ui/src/api/generated/"))]
pub struct KeyReport {
    /// `init`, `status`, `recover` or `rotate-master`.
    pub action: String,
    /// A key file exists for this repository.
    pub enabled: bool,
    /// How the master key is supplied on this machine; `None` when off or
    /// when no master key is available (objects cannot currently be read).
    pub source: Option<String>,
    pub wrapped_key: Option<String>,
    pub recovery_slot: Option<bool>,
    /// One-time recovery code, `init` only. Show it once; it is not stored.
    pub recovery_code: Option<String>,
}

/// Manage at-rest encryption for this repository
#[derive(Parser, Debug)]
#[command(after_help = "EXAMPLES:
    # Turn on at-rest encryption for this repository
    takewhale key init

    # Show whether this repository is encrypted, and how it unlocks
    takewhale key status

    # Use a key file instead of the OS keychain
    TAKEWHALE_ENCRYPTION_KEYFILE=/media/usb/takewhale.key takewhale key init

    # Master key lost — get back in with the code printed at `key init`
    takewhale key recover

    # Master key compromised, or just changing where it lives
    takewhale key rotate-master --new-keyfile /media/usb/new.key

NOTES:
    Encryption is enabled at creation or not at all: `key init` refuses on a
    repository that already holds objects, because sealing what is already there
    means rewriting every object, and a half-encrypted repository cannot make the
    promise the word implies.

    `key rotate-master` replaces the master key that protects the repository key.
    The repository key itself is unchanged, so nothing is rewritten and the
    recovery code keeps working. There is no way to replace the repository key,
    and no way to remove encryption: both would have to rewrite every object.

    The master key is not stored in the repository. `key init` prints a one-time
    recovery code which is the only other way in; if both are lost, the objects
    cannot be recovered by Takewhale or by anyone else.")]
pub struct EncryptionKeyCmd {
    #[command(subcommand)]
    pub subcommand: KeySubcommand,
}

#[derive(Subcommand, Debug)]
pub enum KeySubcommand {
    /// Generate and store this repository's encryption key
    Init,

    /// Show whether this repository is encrypted and how it unlocks
    Status,

    /// Unlock with the recovery code and re-wrap under this machine's master key
    Recover(RecoverOpts),

    /// Re-lock this repository's key under a new master key
    ///
    /// Changes only what protects the key, not the key itself, so no object is
    /// rewritten and the recovery code keeps working. Use it after a stolen
    /// laptop, to change a passphrase, or to move between the OS keychain and a
    /// keyfile.
    ///
    /// This does NOT replace the repository's encryption key. Doing that would
    /// mean re-encrypting every object, which is not supported yet.
    RotateMaster(RotateMasterOpts),
}

/// Re-lock this repository's key under a new master key
#[derive(Parser, Debug)]
pub struct RotateMasterOpts {
    /// Key file holding the new master key
    ///
    /// Needed when rotating from one key file to another: unwrapping the old
    /// key and choosing the new one both read TAKEWHALE_ENCRYPTION_KEYFILE, so
    /// the destination has to be named separately. Omit it to let the new
    /// master come from the usual sources — the OS keychain, or a passphrase.
    #[arg(long, value_name = "PATH")]
    pub new_keyfile: Option<PathBuf>,
}

/// Unlock with the recovery code and re-wrap under this machine's master key
#[derive(Parser, Debug)]
pub struct RecoverOpts {
    /// The recovery code. Prompted for if omitted — which is the better way to
    /// supply it, since an argument lands in shell history.
    #[arg(value_name = "CODE")]
    pub code: Option<String>,
}

impl EncryptionKeyCmd {
    pub async fn execute(&self) -> Result<()> {
        let repo_root = find_repo_root()?;
        match &self.subcommand {
            KeySubcommand::Init => {
                let outcome = encryption::init_repo_key(&repo_root)?;
                if output::machine_mode() {
                    // The one-time recovery code is part of the envelope: the
                    // caller must show it to the user, there is no second chance.
                    return output::emit_ok(&KeyReport {
                        action: "init".into(),
                        enabled: true,
                        source: Some(outcome.source.describe().to_string()),
                        wrapped_key: Some(
                            encryption::key_file_path(&repo_root).display().to_string(),
                        ),
                        recovery_slot: Some(true),
                        recovery_code: Some(outcome.recovery_code.to_string()),
                    });
                }
                output::success("At-rest encryption enabled for this repository");
                println!("  Master key: {}", outcome.source.describe());
                println!(
                    "  Wrapped key: {}",
                    encryption::key_file_path(&repo_root).display()
                );
                println!();

                // The one deliberate display of key material in the whole
                // feature. Written to stdout and nowhere else: not tracing, not
                // the key file, not the clipboard. There is no second chance to
                // show it, so it is framed to look like something to copy.
                println!("  ┌─ RECOVERY CODE ─ write this down now ─────────────┐");
                println!("     {}", outcome.recovery_code.as_str());
                println!("  └───────────────────────────────────────────────────┘");
                println!(
                    "  This is the only time it is shown, and the only way back in if the\n  \
                     master key is lost. It is not stored anywhere."
                );
                println!();

                output::warning(
                    "Objects written from now on are encrypted. Lose both the master key \
                     and the recovery code and they cannot be recovered.",
                );
                if matches!(outcome.source, encryption::MasterSource::Passphrase) {
                    println!(
                        "  You will be asked for this passphrase by every command that reads \
                         or writes objects."
                    );
                }
                Ok(())
            }
            KeySubcommand::Recover(opts) => {
                if output::machine_mode() && opts.code.is_some() {
                    return Err(output::CodedError::new(
                        "invalid_args",
                        "pass the recovery code on stdin with --secret-stdin, not as an argument",
                    )
                    .into());
                }
                let code = match opts.code.clone() {
                    Some(code) => Zeroizing::new(code),
                    None => {
                        if let Some(line) = output::read_secret_line("recovery code")? {
                            line
                        } else {
                            output::ensure_interactive("recovery code")?;
                            Zeroizing::new(
                                dialoguer::Password::new()
                                    .with_prompt("Recovery code")
                                    .interact()?,
                            )
                        }
                    }
                };
                let source = encryption::recover_repo_key(&repo_root, &code)?;
                if output::machine_mode() {
                    return output::emit_ok(&KeyReport {
                        action: "recover".into(),
                        enabled: true,
                        source: Some(source.describe().to_string()),
                        wrapped_key: Some(
                            encryption::key_file_path(&repo_root).display().to_string(),
                        ),
                        recovery_slot: Some(true),
                        recovery_code: None,
                    });
                }
                output::success("Repository unlocked and re-wrapped");
                println!("  Master key: {}", source.describe());
                println!("  Your recovery code is unchanged — keep it.");
                Ok(())
            }
            KeySubcommand::RotateMaster(opts) => {
                let source =
                    encryption::rotate_master_key(&repo_root, opts.new_keyfile.as_deref())?;
                if output::machine_mode() {
                    return output::emit_ok(&KeyReport {
                        action: "rotate-master".into(),
                        enabled: true,
                        source: Some(source.describe().to_string()),
                        wrapped_key: Some(
                            encryption::key_file_path(&repo_root).display().to_string(),
                        ),
                        recovery_slot: Some(encryption::has_recovery_slot(&repo_root)?),
                        recovery_code: None,
                    });
                }
                output::success("Master key rotated");
                println!("  Master key: {}", source.describe());
                println!(
                    "  Wrapped key: {}",
                    encryption::key_file_path(&repo_root).display()
                );
                println!("  Your recovery code is unchanged — keep it.");
                println!();
                // Worth saying plainly: someone rotating after a compromise may
                // assume this re-encrypted the repository. It did not, and the
                // difference matters if the old master leaked alongside a copy
                // of the object store.
                println!(
                    "  This replaced the master key that protects the repository key.\n  \
                     The repository key itself is unchanged, so no object was rewritten."
                );
                Ok(())
            }
            KeySubcommand::Status => {
                if output::machine_mode() {
                    let enabled = encryption::has_key(&repo_root);
                    return output::emit_ok(&KeyReport {
                        action: "status".into(),
                        enabled,
                        // Unlock source on this machine; None if it cannot unlock.
                        source: if enabled {
                            encryption::available_master_source(&repo_root)?
                                .map(|s| s.describe().to_string())
                        } else {
                            None
                        },
                        wrapped_key: enabled
                            .then(|| encryption::key_file_path(&repo_root).display().to_string()),
                        recovery_slot: if enabled {
                            Some(encryption::has_recovery_slot(&repo_root)?)
                        } else {
                            None
                        },
                        recovery_code: None,
                    });
                }
                if !encryption::has_key(&repo_root) {
                    println!("At-rest encryption: off");
                    // Say the condition, not just the command. Suggesting
                    // `key init` to someone whose repository already holds
                    // objects sends them to a refusal with no warning.
                    println!("  Run `takewhale key init` to enable it -- possible only while the");
                    println!("  repository is still empty, since sealing existing objects would");
                    println!("  mean rewriting every one of them.");
                    return Ok(());
                }
                println!("At-rest encryption: on");
                println!(
                    "  Wrapped key: {}",
                    encryption::key_file_path(&repo_root).display()
                );
                match encryption::available_master_source(&repo_root)? {
                    Some(source) => println!("  Unlocks with: {}", source.describe()),
                    None => output::warning(
                        "No master key is available on this machine — objects in this \
                         repository cannot currently be read.",
                    ),
                }
                if encryption::has_recovery_slot(&repo_root)? {
                    println!("  Recovery slot: present (`takewhale key recover`)");
                } else {
                    println!("  Recovery slot: none — the master key is the only way in");
                }
                Ok(())
            }
        }
    }
}
