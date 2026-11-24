use std::path::Path;

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;

use crate::components::ComponentsConfig;
use crate::formats::Format;
use crate::formats::config::FormatsConfig;
use crate::install::InstallConfig;
use crate::interpolation::expand;
use crate::linux::config::LinuxConfig;
use crate::project::ProjectSnapshot;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    pub app_name: Option<String>,
    pub identifier: Option<String>,
    pub description_long: Option<String>,
    pub categories: Option<String>,
    pub components: ComponentsConfig,
    pub linux: LinuxConfig,
    pub install: InstallConfig,
    pub formats: FormatsConfig,
}

impl BreadboxConfig {
    pub fn load(path: Option<&Path>, snapshot: &ProjectSnapshot) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        let mut raw: toml::Value = toml::from_str(&text)
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        expand(&mut raw, snapshot)
            .with_context(|| format!("cannot interpolate config: {}", path.display()))?;
        let config: Self = raw
            .try_into()
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        config.install.validate()?;
        Ok(config)
    }

    pub fn app_name<'a>(&'a self, fallback: &'a str) -> &'a str {
        value(self.app_name.as_deref()).unwrap_or(fallback)
    }

    pub fn identifier(&self) -> Result<&str> {
        let identifier = require_value(self.identifier.as_deref(), "identifier")?.trim();
        if identifier == "."
            || identifier == ".."
            || !identifier
                .chars()
                .all(|value| value.is_ascii_alphanumeric() || matches!(value, '.' | '_' | '-'))
        {
            anyhow::bail!("identifier must be a single safe filename component");
        }
        Ok(identifier)
    }

    pub fn description_long(&self) -> Result<&str> {
        require_value(self.description_long.as_deref(), "description-long")
    }

    pub fn categories(&self) -> Result<&str> {
        require_value(self.categories.as_deref(), "categories")
    }

    pub fn validate(&self, formats: &[Format], root: &Path) -> Result<()> {
        crate::components::validate(self, root, formats)?;
        crate::formats::validate_config(self, formats, root)
    }
}

fn value(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn require_value<'a>(input: Option<&'a str>, label: &str) -> Result<&'a str> {
    value(input).ok_or_else(|| anyhow!("missing required config field: {label}"))
}
