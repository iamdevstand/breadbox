use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

use crate::formats::FormatsConfig;
use crate::project::ProjectSnapshot;

use super::interpolation::{self, FormatsInterpolation};

#[derive(Debug, Clone)]
pub(crate) struct ConfigDocument {
    path: Option<PathBuf>,
    value: toml::Value,
}

impl ConfigDocument {
    pub(crate) fn load(path: Option<&Path>) -> Result<Option<Self>> {
        let Some(path) = path else {
            return Ok(None);
        };

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        let value = toml::from_str(&text)
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        Ok(Some(Self {
            path: Some(path.to_path_buf()),
            value,
        }))
    }

    pub(crate) fn interpolate(&mut self, snapshot: &ProjectSnapshot) -> Result<()> {
        let root_label = self.root_label();
        interpolation::expand(&mut self.value, Some(snapshot), &root_label)
            .with_context(|| format!("cannot interpolate config: {}", self.display()))
    }

    pub(crate) fn interpolate_formats_config_only(&mut self) -> Result<()> {
        let root_label = self.root_label();
        interpolation::expand_formats_config_only(&mut self.value, &root_label)
            .with_context(|| format!("cannot interpolate config: {}", self.display()))
    }

    pub(crate) fn deserialize<T: DeserializeOwned>(&self) -> Result<T> {
        self.value
            .clone()
            .try_into()
            .with_context(|| format!("cannot parse config: {}", self.display()))
    }

    pub(crate) fn formats(&self) -> Result<FormatsConfig> {
        match self.value.get("formats") {
            Some(value) => value
                .clone()
                .try_into()
                .with_context(|| format!("invalid [formats] in config: {}", self.display())),
            None => Ok(FormatsConfig::default()),
        }
    }

    pub(crate) fn formats_interpolation(&self) -> Result<FormatsInterpolation> {
        interpolation::formats_requirement(&self.value, &self.root_label())
    }

    fn display(&self) -> String {
        self.path
            .as_deref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<none>".to_string())
    }

    fn root_label(&self) -> String {
        self.path
            .as_deref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "breadbox.toml".to_string())
    }
}
