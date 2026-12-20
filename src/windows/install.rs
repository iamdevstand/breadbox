use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{
    CommonInstallFile, CommonResolvedInstallFile, InstallSourceKind, InstallTarget,
    resolve_common_file, validate_common_file,
};
use crate::validation::Validation;

use super::registry::{self, RegistryValue};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("windows", validate_destination);

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub common: CommonResolvedInstallFile,
}

pub(crate) fn push(
    files: &mut Vec<ResolvedInstallFile>,
    id: &str,
    source: &Path,
    destination: &Path,
    kind: InstallSourceKind,
    force: bool,
) -> Result<()> {
    let destination = destination
        .to_str()
        .with_context(|| format!("install file '{id}' destination is not valid UTF-8"))?;
    TARGET.validate_destination(destination, id)?;
    let source_exists = match kind {
        InstallSourceKind::File => source.is_file(),
        InstallSourceKind::Dir => source.is_dir(),
    };
    if !source_exists {
        bail!(
            "install file '{id}' source does not exist or has the wrong kind: {}",
            source.display()
        );
    }

    files.push(ResolvedInstallFile {
        common: CommonResolvedInstallFile {
            id: id.to_owned(),
            source: source.to_path_buf(),
            destination: PathBuf::from(destination),
            kind,
            force,
            formats: None,
        },
    });
    Ok(())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    files: BTreeMap<String, InstallFile>,
    #[serde(default)]
    registry: BTreeMap<String, RegistryValue>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct InstallFile {
    #[serde(flatten)]
    common: CommonInstallFile,
}

impl InstallFiles {
    pub fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        for (id, file) in &self.files {
            validation.check(validate_common_file(id, &file.common, TARGET, None).map(|_| ()));
        }
        for (id, value) in &self.registry {
            validation.check(registry::validate_value(id, value));
        }
        validation.finish()
    }

    pub(crate) fn registry(&self) -> &BTreeMap<String, RegistryValue> {
        &self.registry
    }
}

pub fn resolve_files(
    root: &Path,
    target: InstallTarget,
    files: &InstallFiles,
    selected: &[Format],
) -> Result<Vec<ResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in &files.files {
        let Some(validated) = validate_common_file(id, &file.common, target, Some(selected))?
        else {
            continue;
        };
        resolved.push(ResolvedInstallFile {
            common: resolve_common_file(root, target, id, &file.common, validated)?,
        });
    }
    Ok(resolved)
}

pub(crate) fn normalize_entries(entries: &mut Vec<ResolvedInstallFile>) -> Result<()> {
    let mut normalized = Vec::with_capacity(entries.len());
    for mut entry in entries.drain(..) {
        entry.common.destination =
            normalize_destination(&entry.common.destination, &entry.common.id)?;
        push_normalized(&mut normalized, entry)?;
    }
    *entries = normalized;
    Ok(())
}

fn push_normalized(
    entries: &mut Vec<ResolvedInstallFile>,
    entry: ResolvedInstallFile,
) -> Result<()> {
    let destination = entry.common.destination.clone();
    let kind = entry.common.kind;
    let id = entry.common.id.clone();
    let force = entry.common.force;

    if let Some(index) = entries
        .iter()
        .position(|existing| same_destination(&existing.common.destination, &destination))
    {
        match (kind, entries[index].common.kind) {
            (InstallSourceKind::File, InstallSourceKind::File) if force => {
                entries.remove(index);
            }
            (InstallSourceKind::File, InstallSourceKind::File) => {
                bail!(
                    "install file '{id}' would overwrite an already declared file: {}. Set force = true to overwrite",
                    destination.display()
                );
            }
            (InstallSourceKind::Dir, InstallSourceKind::Dir) if force => {
                entries.remove(index);
            }
            (InstallSourceKind::Dir, InstallSourceKind::Dir) => {
                bail!(
                    "install file '{id}' would duplicate an already declared directory: {}. Set force = true to replace it",
                    destination.display()
                );
            }
            (InstallSourceKind::File, InstallSourceKind::Dir) => {
                bail!(
                    "install file '{id}' cannot replace an already declared directory with a file: {}",
                    destination.display()
                );
            }
            (InstallSourceKind::Dir, InstallSourceKind::File) => {
                bail!(
                    "install file '{id}' cannot replace an already declared file with a directory: {}",
                    destination.display()
                );
            }
        }
    }

    if kind == InstallSourceKind::File
        && let Some(existing) = entries.iter().find(|existing| {
            existing.common.kind == InstallSourceKind::Dir
                && is_ancestor(&existing.common.destination, &destination)
        })
    {
        bail!(
            "install file '{id}' cannot be installed below an already declared directory: {}. Declare a more specific directory or file entry instead",
            existing.common.destination.display()
        );
    }

    if let Some(existing) = entries.iter().find(|existing| {
        existing.common.kind == InstallSourceKind::File
            && is_ancestor(&existing.common.destination, &destination)
    }) {
        bail!(
            "install file '{id}' cannot be installed below an already declared file: {}",
            existing.common.destination.display()
        );
    }

    if let Some(existing) = entries
        .iter()
        .find(|existing| is_ancestor(&destination, &existing.common.destination))
    {
        if kind == InstallSourceKind::File {
            bail!(
                "install file '{id}' cannot be installed at a path that contains an already declared entry: {}",
                existing.common.destination.display()
            );
        }
        if !force {
            bail!(
                "install file '{id}' would overwrite an already declared entry: {}. Set force = true to overwrite",
                existing.common.destination.display()
            );
        }
        entries.retain(|existing| !is_ancestor(&destination, &existing.common.destination));
    }

    entries.push(entry);
    Ok(())
}

fn same_destination(left: &Path, right: &Path) -> bool {
    destination_key(left) == destination_key(right)
}

fn is_ancestor(ancestor: &Path, path: &Path) -> bool {
    let ancestor = destination_key(ancestor);
    let path = destination_key(path);
    path != ancestor && path.starts_with(&ancestor)
}

fn destination_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn normalize_destination(path: &Path, id: &str) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            _ => bail!(
                "install file '{id}' has invalid Windows destination: {}",
                path.display()
            ),
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    Ok(normalized)
}

fn validate_destination(destination: &str, id: &str) -> Result<()> {
    if destination.trim().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    let path = PathBuf::from(destination);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_)
                    | Component::RootDir
                    | Component::ParentDir
                    | Component::CurDir
            )
        })
    {
        bail!(
            "install file '{id}' destination must be relative and cannot contain '.' or '..' on Windows"
        );
    }
    Ok(())
}
