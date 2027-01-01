//! `breadbox.toml` loading and top-level validation.
//!
//! Loading is two-phase: parse the raw TOML document, expand `${...}`
//! interpolation tokens against project/build metadata, then deserialize into
//! [`BreadboxConfig`] with strict field checking.

mod build;
mod document;
mod interpolation;

use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

#[cfg(test)]
use build::ResolvedBuildSettings;
pub(crate) use build::{BuildSettings, ResolvedCargoFeatures};
pub(crate) use document::ConfigDocument;

use crate::clippy_gate::ClippyConfig;
use crate::components::ComponentsConfig;
use crate::formats::{Format, FormatsConfig};
use crate::install::InstallConfig;
use crate::linux::config::LinuxConfig;
use crate::project::ProjectSnapshot;
use crate::test_gate::TestConfig;
use crate::validation::Validation;
use crate::windows::config::WindowsConfig;

/// Parsed top-level `breadbox.toml` configuration.
///
/// Unknown fields are rejected. Most string fields are optional and fall back to
/// Cargo/package metadata when read through accessor methods.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    app_name: Option<String>,
    description_short: Option<String>,
    description_long: Option<String>,
    homepage: Option<String>,
    license_name: Option<String>,
    publisher: Option<String>,
    pub build: BuildSettings,
    pub components: ComponentsConfig,
    pub linux: LinuxConfig,
    pub windows: WindowsConfig,
    pub install: InstallConfig,
    pub formats: FormatsConfig,
    pub tests: TestConfig,
    pub clippy: ClippyConfig,
}

impl BreadboxConfig {
    /// Loads and validates a config file.
    ///
    /// Interpolation happens before deserialization so typed values (ints/bools/
    /// arrays/tables) can be produced by whole-string tokens.
    pub fn load(document: &mut ConfigDocument, snapshot: &ProjectSnapshot) -> Result<Self> {
        document.interpolate(snapshot)?;
        let config: Self = document.deserialize()?;
        config.build.validate()?;
        config.install.validate()?;
        config.formats.validate()?;
        Ok(config)
    }

    /// Returns configured app name or `fallback` when unset/blank.
    pub fn app_name<'a>(&'a self, fallback: &'a str) -> &'a str {
        value(self.app_name.as_deref()).unwrap_or(fallback)
    }

    /// Optional short description, trimmed.
    pub fn description_short(&self) -> Option<&str> {
        trimmed(self.description_short.as_deref())
    }

    /// Optional long description (blank-only values treated as unset).
    pub fn description_long(&self) -> Option<&str> {
        value(self.description_long.as_deref())
    }

    /// Optional homepage URL, trimmed.
    pub fn homepage(&self) -> Option<&str> {
        trimmed(self.homepage.as_deref())
    }

    /// Optional license display name, trimmed.
    pub fn license_name(&self) -> Option<&str> {
        trimmed(self.license_name.as_deref())
    }

    /// Optional publisher/maintainer display name, trimmed.
    pub fn publisher(&self) -> Option<&str> {
        trimmed(self.publisher.as_deref())
    }

    /// Performs cross-field validation for the selected formats.
    pub fn validate(&self, formats: &[Format], root: &Path) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(validate_single_line("homepage", self.homepage()));
        validation.check(validate_single_line(
            "description-short",
            self.description_short(),
        ));
        validation.check(validate_single_line("license-name", self.license_name()));
        validation.check(validate_single_line("publisher", self.publisher()));
        validation.check(crate::components::validate(self, root, formats));
        validation.check(crate::formats::validate_config(self, formats, root));
        validation.finish()
    }
}

/// Treats blank/whitespace-only values as unset.
fn value(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

/// Trims and treats empty values as unset.
fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Rejects values containing CR/LF for fields that must be single-line.
fn validate_single_line(name: &str, value: Option<&str>) -> Result<()> {
    if let Some(value) = value
        && value
            .chars()
            .any(|character| matches!(character, '\n' | '\r'))
    {
        bail!("{name} must not contain newlines");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_section_deserializes() {
        let config: BreadboxConfig =
            toml::from_str("[build]\nprofile = \"dev\"\nout-dir = \"artifacts\"\n").unwrap();

        assert_eq!(
            config.build.resolve().unwrap(),
            ResolvedBuildSettings {
                profile: "dev".into(),
                out_dir: "artifacts".into(),
                bin: None,
                cargo_features: ResolvedCargoFeatures::default(),
            }
        );
    }
}
