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
    use std::collections::BTreeMap;
    use std::num::NonZeroU32;
    use std::path::PathBuf;

    use super::{LinuxConfig, ResolvedIcon, icon_area, validate_icon_size};

    fn icon(size: &str) -> ResolvedIcon {
        ResolvedIcon {
            size: size.to_string(),
            source: PathBuf::from("/icons/icon"),
            extension: if size == "scalable" { "svg" } else { "png" },
        }
    }

    #[test]
    fn identifier_trims_and_accepts_safe_components() {
        for value in ["com.example.demo", "my_app-2", " App_1 "] {
            let config = LinuxConfig {
                identifier: Some(value.to_string()),
                ..LinuxConfig::default()
            };
            assert_eq!(config.identifier().unwrap(), value.trim());
        }
    }

    #[test]
    fn identifier_rejects_missing_and_unsafe_components() {
        for value in ["", " ", "   "] {
            let config = LinuxConfig {
                identifier: Some(value.to_string()),
                ..LinuxConfig::default()
            };
            assert_eq!(
                config.identifier().unwrap_err().to_string(),
                "linux.identifier is required"
            );
        }

        let config = LinuxConfig::default();
        assert_eq!(
            config.identifier().unwrap_err().to_string(),
            "linux.identifier is required"
        );

        for value in [".", "..", "com/example", "com example", "com:example"] {
            let config = LinuxConfig {
                identifier: Some(value.to_string()),
                ..LinuxConfig::default()
            };
            assert_eq!(
                config.identifier().unwrap_err().to_string(),
                "linux.identifier must be a single safe filename component"
            );
        }
    }

    #[test]
    fn zero_epoch_is_unset() {
        let config = LinuxConfig {
            epoch: Some(0),
            ..LinuxConfig::default()
        };
        assert_eq!(config.epoch(), None);
    }

    #[test]
    fn nonzero_epoch_is_returned() {
        let config = LinuxConfig {
            epoch: Some(2),
            ..LinuxConfig::default()
        };
        assert_eq!(config.epoch(), NonZeroU32::new(2));
    }

    #[test]
    fn validates_icon_sizes_and_extensions() {
        assert_eq!(
            validate_icon_size("scalable", "/icons/icon.svg").unwrap(),
            "svg"
        );
        assert_eq!(
            validate_icon_size("scalable", "/icons/icon.SVG").unwrap(),
            "svg"
        );
        assert_eq!(
            validate_icon_size("64x64", "/icons/icon.PNG").unwrap(),
            "png"
        );
        assert_eq!(
            validate_icon_size("64x64", "/icons/icon.xpm").unwrap(),
            "xpm"
        );

        for (size, value, expected) in [
            (
                "scalable",
                "/icons/icon.png",
                "linux.icons.scalable must be an .svg file",
            ),
            (
                "64",
                "/icons/icon.png",
                "linux.icons key '64' must be 'scalable' or 'WxH'",
            ),
            (
                "64x",
                "/icons/icon.png",
                "linux.icons key '64x' must be 'scalable' or 'WxH'",
            ),
            (
                "x64",
                "/icons/icon.png",
                "linux.icons key 'x64' must be 'scalable' or 'WxH'",
            ),
            (
                "64X64",
                "/icons/icon.png",
                "linux.icons key '64X64' must be 'scalable' or 'WxH'",
            ),
            (
                "64x64",
                "/icons/icon.gif",
                "linux.icons.64x64 must be a .png or .xpm file",
            ),
            (
                "64x64",
                "/icons/icon",
                "linux.icons.64x64 must be a .png or .xpm file",
            ),
        ] {
            let error = validate_icon_size(size, value).unwrap_err().to_string();
            assert!(
                error.contains(expected),
                "unexpected error for {size}: {error}"
            );
        }
    }

    #[test]
    fn icon_area_parses_dimensions() {
        assert_eq!(icon_area("16x16"), Some(256));
        assert_eq!(icon_area("128x64"), Some(8192));

        for size in ["", "64", "64x", "x64", "64X64", "64x64x", "scalable"] {
            assert_eq!(icon_area(size), None, "unexpected area for '{size}'");
        }
    }

    #[test]
    fn preferred_icon_prefers_scalable() {
        let icons = [icon("16x16"), icon("scalable"), icon("128x128")];

        assert_eq!(
            LinuxConfig::preferred_icon(&icons).unwrap().size,
            "scalable"
        );
    }

    #[test]
    fn preferred_icon_selects_largest_area() {
        let icons = [
            icon("16x16"),
            icon("64x64"),
            icon("128x64"),
            icon("invalid"),
        ];

        assert_eq!(LinuxConfig::preferred_icon(&icons).unwrap().size, "128x64");
    }

    #[test]
    fn preferred_icon_ignores_invalid_or_empty() {
        assert!(LinuxConfig::preferred_icon(&[]).is_none());
        assert!(LinuxConfig::preferred_icon(&[icon("invalid")]).is_none());

        let icons = [icon("invalid"), icon("32x32")];
        assert_eq!(LinuxConfig::preferred_icon(&icons).unwrap().size, "32x32");
    }

    #[test]
    fn resolves_existing_icons() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("icon.png"), b"png").unwrap();
        std::fs::write(temp.path().join("icon.svg"), b"svg").unwrap();

        let config = LinuxConfig {
            icons: BTreeMap::from([
                ("64x64".to_string(), "icon.png".to_string()),
                ("scalable".to_string(), "icon.svg".to_string()),
            ]),
            ..LinuxConfig::default()
        };

        let resolved = config.resolved_icons(temp.path()).unwrap();

        let png = resolved.iter().find(|icon| icon.size == "64x64").unwrap();
        assert_eq!(png.extension, "png");
        assert_eq!(png.source, temp.path().join("icon.png"));

        let svg = resolved
            .iter()
            .find(|icon| icon.size == "scalable")
            .unwrap();
        assert_eq!(svg.extension, "svg");
        assert_eq!(svg.source, temp.path().join("icon.svg"));
    }

    #[test]
    fn validate_icons_reports_missing_files() {
        let temp = tempfile::tempdir().unwrap();
        let config = LinuxConfig {
            icons: BTreeMap::from([("64x64".to_string(), "missing.png".to_string())]),
            ..LinuxConfig::default()
        };

        let error = config.validate_icons(temp.path()).unwrap_err().to_string();

        assert_eq!(
            error,
            format!(
                "linux.icons.64x64 does not exist: {}",
                temp.path().join("missing.png").display()
            )
        );
    }
}
