//! Packaging format registry and selection.
//!
//! Each supported format is a static [`Format`] spec with host support,
//! dependency requirements, optional config/manifest validation hooks and a
//! build function. Selection is driven by CLI `--format` values plus
//! `formats.allowed` in config.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::{CARGO, Dependency};
use crate::install::InstallTarget;
use crate::pipeline::BuildContext;
use crate::validation::Validation;

mod appimage;
mod deb;
mod inno;
mod pkg;
mod raw;
mod rpm;
mod select;
mod util;
mod wix;

pub(crate) use deb::package_name as deb_package_name;
pub(crate) use pkg::package_name as pkg_package_name;
pub(crate) use rpm::package_name as rpm_package_name;
pub(crate) use select::{CliFormatParser, resolve_cli_formats};

static FORMATS: &[Format] = &[
    appimage::SPEC,
    deb::SPEC,
    inno::SPEC,
    pkg::SPEC,
    raw::SPEC,
    rpm::SPEC,
    wix::SPEC,
];

/// Format-specific config and optional project format allowlist.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct FormatsConfig {
    allowed: Option<Vec<String>>,
    pub(crate) deb: deb::Config,
    pub(crate) inno: inno::Config,
    pub(crate) pkg: pkg::Config,
    pub(crate) rpm: rpm::Config,
    pub(crate) raw: raw::Config,
    pub(crate) appimage: appimage::Config,
    pub(crate) wix: wix::Config,
}

impl FormatsConfig {
    /// Validates the allowlist syntax (if present).
    pub(crate) fn validate(&self) -> Result<()> {
        self.allowed_formats().map(|_| ())
    }

    /// Ensures all selected formats are permitted by `formats.allowed`.
    ///
    /// When `allowed` is omitted, all known formats are permitted.
    pub(crate) fn ensure_allowed(&self, selected: &[Format]) -> Result<()> {
        let Some(allowed) = self.allowed_formats()? else {
            return Ok(());
        };
        let disallowed = selected
            .iter()
            .filter(|format| !allowed.contains(format))
            .map(|format| format.name)
            .collect::<Vec<_>>();
        if disallowed.is_empty() {
            return Ok(());
        }

        let allowed = allowed
            .iter()
            .map(|format| format.name)
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "format(s) not allowed by this project: {}. Allowed formats: {allowed}",
            disallowed.join(", ")
        )
    }

    pub(crate) fn allowed_formats(&self) -> Result<Option<Vec<Format>>> {
        let Some(values) = self.allowed.as_deref() else {
            return Ok(None);
        };
        if values.is_empty() {
            bail!("formats.allowed must list at least one format. Omit it to allow all formats");
        }

        let mut formats = Vec::new();
        for value in values {
            let value = value.trim();
            if value.is_empty() {
                bail!("formats.allowed contains an empty format");
            }
            let format = Format::from_str(value).map_err(|_| {
                anyhow::anyhow!("formats.allowed contains unknown format '{value}'")
            })?;
            if formats.contains(&format) {
                bail!("formats.allowed contains duplicate format '{value}'");
            }
            formats.push(format);
        }
        Ok(Some(formats))
    }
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

/// Static specification for a packaging format.
///
/// Add a new format by defining a `const SPEC: Format` in its module and
/// registering it in `FORMATS`.
#[derive(Clone, Copy)]
pub(crate) struct Format {
    /// CLI/config format name (e.g. `deb`, `wix`).
    pub(crate) name: &'static str,
    /// One-line description shown in CLI help/listing.
    pub(crate) description: &'static str,
    /// Host OS required to build this format.
    pub(crate) host: Host,
    /// Install target namespaces this format consumes.
    pub(crate) install_targets: &'static [InstallTarget],
    /// Extra Cargo manifest validation required by this format.
    pub(crate) validate_manifest: Option<ValidateManifestFn>,
    /// Extra config validation required by this format.
    pub(crate) validate_config: Option<ValidateConfigFn>,
    /// Builds the format artifact and returns its output path.
    pub(crate) build: BuildFn,
    /// Always-required host dependencies for this format.
    pub(crate) dependencies: &'static [Dependency],
    /// Additional host dependencies derived from format config.
    pub(crate) config_dependencies: Option<ConfigDependenciesFn>,
}

impl Format {
    // Base for `..Format::DEFAULT` in const SPEC literals: omitted fields keep their
    // empty/default values, so adding a hook only touches the format that uses it.
    // This must be a const because Default::default() cannot be called in const
    // context. The placeholder name/build values must never be used by real specs.
    const DEFAULT: Self = Self {
        name: "",
        description: "",
        host: Host::Any,
        install_targets: &[],
        validate_manifest: None,
        validate_config: None,
        build: |_| bail!("format has no build function"),
        dependencies: &[],
        config_dependencies: None,
    };

    /// Returns whether this format can run on the current host OS.
    pub(crate) fn supports_host(self) -> bool {
        match self.host {
            Host::Any => true,
            Host::Linux => cfg!(target_os = "linux"),
            Host::Windows => cfg!(windows),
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

    pub(crate) fn is_windows_package(self) -> bool {
        self.host == Host::Windows
    }

    /// Builds the format after enforcing host compatibility.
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

/// Runs format-specific Cargo manifest validation for selected formats.
pub(crate) fn validate_manifest(manifest: &CargoManifest, formats: &[Format]) -> Result<()> {
    for format in formats {
        if let Some(validate_manifest) = format.validate_manifest {
            validate_manifest(manifest)?;
        }
    }
    Ok(())
}

/// Runs format/platform config validation for selected formats.
pub(crate) fn validate_config(
    config: &BreadboxConfig,
    formats: &[Format],
    root: &Path,
) -> Result<()> {
    let mut validation = Validation::new();
    for format in formats {
        if let Some(validate_config) = format.validate_config {
            validation.check(validate_config(config, root));
        }
    }
    if has_linux_package(formats) {
        validation.check(crate::linux::config::validate(config, root));
    }
    if has_windows_package(formats) {
        validation.check(crate::windows::config::validate(config, root));
        validation.check(crate::windows::install::validate_root_conditions(config));
        validation.check(crate::windows::install::validate_feature_refs(
            config, formats,
        ));
    }
    validation.finish()
}

/// Returns `true` when any selected format is a Linux package format.
pub(crate) fn has_linux_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.is_linux_package())
}

/// Returns `true` when any selected format is a Windows package format.
pub(crate) fn has_windows_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.is_windows_package())
}

/// Lists formats supported by the current host OS.
pub(crate) fn host_supported_formats() -> Vec<Format> {
    FORMATS
        .iter()
        .copied()
        .filter(|format| format.supports_host())
        .collect()
}

/// Collects unique install targets required by selected formats, preserving order.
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

/// Returns static host dependencies for formats (always includes Cargo).
pub(crate) fn static_dependencies(formats: &[Format]) -> Vec<Dependency> {
    let mut dependencies = vec![CARGO];
    for format in formats {
        dependencies.extend_from_slice(format.dependencies);
    }
    dependencies
}

/// Returns static plus config-dependent host dependencies for selected formats.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn config(allowed: Option<&[&str]>) -> FormatsConfig {
        FormatsConfig {
            allowed: allowed.map(|values| values.iter().map(|value| value.to_string()).collect()),
            ..FormatsConfig::default()
        }
    }

    fn format(name: &str) -> Format {
        name.parse().unwrap()
    }

    #[test]
    fn allowlist_permits_any_format_when_unset() {
        let config = config(None);

        config.validate().unwrap();
        config
            .ensure_allowed(&[format("deb"), format("rpm")])
            .unwrap();
    }

    #[test]
    fn allowlist_permits_selected_subset_and_trims_entries() {
        let config = config(Some(&[" rpm "]));

        config.validate().unwrap();
        config.ensure_allowed(&[format("rpm")]).unwrap();
    }

    #[test]
    fn allowlist_rejects_disallowed_selection() {
        let config = config(Some(&["rpm"]));

        let error = config
            .ensure_allowed(&[format("deb"), format("appimage")])
            .unwrap_err()
            .to_string();

        assert!(error.contains("deb, appimage"));
        assert!(error.contains("Allowed formats: rpm"));
    }

    #[test]
    fn allowlist_rejects_invalid_entries() {
        let error = config(Some(&[])).validate().unwrap_err().to_string();
        assert!(error.contains("must list at least one format"));

        let error = config(Some(&[" "])).validate().unwrap_err().to_string();
        assert!(error.contains("contains an empty format"));

        let error = config(Some(&["not-a-format"]))
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("contains unknown format 'not-a-format'"));

        let error = config(Some(&["rpm", "rpm"]))
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("contains duplicate format 'rpm'"));
    }
}
