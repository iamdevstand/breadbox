use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::components::ComponentsConfig;
use crate::formats::Format;
use crate::formats::config::FormatsConfig;
use crate::install::InstallConfig;
use crate::interpolation::expand;
use crate::linux::config::LinuxConfig;
use crate::project::ProjectSnapshot;
use crate::test_gate::TestConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    pub app_name: Option<String>,
    pub components: ComponentsConfig,
    pub linux: LinuxConfig,
    pub install: InstallConfig,
    pub formats: FormatsConfig,
    pub tests: Option<TestConfig>,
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

    pub fn validate(&self, formats: &[Format], root: &Path) -> Result<()> {
        crate::components::validate(self, root, formats)?;
        crate::formats::validate_config(self, formats, root)
    }
}

fn value(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}
