use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components::Component;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::install::FileRole;
use crate::linux::staging::{self, StagedInstallFile};
use crate::project::resolve_path;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub license_file: Option<String>,
}

pub struct License;

impl Component for License {
    fn enabled(&self, config: &BuildConfig) -> bool {
        config.breadbox.components.license.license_file.is_some()
    }

    fn validate(&self, config: &BreadboxConfig, root: &Path, formats: &[Format]) -> Result<()> {
        if !crate::formats::has_capability(formats, crate::linux::LINUX_PACKAGE) {
            return Ok(());
        }
        let Some(value) = config.components.license.license_file.as_deref() else {
            return Ok(());
        };
        let value = value.trim();
        if value.is_empty() {
            bail!("components.license.license-file must not be empty");
        }
        let source = resolve_path(root, Path::new(value));
        if !source.is_file() {
            bail!(
                "components.license.license-file does not exist: {}",
                source.display()
            );
        }
        Ok(())
    }

    fn stage_linux(
        &self,
        config: &BuildConfig,
        root: &Path,
        format: Format,
        files: &mut Vec<StagedInstallFile>,
    ) -> Result<()> {
        let Some(value) = config.breadbox.components.license.license_file.as_deref() else {
            return Ok(());
        };
        let value = value.trim();
        if value.is_empty() {
            bail!("components.license.license-file must not be empty");
        }
        let source = resolve_path(&config.project_root, Path::new(value));
        let Some(name) = source.file_name() else {
            bail!("components.license.license-file has no filename");
        };

        let destination = match format.name() {
            "rpm" => root
                .join("usr/share/licenses")
                .join(&config.manifest.package_name)
                .join(name),
            "appimage" => root.join(name),
            #[cfg(feature = "deb")]
            "deb" => root
                .join("usr/share/doc")
                .join(crate::formats::deb::package_name(
                    &config.manifest.package_name,
                )?)
                .join("copyright"),
            #[cfg(feature = "pkg")]
            "pkg" => root
                .join("usr/share/licenses")
                .join(crate::formats::pkg::package_name(
                    &config.manifest.package_name,
                )?)
                .join(name),
            other if format.has_capability(crate::linux::LINUX_PACKAGE) => {
                bail!("license component has no layout for format '{other}'")
            }
            _ => return Ok(()),
        };
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        fs::copy(&source, &destination)
            .with_context(|| format!("cannot stage license file to {}", destination.display()))?;
        staging::push_file(files, destination, FileRole::License);
        Ok(())
    }
}
