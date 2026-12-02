use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::formats::{Format, Host};
#[cfg(unix)]
use crate::linux::install::set_executable;
use crate::pipeline::BuildContext;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {}

pub(crate) const SPEC: Format = Format {
    name: "raw",
    description: "Build the binary without packaging",
    host: Host::Any,
    install_targets: &[],
    validate_manifest: None,
    validate_config: None,
    build: build_raw,
    dependencies: &[],
    config_dependencies: None,
};

fn build_raw(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let manifest = &config.manifest;

    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let name = format!(
        "{}_{}_{}{suffix}",
        manifest.package_name,
        manifest.version,
        config.arch.as_str()
    );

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
    set_executable(&destination)?;

    Ok(destination)
}
