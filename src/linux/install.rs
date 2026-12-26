use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{
    CommonInstallFile, CommonResolvedInstallFile, InstallSourceKind, InstallTarget,
    ValidatedCommonFile, resolve_common_file, validate_common_file,
};
use crate::platform;
pub(crate) use crate::platform::{mode_of, set_executable, set_mode};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("linux", validate_destination);

pub(crate) const DEFAULT_FILE_MODE: u32 = 0o644;
pub(crate) const DEFAULT_EXEC_MODE: u32 = 0o755;
pub(crate) const DEFAULT_DIR_MODE: u32 = 0o755;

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
        warn_special_mode(id, validated.mode);

        resolved.push(ResolvedInstallFile {
            common,
            role: file.role,
            mode: validated.mode,
        });
    }
    Ok(resolved)
}

pub fn copy_install_file(destination: &Path, file: &ResolvedInstallFile) -> Result<Vec<PathBuf>> {
    match file.common.kind {
        InstallSourceKind::Dir => {
            preflight_dir_recursive(
                &file.common.source,
                destination,
                &file.common.destination,
                &file.common.id,
                file.common.force,
            )?;
            copy_dir_recursive(&file.common.source, destination, file.mode)
        }
        InstallSourceKind::File => {
            if let Some(parent) = destination.parent() {
                create_dirs(parent)?;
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
            let mode = file
                .mode
                .unwrap_or_else(|| default_file_mode(&file.common.source));
            set_mode(destination, mode)?;
            Ok(vec![destination.to_path_buf()])
        }
    }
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

fn copy_dir_recursive(
    source: &Path,
    destination: &Path,
    base_mode: Option<u32>,
) -> Result<Vec<PathBuf>> {
    create_dirs(destination)?;
    let mut copied = Vec::new();
    for entry in
        fs::read_dir(source).with_context(|| format!("cannot read {}", source.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copied.extend(copy_dir_recursive(&path, &target, base_mode)?);
        } else if file_type.is_file() {
            fs::copy(&path, &target).with_context(|| {
                format!("cannot copy {} to {}", path.display(), target.display())
            })?;
            set_mode(&target, recursive_file_mode(base_mode, &path))?;
            copied.push(target);
        }
    }
    Ok(copied)
}

fn validate_destination(destination: &str, id: &str) -> Result<()> {
    if destination.trim().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    if !destination.starts_with('/') {
        bail!("install file '{id}' destination must be absolute on Linux");
    }
    if destination.split('/').any(|segment| segment == "..") {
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

fn warn_special_mode(id: &str, mode: Option<u32>) {
    if let Some(mode) = mode
        && mode & 0o7000 != 0
    {
        crate::output::warning(&format!(
            "install file '{id}' mode sets special permission bits (0o{mode:o})"
        ));
    }
}

pub(crate) fn default_file_mode(source: &Path) -> u32 {
    if platform::has_executable_bit(source) {
        DEFAULT_EXEC_MODE
    } else {
        DEFAULT_FILE_MODE
    }
}

fn recursive_file_mode(base_mode: Option<u32>, source: &Path) -> u32 {
    let Some(base_mode) = base_mode else {
        return default_file_mode(source);
    };
    if base_mode & 0o111 != 0 || !platform::has_executable_bit(source) {
        return base_mode;
    }
    base_mode | ((base_mode & 0o444) >> 2)
}

pub(crate) fn create_dirs(path: &Path) -> Result<()> {
    let mut missing = Vec::new();
    let mut current = Some(path);
    while let Some(directory) = current {
        if directory.as_os_str().is_empty() || directory.exists() {
            break;
        }
        missing.push(directory.to_path_buf());
        current = directory.parent();
    }
    fs::create_dir_all(path)
        .with_context(|| format!("cannot create directory: {}", path.display()))?;
    for directory in &missing {
        set_mode(directory, DEFAULT_DIR_MODE)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_destination;

    #[test]
    fn validates_posix_destinations_independently_of_host() {
        assert!(validate_destination("/usr/bin/demo", "demo").is_ok());
        assert!(validate_destination("/usr/./bin/demo", "demo").is_ok());
        assert!(
            validate_destination("usr/bin/demo", "demo")
                .unwrap_err()
                .to_string()
                .contains("must be absolute on Linux")
        );
        assert!(
            validate_destination("/usr/../bin/demo", "demo")
                .unwrap_err()
                .to_string()
                .contains("cannot contain '..'")
        );
        assert!(
            validate_destination("   ", "demo")
                .unwrap_err()
                .to_string()
                .contains("has empty destination")
        );
    }
}
