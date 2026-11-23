use std::collections::{BTreeMap, BTreeSet};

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
