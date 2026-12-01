use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Result, bail};
use clap::ValueEnum;

use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::{CARGO, Dependency};
use crate::formats::config::FormatsConfig;
use crate::install::InstallTarget;
use crate::pipeline::BuildContext;

mod appimage;
pub(crate) mod config;
pub(crate) mod deb;
pub(crate) mod pkg;
mod raw;
mod rpm;
mod util;

static FORMATS: &[Format] = &[
    appimage::FORMAT,
    deb::FORMAT,
    pkg::FORMAT,
    raw::FORMAT,
    rpm::FORMAT,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Capability(&'static str);

impl Capability {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self(name)
    }
}

#[derive(Clone, Copy)]
pub struct Format {
    name: &'static str,
    description: &'static str,
    hosts: &'static [&'static str],
    capabilities: &'static [Capability],
    install_targets: &'static [InstallTarget],
    validate_manifest: fn(&CargoManifest) -> Result<()>,
    validate_config: fn(&BreadboxConfig, &Path) -> Result<()>,
    build: fn(&BuildContext) -> Result<PathBuf>,
    dependencies: &'static [Dependency],
    config_dependencies: fn(&FormatsConfig) -> Result<&'static [Dependency]>,
}

impl Format {
    pub(crate) fn name(self) -> &'static str {
        self.name
    }

    pub(crate) fn supports_host(self) -> bool {
        self.hosts.is_empty() || self.hosts.contains(&std::env::consts::OS)
    }

    pub(crate) fn host_label(self) -> &'static str {
        if self.hosts.is_empty() {
            "any"
        } else {
            self.hosts[0]
        }
    }

    pub(crate) fn has_capability(self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }

    pub(crate) fn install_targets(self) -> &'static [InstallTarget] {
        self.install_targets
    }

    pub(crate) fn dependencies(self) -> &'static [Dependency] {
        self.dependencies
    }

    pub(crate) fn config_dependencies(
        self,
        format_configs: &FormatsConfig,
    ) -> Result<&'static [Dependency]> {
        (self.config_dependencies)(format_configs)
    }

    pub(crate) fn validate_manifest(self, manifest: &CargoManifest) -> Result<()> {
        (self.validate_manifest)(manifest)
    }

    pub(crate) fn validate_config(self, config: &BreadboxConfig, root: &Path) -> Result<()> {
        (self.validate_config)(config, root)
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

pub(crate) fn all_formats() -> &'static [Format] {
    FORMATS
}

pub(crate) fn validate_manifest(manifest: &CargoManifest, formats: &[Format]) -> Result<()> {
    for format in formats {
        format.validate_manifest(manifest)?;
    }
    Ok(())
}

pub(crate) fn validate_config(
    config: &BreadboxConfig,
    formats: &[Format],
    root: &Path,
) -> Result<()> {
    config.formats.validate(all_formats())?;
    for format in formats {
        format.validate_config(config, root)?;
    }
    if has_capability(formats, crate::linux::LINUX_PACKAGE) {
        crate::linux::config::validate(config, root)?;
    }
    Ok(())
}

pub(crate) fn has_capability(formats: &[Format], capability: Capability) -> bool {
    formats
        .iter()
        .any(|format| format.has_capability(capability))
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
        .map(|format| format.name())
        .collect::<Vec<_>>()
        .join(", ");
    format!("Formats supported on this host: {formats}")
}

pub(crate) fn install_targets(formats: &[Format]) -> Vec<InstallTarget> {
    let mut targets = Vec::new();
    for format in formats {
        for target in format.install_targets() {
            if !targets.contains(target) {
                targets.push(*target);
            }
        }
    }
    targets
}

fn no_config_dependencies(_format_configs: &FormatsConfig) -> Result<&'static [Dependency]> {
    Ok(&[])
}

pub(crate) fn required_dependencies(
    formats: &[Format],
    format_configs: &FormatsConfig,
) -> Result<Vec<Dependency>> {
    let mut dependencies = vec![CARGO];
    for format in formats {
        dependencies.extend_from_slice(format.dependencies());
        dependencies.extend_from_slice(format.config_dependencies(format_configs)?);
    }
    Ok(dependencies)
}

pub(crate) fn resolve_selected(formats: &[Format]) -> Result<Vec<Format>> {
    if formats.is_empty() {
        let available = host_supported_formats()
            .iter()
            .map(|format| format.name())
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
        .map(|format| format!("{} (requires {})", format.name(), format.host_label()))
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
