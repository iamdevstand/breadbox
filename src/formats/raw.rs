use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::formats::{Format, Host};
use crate::pipeline::BuildContext;
use crate::platform::EXE_SUFFIX;
#[cfg(unix)]
use crate::platform::set_executable;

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

    let name = format!(
        "{}_{}_{}{EXE_SUFFIX}",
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
