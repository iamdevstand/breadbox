use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Result, bail};
use clap::ValueEnum;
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
        }
    }

    pub(crate) fn host_label(self) -> &'static str {
        match self.host {
            Host::Any => "any",
            Host::Linux => "linux",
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

impl FromStr for Format {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        <Self as ValueEnum>::from_str(value, false)
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

impl ValueEnum for Format {
    fn value_variants<'a>() -> &'a [Self] {
        FORMATS
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(clap::builder::PossibleValue::new(self.name).help(self.description))
    }

    fn from_str(input: &str, ignore_case: bool) -> std::result::Result<Self, String> {
        FORMATS
            .iter()
            .copied()
            .find(|format| {
                if ignore_case {
                    format.name.eq_ignore_ascii_case(input)
                } else {
                    format.name == input
                }
            })
            .ok_or_else(|| format!("unknown format '{input}'"))
    }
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
    Ok(())
}

pub(crate) fn has_linux_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.is_linux_package())
}

pub(crate) fn host_supported_formats() -> Vec<Format> {
    FORMATS
        .iter()
        .copied()
        .filter(|format| format.supports_host())
        .collect()
}

pub(crate) fn host_formats_help() -> String {
    let formats = host_supported_formats()
        .iter()
        .map(|format| format.name)
        .collect::<Vec<_>>()
        .join(", ");
    format!("Formats supported on this host: {formats}")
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

pub(crate) fn resolve_selected(formats: &[Format]) -> Result<Vec<Format>> {
    if formats.is_empty() {
        let available = host_supported_formats()
            .iter()
            .map(|format| format.name)
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "no format specified, supported formats on this host: {available}; other formats are not supported on this host"
        );
    }

    let formats = deduplicate(formats);
    let unsupported = formats
        .iter()
        .filter(|format| !format.supports_host())
        .map(|format| format!("{} (requires {})", format.name, format.host_label()))
        .collect::<Vec<_>>();
    if !unsupported.is_empty() {
        bail!(
            "format(s) not supported on host '{}': {}",
            std::env::consts::OS,
            unsupported.join(", ")
        );
    }
    Ok(formats)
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
