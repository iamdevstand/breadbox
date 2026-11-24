use std::hash::{Hash, Hasher};
use std::path::Path;
use std::str::FromStr;

use anyhow::{Result, bail};
use clap::ValueEnum;

use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::{CARGO, Dependency};
use crate::install::InstallTarget;
use crate::pipeline::BuildContext;

#[cfg(feature = "appimage")]
mod appimage;
pub mod config;
#[cfg(feature = "deb")]
pub(crate) mod deb;
#[cfg(feature = "pkg")]
pub(crate) mod pkg;
#[cfg(feature = "raw")]
mod raw;
#[cfg(feature = "rpm")]
pub(crate) mod rpm;

static FORMATS: &[Format] = &[
    #[cfg(feature = "appimage")]
    appimage::FORMAT,
    #[cfg(feature = "deb")]
    deb::FORMAT,
    #[cfg(feature = "pkg")]
    pkg::FORMAT,
    #[cfg(feature = "raw")]
    raw::FORMAT,
    #[cfg(feature = "rpm")]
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
    label: &'static str,
    hosts: &'static [&'static str],
    capabilities: &'static [Capability],
    install_targets: &'static [InstallTarget],
    validate_manifest: fn(&CargoManifest) -> Result<()>,
    validate_config: fn(&BreadboxConfig, &Path) -> Result<()>,
    build: fn(&BuildContext) -> Result<()>,
    dependencies: &'static [Dependency],
}

impl Format {
    pub fn name(self) -> &'static str {
        self.name
    }

    pub(crate) fn label(self) -> &'static str {
        self.label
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

    pub(crate) fn validate_manifest(self, manifest: &CargoManifest) -> Result<()> {
        (self.validate_manifest)(manifest)
    }

    pub(crate) fn validate_config(self, config: &BreadboxConfig, root: &Path) -> Result<()> {
        (self.validate_config)(config, root)
    }

    pub(crate) fn build(self, context: &BuildContext) -> Result<()> {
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
            .field("label", &self.label)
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
        Some(clap::builder::PossibleValue::new(self.name))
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

pub(crate) fn enabled_formats() -> Vec<Format> {
    FORMATS.to_vec()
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
    config.formats.validate(&enabled_formats())?;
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

pub(crate) fn required_dependencies(formats: &[Format]) -> Vec<Dependency> {
    let mut dependencies = vec![CARGO];
    for format in formats {
        dependencies.extend_from_slice(format.dependencies());
    }
    dependencies
}

pub(crate) fn resolve_selected(formats: &[Format]) -> Result<Vec<Format>> {
    if formats.is_empty() {
        let formats = host_supported_formats();
        if formats.is_empty() {
            let enabled = enabled_formats();
            if enabled.is_empty() {
                bail!("this breadbox binary was compiled without formats");
            }
            let names = enabled
                .iter()
                .map(|format| format.name())
                .collect::<Vec<_>>()
                .join(", ");
            bail!(
                "no enabled formats are supported on host '{}'; enabled formats: {names}",
                std::env::consts::OS
            );
        }
        return Ok(formats);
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
