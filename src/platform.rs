#[cfg(unix)]
use std::fs;
use std::path::Path;

#[cfg(unix)]
use anyhow::Context;
use anyhow::Result;

#[cfg(windows)]
pub(crate) const EXE_SUFFIX: &str = ".exe";

#[cfg(not(windows))]
pub(crate) const EXE_SUFFIX: &str = "";

#[cfg(unix)]
pub(crate) fn has_executable_bit(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
pub(crate) fn has_executable_bit(_path: &Path) -> bool {
    false
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    has_executable_bit(path) || (cfg!(not(unix)) && path.is_file())
}

pub(crate) fn set_executable(path: &Path) -> Result<()> {
    set_mode(path, 0o755)
}

#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .with_context(|| format!("cannot read permissions: {}", path.display()))?
        .permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions)
        .with_context(|| format!("cannot set permissions: {}", path.display()))
}

#[cfg(not(unix))]
pub(crate) fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    anyhow::bail!("cannot set file permissions on this platform")
}

#[cfg(unix)]
pub(crate) fn mode_of(path: &Path) -> Result<u32> {
    use std::os::unix::fs::PermissionsExt;

    Ok(fs::metadata(path)
        .with_context(|| format!("cannot read permissions: {}", path.display()))?
        .permissions()
        .mode()
        & 0o7777)
}

#[cfg(not(unix))]
pub(crate) fn mode_of(_path: &Path) -> Result<u32> {
    anyhow::bail!("cannot read file permissions on this platform")
}
