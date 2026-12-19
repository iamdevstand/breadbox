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

pub(crate) fn push(
    files: &mut Vec<CommonResolvedInstallFile>,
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

    files.push(CommonResolvedInstallFile {
        id: id.to_owned(),
        source: source.to_path_buf(),
        destination: PathBuf::from(destination),
        kind,
        force,
        formats: None,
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
) -> Result<Vec<CommonResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in &files.files {
        let Some(validated) = validate_common_file(id, &file.common, target, Some(selected))?
        else {
            continue;
        };
        resolved.push(resolve_common_file(
            root,
            target,
            id,
            &file.common,
            validated,
        )?);
    }
    Ok(resolved)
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
