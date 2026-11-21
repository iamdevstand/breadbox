use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    pub app_name: Option<String>,
    pub license_file: Option<String>,
}

impl BreadboxConfig {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("cannot parse config: {}", path.display()))
    }

    pub fn app_name<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.app_name.as_deref().unwrap_or(fallback)
    }
}
