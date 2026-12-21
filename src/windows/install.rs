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

use super::feature::{
    self as windows_feature, WindowsFeature, ensure_feature_defined, merge_features,
    validate_features,
};
use super::registry::{self, RegistryValue};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("windows", validate_destination);

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub common: CommonResolvedInstallFile,
    pub feature: Option<String>,
}

pub(crate) fn push(
    files: &mut Vec<ResolvedInstallFile>,
    id: &str,
    source: &Path,
    destination: &Path,
    kind: InstallSourceKind,
    force: bool,
    feature: Option<&str>,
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
        feature: feature
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    });
    Ok(())
}

pub(crate) fn collect_entries(
    context: &crate::pipeline::BuildContext,
    binary_destination: &Path,
) -> Result<Vec<ResolvedInstallFile>> {
    let config = context.config;
    let binary = config.binary_path();
    if !binary.is_file() {
        bail!(
            "binary not found for profile '{}': {}",
            config.profile,
            binary.display()
        );
    }

    let mut entries = Vec::new();
    push(
        &mut entries,
        "binary",
        binary,
        binary_destination,
        InstallSourceKind::File,
        false,
        None,
    )?;
    entries.extend(crate::components::windows_files(context)?);
    for file in config.resolved.windows_files_for(context.format) {
        entries.push((*file).clone());
    }
    normalize_entries(&mut entries)?;
    Ok(entries)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    files: BTreeMap<String, InstallFile>,
    #[serde(default)]
    registry: BTreeMap<String, RegistryValue>,
    #[serde(default)]
    features: BTreeMap<String, WindowsFeature>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct InstallFile {
    #[serde(flatten)]
    common: CommonInstallFile,
    #[serde(default)]
    feature: Option<String>,
}

impl InstallFiles {
    pub fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(validate_features(&self.features));
        for (id, file) in &self.files {
            validation.check(validate_common_file(id, &file.common, TARGET, None).map(|_| ()));
            if file
                .feature
                .as_deref()
                .is_some_and(|feature| feature.trim().is_empty())
            {
                validation.push(anyhow::anyhow!(
                    "install.windows.files.{id} has empty feature"
                ));
            }
        }
        for (id, value) in &self.registry {
            validation.check(registry::validate_value(id, value));
        }
        validation.finish()
    }

    pub(crate) fn validate_feature_refs(
        &self,
        features: &BTreeMap<String, WindowsFeature>,
    ) -> Result<()> {
        let mut validation = Validation::new();
        for (id, file) in &self.files {
            if let Some(feature) = file
                .feature
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                validation.check(ensure_feature_defined(
                    features,
                    feature,
                    &format!("install.windows.files.{id}"),
                ));
            }
        }
        for (id, value) in &self.registry {
            if let Some(feature) = value.feature() {
                validation.check(ensure_feature_defined(
                    features,
                    feature,
                    &format!("install.windows.registry.{id}"),
                ));
            }
        }
        validation.finish()
    }

    pub(crate) fn features(&self) -> &BTreeMap<String, WindowsFeature> {
        &self.features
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
        let feature = file
            .feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|feature| {
                windows_feature::canonical_feature_id(files.features(), feature)
                    .unwrap_or(feature)
                    .to_owned()
            });
        resolved.push(ResolvedInstallFile {
            common: resolve_common_file(root, target, id, &file.common, validated)?,
            feature,
        });
    }
    Ok(resolved)
}

pub(crate) fn effective_features(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<BTreeMap<String, WindowsFeature>> {
    let mut features = config
        .install
        .windows
        .as_ref()
        .map(|files| files.features().clone())
        .unwrap_or_default();
    validate_features(&features)?;
    merge_features(
        &mut features,
        crate::components::windows_features(config, formats)?,
    )?;
    Ok(features)
}

pub(crate) fn validate_feature_refs(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<()> {
    let features = effective_features(config, formats)?;
    match config.install.windows.as_ref() {
        Some(files) => files.validate_feature_refs(&features),
        None => Ok(()),
    }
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

pub(crate) fn normalize_destination(path: &Path, id: &str) -> Result<PathBuf> {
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
