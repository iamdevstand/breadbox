use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::formats::Format;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct FormatsConfig {
    #[serde(flatten)]
    sections: BTreeMap<String, toml::Value>,
}

impl FormatsConfig {
    pub(crate) fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        let raw: toml::Value = toml::from_str(&text)
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        match raw.get("formats") {
            Some(value) => value
                .clone()
                .try_into::<Self>()
                .with_context(|| format!("invalid [formats] in config: {}", path.display())),
            None => Ok(Self::default()),
        }
    }

    pub(crate) fn section<T: DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let Some(value) = self.sections.get(name) else {
            return Ok(None);
        };
        value
            .clone()
            .try_into::<T>()
            .with_context(|| format!("invalid [formats.{name}] section"))
            .map(Some)
    }

    pub(crate) fn validate(&self, formats: &[Format]) -> Result<()> {
        let known = formats
            .iter()
            .map(|format| format.name())
            .collect::<BTreeSet<_>>();
        for name in self.sections.keys() {
            if !known.contains(name.as_str()) {
                bail!("unknown [formats.{name}] section");
            }
        }
        Ok(())
    }
}
