use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::config::BreadboxConfig;
use crate::linux::desktop::{self, DesktopValue};
use crate::project::resolve_path;
use crate::validation::Validation;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LinuxConfig {
    identifier: Option<String>,
    epoch: Option<u32>,
    #[serde(default)]
    pub icons: BTreeMap<String, String>,
    #[serde(default)]
    pub desktop: DesktopConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DesktopConfig {
    #[serde(flatten)]
    pub entries: BTreeMap<String, DesktopValue>,
    #[serde(default)]
    pub actions: BTreeMap<String, BTreeMap<String, DesktopValue>>,
}

#[derive(Debug, Clone)]
pub struct ResolvedIcon {
    pub size: String,
    pub source: PathBuf,
    pub extension: &'static str,
}

pub fn validate(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    validation.check(desktop::validate_config(&config.linux.desktop));
    validation.check(config.linux.identifier().map(|_| ()));
    validation.check(config.linux.validate_icons(root));
    validation.finish()
}

impl LinuxConfig {
    pub fn identifier(&self) -> Result<&str> {
        let identifier = require_value(self.identifier.as_deref(), "linux.identifier")?.trim();
        if identifier == "."
            || identifier == ".."
            || !identifier
                .chars()
                .all(|value| value.is_ascii_alphanumeric() || matches!(value, '.' | '_' | '-'))
        {
            bail!("linux.identifier must be a single safe filename component");
        }
        Ok(identifier)
    }

    pub fn epoch(&self) -> Option<NonZeroU32> {
        self.epoch.and_then(NonZeroU32::new)
    }

    pub fn resolved_icons(&self, root: &Path) -> Result<Vec<ResolvedIcon>> {
        self.icons
            .iter()
            .map(|(size, value)| resolve_icon(root, size, value))
            .collect()
    }

    fn validate_icons(&self, root: &Path) -> Result<()> {
        let mut validation = Validation::new();
        for (size, value) in &self.icons {
            validation.check(resolve_icon(root, size, value).map(|_| ()));
        }
        validation.finish()
    }

    pub fn preferred_icon(icons: &[ResolvedIcon]) -> Option<&ResolvedIcon> {
        if let Some(icon) = icons.iter().find(|icon| icon.size == "scalable") {
            return Some(icon);
        }
        icons
            .iter()
            .filter_map(|icon| icon_area(&icon.size).map(|area| (area, icon)))
            .max_by_key(|(area, _)| *area)
            .map(|(_, icon)| icon)
    }
}

fn resolve_icon(root: &Path, size: &str, value: &str) -> Result<ResolvedIcon> {
    let extension = validate_icon_size(size, value)?;
    let source = resolve_path(root, value);
    if !source.is_file() {
        bail!("linux.icons.{size} does not exist: {}", source.display());
    }
    Ok(ResolvedIcon {
        size: size.to_string(),
        source,
        extension,
    })
}

fn validate_icon_size(size: &str, value: &str) -> Result<&'static str> {
    let ext = Path::new(value)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if size == "scalable" {
        if ext != "svg" {
            bail!("linux.icons.scalable must be an .svg file");
        }
        return Ok("svg");
    }
    let Some((w, h)) = size.split_once('x') else {
        bail!("linux.icons key '{size}' must be 'scalable' or 'WxH'");
    };
    if w.parse::<u32>().is_err() || h.parse::<u32>().is_err() {
        bail!("linux.icons key '{size}' must be 'scalable' or 'WxH'");
    }
    match ext.as_str() {
        "png" => Ok("png"),
        "xpm" => Ok("xpm"),
        _ => bail!("linux.icons.{size} must be a .png or .xpm file"),
    }
}

fn icon_area(size: &str) -> Option<u64> {
    let (w, h) = size.split_once('x')?;
    let w: u32 = w.parse().ok()?;
    let h: u32 = h.parse().ok()?;
    Some(u64::from(w) * u64::from(h))
}

fn require_value<'a>(input: Option<&'a str>, label: &str) -> Result<&'a str> {
    input
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("{label} is required"))
}

#[cfg(test)]
mod tests {
    use super::LinuxConfig;

    #[test]
    fn zero_epoch_is_unset() {
        let config = LinuxConfig {
            epoch: Some(0),
            ..LinuxConfig::default()
        };
        assert_eq!(config.epoch(), None);
    }
}
