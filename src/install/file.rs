use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::target::InstallTarget;
use crate::formats::Format;
use crate::project::resolve_path;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct CommonInstallFile {
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub recursive: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub formats: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallSourceKind {
    File,
    Dir,
}

#[derive(Debug, Clone)]
pub struct CommonResolvedInstallFile {
    pub id: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub kind: InstallSourceKind,
    pub force: bool,
    pub formats: Option<Vec<Format>>,
}

#[derive(Debug, Clone)]
pub(crate) struct ValidatedCommonFile {
    pub(crate) formats: Option<Vec<Format>>,
}

pub(crate) fn validate_common_file(
    id: &str,
    file: &CommonInstallFile,
    target: InstallTarget,
    selected: Option<&[Format]>,
) -> Result<Option<ValidatedCommonFile>> {
    let formats = resolve_format_filter(id, file.formats.as_deref(), target)?;
    if let Some(selected) = selected
        && let Some(formats) = &formats
        && !formats.iter().any(|format| selected.contains(format))
    {
        return Ok(None);
    }

    validate_source(id, &file.source)?;
    Ok(Some(ValidatedCommonFile { formats }))
}

pub(crate) fn resolve_common_file(
    root: &Path,
    target: InstallTarget,
    id: &str,
    file: &CommonInstallFile,
    validated: ValidatedCommonFile,
) -> Result<CommonResolvedInstallFile> {
    let source = resolve_source(root, &file.source, id)?;
    let destination = resolve_destination(target, &file.destination, id)?;
    let kind = detect_kind(&source, id, file.recursive)?;
    Ok(CommonResolvedInstallFile {
        id: id.to_owned(),
        source,
        destination,
        kind,
        force: file.force,
        formats: validated.formats,
    })
}

fn resolve_source(root: &Path, source: &str, id: &str) -> Result<PathBuf> {
    validate_source(id, source)?;
    Ok(resolve_path(root, source))
}

fn resolve_destination(target: InstallTarget, destination: &str, id: &str) -> Result<PathBuf> {
    target.validate_destination(destination, id)?;
    Ok(PathBuf::from(destination))
}

fn validate_source(id: &str, source: &str) -> Result<()> {
    if source.trim().is_empty() {
        bail!("install file '{id}' has empty source");
    }
    Ok(())
}

fn detect_kind(source: &Path, id: &str, recursive: bool) -> Result<InstallSourceKind> {
    if source.is_dir() {
        Ok(InstallSourceKind::Dir)
    } else if source.is_file() {
        if recursive {
            bail!("install file '{id}' sets recursive=true but source is a file");
        }
        Ok(InstallSourceKind::File)
    } else {
        bail!(
            "install file '{id}' source does not exist: {}",
            source.display()
        )
    }
}

fn resolve_format_filter(
    id: &str,
    values: Option<&[String]>,
    target: InstallTarget,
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
        let format = Format::from_str(value)
            .map_err(|_| anyhow::anyhow!("install file '{id}' has unknown format '{value}'"))?;
        if !format.install_targets.contains(&target) {
            bail!(
                "install file '{id}' format '{value}' does not support [install.{}]",
                target.key()
            );
        }
        if !resolved.contains(&format) {
            resolved.push(format);
        }
    }
    if resolved.is_empty() {
        bail!("install file '{id}' has an empty format filter");
    }
    Ok(Some(resolved))
}
