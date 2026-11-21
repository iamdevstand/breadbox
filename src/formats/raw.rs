use anyhow::{Context, Result};

use crate::formats::Format;
use crate::output;
use crate::pipeline::BuildContext;

pub(super) static FORMAT: Format = Format {
    name: "raw",
    build,
    dependencies: &[],
};

pub(super) fn build(context: &BuildContext) -> Result<()> {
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
    std::fs::copy(&source, &destination)
        .with_context(|| format!("cannot copy binary to {}", destination.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&destination)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&destination, permissions)?;
    }

    output::artifact(&context.format.name().to_uppercase(), &destination);
    Ok(())
}
