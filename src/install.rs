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
            .filter(|file| match &file.common.formats {
                Some(formats) => formats.contains(&format),
                None => true,
            })
            .collect()
    }
}

impl InstallConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(files) = &self.linux {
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
        if self.linux.is_some()
            && !formats.iter().any(|format| {
                format
                    .install_targets
                    .contains(&crate::linux::install::TARGET)
            })
        {
            crate::output::warning(
                "[install.linux] is unused because no selected format supports Linux install files",
            );
        }
        for target in self.targets.keys() {
            if !known.contains(target.as_str()) {
                bail!("unknown [install.{target}] target");
            }
        }
        Ok(())
    }
}
