use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{
    InstallTarget, copy_dir_recursive, detect_recursive, ensure_can_overwrite,
    preflight_dir_recursive, resolve_destination, resolve_format_filter, resolve_source,
    validate_source,
};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("linux", validate_destination);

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
    #[serde(default)]
    pub force: bool,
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
    pub force: bool,
    pub role: FileRole,
    pub mode: Option<u32>,
    pub formats: Option<Vec<Format>>,
}

impl InstallFiles {
    pub fn validate(&self) -> Result<()> {
        for (id, file) in &self.files {
            validate_file(id, file, TARGET, None)?;
        }
        Ok(())
    }
}

struct ValidatedFile {
    mode: Option<u32>,
    formats: Option<Vec<Format>>,
}

fn validate_file(
    id: &str,
    file: &InstallFile,
    target: InstallTarget,
    selected: Option<&[Format]>,
) -> Result<Option<ValidatedFile>> {
    let formats = resolve_format_filter(id, file.formats.as_deref(), target)?;
    if let Some(selected) = selected
        && let Some(formats) = &formats
        && !formats.iter().any(|format| selected.contains(format))
    {
        return Ok(None);
    }

    validate_source(id, &file.source)?;
    let mode = resolve_mode(file.mode.as_deref(), id)?;
    if mode.is_some() && file.recursive {
        bail!("install file '{id}' cannot set mode when recursive");
    }
    Ok(Some(ValidatedFile { mode, formats }))
}

pub fn resolve_files(
    root: &Path,
    target: InstallTarget,
    files: &InstallFiles,
    selected: &[Format],
) -> Result<Vec<ResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in &files.files {
        let Some(validated) = validate_file(id, file, target, Some(selected))? else {
            continue;
        };

        let source = resolve_source(root, &file.source, id)?;
        let destination = resolve_destination(target, &file.destination, id)?;
        let recursive = detect_recursive(&source, id, file.recursive)?;
        if validated.mode.is_some() && recursive {
            bail!("install file '{id}' cannot set mode when recursive");
        }

        resolved.push(ResolvedInstallFile {
            id: id.clone(),
            source,
            destination,
            recursive,
            force: file.force,
            role: file.role,
            mode: validated.mode,
            formats: validated.formats,
        });
    }
    Ok(resolved)
}

pub fn copy_install_file(destination: &Path, file: &ResolvedInstallFile) -> Result<Vec<PathBuf>> {
    let copied = if file.recursive {
        preflight_dir_recursive(
            &file.source,
            destination,
            &file.destination,
            &file.id,
            file.force,
        )?;
        copy_dir_recursive(&file.source, destination)?
    } else {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        ensure_can_overwrite(destination, &file.destination, &file.id, file.force)?;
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

pub(crate) fn set_executable(path: &Path) -> Result<()> {
    set_mode(path, 0o755)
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
    bail!("cannot set file permissions on this platform")
}
