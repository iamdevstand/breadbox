use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::build_config::BuildConfig;
use crate::dependencies;
use crate::formats::{Format, required_dependencies};
use crate::output;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct BuildContext<'a> {
    pub config: &'a BuildConfig,
    pub temp: &'a Path,
    pub format: Format,
}

struct TempDir {
    path: PathBuf,
    keep: bool,
}

impl TempDir {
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

    fn keep(mut self) -> PathBuf {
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

pub fn run(config: &BuildConfig) -> Result<()> {
    output::banner();
    check_dependencies(config)?;
    step("Building binary", || cargo_build(config))?;

    fs::create_dir_all(&config.out_dir).with_context(|| {
        format!(
            "cannot create output directory: {}",
            config.out_dir.display()
        )
    })?;

    let temp = TempDir::new()?;
    let temp_path = temp.path().to_path_buf();
    output::temp(&temp_path);

    let mut failed = Vec::new();
    for format in &config.formats {
        let context = BuildContext {
            config,
            temp: &temp_path,
            format: *format,
        };
        let label = format!("Building {}", format.name().to_uppercase());
        if let Err(error) = step(&label, || format.build(&context)) {
            failed.push((format.name().to_string(), error));
        }
    }

    if failed.is_empty() {
        if config.keep_temp {
            let kept = temp.keep();
            output::temp_kept(&kept);
        }
        return Ok(());
    }

    let kept = temp.keep();
    output::temp_preserved(&kept);
    output::format_failures(&failed);
    bail!(
        "format build failed: {}",
        failed
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn check_dependencies(config: &BuildConfig) -> Result<()> {
    let dependencies = required_dependencies(&config.formats);
    dependencies::require(&config.project_root, &dependencies, &config.invocation)
}

fn cargo_build(config: &BuildConfig) -> Result<()> {
    let mut command = Command::new("cargo");
    command.arg("build");
    if config.profile == "release" {
        command.arg("--release");
    } else {
        command.arg("--profile").arg(&config.profile);
    }
    if config.locked {
        command.arg("--locked");
    }
    command
        .arg("--manifest-path")
        .arg(&config.manifest_path)
        .arg("--target-dir")
        .arg(config.target_dir())
        .current_dir(&config.project_root);
    execute(&mut command)
}

fn execute(command: &mut Command) -> Result<()> {
    let description = describe(command);
    let status = command
        .status()
        .with_context(|| format!("failed to run {description}"))?;
    if !status.success() {
        bail!("command failed (exit {status}): {description}");
    }
    Ok(())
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

fn step<F>(label: &str, action: F) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    output::section(label);
    let started = Instant::now();
    let result = action();
    let elapsed = started.elapsed();
    match result {
        Ok(()) => {
            output::success(label, elapsed);
            Ok(())
        }
        Err(error) => {
            output::fail(label, elapsed);
            Err(error)
        }
    }
}
