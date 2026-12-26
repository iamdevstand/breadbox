//! Install file configuration and resolution.
//!
//! `[install.<target>]` entries are validated and resolved into concrete source/
//! destination mappings for the selected formats (currently Linux/Windows).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::formats::Format;

mod file;
mod target;

pub(crate) use file::{
    CommonInstallFile, CommonResolvedInstallFile, InstallSourceKind, ValidatedCommonFile,
    resolve_common_file, validate_common_file,
};
pub(crate) use target::InstallTarget;

/// User-configured install targets from `breadbox.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct InstallConfig {
    pub linux: Option<crate::linux::install::InstallFiles>,
    pub windows: Option<crate::windows::install::InstallFiles>,
    #[serde(flatten)]
    targets: BTreeMap<String, toml::Value>,
}

/// Format-filtered, resolved install files ready for staging/packaging.
#[derive(Debug, Clone, Default)]
pub struct ResolvedInstall {
    linux: Vec<crate::linux::install::ResolvedInstallFile>,
    windows: Vec<crate::windows::install::ResolvedInstallFile>,
}

impl ResolvedInstall {
    /// Resolves configured install files for targets required by `formats`.
    pub fn resolve(config: &InstallConfig, formats: &[Format], root: &Path) -> Result<Self> {
        config.validate_targets(formats)?;
        let mut resolved = Self::default();
        for target in crate::formats::install_targets(formats) {
            match target.key() {
                "linux" => {
                    let Some(files) = config.linux.as_ref() else {
                        continue;
                    };
                    resolved.linux =
                        crate::linux::install::resolve_files(root, target, files, formats)?;
                }
                "windows" => {
                    let Some(files) = config.windows.as_ref() else {
                        continue;
                    };
                    resolved.windows =
                        crate::windows::install::resolve_files(root, target, files, formats)?;
                }
                other => bail!("install target '{other}' has no resolver"),
            }
        }
        Ok(resolved)
    }

    /// Returns Linux install files applicable to `format`.
    pub fn linux_files_for(
        &self,
        format: Format,
    ) -> Vec<&crate::linux::install::ResolvedInstallFile> {
        self.linux
            .iter()
            .filter(|file| match &file.common.formats {
                Some(formats) => formats.contains(&format),
                None => true,
            })
            .collect()
    }

    /// Returns Windows install files applicable to `format`.
    pub fn windows_files_for(
        &self,
        format: Format,
    ) -> Vec<&crate::windows::install::ResolvedInstallFile> {
        self.windows
            .iter()
            .filter(|file| match &file.common.formats {
                Some(formats) => formats.contains(&format),
                None => true,
            })
            .collect()
    }
}

impl InstallConfig {
    /// Validates per-target install config sections.
    pub fn validate(&self) -> Result<()> {
        if let Some(files) = &self.linux {
            files.validate()?;
        }
        if let Some(files) = &self.windows {
            files.validate()?;
        }
        Ok(())
    }

    fn validate_targets(&self, formats: &[Format]) -> Result<()> {
        let known = formats
            .iter()
            .flat_map(|format| format.install_targets)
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
