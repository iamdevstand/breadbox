use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{
    CommonInstallFile, CommonResolvedInstallFile, InstallTarget, ValidatedCommonFile,
    resolve_common_file, validate_common_file,
};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("linux", validate_destination);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    files: BTreeMap<String, InstallFile>,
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
struct InstallFile {
    #[serde(flatten)]
    common: CommonInstallFile,
    #[serde(default)]
    role: FileRole,
    mode: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub common: CommonResolvedInstallFile,
    pub role: FileRole,
    pub mode: Option<u32>,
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
    common: ValidatedCommonFile,
    mode: Option<u32>,
}

fn validate_file(
    id: &str,
    file: &InstallFile,
    target: InstallTarget,
    selected: Option<&[Format]>,
) -> Result<Option<ValidatedFile>> {
    let Some(common) = validate_common_file(id, &file.common, target, selected)? else {
        return Ok(None);
    };

    let mode = resolve_mode(file.mode.as_deref(), id)?;
    if mode.is_some() && file.common.recursive {
        bail!("install file '{id}' cannot set mode when recursive");
    }
    Ok(Some(ValidatedFile { common, mode }))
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

        let common = resolve_common_file(root, target, id, &file.common, validated.common)?;
        if validated.mode.is_some() && common.recursive {
            bail!("install file '{id}' cannot set mode when recursive");
        }

        resolved.push(ResolvedInstallFile {
            common,
            role: file.role,
            mode: validated.mode,
        });
    }
    Ok(resolved)
}

pub fn copy_install_file(destination: &Path, file: &ResolvedInstallFile) -> Result<Vec<PathBuf>> {
    let copied = if file.common.recursive {
        preflight_dir_recursive(
            &file.common.source,
            destination,
            &file.common.destination,
            &file.common.id,
            file.common.force,
        )?;
        copy_dir_recursive(&file.common.source, destination)?
    } else {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        ensure_can_overwrite(
            destination,
            &file.common.destination,
            &file.common.id,
            file.common.force,
        )?;
        fs::copy(&file.common.source, destination).with_context(|| {
            format!(
                "cannot copy install file '{}' to {}",
                file.common.id,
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

fn ensure_can_overwrite(
    destination: &Path,
    display_destination: &Path,
    id: &str,
    force: bool,
) -> Result<()> {
    if destination.is_dir() {
        bail!(
            "install file '{id}' cannot replace an existing directory with a file: {}",
            display_destination.display()
        );
    }
    if !force && destination.exists() {
        bail!(
            "install file '{id}' would overwrite an already staged file: {}. Set force = true to overwrite",
            display_destination.display()
        );
    }
    Ok(())
}

fn preflight_dir_recursive(
    source: &Path,
    destination: &Path,
    display_destination: &Path,
    id: &str,
    force: bool,
) -> Result<()> {
    if destination.is_file() {
        bail!(
            "install file '{id}' cannot replace an existing file with a directory: {}",
            display_destination.display()
        );
    }
    for entry in
        fs::read_dir(source).with_context(|| format!("cannot read {}", source.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let display_target = display_destination.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            bail!(
                "install file '{id}' contains a symbolic link, which is not supported: {}",
                path.display()
            );
        } else if file_type.is_dir() {
            preflight_dir_recursive(&path, &target, &display_target, id, force)?;
        } else if file_type.is_file() {
            ensure_can_overwrite(&target, &display_target, id, force)?;
        }
    }
    Ok(())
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
