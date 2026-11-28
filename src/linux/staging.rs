use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::build_config::BuildConfig;
use crate::formats::Format;
use crate::linux::install::{self, FileRole};

pub struct StagedInstallFile {
    pub destination: PathBuf,
    pub role: FileRole,
}

pub struct StagedPaths {
    pub binary: PathBuf,
    pub desktop: PathBuf,
    pub files: Vec<StagedInstallFile>,
}

pub fn stage(
    root: &Path,
    config: &BuildConfig,
    desktop_contents: &str,
    format: Format,
) -> Result<StagedPaths> {
    let identifier = config.breadbox.linux.identifier()?;
    let bin_dir = root.join("usr/bin");
    let applications = root.join("usr/share/applications");
    let mut files = Vec::new();

    fs::create_dir_all(&bin_dir)
        .with_context(|| format!("cannot create directory: {}", bin_dir.display()))?;
    fs::create_dir_all(&applications)
        .with_context(|| format!("cannot create directory: {}", applications.display()))?;

    let binary = bin_dir.join(&config.manifest.binary_name);
    fs::copy(config.binary_path(), &binary)
        .with_context(|| format!("cannot stage binary to {}", binary.display()))?;
    set_executable(&binary)?;
    push_file(&mut files, binary.clone(), FileRole::Data);

    let desktop = applications.join(format!("{identifier}.desktop"));
    fs::write(&desktop, desktop_contents)
        .with_context(|| format!("cannot write desktop file: {}", desktop.display()))?;
    push_file(&mut files, desktop.clone(), FileRole::Data);

    for icon in config.breadbox.linux.resolved_icons(&config.project_root)? {
        let dir = root.join(format!("usr/share/icons/hicolor/{}/apps", icon.size));
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create directory: {}", dir.display()))?;
        let destination = dir.join(format!("{identifier}.{}", icon.extension));
        fs::copy(&icon.source, &destination)
            .with_context(|| format!("cannot stage icon to {}", destination.display()))?;
        push_file(&mut files, destination, FileRole::Data);
    }

    for file in config.resolved.linux_files_for(format) {
        let destination = root.join(
            file.destination
                .strip_prefix("/")
                .unwrap_or(&file.destination),
        );
        for path in install::copy_install_file(&destination, file)? {
            push_file(&mut files, path, file.role);
        }
    }

    crate::components::stage_linux(config, root, format, &mut files)?;

    Ok(StagedPaths {
        binary,
        desktop,
        files,
    })
}

pub(crate) fn push_file(files: &mut Vec<StagedInstallFile>, destination: PathBuf, role: FileRole) {
    if let Some(file) = files
        .iter_mut()
        .find(|file| file.destination == destination)
    {
        file.role = role;
    } else {
        files.push(StagedInstallFile { destination, role });
    }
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
