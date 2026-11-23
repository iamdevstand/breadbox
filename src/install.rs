use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;

#[derive(Debug, Clone, Copy)]
pub struct InstallTarget {
    key: &'static str,
    validate_base: fn(Option<&str>, &str) -> Result<()>,
    validate_destination: fn(&str, &str) -> Result<()>,
}

impl InstallTarget {
    pub const fn new(
        key: &'static str,
        validate_base: fn(Option<&str>, &str) -> Result<()>,
        validate_destination: fn(&str, &str) -> Result<()>,
    ) -> Self {
        Self {
            key,
            validate_base,
            validate_destination,
        }
    }

    pub fn key(self) -> &'static str {
        self.key
    }

    fn validate_base(self, base: Option<&str>, id: &str) -> Result<()> {
        (self.validate_base)(base, id)
    }

    fn validate_destination(self, destination: &str, id: &str) -> Result<()> {
        (self.validate_destination)(destination, id)
    }
}

impl PartialEq for InstallTarget {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for InstallTarget {}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct InstallConfig {
    #[serde(flatten)]
    pub targets: BTreeMap<String, InstallFiles>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    pub files: BTreeMap<String, InstallFile>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFile {
    pub source: String,
    pub destination: String,
    #[serde(default)]
    pub recursive: bool,
    pub base: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub id: String,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub recursive: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedInstall {
    targets: BTreeMap<String, Vec<ResolvedInstallFile>>,
}

impl ResolvedInstall {
    pub fn resolve(config: &InstallConfig, formats: &[Format], root: &Path) -> Result<Self> {
        config.validate_targets(&crate::formats::enabled_formats())?;
        let mut resolved = Self::default();
        for target in crate::formats::install_targets(formats) {
            let Some(files) = config.targets.get(target.key()) else {
                continue;
            };
            let files = resolve_files(root, target, &files.files)?;
            resolved.targets.insert(target.key().to_string(), files);
        }
        Ok(resolved)
    }

    pub fn files(&self, target: &str) -> &[ResolvedInstallFile] {
        self.targets.get(target).map_or(&[], Vec::as_slice)
    }
}

impl InstallConfig {
    fn validate_targets(&self, formats: &[Format]) -> Result<()> {
        let known = formats
            .iter()
            .flat_map(|format| format.install_targets())
            .map(|target| target.key())
            .collect::<BTreeSet<_>>();
        for target in self.targets.keys() {
            if !known.contains(target.as_str()) {
                bail!("unknown [install.{target}] target");
            }
        }
        Ok(())
    }
}

fn resolve_files(
    root: &Path,
    target: InstallTarget,
    files: &BTreeMap<String, InstallFile>,
) -> Result<Vec<ResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in files {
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
        resolved.push(ResolvedInstallFile {
            id: id.clone(),
            source,
            destination,
            recursive,
        });
    }
    Ok(resolved)
}

fn resolve_source(root: &Path, source: &str, id: &str) -> Result<PathBuf> {
    if source.trim().is_empty() {
        bail!("install file '{id}' has empty source");
    }
    let path = Path::new(source);
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    })
}

fn resolve_destination(target: InstallTarget, destination: &str, id: &str) -> Result<PathBuf> {
    target.validate_destination(destination, id)?;
    Ok(PathBuf::from(destination))
}

pub fn copy_install_file(destination: &Path, file: &ResolvedInstallFile) -> Result<()> {
    if file.recursive {
        copy_dir_recursive(&file.source, destination)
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
        Ok(())
    }
}

fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)
        .with_context(|| format!("cannot create directory: {}", destination.display()))?;
    for entry in fs::read_dir(source)
        .with_context(|| format!("cannot read directory: {}", source.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if file_type.is_file() {
            fs::copy(&path, &target).with_context(|| {
                format!("cannot copy {} to {}", path.display(), target.display())
            })?;
        }
    }
    Ok(())
}
