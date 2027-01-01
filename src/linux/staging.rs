use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::linux::install::{self, FileRole, set_executable};
use crate::pipeline::BuildContext;

pub struct StagedInstallFile {
    pub destination: PathBuf,
    pub role: FileRole,
}

pub struct StagedPaths {
    pub binary: PathBuf,
    pub desktop: PathBuf,
    pub files: Vec<StagedInstallFile>,
}

pub fn stage(root: &Path, context: &BuildContext, desktop_contents: &str) -> Result<StagedPaths> {
    let mut staged = stage_base(root, context, desktop_contents)?;
    stage_install_files(root, context, &mut staged.files)?;
    Ok(staged)
}

pub(crate) fn stage_base(
    root: &Path,
    context: &BuildContext,
    desktop_contents: &str,
) -> Result<StagedPaths> {
    let config = context.config;
    let identifier = config.breadbox.linux.identifier()?;
    let bin_dir = root.join("usr/bin");
    let applications = root.join("usr/share/applications");
    let mut files = Vec::new();

    install::create_dirs(&bin_dir)?;
    install::create_dirs(&applications)?;

    let binary = bin_dir.join(&config.manifest.binary_name);
    fs::copy(config.binary_path(), &binary)
        .with_context(|| format!("cannot stage binary to {}", binary.display()))?;
    set_executable(&binary)?;
    push_file(&mut files, binary.clone(), FileRole::Data);

    let desktop = applications.join(format!("{identifier}.desktop"));
    fs::write(&desktop, desktop_contents)
        .with_context(|| format!("cannot write desktop file: {}", desktop.display()))?;
    install::set_mode(&desktop, install::DEFAULT_FILE_MODE)?;
    push_file(&mut files, desktop.clone(), FileRole::Data);

    for icon in config.breadbox.linux.resolved_icons(&config.project_root)? {
        let dir = root.join(format!("usr/share/icons/hicolor/{}/apps", icon.size));
        install::create_dirs(&dir)?;
        let destination = dir.join(format!("{identifier}.{}", icon.extension));
        fs::copy(&icon.source, &destination)
            .with_context(|| format!("cannot stage icon to {}", destination.display()))?;
        install::set_mode(&destination, install::DEFAULT_FILE_MODE)?;
        push_file(&mut files, destination, FileRole::Data);
    }

    crate::components::stage_linux(context, root, &mut files)?;

    Ok(StagedPaths {
        binary,
        desktop,
        files,
    })
}

pub(crate) fn stage_install_files(
    root: &Path,
    context: &BuildContext,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    for file in context.config.resolved.linux_files_for(context.format) {
        let destination = root.join(
            file.common
                .destination
                .strip_prefix("/")
                .unwrap_or(&file.common.destination),
        );
        for path in install::copy_install_file(&destination, file)? {
            push_file(files, path, file.role);
        }
    }
    Ok(())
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

pub(crate) fn relative_unix_path(root: &Path, destination: &Path) -> Option<String> {
    let relative = destination.strip_prefix(root).unwrap_or(destination);
    let unix = relative.to_string_lossy().replace('\\', "/");
    let unix = unix.trim_start_matches('/').to_string();
    if unix.is_empty() { None } else { Some(unix) }
}

pub(crate) fn config_unix_paths(root: &Path, staged: &StagedPaths) -> Vec<String> {
    let mut entries = std::collections::BTreeSet::new();
    for file in &staged.files {
        if !matches!(file.role, FileRole::Config) {
            continue;
        }
        if let Some(unix) = relative_unix_path(root, &file.destination) {
            entries.insert(unix);
        }
    }
    entries.into_iter().collect()
}
