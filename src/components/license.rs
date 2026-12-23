use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::install::InstallSourceKind;
use crate::linux::install::{self, FileRole};
use crate::linux::staging::{self, StagedInstallFile};
use crate::pipeline::BuildContext;
use crate::project::resolve_path;
use crate::windows::install as windows_install;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    license_file: Option<String>,
}

impl Config {
    pub(crate) fn resolve_file(&self, root: &Path) -> Result<Option<PathBuf>> {
        let Some(value) = self.license_file.as_deref() else {
            return Ok(None);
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
        Ok(Some(source))
    }
}

pub(super) const SPEC: Component = Component {
    name: "license",
    enabled,
    format_support: FormatSupport::AnyPackage,
    validate: Some(validate),
    prepare: None,
    stage_linux: Some(stage_linux),
    windows_files: Some(windows_files),
    windows_registry: None,
    windows_features: None,
    windows_environment: None,
    desktop_entries: None,
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.license.license_file.is_some()
}

fn validate(config: &BreadboxConfig, root: &Path, _formats: &[Format]) -> Result<()> {
    config.components.license.resolve_file(root).map(|_| ())
}

fn stage_linux(
    context: &BuildContext,
    root: &Path,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    let config = context.config;
    let Some(source) = config
        .breadbox
        .components
        .license
        .resolve_file(&config.project_root)?
    else {
        return Ok(());
    };
    let Some(name) = source.file_name() else {
        bail!("components.license.license-file has no filename");
    };

    let destination = match context.format.name {
        "rpm" => root
            .join("usr/share/licenses")
            .join(crate::formats::rpm_package_name(
                &config.manifest.package_name,
            )?)
            .join(name),
        "appimage" => root.join(name),
        "deb" => root
            .join("usr/share/doc")
            .join(crate::formats::deb_package_name(
                &config.manifest.package_name,
            )?)
            .join("copyright"),
        "pkg" => root
            .join("usr/share/licenses")
            .join(crate::formats::pkg_package_name(
                &config.manifest.package_name,
            )?)
            .join(name),
        other => bail!("license component has no layout for format '{other}'"),
    };
    if let Some(parent) = destination.parent() {
        install::create_dirs(parent)?;
    }
    fs::copy(&source, &destination)
        .with_context(|| format!("cannot stage license file to {}", destination.display()))?;
    install::set_mode(&destination, install::DEFAULT_FILE_MODE)?;
    staging::push_file(files, destination, FileRole::License);
    Ok(())
}

fn windows_files(
    context: &BuildContext,
    files: &mut Vec<windows_install::ResolvedInstallFile>,
) -> Result<()> {
    let config = context.config;
    let Some(source) = config
        .breadbox
        .components
        .license
        .resolve_file(&config.project_root)?
    else {
        return Ok(());
    };
    let Some(name) = source.file_name() else {
        bail!("components.license.license-file has no filename");
    };

    windows_install::push(
        files,
        "license",
        &source,
        Path::new(name),
        InstallSourceKind::File,
        false,
        None,
    )?;
    Ok(())
}
