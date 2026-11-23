use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::build_config::BuildConfig;
use crate::install;

pub struct StagedPaths {
    pub binary: PathBuf,
    pub desktop: PathBuf,
}

pub fn stage(root: &Path, config: &BuildConfig, desktop_contents: &str) -> Result<StagedPaths> {
    let identifier = config.breadbox.identifier()?;
    let bin_dir = root.join("usr/bin");
    let applications = root.join("usr/share/applications");

    fs::create_dir_all(&bin_dir)
        .with_context(|| format!("cannot create directory: {}", bin_dir.display()))?;
    fs::create_dir_all(&applications)
        .with_context(|| format!("cannot create directory: {}", applications.display()))?;

    let binary = bin_dir.join(&config.manifest.binary_name);
    fs::copy(config.binary_path(), &binary)
        .with_context(|| format!("cannot stage binary to {}", binary.display()))?;
    set_executable(&binary)?;

    let desktop = applications.join(format!("{identifier}.desktop"));
    fs::write(&desktop, desktop_contents)
        .with_context(|| format!("cannot write desktop file: {}", desktop.display()))?;

    for icon in config.breadbox.linux.resolved_icons(&config.project_root)? {
        let dir = root.join(format!("usr/share/icons/hicolor/{}/apps", icon.size));
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create directory: {}", dir.display()))?;
        let destination = dir.join(format!("{identifier}.{}", icon.extension));
        fs::copy(&icon.source, &destination)
            .with_context(|| format!("cannot stage icon to {}", destination.display()))?;
    }

    for file in config.resolved.files("linux") {
        let destination = root.join(
            file.destination
                .strip_prefix("/")
                .unwrap_or(&file.destination),
        );
        install::copy_install_file(&destination, file)?;
    }

    Ok(StagedPaths { binary, desktop })
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}
