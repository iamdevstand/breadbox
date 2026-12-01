use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::formats::{Format, no_config_dependencies};
use crate::pipeline::BuildContext;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {}

pub(super) static FORMAT: Format = Format {
    name: "raw",
    description: "Build the binary without packaging",
    hosts: &[],
    capabilities: &[],
    install_targets: &[],
    validate_manifest,
    validate_config,
    build,
    dependencies: &[],
    config_dependencies: no_config_dependencies,
};

fn validate_manifest(_manifest: &CargoManifest) -> Result<()> {
    Ok(())
}

fn validate_config(breadbox: &BreadboxConfig, _root: &Path) -> Result<()> {
    let _config = raw_config(breadbox)?;
    Ok(())
}

fn raw_config(breadbox: &BreadboxConfig) -> Result<Config> {
    Ok(breadbox.formats.section("raw")?.unwrap_or_default())
}

pub(super) fn build(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let manifest = &config.manifest;

    let name = if cfg!(windows) {
        format!(
            "{}_{}_{}.exe",
            manifest.package_name,
            manifest.version,
            config.arch.as_str()
        )
    } else {
        format!(
            "{}_{}_{}",
            manifest.package_name,
            manifest.version,
            config.arch.as_str()
        )
    };

    let source = config.binary_path();
    if !source.is_file() {
        anyhow::bail!(
            "binary not found for profile '{}': {}",
            config.profile,
            source.display()
        );
    }

    let destination = config.out_dir.join(name);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(source, &destination)
        .with_context(|| format!("cannot copy binary to {}", destination.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&destination)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&destination, permissions)?;
    }

    Ok(destination)
}
