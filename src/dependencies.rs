//! Host dependency discovery and validation.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::platform::is_executable_file;
use crate::project::resolve_path;

/// A host dependency required by selected formats/components.
#[derive(Debug, Clone, Copy)]
pub enum Dependency {
    Tool {
        name: &'static str,
        message: Option<&'static str>,
    },
    PreferredTool {
        label: &'static str,
        candidates: &'static [ToolCandidate],
        message: Option<&'static str>,
    },
    PreferredToolCommand {
        label: &'static str,
        candidates: &'static [ToolCandidate],
        args: &'static [&'static str],
        expected_output: &'static str,
        message: Option<&'static str>,
    },
}

/// A possible executable location for a dependency.
#[derive(Debug, Clone, Copy)]
pub enum ToolCandidate {
    /// Read an explicit executable path from an environment variable.
    Env(&'static str),
    /// Look under a Program Files-style environment root.
    ProgramFiles(&'static str, &'static str),
    /// Search for a program name on `PATH` (or a direct path).
    Program(&'static str),
}

pub(crate) const CARGO_MESSAGE: &str = "Install Rust with rustup: https://rustup.rs";

/// Required Cargo tool dependency.
pub const CARGO: Dependency = Dependency::tool_with_message("cargo", CARGO_MESSAGE);

/// A missing or unusable host dependency reported to the user.
#[derive(Debug)]
pub struct MissingDependency {
    pub label: String,
    pub message: Option<String>,
}

impl MissingDependency {
    fn with_error(mut self, error: String) -> Self {
        self.message = Some(error);
        self
    }
}

impl std::fmt::Display for MissingDependency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(message) => write!(f, "{} ({message})", self.label),
            None => write!(f, "{}", self.label),
        }
    }
}

impl Dependency {
    /// Declares a required program looked up by name/path.
    pub const fn tool_with_message(name: &'static str, message: &'static str) -> Self {
        Self::Tool {
            name,
            message: Some(message),
        }
    }

    /// Declares a dependency satisfied by the first available candidate.
    pub const fn preferred_tool_with_message(
        label: &'static str,
        candidates: &'static [ToolCandidate],
        message: &'static str,
    ) -> Self {
        Self::PreferredTool {
            label,
            candidates,
            message: Some(message),
        }
    }

    /// Declares a candidate tool that must also respond to a probe command.
    pub const fn preferred_tool_command_with_message(
        label: &'static str,
        candidates: &'static [ToolCandidate],
        args: &'static [&'static str],
        expected_output: &'static str,
        message: &'static str,
    ) -> Self {
        Self::PreferredToolCommand {
            label,
            candidates,
            args,
            expected_output,
            message: Some(message),
        }
    }

    /// Display label used in diagnostics.
    pub fn label(self) -> String {
        match self {
            Self::Tool { name, .. } => name.to_string(),
            Self::PreferredTool { label, .. } | Self::PreferredToolCommand { label, .. } => {
                label.to_string()
            }
        }
    }

    /// Optional user-facing remediation hint.
    pub const fn message(self) -> Option<&'static str> {
        match self {
            Self::Tool { message, .. }
            | Self::PreferredTool { message, .. }
            | Self::PreferredToolCommand { message, .. } => message,
        }
    }

    /// Returns `true` when the dependency is usable.
    pub fn is_available(self, root: &Path) -> bool {
        self.availability(root).is_ok_and(|available| available)
    }

    /// Checks availability, returning errors for invalid explicit configuration.
    pub fn availability(self, root: &Path) -> Result<bool> {
        Ok(match self {
            Self::Tool { name, .. } => tool_available(root, name),
            Self::PreferredTool { candidates, .. } => {
                preferred_tool_path(root, candidates)?.is_some()
            }
            Self::PreferredToolCommand {
                label,
                candidates,
                args,
                expected_output,
                ..
            } => preferred_tool_command_available(root, label, candidates, args, expected_output)?,
        })
    }
}

/// Returns missing/invalid dependencies, de-duplicated by label.
pub fn missing(root: &Path, dependencies: &[Dependency]) -> Vec<MissingDependency> {
    let mut seen = Vec::new();
    let mut result = Vec::new();

    for dependency in dependencies {
        let label = dependency.label();
        if seen.contains(&label) {
            continue;
        }
        seen.push(label.clone());

        match dependency.availability(root) {
            Ok(true) => {}
            Ok(false) => result.push(MissingDependency {
                label,
                message: dependency.message().map(str::to_string),
            }),
            Err(error) => result.push(
                MissingDependency {
                    label,
                    message: None,
                }
                .with_error(error.to_string()),
            ),
        }
    }

    result
}

fn format_missing(missing: &[MissingDependency]) -> String {
    missing
        .iter()
        .map(|dependency| format!("  {dependency}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Errors when any required dependency is missing or invalid.
pub fn require(root: &Path, dependencies: &[Dependency]) -> Result<()> {
    let missing = missing(root, dependencies);
    if missing.is_empty() {
        return Ok(());
    }

    bail!(
        "missing host dependencies:\n{}\nrun `breadbox doctor --format <formats>` with the same selected formats",
        format_missing(&missing)
    )
}

/// Resolves the first usable candidate path, if any.
pub fn preferred_tool_path(root: &Path, candidates: &[ToolCandidate]) -> Result<Option<PathBuf>> {
    for candidate in candidates {
        if let Some(path) = candidate.resolve(root) {
            return Ok(Some(path));
        }
        if let ToolCandidate::Env(var) = candidate
            && let Some(value) = std::env::var_os(var)
            && !value.is_empty()
        {
            bail!("{var} is set but does not point to an executable file");
        }
    }

    Ok(None)
}

impl ToolCandidate {
    fn resolve(self, root: &Path) -> Option<PathBuf> {
        match self {
            Self::Env(var) => env_tool_path(root, var),
            Self::ProgramFiles(var, relative) => {
                program_files_path(var, relative).filter(|path| is_executable_file(path))
            }
            Self::Program(name) => find_tool(root, name),
        }
    }
}

fn env_tool_path(root: &Path, var: &str) -> Option<PathBuf> {
    let value = std::env::var_os(var)?;
    if value.is_empty() {
        return None;
    }
    let path = resolve_path(root, PathBuf::from(value));
    is_executable_file(&path).then_some(path)
}

fn program_files_path(var: &str, relative: &str) -> Option<PathBuf> {
    let base = std::env::var_os(var)?;
    if base.is_empty() {
        return None;
    }
    Some(Path::new(&base).join(relative))
}

fn find_tool(root: &Path, name: &str) -> Option<PathBuf> {
    if name.contains(std::path::MAIN_SEPARATOR) {
        let path = resolve_path(root, name);
        return is_executable_file(&path).then_some(path);
    }

    let path = std::env::var_os("PATH")?;

    #[cfg(windows)]
    let extensions = pathextensions();

    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }

        #[cfg(windows)]
        for extension in &extensions {
            let candidate = directory.join(format!("{name}{extension}"));
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    None
}

fn preferred_tool_command_available(
    root: &Path,
    label: &str,
    candidates: &'static [ToolCandidate],
    args: &'static [&'static str],
    expected_output: &str,
) -> Result<bool> {
    let Some(tool) = preferred_tool_path(root, candidates)? else {
        return Ok(false);
    };
    let output = Command::new(tool)
        .args(args)
        .output()
        .with_context(|| format!("cannot check {label}"))?;
    if !output.status.success() {
        return Ok(false);
    }

    let expected_output = expected_output.to_ascii_lowercase();
    let stdout = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
    let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    Ok(stdout.contains(&expected_output) || stderr.contains(&expected_output))
}

fn tool_available(root: &Path, name: &str) -> bool {
    find_tool(root, name).is_some()
}

#[cfg(windows)]
fn pathextensions() -> Vec<String> {
    std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(|extension| extension.to_string())
        .collect()
}
