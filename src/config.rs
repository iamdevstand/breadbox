mod document;
mod interpolation;

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

pub(crate) use document::ConfigDocument;
pub(crate) use interpolation::FormatsInterpolation;

use crate::components::ComponentsConfig;
use crate::formats::{Format, FormatsConfig};
use crate::install::InstallConfig;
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
    pub tests: TestConfig,
}

impl BreadboxConfig {
    pub fn load(path: Option<&Path>, snapshot: &ProjectSnapshot) -> Result<Self> {
        let Some(mut document) = ConfigDocument::load(path)? else {
            return Ok(Self::default());
        };

        document.interpolate(snapshot)?;
        let config: Self = document.deserialize()?;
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
