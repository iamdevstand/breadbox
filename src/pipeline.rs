//! Build orchestration.
//!
//! The pipeline resolves host dependencies, runs configured cargo gates, builds the
//! binary once, prepares shared component artifacts, then builds each selected
//! format. Failures are recorded in [`BuildReport`] so the final summary reflects
//! what actually ran.

use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::build_config::BuildConfig;
use crate::cancel;
use crate::clippy_gate::ClippyMode;
use crate::components;
use crate::dependencies;
use crate::formats::{Format, required_dependencies};
use crate::output;
use crate::report::{BuildOutcome, BuildReport, StepRef};
use crate::test_gate::TestMode;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Per-format build input shared by format builders and component hooks.
pub struct BuildContext<'a> {
    pub config: &'a BuildConfig,
    pub temp: &'a Path,
    pub format: Format,
}

/// Temporary build workspace removed on drop unless explicitly retained.
struct TempDir {
    path: PathBuf,
    keep: bool,
}

impl TempDir {
    /// Creates a unique temp directory for a build run.
    fn new() -> Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "breadbox-build.{}-{}-{}",
            std::process::id(),
            nanos,
            sequence
        ));
        fs::create_dir(&path)
            .with_context(|| format!("cannot create temporary directory: {}", path.display()))?;
        Ok(Self { path, keep: false })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    /// Prevents cleanup and returns the directory path for diagnostics.
    fn into_path(mut self) -> PathBuf {
        self.keep = true;
        self.path.clone()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Runs the full build pipeline and prints a summary.
///
/// Returns an error for build failures. Interrupt requests are surfaced via the
/// process exit code in the CLI layer after a canceled summary is printed.
pub fn run(config: &BuildConfig) -> Result<()> {
    let mut report = BuildReport::new(
        config.formats.iter().map(|format| format.name),
        config.tests_enabled(),
        config.clippy_enabled(),
    );
    let result = run_steps(config, &mut report);
    if !cancel::requested()
        && let Err(error) = &result
    {
        let reason = if config.test_mode == TestMode::Block && report.is_test_failed() {
            Some("test failed")
        } else if config.clippy_mode == ClippyMode::Block && report.is_clippy_failed() {
            Some("clippy failed")
        } else if report.is_binary_failed() {
            Some("binary failed")
        } else if report.has_format_failure() {
            Some("format failed")
        } else {
            None
        };
        if let Some(reason) = reason {
            report.mark_unattempted(reason);
        } else {
            report.fail_setup(short_error(error));
            report.mark_unattempted("setup failed");
        }
    }
    let outcome = if cancel::requested() {
        report.cancel_pending();
        BuildOutcome::Interrupted
    } else if result.is_err() {
        BuildOutcome::Failed
    } else {
        BuildOutcome::Succeeded
    };
    output::build_summary(&report, outcome, config);
    result
}

/// Executes pipeline stages in order and records step outcomes.
///
/// Gate failures honor `warn`/`block` modes. Format builds continue after a
/// non-interrupt failure so other formats can be attempted. Temp files are kept
/// on format failure or `--keep-temp`.
fn run_steps(config: &BuildConfig, report: &mut BuildReport) -> Result<()> {
    cancel::abort_if_requested()?;
    check_dependencies(config)?;
    if config.tests_enabled() {
        let result = step(report, StepRef::Test, || cargo_test(config));
        match result {
            Ok(()) => {}
            Err(error) if cancel::requested() => return Err(error),
            Err(error) => match config.test_mode {
                TestMode::Warn => output::warning(&format!(
                    "tests failed, continuing: {}",
                    short_error(&error)
                )),
                TestMode::Block => return Err(error),
                TestMode::Off => unreachable!(),
            },
        }
    }
    if config.clippy_enabled() {
        let result = step(report, StepRef::Clippy, || cargo_clippy(config));
        match result {
            Ok(()) => {}
            Err(error) if cancel::requested() => return Err(error),
            Err(error) => match config.clippy_mode {
                ClippyMode::Warn => output::warning(&format!(
                    "clippy failed, continuing: {}",
                    short_error(&error)
                )),
                ClippyMode::Block => return Err(error),
                ClippyMode::Off => unreachable!(),
            },
        }
    }
    step(report, StepRef::Binary, || cargo_build(config))?;

    fs::create_dir_all(&config.out_dir).with_context(|| {
        format!(
            "cannot create output directory: {}",
            config.out_dir.display()
        )
    })?;

    let temp = TempDir::new()?;
    let temp_path = temp.path().to_path_buf();
    let mut format_failed = false;

    let result = (|| {
        if cancel::requested() {
            return Err(cancel::interrupted());
        }
        components::prepare(config, &temp_path)?;

        let mut failed = Vec::new();
        for format in &config.formats {
            if cancel::requested() {
                return Err(cancel::interrupted());
            }

            let context = BuildContext {
                config,
                temp: &temp_path,
                format: *format,
            };
            let result = step(report, StepRef::Format(format.name), || {
                format.build(&context)
            });
            match result {
                Ok(path) => report.artifact(format.name, &path),
                Err(error) => {
                    if cancel::is_interrupted(&error) {
                        return Err(error);
                    }
                    format_failed = true;
                    failed.push((format.name, error));
                }
            }
        }

        if cancel::requested() {
            return Err(cancel::interrupted());
        }
        if failed.is_empty() {
            return Ok(());
        }

        let names = failed
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ");
        let details = failed
            .iter()
            .map(|(name, error)| format!("{name}: {error:#}"))
            .collect::<Vec<_>>()
            .join("\n");
        bail!("build failed for {names}:\n{details}")
    })();

    if config.keep_temp || format_failed {
        let reason = if format_failed {
            "format failure"
        } else {
            "--keep-temp"
        };
        let kept = temp.into_path();
        report.temp_retained(&kept, reason);
    }
    result
}

fn short_error(error: &anyhow::Error) -> String {
    let text = error.to_string();
    let first = text.lines().next().unwrap_or_default().trim();
    if first.is_empty() {
        error.root_cause().to_string()
    } else {
        first.to_string()
    }
}

/// Validates host tools required by the selected formats/config.
fn check_dependencies(config: &BuildConfig) -> Result<()> {
    let dependencies = required_dependencies(&config.formats, &config.breadbox.formats);
    dependencies::require(&config.project_root, &dependencies)
}

/// Builds a cargo command with shared project/profile/target/lock settings.
fn cargo_command(config: &BuildConfig, subcommand: &str) -> Command {
    let mut command = Command::new("cargo");
    command.arg(subcommand);
    if config.profile == "release" {
        command.arg("--release");
    } else {
        command.arg("--profile").arg(&config.profile);
    }
    if config.locked {
        command.arg("--locked");
    }
    if config.cargo_features.no_default_features {
        command.arg("--no-default-features");
    }
    if config.cargo_features.all_features {
        command.arg("--all-features");
    }
    if !config.cargo_features.features.is_empty() {
        command
            .arg("--features")
            .arg(config.cargo_features.features.join(","));
    }
    command
        .arg("--manifest-path")
        .arg(&config.manifest_path)
        .arg("--target-dir")
        .arg(config.target_dir())
        .current_dir(&config.project_root);
    command
}

fn cargo_build_command(config: &BuildConfig) -> Command {
    let mut command = cargo_command(config, "build");
    command.arg("--bin").arg(&config.manifest.binary_name);
    command
}

fn cargo_build(config: &BuildConfig) -> Result<()> {
    execute(&mut cargo_build_command(config)).with_context(|| "cargo build failed")
}

fn cargo_test(config: &BuildConfig) -> Result<()> {
    execute(&mut cargo_command(config, "test")).with_context(|| "cargo test failed")
}

fn cargo_clippy(config: &BuildConfig) -> Result<()> {
    let mut command = cargo_command(config, "clippy");
    command
        .arg("--all-targets")
        .arg("--")
        .arg("-D")
        .arg("warnings");
    execute(&mut command).with_context(|| "cargo clippy failed")
}

/// Runs a child process while polling for cancellation.
///
/// On cancellation the child is killed and an interrupted error is returned.
pub(crate) fn execute(command: &mut Command) -> Result<()> {
    let description = describe(command);
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to run {description}"))?;
    loop {
        if cancel::requested() {
            let _ = child.kill();
            let _ = child.wait();
            thread::sleep(Duration::from_millis(50));
            return Err(cancel::interrupted());
        }

        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("cannot check {description}"))?
        {
            if !status.success() {
                let code = status.code().unwrap_or(-1);
                let program = command.get_program().to_string_lossy();
                bail!("{program} failed with exit code {code}");
            }
            return Ok(());
        }

        thread::sleep(Duration::from_millis(50));
    }
}

fn describe(command: &Command) -> String {
    let mut parts = vec![command.get_program().to_string_lossy().into_owned()];
    parts.extend(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    parts.join(" ")
}

/// Runs a named report step with timing/output and cancellation-aware status updates.
fn step<T, F>(report: &mut BuildReport, id: StepRef<'_>, action: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    cancel::abort_if_requested()?;
    output::step_start(id);
    let started = Instant::now();
    let result = action();
    let elapsed = started.elapsed();
    output::step_finish(id, elapsed);
    let canceled = cancel::requested();
    match result {
        Ok(_) if canceled => {
            report.cancel(id, elapsed);
            Err(cancel::interrupted())
        }
        Ok(value) => {
            report.succeed(id, elapsed);
            Ok(value)
        }
        Err(error) if canceled && cancel::is_interrupted(&error) => {
            report.cancel(id, elapsed);
            Err(error)
        }
        Err(error) => {
            report.fail(id, elapsed, short_error(&error));
            Err(error)
        }
    }
}
