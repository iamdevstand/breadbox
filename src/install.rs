use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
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

    pub(crate) fn validate_base(self, base: Option<&str>, id: &str) -> Result<()> {
        (self.validate_base)(base, id)
    }

    pub(crate) fn validate_destination(self, destination: &str, id: &str) -> Result<()> {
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
    pub linux: Option<crate::linux::install::InstallFiles>,
    #[serde(flatten)]
    targets: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Default)]
pub struct ResolvedInstall {
    linux: Vec<crate::linux::install::ResolvedInstallFile>,
}

impl ResolvedInstall {
    pub fn resolve(config: &InstallConfig, formats: &[Format], root: &Path) -> Result<Self> {
        let enabled = crate::formats::enabled_formats();
        config.validate_targets(&enabled)?;
        let mut resolved = Self::default();
        for target in crate::formats::install_targets(formats) {
            match target.key() {
                "linux" => {
                    let Some(files) = config.linux.as_ref() else {
                        continue;
                    };
                    resolved.linux = crate::linux::install::resolve_files(
                        root, target, files, formats, &enabled,
                    )?;
                }
                other => bail!("install target '{other}' has no resolver"),
            }
        }
        Ok(resolved)
    }

    pub fn linux_files_for(
        &self,
        format: Format,
    ) -> Vec<&crate::linux::install::ResolvedInstallFile> {
        self.linux
            .iter()
            .filter(|file| match &file.formats {
                Some(formats) => formats.contains(&format),
                None => true,
            })
            .collect()
    }
}

impl InstallConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(files) = &self.linux {
            files.validate(&crate::formats::enabled_formats())?;
        }
        Ok(())
    }

    fn validate_targets(&self, formats: &[Format]) -> Result<()> {
        let known = formats
            .iter()
            .flat_map(|format| format.install_targets())
            .map(|target| target.key())
            .collect::<BTreeSet<_>>();
        if self.linux.is_some()
            && !formats.iter().any(|format| {
                format
                    .install_targets()
                    .contains(&crate::linux::install::TARGET)
            })
        {
            bail!("unknown [install.linux] target");
        }
        for target in self.targets.keys() {
            if !known.contains(target.as_str()) {
                bail!("unknown [install.{target}] target");
            }
        }
        Ok(())
    }
}

pub(crate) fn resolve_source(root: &Path, source: &str, id: &str) -> Result<PathBuf> {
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

pub(crate) fn resolve_destination(
    target: InstallTarget,
    destination: &str,
    id: &str,
) -> Result<PathBuf> {
    target.validate_destination(destination, id)?;
    Ok(PathBuf::from(destination))
}
