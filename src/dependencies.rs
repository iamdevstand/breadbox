use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};

// Dead code for future format implementations
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub enum Dependency {
    Tool {
        name: &'static str,
        message: Option<&'static str>,
    },
    EnvTool {
        var: &'static str,
        message: Option<&'static str>,
    },
    CommandProbe {
        label: &'static str,
        program: &'static str,
        args: &'static [&'static str],
        needle: &'static str,
        message: Option<&'static str>,
    },
}

pub const CARGO: Dependency =
    Dependency::tool_with_message("cargo", "Install Rust with rustup: https://rustup.rs");

#[derive(Debug)]
pub struct MissingDependency {
    pub label: String,
    pub message: Option<&'static str>,
}

impl std::fmt::Display for MissingDependency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.message {
            Some(message) => write!(f, "{} ({message})", self.label),
            None => write!(f, "{}", self.label),
        }
    }
}

#[allow(dead_code)]
impl Dependency {
    pub const fn tool(name: &'static str) -> Self {
        Self::Tool {
            name,
            message: None,
        }
    }

    pub const fn tool_with_message(name: &'static str, message: &'static str) -> Self {
        Self::Tool {
            name,
            message: Some(message),
        }
    }

    pub const fn env_tool(var: &'static str) -> Self {
        Self::EnvTool { var, message: None }
    }

    pub const fn env_tool_with_message(var: &'static str, message: &'static str) -> Self {
        Self::EnvTool {
            var,
            message: Some(message),
        }
    }

    pub const fn command_probe(
        label: &'static str,
        program: &'static str,
        args: &'static [&'static str],
        needle: &'static str,
    ) -> Self {
        Self::CommandProbe {
            label,
            program,
            args,
            needle,
            message: None,
        }
    }

    pub const fn command_probe_with_message(
        label: &'static str,
        program: &'static str,
        args: &'static [&'static str],
        needle: &'static str,
        message: &'static str,
    ) -> Self {
        Self::CommandProbe {
            label,
            program,
            args,
            needle,
            message: Some(message),
        }
    }

    pub fn label(self, root: &Path) -> String {
        match self {
            Self::Tool { name, .. } => name.to_string(),
            Self::EnvTool { var, .. } => match std::env::var_os(var) {
                Some(value) if !value.is_empty() => resolve_path(root, PathBuf::from(value))
                    .display()
                    .to_string(),
                _ => format!("${var}"),
            },
            Self::CommandProbe { label, .. } => label.to_string(),
        }
    }

    pub const fn message(self) -> Option<&'static str> {
        match self {
            Self::Tool { message, .. }
            | Self::EnvTool { message, .. }
            | Self::CommandProbe { message, .. } => message,
        }
    }

    pub fn is_available(self, root: &Path) -> bool {
        match self {
            Self::Tool { name, .. } => tool_available(root, name),
            Self::EnvTool { var, .. } => match std::env::var_os(var) {
                Some(value) if !value.is_empty() => {
                    resolve_path(root, PathBuf::from(value)).is_file()
                }
                _ => false,
            },
            Self::CommandProbe {
                program,
                args,
                needle,
                ..
            } => command_probe_available(program, args, needle),
        }
    }
}

pub fn missing(root: &Path, dependencies: &[Dependency]) -> Vec<MissingDependency> {
    let mut seen = Vec::new();
    let mut result = Vec::new();

    for dependency in dependencies {
        let label = dependency.label(root);
        if seen.contains(&label) {
            continue;
        }
        seen.push(label.clone());

        if !dependency.is_available(root) {
            result.push(MissingDependency {
                label,
                message: dependency.message(),
            });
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

pub fn require(root: &Path, dependencies: &[Dependency]) -> Result<()> {
    let missing = missing(root, dependencies);
    if missing.is_empty() {
        return Ok(());
    }

    bail!(
        "missing host dependencies:\n{}\n{}",
        format_missing(&missing),
        doctor_hint()
    )
}

fn doctor_hint() -> String {
    let invocation = std::env::args_os()
        .next()
        .map(|arg| arg.to_string_lossy().into_owned())
        .filter(|arg| !arg.is_empty())
        .unwrap_or_else(|| "breadbox".to_string());

    format!("run `{invocation} doctor` to check host dependencies")
}

fn tool_available(root: &Path, name: &str) -> bool {
    if name.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(&resolve_path(root, name));
    }

    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };

    #[cfg(windows)]
    let extensions = pathextensions();

    std::env::split_paths(&path).any(|directory| {
        if is_executable_file(&directory.join(name)) {
            return true;
        }

        #[cfg(windows)]
        {
            extensions
                .iter()
                .any(|extension| is_executable_file(&directory.join(format!("{name}{extension}"))))
        }
        #[cfg(not(windows))]
        {
            false
        }
    })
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

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn command_probe_available(program: &str, args: &[&str], needle: &str) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .map(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(needle)
        })
        .unwrap_or(false)
}

fn resolve_path(root: &Path, value: impl AsRef<Path>) -> PathBuf {
    let value = value.as_ref();
    if value.is_absolute() {
        value.to_path_buf()
    } else {
        root.join(value)
    }
}
