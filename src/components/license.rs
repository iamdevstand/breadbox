use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::install::FileRole;
use crate::linux::staging::{self, StagedInstallFile};
use crate::pipeline::BuildContext;
use crate::project::resolve_path;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    license_file: Option<String>,
}

pub(super) const SPEC: Component = Component {
    enabled,
    format_support: FormatSupport::LinuxPackages,
    validate: Some(validate),
    prepare: None,
    stage_linux: Some(stage_linux),
    desktop_entries: None,
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.license.license_file.is_some()
}

fn validate(config: &BreadboxConfig, root: &Path, _formats: &[Format]) -> Result<()> {
    let _ = resolve_license_file(&config.components.license, root)?;
    Ok(())
}

fn stage_linux(
    context: &BuildContext,
    root: &Path,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    let config = context.config;
    let Some(source) =
        resolve_license_file(&config.breadbox.components.license, &config.project_root)?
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
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create directory: {}", parent.display()))?;
    }
    fs::copy(&source, &destination)
        .with_context(|| format!("cannot stage license file to {}", destination.display()))?;
    staging::push_file(files, destination, FileRole::License);
    Ok(())
}

fn resolve_license_file(config: &Config, root: &Path) -> Result<Option<PathBuf>> {
    let Some(value) = config.license_file.as_deref() else {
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
