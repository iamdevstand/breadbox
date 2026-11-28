use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::config::BreadboxConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LinuxConfig {
    pub identifier: Option<String>,
    pub description_long: Option<String>,
    pub categories: Option<String>,
    #[serde(default)]
    pub icons: BTreeMap<String, String>,
    #[serde(default)]
    pub desktop: DesktopConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DesktopConfig {
    pub template: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedIcon {
    pub size: String,
    pub source: PathBuf,
    pub extension: &'static str,
}

pub fn validate(config: &BreadboxConfig, root: &Path) -> Result<()> {
    if let Some(template) = config.linux.desktop_template_path(root)
        && !template.is_file()
    {
        bail!(
            "linux.desktop.template does not exist: {}",
            template.display()
        );
    }
    config.linux.identifier()?;
    config.linux.categories()?;
    config.linux.description_long()?;
    config.linux.resolved_icons(root)?;
    Ok(())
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

    pub fn description_long(&self) -> Result<&str> {
        require_value(self.description_long.as_deref(), "linux.description-long")
    }

    pub fn categories(&self) -> Result<&str> {
        require_value(self.categories.as_deref(), "linux.categories")
    }

    pub fn resolved_icons(&self, root: &Path) -> Result<Vec<ResolvedIcon>> {
        let mut icons = Vec::new();
        for (size, value) in &self.icons {
            let extension = validate_icon_size(size, value)?;
            let source = resolve_path(root, value);
            if !source.is_file() {
                bail!("linux.icons.{size} does not exist: {}", source.display());
            }
            icons.push(ResolvedIcon {
                size: size.clone(),
                source,
                extension,
            });
        }
        Ok(icons)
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

    pub fn desktop_template_path(&self, root: &Path) -> Option<PathBuf> {
        let template = self.desktop.template.as_deref()?.trim();
        if template.is_empty() {
            return None;
        }
        Some(resolve_path(root, template))
    }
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

fn resolve_path(root: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn require_value<'a>(input: Option<&'a str>, label: &str) -> Result<&'a str> {
    input
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("missing required config field: {label}"))
}
