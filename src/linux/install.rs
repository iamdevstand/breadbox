use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{InstallTarget, resolve_destination, resolve_source};

pub(crate) static TARGET: InstallTarget =
    InstallTarget::new("linux", validate_base, validate_destination);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    pub files: BTreeMap<String, InstallFile>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileRole {
    #[default]
    Data,
    License,
    Copyright,
    Doc,
    Config,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFile {
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub recursive: bool,
    pub base: Option<String>,
    #[serde(default)]
    pub role: FileRole,
    pub mode: Option<String>,
    #[serde(default)]
    pub formats: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub id: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub recursive: bool,
    pub role: FileRole,
    pub mode: Option<u32>,
    pub formats: Option<Vec<Format>>,
}

impl InstallFiles {
    pub fn validate(&self, enabled: &[Format]) -> Result<()> {
        for (id, file) in &self.files {
            validate_source(id, &file.source)?;
            TARGET.validate_base(file.base.as_deref(), id)?;
            TARGET.validate_destination(&file.destination, id)?;
            let mode = resolve_mode(file.mode.as_deref(), id)?;
            if mode.is_some() && file.recursive {
                bail!("install file '{id}' cannot set mode when recursive");
            }
            resolve_format_filter(id, file.formats.as_deref(), enabled)?;
        }
        Ok(())
    }
}

pub fn resolve_files(
    root: &Path,
    target: InstallTarget,
    files: &InstallFiles,
    selected: &[Format],
    enabled: &[Format],
) -> Result<Vec<ResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in &files.files {
        let format_filter = resolve_format_filter(id, file.formats.as_deref(), enabled)?;
        if let Some(formats) = &format_filter
            && !formats.iter().any(|format| selected.contains(format))
        {
            continue;
        }

        let source = resolve_source(root, &file.source, id)?;
        target.validate_base(file.base.as_deref(), id)?;
        let destination = resolve_destination(target, &file.destination, id)?;
        let recursive = if source.is_dir() {
            true
        } else if source.is_file() {
            if file.recursive {
                bail!("install file '{id}' sets recursive=true but source is a file");
            }
            false
        } else {
            bail!(
                "install file '{id}' source does not exist: {}",
                source.display()
            );
        };
        let mode = resolve_mode(file.mode.as_deref(), id)?;
        if mode.is_some() && recursive {
            bail!("install file '{id}' cannot set mode when recursive");
        }

        resolved.push(ResolvedInstallFile {
            id: id.clone(),
            source,
            destination,
            recursive,
            role: file.role,
            mode,
            formats: format_filter,
        });
    }
    Ok(resolved)
}

pub fn copy_install_file(destination: &Path, file: &ResolvedInstallFile) -> Result<Vec<PathBuf>> {
    let copied = if file.recursive {
        copy_dir_recursive(&file.source, destination)?
    } else {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        fs::copy(&file.source, destination).with_context(|| {
            format!(
                "cannot copy install file '{}' to {}",
                file.id,
                destination.display()
            )
        })?;
        vec![destination.to_path_buf()]
    };

    if let Some(mode) = file.mode {
        for path in &copied {
            set_mode(path, mode)?;
        }
    }
    Ok(copied)
}

fn validate_base(base: Option<&str>, id: &str) -> Result<()> {
    if !base.is_none_or(|value| value.trim() == "app") {
        bail!(
            "install file '{id}' sets base='{}' but non-app bases are only supported for [install.windows.files]",
            base.unwrap_or_default()
        );
    }
    Ok(())
}

fn validate_destination(destination: &str, id: &str) -> Result<()> {
    if destination.trim().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    let path = PathBuf::from(destination);
    if !path.is_absolute() {
        bail!("install file '{id}' destination must be absolute on Linux");
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("install file '{id}' destination cannot contain '..'");
    }
    Ok(())
}

fn validate_source(id: &str, source: &str) -> Result<()> {
    if source.trim().is_empty() {
        bail!("install file '{id}' has empty source");
    }
    Ok(())
}

fn resolve_mode(value: Option<&str>, id: &str) -> Result<Option<u32>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let value = value.strip_prefix("0o").unwrap_or(value);
    if value.is_empty() {
        bail!("install file '{id}' has an empty mode");
    }
    let mode = u32::from_str_radix(value, 8)
        .with_context(|| format!("install file '{id}' has invalid mode '{value}'"))?;
    if mode > 0o7777 {
        bail!("install file '{id}' mode is out of range");
    }
    Ok(Some(mode))
}

fn resolve_format_filter(
    id: &str,
    values: Option<&[String]>,
    enabled: &[Format],
) -> Result<Option<Vec<Format>>> {
    let Some(values) = values else {
        return Ok(None);
    };

    let mut resolved = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            bail!("install file '{id}' has an empty format entry");
        }
        let format = Format::from_str(value).map_err(|error| {
            anyhow::anyhow!("install file '{id}' has unknown format '{value}': {error}")
        })?;
        if !enabled.contains(&format) {
            bail!("install file '{id}' references disabled format '{value}'");
        }
        if !format.install_targets().contains(&TARGET) {
            bail!("install file '{id}' format '{value}' does not support [install.linux]");
        }
        if !resolved.contains(&format) {
            resolved.push(format);
        }
    }
    Ok(Some(resolved))
}

fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(destination)
        .with_context(|| format!("cannot create directory: {}", destination.display()))?;
    let mut copied = Vec::new();
    for entry in
        fs::read_dir(source).with_context(|| format!("cannot read {}", source.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copied.extend(copy_dir_recursive(&path, &target)?);
        } else if file_type.is_file() {
            fs::copy(&path, &target).with_context(|| {
                format!("cannot copy {} to {}", path.display(), target.display())
            })?;
            copied.push(target);
        }
    }
    Ok(copied)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .with_context(|| format!("cannot read permissions: {}", path.display()))?
        .permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
        .with_context(|| format!("cannot set permissions: {}", path.display()))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}
