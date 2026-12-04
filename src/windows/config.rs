use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::config::BreadboxConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WindowsConfig {}

pub fn validate(_config: &BreadboxConfig, _root: &Path) -> Result<()> {
    Ok(())
}
