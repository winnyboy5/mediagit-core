// SPDX-License-Identifier: BUSL-1.1
// Copyright (C) 2025-2026 Aswin Krishnamoorthy

//! Logging initialization and setup.
//!
//! This module provides functions to initialize the tracing system with
//! different configurations and output formats.

use crate::config::{LogConfig, LogError, LogFormat, LogOutput};
use std::io;
use tracing_subscriber::fmt::format::FmtSpan;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, fmt};

/// Initialize tracing with the specified format and optional log level.
///
/// This is a convenience function that uses default configuration except
/// for the format and log level.
///
/// # Arguments
///
/// * `format` - The output format for logs
/// * `level` - Optional log level (e.g., "info", "debug"). If None, uses RUST_LOG env var
///
/// # Example
///
/// ```ignore
/// use takewhale_observability::{init_tracing, LogFormat};
///
/// #[tokio::main]
/// async fn main() {
///     init_tracing(LogFormat::Pretty, Some("debug")).unwrap();
///     tracing::info!("Application started");
/// }
/// ```
pub fn init_tracing(format: LogFormat, level: Option<&str>) -> Result<(), LogError> {
    let config = LogConfig::new()
        .with_format(format)
        .with_level(level.unwrap_or("info"));
    init_tracing_with_config(config)
}

/// Initialize tracing with a detailed configuration.
///
/// # Arguments
///
/// * `config` - The logging configuration
///
/// # Example
///
/// ```ignore
/// use takewhale_observability::{init_tracing_with_config, LogConfig, LogFormat};
///
/// #[tokio::main]
/// async fn main() {
///     let config = LogConfig::new()
///         .with_format(LogFormat::Json)
///         .with_level("debug")
///         .with_timestamps(true);
///
///     init_tracing_with_config(config).unwrap();
///     tracing::info!("Application started");
/// }
/// ```
pub fn init_tracing_with_config(config: LogConfig) -> Result<(), LogError> {
    let env_filter = build_env_filter(&config)?;
    let registry = Registry::default().with(env_filter);

    match config.format {
        LogFormat::Pretty => {
            let layer = fmt::layer()
                .with_writer(get_writer(&config.output))
                .with_target(config.include_targets)
                .with_thread_ids(config.include_thread_ids)
                .with_thread_names(false)
                .with_span_events(FmtSpan::ACTIVE);
            // No `.pretty()`: it prints `at file:line` source locations, which
            // are noise for a user. Colour only when the stream is a terminal.
            let ansi = colour_on(&config);

            if config.use_timestamps {
                registry
                    .with(layer.with_timer(fmt::time::SystemTime).with_ansi(ansi))
                    .init();
            } else {
                registry.with(layer.without_time().with_ansi(ansi)).init();
            }
        }
        LogFormat::Full => {
            // Deliberately the bare `fmt::layer()` with nothing configured on
            // it. This variant exists to reproduce, byte for byte, what
            // `takewhale-server` emitted before it was wired to this crate, so
            // that wiring it up could not change the shape of a single log
            // line. Applying `with_target`/`with_thread_ids`/timer settings
            // here would defeat that; the other variants are where the knobs
            // apply.
            //
            // The one exception is colour: the bare layer always wrote ANSI
            // escapes, so when the desktop app (or a log file, or a service
            // manager) captured the server's output it showed `[2m...[0m`
            // garbage. Colour only when the stream is a real terminal.
            registry
                .with(
                    fmt::layer()
                        .with_writer(get_writer(&config.output))
                        .with_ansi(colour_on(&config)),
                )
                .init();
        }
        LogFormat::Compact => {
            let layer = fmt::layer()
                .with_writer(get_writer(&config.output))
                .with_target(config.include_targets)
                .with_thread_ids(config.include_thread_ids)
                .with_thread_names(false)
                .with_span_events(FmtSpan::CLOSE)
                .compact();

            // As for Pretty: colour only when the stream is a terminal, so a
            // pipe or a log file never gets escape codes.
            let ansi = colour_on(&config);
            if config.use_timestamps {
                registry
                    .with(layer.with_timer(fmt::time::SystemTime).with_ansi(ansi))
                    .init();
            } else {
                registry.with(layer.without_time().with_ansi(ansi)).init();
            }
        }
        LogFormat::Json => {
            let layer = fmt::layer()
                .with_writer(get_writer(&config.output))
                .json()
                .with_target(config.include_targets)
                .with_thread_ids(config.include_thread_ids)
                .with_thread_names(true)
                .with_span_events(FmtSpan::FULL);

            if config.use_timestamps {
                registry
                    .with(layer.with_timer(fmt::time::SystemTime))
                    .init();
            } else {
                registry.with(layer.without_time()).init();
            }
        }
    }

    Ok(())
}

/// Whether log lines carry ANSI colour (#187): only on a real terminal, only
/// when the config allows it, and never when `NO_COLOR` is set to anything
/// non-empty (<https://no-color.org>).
fn colour_on(config: &LogConfig) -> bool {
    colour_allowed(
        config.use_color,
        std::env::var_os("NO_COLOR").as_deref(),
        stream_is_terminal(&config.output),
    )
}

fn colour_allowed(use_color: bool, no_color: Option<&std::ffi::OsStr>, terminal: bool) -> bool {
    use_color && terminal && no_color.is_none_or(|v| v.is_empty())
}

fn stream_is_terminal(output: &LogOutput) -> bool {
    use std::io::IsTerminal;
    match output {
        LogOutput::Stdout => io::stdout().is_terminal(),
        LogOutput::Stderr => io::stderr().is_terminal(),
    }
}

/// A `MakeWriter` over stdout/stderr that allocates nothing per event.
///
/// WHY THIS IS NOT A `Box`. It was: `get_writer` returned
/// `fn() -> Box<dyn io::Write + Send>`, so every log event heap-allocated a box
/// and wrote through a vtable. That is a cost per LINE, and the server logs at
/// `takewhale_server=debug,tower_http=debug` -- one span per HTTP request -- so
/// on a push issuing thousands of chunk requests it is thousands of
/// allocations.
///
/// It also arrived as a silent regression. Before the server was wired to this
/// crate it used a bare `fmt::layer()`, whose default writer is `io::stdout`
/// with neither an allocation nor dynamic dispatch. Wiring the crate up kept
/// the OUTPUT byte-identical and quietly changed the COST, which is exactly the
/// kind of "refactor" that shows up later as a throughput number nobody can
/// explain.
///
/// `EitherWriter` keeps the choice of stream without erasing the type, so the
/// write is a direct call again.
#[derive(Clone, Copy, Debug)]
struct StdStreamWriter(LogOutput);

impl tracing_subscriber::fmt::MakeWriter<'_> for StdStreamWriter {
    type Writer = tracing_subscriber::fmt::writer::EitherWriter<io::Stdout, io::Stderr>;

    fn make_writer(&self) -> Self::Writer {
        use tracing_subscriber::fmt::writer::EitherWriter;
        match self.0 {
            LogOutput::Stdout => EitherWriter::A(io::stdout()),
            LogOutput::Stderr => EitherWriter::B(io::stderr()),
        }
    }
}

/// Get the writer for the specified output.
fn get_writer(output: &LogOutput) -> StdStreamWriter {
    StdStreamWriter(*output)
}

/// Build an environment filter for the given configuration
fn build_env_filter(config: &LogConfig) -> Result<EnvFilter, LogError> {
    let level_str = config.get_effective_level();

    EnvFilter::try_new(&level_str).map_err(|e| {
        LogError::ConfigError(format!("Failed to parse log filter '{}': {}", level_str, e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Note: Tests that initialize the global subscriber are not included here
    // because once a global default is set, it cannot be changed in tests.
    // See integration_tests.rs for those tests.

    #[test]
    fn test_env_filter_parsing() {
        // Test just the filter parsing logic
        let result = build_env_filter(&LogConfig::new().with_level("debug"));
        assert!(result.is_ok());
    }

    #[test]
    fn no_color_turns_colour_off() {
        use std::ffi::OsStr;
        assert!(colour_allowed(true, None, true));
        assert!(!colour_allowed(true, Some(OsStr::new("1")), true));
        assert!(!colour_allowed(true, Some(OsStr::new("anything")), true));
        // An empty NO_COLOR does not count, per no-color.org.
        assert!(colour_allowed(true, Some(OsStr::new("")), true));
        assert!(
            !colour_allowed(true, None, false),
            "never colour a pipe or file"
        );
        assert!(!colour_allowed(false, None, true), "--color never wins");
    }

    #[test]
    fn test_valid_trace_level() {
        let result = build_env_filter(&LogConfig::new().with_level("trace"));
        assert!(result.is_ok());
    }
}
