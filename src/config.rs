mod document;
mod interpolation;

use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    app_name: Option<String>,
    description_short: Option<String>,
    description_long: Option<String>,
    homepage: Option<String>,
    license_name: Option<String>,
    publisher: Option<String>,
    pub components: ComponentsConfig,
    pub linux: LinuxConfig,
    pub windows: WindowsConfig,
    pub install: InstallConfig,
    pub formats: FormatsConfig,
    pub tests: TestConfig,
    pub clippy: ClippyConfig,
}

impl BreadboxConfig {
    pub fn load(path: Option<&Path>, snapshot: &ProjectSnapshot) -> Result<Self> {
        let Some(mut document) = ConfigDocument::load(path)? else {
            return Ok(Self::default());
        };

        document.interpolate(snapshot)?;
        let config: Self = document.deserialize()?;
        config.install.validate()?;
        config.formats.validate()?;
        Ok(config)
    }

    pub fn app_name<'a>(&'a self, fallback: &'a str) -> &'a str {
        value(self.app_name.as_deref()).unwrap_or(fallback)
    }

    pub fn description_short(&self) -> Option<&str> {
        trimmed(self.description_short.as_deref())
    }

    pub fn description_long(&self) -> Option<&str> {
        value(self.description_long.as_deref())
    }

    pub fn homepage(&self) -> Option<&str> {
        trimmed(self.homepage.as_deref())
    }

    pub fn license_name(&self) -> Option<&str> {
        trimmed(self.license_name.as_deref())
    }

    pub fn publisher(&self) -> Option<&str> {
        trimmed(self.publisher.as_deref())
    }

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

fn value(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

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
