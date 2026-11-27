use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::Format;
use crate::linux;
use crate::linux::install;
use crate::linux::staging;
use crate::output;
use crate::pipeline::{self, BuildContext};

const WGET: Dependency = Dependency::tool_with_message("wget", "Install wget");
const SHA256SUM: Dependency = Dependency::tool_with_message("sha256sum", "Install coreutils");
const LINUXDEPLOY_RELEASE: &str = "1-alpha-20251107-1";

pub(super) static FORMAT: Format = Format {
    name: "appimage",
    label: "APPIMAGE",
    hosts: &["linux"],
    capabilities: &[linux::LINUX_PACKAGE],
    install_targets: &[install::TARGET],
    validate_manifest,
    validate_config,
    build,
    dependencies: &[WGET, SHA256SUM],
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {}

fn validate_manifest(_manifest: &crate::cargo_manifest::CargoManifest) -> Result<()> {
    Ok(())
}

fn validate_config(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let _: Option<Config> = config.formats.section("appimage")?;
    let icons = config.linux.resolved_icons(root)?;
    if icons.is_empty() {
        bail!("appimage requires at least one linux.icons entry");
    }
    let preferred = linux::config::LinuxConfig::preferred_icon(&icons)
        .context("appimage requires a usable linux.icons entry")?;
    let icon = linux::desktop::icon_value(config, root)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .context("desktop entry must contain a non-empty Icon value for appimage builds")?;
    root_icon_filename(&icon, preferred.extension)?;
    Ok(())
}

fn build(context: &BuildContext) -> Result<()> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(config)?;
    let desktop_icon = desktop_icon_value(&desktop)?;
    let identifier = config.breadbox.identifier()?;
    let arch = appimage_arch(config.arch);

    let appdir = context
        .temp
        .join(format!("{}.AppDir", config.manifest.package_name));
    fs::create_dir_all(&appdir)
        .with_context(|| format!("cannot create directory: {}", appdir.display()))?;
    let staged = staging::stage(&appdir, config, &desktop, context.format)?;

    let top_desktop = appdir.join(format!("{identifier}.desktop"));
    fs::copy(&staged.desktop, &top_desktop)
        .with_context(|| format!("cannot stage desktop file to {}", top_desktop.display()))?;

    let icons = config.breadbox.linux.resolved_icons(&config.project_root)?;
    let preferred =
        linux::config::LinuxConfig::preferred_icon(&icons).context("missing linux.icons config")?;
    let staged_icon_name = format!("{identifier}.{}", preferred.extension);
    let staged_icon = appdir.join(format!(
        "usr/share/icons/hicolor/{}/apps/{staged_icon_name}",
        preferred.size
    ));
    let icon_filename = root_icon_filename(desktop_icon, preferred.extension)?;
    let hicolor_icon = appdir.join(format!(
        "usr/share/icons/hicolor/{}/apps/{icon_filename}",
        preferred.size
    ));
    if hicolor_icon != staged_icon {
        fs::copy(&staged_icon, &hicolor_icon)
            .with_context(|| format!("cannot stage icon to {}", hicolor_icon.display()))?;
    }
    let top_icon = appdir.join(&icon_filename);
    fs::copy(&hicolor_icon, &top_icon)
        .with_context(|| format!("cannot stage icon to {}", top_icon.display()))?;

    let linuxdeploy = context.temp.join(format!("linuxdeploy-{arch}.AppImage"));
    let url = format!(
        "https://github.com/linuxdeploy/linuxdeploy/releases/download/{LINUXDEPLOY_RELEASE}/linuxdeploy-{arch}.AppImage"
    );
    let mut download = Command::new("wget");
    download
        .arg("-q")
        .arg("-O")
        .arg(&linuxdeploy)
        .arg(&url)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    pipeline::execute(&mut download)?;
    verify_sha256(&linuxdeploy, linuxdeploy_digest(arch))?;
    set_executable(&linuxdeploy)?;

    let destination = config.out_dir.join(artifact_name(config));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut command = Command::new(&linuxdeploy);
    command
        .current_dir(context.temp)
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .env("LDAI_OUTPUT", &destination)
        .env("LINUXDEPLOY_OUTPUT_VERSION", &config.manifest.version)
        .arg("--appdir")
        .arg(&appdir)
        .arg("--executable")
        .arg(&staged.binary)
        .arg("--desktop-file")
        .arg(&top_desktop)
        .arg("--icon-file")
        .arg(&hicolor_icon)
        .arg("--output")
        .arg("appimage");
    pipeline::execute(&mut command)?;

    if !destination.is_file() {
        bail!("linuxdeploy did not produce {}", destination.display());
    }

    output::artifact(context.format.label(), &destination);
    Ok(())
}

fn artifact_name(config: &BuildConfig) -> String {
    format!(
        "{}_{}_{}.AppImage",
        config.manifest.package_name,
        config.manifest.version,
        appimage_arch(config.arch)
    )
}

fn desktop_icon_value(desktop: &str) -> Result<&str> {
    desktop
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("Icon="))
        .map(str::trim)
        .find(|value| !value.is_empty())
        .with_context(|| "desktop entry must contain a non-empty Icon value for appimage builds")
}

fn root_icon_filename(icon: &str, extension: &str) -> Result<String> {
    let name = Path::new(icon)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .with_context(|| format!("invalid desktop Icon value: {icon}"))?;
    if let Some(existing) = Path::new(name).extension().and_then(|ext| ext.to_str())
        && matches!(
            existing.to_ascii_lowercase().as_str(),
            "png" | "svg" | "xpm"
        )
    {
        if !existing.eq_ignore_ascii_case(extension) {
            bail!("desktop Icon '{icon}' must use .{extension} or omit the extension");
        }
        return Ok(name.to_string());
    }
    Ok(format!("{name}.{extension}"))
}

fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .with_context(|| format!("cannot checksum {}", path.display()))?;
    if !output.status.success() {
        bail!("sha256sum failed for {}", path.display());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let actual = stdout.split_whitespace().next().unwrap_or_default();
    if actual != expected {
        bail!("linuxdeploy checksum mismatch: expected {expected}, got {actual}");
    }
    Ok(())
}

fn linuxdeploy_digest(arch: &str) -> &'static str {
    match arch {
        "i386" => "a2a88d142aac42db779483ca07c10dbf318b27f514691107fc88a202faae17b5",
        "x86_64" => "c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d",
        "armhf" => "e359161979fa4bee50b92ce7102fb510299caebf34f711d983fba7a8f4bb1c2e",
        "aarch64" => "620095110d693282b8ebeb244a95b5e911cf8f65f76c88b4b47d16ae6346fcff",
        _ => "",
    }
}

fn appimage_arch(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "i386",
        Arch::X86_64 => "x86_64",
        Arch::Arm => "armhf",
        Arch::Aarch64 => "aarch64",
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
