use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Result, bail};
use clap::builder::{PossibleValue, TypedValueParser};
use serde::Deserialize;

use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::{CARGO, Dependency};
use crate::install::InstallTarget;
use crate::pipeline::BuildContext;

mod appimage;
pub(crate) mod deb;
pub(crate) mod pkg;
mod raw;
mod rpm;
mod util;

static FORMATS: &[Format] = &[appimage::SPEC, deb::SPEC, pkg::SPEC, raw::SPEC, rpm::SPEC];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct FormatsConfig {
    pub(crate) deb: deb::Config,
    pub(crate) pkg: pkg::Config,
    pub(crate) rpm: rpm::Config,
    pub(crate) raw: raw::Config,
    pub(crate) appimage: appimage::Config,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Any,
    Linux,
    Windows,
}

type ValidateManifestFn = fn(&CargoManifest) -> Result<()>;
type ValidateConfigFn = fn(&BreadboxConfig, &Path) -> Result<()>;
type BuildFn = fn(&BuildContext) -> Result<PathBuf>;
type ConfigDependenciesFn = fn(&FormatsConfig) -> &'static [Dependency];

#[derive(Clone, Copy)]
pub(crate) struct Format {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) host: Host,
    pub(crate) install_targets: &'static [InstallTarget],
    pub(crate) validate_manifest: Option<ValidateManifestFn>,
    pub(crate) validate_config: Option<ValidateConfigFn>,
    pub(crate) build: BuildFn,
    pub(crate) dependencies: &'static [Dependency],
    pub(crate) config_dependencies: Option<ConfigDependenciesFn>,
}

impl Format {
    pub(crate) fn supports_host(self) -> bool {
        match self.host {
            Host::Any => true,
            Host::Linux => std::env::consts::OS == "linux",
            Host::Windows => std::env::consts::OS == "windows",
        }
    }

    pub(crate) fn host_label(self) -> &'static str {
        match self.host {
            Host::Any => "any",
            Host::Linux => "linux",
            Host::Windows => "windows",
        }
    }

    pub(crate) fn is_linux_package(self) -> bool {
        self.host == Host::Linux
    }

    pub(crate) fn build(self, context: &BuildContext) -> Result<PathBuf> {
        if !self.supports_host() {
            bail!(
                "format '{}' requires {} host (current: {})",
                self.name,
                self.host_label(),
                std::env::consts::OS
            );
        }
        (self.build)(context)
    }
}

impl std::fmt::Debug for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Format")
            .field("name", &self.name)
            .finish()
    }
}

impl PartialEq for Format {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Format {}

impl Hash for Format {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

impl FromStr for Format {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        FORMATS
            .iter()
            .copied()
            .find(|format| format.name == value)
            .ok_or_else(|| format!("unknown format '{value}'"))
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CliFormatParser;

impl TypedValueParser for CliFormatParser {
    type Value = String;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> std::result::Result<Self::Value, clap::Error> {
        value
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| invalid_format_value(command, "format must be valid UTF-8"))
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(cli_possible_values().into_iter()))
    }
}

fn invalid_format_value(command: &clap::Command, message: impl std::fmt::Display) -> clap::Error {
    let mut command = command.clone();
    command.error(clap::error::ErrorKind::InvalidValue, message)
}

fn cli_possible_values() -> Vec<PossibleValue> {
    host_supported_formats()
        .into_iter()
        .map(|format| PossibleValue::new(format.name).help(format.description))
        .collect()
}

pub(crate) fn validate_manifest(manifest: &CargoManifest, formats: &[Format]) -> Result<()> {
    for format in formats {
        if let Some(validate_manifest) = format.validate_manifest {
            validate_manifest(manifest)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_config(
    config: &BreadboxConfig,
    formats: &[Format],
    root: &Path,
) -> Result<()> {
    for format in formats {
        if let Some(validate_config) = format.validate_config {
            validate_config(config, root)?;
        }
    }
    if has_linux_package(formats) {
        crate::linux::config::validate(config, root)?;
    }
    if has_windows_package(formats) {
        crate::windows::config::validate(config, root)?;
    }
    Ok(())
}

pub(crate) fn has_linux_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.is_linux_package())
}

pub(crate) fn has_windows_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.host == Host::Windows)
}

pub(crate) fn host_supported_formats() -> Vec<Format> {
    FORMATS
        .iter()
        .copied()
        .filter(|format| format.supports_host())
        .collect()
}

pub(crate) fn install_targets(formats: &[Format]) -> Vec<InstallTarget> {
    let mut targets = Vec::new();
    for format in formats {
        for target in format.install_targets {
            if !targets.contains(target) {
                targets.push(*target);
            }
        }
    }
    targets
}

pub(crate) fn static_dependencies(formats: &[Format]) -> Vec<Dependency> {
    let mut dependencies = vec![CARGO];
    for format in formats {
        dependencies.extend_from_slice(format.dependencies);
    }
    dependencies
}

pub(crate) fn required_dependencies(
    formats: &[Format],
    format_configs: &FormatsConfig,
) -> Vec<Dependency> {
    let mut dependencies = static_dependencies(formats);
    for format in formats {
        if let Some(config_dependencies) = format.config_dependencies {
            dependencies.extend_from_slice(config_dependencies(format_configs));
        }
    }
    dependencies
}

pub(crate) fn resolve_cli_formats(values: &[String]) -> Result<Vec<Format>> {
    let supported = host_supported_formats();
    let mut formats = Vec::new();
    let mut unknown = Vec::new();
    let mut unsupported = Vec::new();

    for value in values {
        let value = value.trim();
        match Format::from_str(value) {
            Ok(format) if format.supports_host() => formats.push(format),
            Ok(format) => unsupported.push(format!(
                "{} (requires {})",
                format.name,
                format.host_label()
            )),
            Err(_) => unknown.push(unknown_format_detail(value, &supported)),
        }
    }

    let formats = deduplicate(&formats);
    if unknown.is_empty() && unsupported.is_empty() {
        return Ok(formats);
    }

    let supported_names = supported
        .iter()
        .map(|format| format.name)
        .collect::<Vec<_>>()
        .join(", ");
    let mut message = String::new();
    if !unknown.is_empty() {
        message.push_str(&format!("unknown format(s): {}", unknown.join("; ")));
    }
    if !unsupported.is_empty() {
        if !message.is_empty() {
            message.push('\n');
        }
        message.push_str(&format!(
            "format(s) not supported on host '{}': {}",
            std::env::consts::OS,
            unsupported.join(", ")
        ));
    }
    message.push_str(&format!("\nsupported on this host: {supported_names}"));
    bail!("{message}")
}

fn unknown_format_detail(value: &str, supported: &[Format]) -> String {
    let mut detail = format!("'{value}'");
    if let Some(suggestion) = suggestion(value, supported.iter().map(|format| format.name)) {
        detail.push_str(&format!(" (did you mean '{suggestion}'?)"));
    }
    detail
}

fn suggestion<'a>(value: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let value = value.to_ascii_lowercase();
    let mut best = None;
    let mut best_score = usize::MAX;
    let mut best_overlap = 0;
    for candidate in candidates {
        let score = edit_distance(&value, candidate);
        let overlap = longest_common_subsequence(&value, candidate);
        if score < best_score || (score == best_score && overlap > best_overlap) {
            best_score = score;
            best_overlap = overlap;
            best = Some(candidate);
        }
    }
    match best {
        Some(candidate) if best_score <= 3 && best_overlap >= 2 => Some(candidate),
        _ => None,
    }
}

fn longest_common_subsequence(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = vec![0; right.len() + 1];
    let mut current = vec![0; right.len() + 1];
    for left_char in left.chars() {
        current[0] = 0;
        for (j, right_char) in right.iter().copied().enumerate() {
            current[j + 1] = if left_char == right_char {
                previous[j] + 1
            } else {
                previous[j + 1].max(current[j])
            };
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    let mut current = vec![0; right.len() + 1];
    for (i, left_char) in left.chars().enumerate() {
        current[0] = i + 1;
        for (j, right_char) in right.iter().copied().enumerate() {
            let cost = usize::from(left_char != right_char);
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn deduplicate(formats: &[Format]) -> Vec<Format> {
    let mut unique = Vec::new();
    for format in formats {
        if !unique.contains(format) {
            unique.push(*format);
        }
    }
    unique
}
