use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::{Format, Host};
use crate::linux;
use crate::linux::install;
use crate::linux::staging;
use crate::output;
use crate::pipeline::{self, BuildContext};
use crate::project::resolve_path;
use crate::validation::Validation;

use super::util;

const WGET: Dependency = Dependency::tool_with_message("wget", "Install wget");
const LINUXDEPLOY_RELEASE: &str = "1-alpha-20251107-1";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    libraries: Vec<String>,
    exclude_libraries: Vec<String>,
}

impl Config {
    fn validate(&self, root: &Path) -> Result<()> {
        let mut validation = Validation::new();
        for value in util::validated_normalized_list(
            &self.libraries,
            "formats.appimage.libraries",
            &mut validation,
        ) {
            let path = resolve_path(root, value);
            if !path.is_file() {
                validation.push(anyhow!(
                    "formats.appimage.libraries file does not exist: {}",
                    path.display()
                ));
            }
        }
        let _ = util::validated_normalized_list(
            &self.exclude_libraries,
            "formats.appimage.exclude-libraries",
            &mut validation,
        );
        validation.finish()
    }

    fn resolved_libraries(&self, root: &Path) -> Vec<PathBuf> {
        util::normalized_list(&self.libraries)
            .into_iter()
            .map(|value| resolve_path(root, value))
            .collect()
    }

    fn exclude_libraries(&self) -> Vec<&str> {
        util::normalized_list(&self.exclude_libraries)
    }
}

pub(crate) const SPEC: Format = Format {
    name: "appimage",
    description: "Build a Linux AppImage bundle",
    host: Host::Linux,
    install_targets: &[install::TARGET],
    validate_config: Some(validate_config),
    build: build_appimage,
    dependencies: &[WGET],
    ..Format::DEFAULT
};

fn validate_config(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let mut validation = Validation::new();

    let desktop = linux::desktop::validate_config(&config.linux.desktop);
    let desktop_valid = desktop.is_ok();
    validation.check(desktop);
    validation.check(config.formats.appimage.validate(root));

    let icons = match config.linux.resolved_icons(root) {
        Ok(icons) => Some(icons),
        Err(error) => {
            validation.push(error);
            None
        }
    };
    let preferred = if let Some(icons) = &icons {
        if icons.is_empty() {
            validation.push(anyhow!("appimage requires at least one linux.icons entry"));
            None
        } else {
            linux::config::LinuxConfig::preferred_icon(icons)
        }
    } else {
        None
    };

    if desktop_valid && let Some(preferred) = preferred {
        match linux::desktop::configured_icon(config) {
            Ok(Some(icon)) => {
                let icon = icon.trim();
                if icon.is_empty() {
                    validation.push(anyhow!(
                        "desktop entry must contain a non-empty Icon value for appimage builds"
                    ));
                } else {
                    validation.check(root_icon_filename(icon, preferred.extension).map(|_| ()));
                }
            }
            Ok(None) => validation.push(anyhow!(
                "desktop entry must contain a non-empty Icon value for appimage builds"
            )),
            Err(error) => validation.push(error),
        }
    }

    validation.finish()
}

fn build_appimage(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(context)?;
    let desktop_icon = desktop
        .icon
        .as_deref()
        .filter(|value| !value.is_empty())
        .context("desktop entry must contain a non-empty Icon value for appimage builds")?;
    let identifier = config.breadbox.linux.identifier()?;
    let arch = appimage_arch(config.arch);

    let appdir = context
        .temp
        .join(format!("{}.AppDir", config.manifest.package_name));
    install::create_dirs(&appdir)?;
    let mut staged = staging::stage_base(&appdir, context, &desktop.contents)?;

    staging::stage_install_files(&appdir, context, &mut staged.files)?;

    let top_desktop = appdir.join(format!("{identifier}.desktop"));
    if !top_desktop.exists() {
        fs::copy(&staged.desktop, &top_desktop)
            .with_context(|| format!("cannot stage desktop file to {}", top_desktop.display()))?;
        install::set_mode(&top_desktop, install::DEFAULT_FILE_MODE)?;
        staging::push_file(
            &mut staged.files,
            top_desktop.clone(),
            install::FileRole::Data,
        );
    }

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
    if hicolor_icon != staged_icon && !hicolor_icon.exists() {
        fs::copy(&staged_icon, &hicolor_icon)
            .with_context(|| format!("cannot stage icon to {}", hicolor_icon.display()))?;
        install::set_mode(&hicolor_icon, install::DEFAULT_FILE_MODE)?;
        staging::push_file(
            &mut staged.files,
            hicolor_icon.clone(),
            install::FileRole::Data,
        );
    }
    let top_icon = appdir.join(&icon_filename);
    if !top_icon.exists() {
        fs::copy(&hicolor_icon, &top_icon)
            .with_context(|| format!("cannot stage icon to {}", top_icon.display()))?;
        install::set_mode(&top_icon, install::DEFAULT_FILE_MODE)?;
        staging::push_file(&mut staged.files, top_icon, install::FileRole::Data);
    }

    let linuxdeploy = ensure_linuxdeploy(context, arch)?;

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
        .arg(&hicolor_icon);
    for library in config
        .breadbox
        .formats
        .appimage
        .resolved_libraries(&config.project_root)
    {
        if !library.is_file() {
            bail!(
                "formats.appimage.libraries file does not exist: {}",
                library.display()
            );
        }
        command.arg("--library").arg(library);
    }
    for pattern in config.breadbox.formats.appimage.exclude_libraries() {
        command.arg("--exclude-library").arg(pattern);
    }
    command.arg("--output").arg("appimage");
    pipeline::execute(&mut command)?;

    let destination = resolve_output(&destination, context.temp, &linuxdeploy)?;

    Ok(destination)
}

fn artifact_name(config: &BuildConfig) -> String {
    format!(
        "{}_{}_{}.AppImage",
        config.manifest.package_name,
        config.manifest.version,
        appimage_arch(config.arch)
    )
}

fn ensure_linuxdeploy(context: &BuildContext, arch: &str) -> Result<PathBuf> {
    let digest = linuxdeploy_digest(arch);
    if digest.is_empty() {
        bail!("no linuxdeploy checksum for architecture {arch}");
    }

    let cache_path = linuxdeploy_cache_path(arch);
    if let Some(path) = &cache_path
        && path.is_file()
        && verify_sha256(path, digest).is_ok()
    {
        output::note(&format!("using cached linuxdeploy {arch}"));
        return cached_executable(context, path, arch);
    }

    if cache_path.as_ref().is_some_and(|path| path.is_file()) {
        output::note(&format!(
            "cached linuxdeploy {arch} failed checksum, downloading again"
        ));
    } else {
        output::note(&format!("downloading linuxdeploy {arch}"));
    }

    let staged = context.temp.join(format!("linuxdeploy-{arch}.AppImage"));
    let url = format!(
        "https://github.com/linuxdeploy/linuxdeploy/releases/download/{LINUXDEPLOY_RELEASE}/linuxdeploy-{arch}.AppImage"
    );
    let mut download = Command::new("wget");
    download
        .arg("--progress=dot:giga")
        .arg("--timeout=30")
        .arg("--tries=5")
        .arg("-O")
        .arg(&staged)
        .arg(&url)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    pipeline::execute(&mut download)?;
    verify_sha256(&staged, digest)?;
    install::set_executable(&staged)?;

    if let Some(path) = &cache_path {
        match cache_linuxdeploy(&staged, path) {
            Ok(()) => return Ok(path.clone()),
            Err(error) => output::warning(&format!("cannot cache linuxdeploy: {error}")),
        }
    }
    Ok(staged)
}

fn cached_executable(context: &BuildContext, cache_path: &Path, arch: &str) -> Result<PathBuf> {
    if install::set_executable(cache_path).is_ok() {
        return Ok(cache_path.to_path_buf());
    }

    output::note(&format!(
        "cannot make cached linuxdeploy {arch} executable, using a temporary copy"
    ));
    let staged = context
        .temp
        .join(format!("linuxdeploy-{arch}-cached.AppImage"));
    fs::copy(cache_path, &staged)
        .with_context(|| format!("cannot copy cached linuxdeploy to {}", staged.display()))?;
    install::set_executable(&staged)?;
    Ok(staged)
}

fn linuxdeploy_cache_path(arch: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty() && Path::new(value.as_os_str()).is_absolute())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty() && Path::new(value.as_os_str()).is_absolute())
                .map(|home| PathBuf::from(home).join(".cache"))
        })?;
    Some(
        base.join("breadbox")
            .join("linuxdeploy")
            .join(format!("{LINUXDEPLOY_RELEASE}-{arch}"))
            .join(format!("linuxdeploy-{arch}.AppImage")),
    )
}

fn cache_linuxdeploy(source: &Path, destination: &Path) -> Result<()> {
    let parent = destination
        .parent()
        .context("linuxdeploy cache path has no parent")?;
    fs::create_dir_all(parent)?;

    let mut name = destination
        .file_name()
        .context("linuxdeploy cache path has no file name")?
        .to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = parent.join(name);

    let result = (|| {
        fs::copy(source, &temporary)?;
        install::set_executable(&temporary)?;
        fs::rename(&temporary, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn resolve_output(expected: &Path, temp_dir: &Path, linuxdeploy: &Path) -> Result<PathBuf> {
    if expected.is_file() {
        return Ok(expected.to_path_buf());
    }

    let mut candidates = fs::read_dir(temp_dir)
        .with_context(|| format!("cannot read directory: {}", temp_dir.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path.extension().and_then(|ext| ext.to_str()) == Some("AppImage")
                && path != linuxdeploy
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| !name.starts_with("linuxdeploy-"))
        })
        .collect::<Vec<_>>();
    candidates.sort();
    if candidates.len() == 1 {
        let found = candidates.remove(0);
        if let Some(parent) = expected.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&found, expected).with_context(|| {
            format!(
                "cannot copy AppImage from {} to {}",
                found.display(),
                expected.display()
            )
        })?;
        return Ok(expected.to_path_buf());
    }

    bail!("linuxdeploy did not produce {}", expected.display());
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
    let mut file =
        fs::File::open(path).with_context(|| format!("cannot checksum {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .with_context(|| format!("cannot checksum {}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut actual = String::with_capacity(64);
    for byte in hasher.finalize() {
        actual.push(HEX[(byte >> 4) as usize] as char);
        actual.push(HEX[(byte & 0xf) as usize] as char);
    }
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

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{
        Config, appimage_arch, linuxdeploy_digest, resolve_output, root_icon_filename,
        verify_sha256,
    };
    use crate::arch::Arch;

    #[test]
    fn root_icon_filename_accepts_missing_or_matching_extension() {
        assert_eq!(root_icon_filename("myapp", "svg").unwrap(), "myapp.svg");
        assert_eq!(root_icon_filename("myapp.svg", "svg").unwrap(), "myapp.svg");
        assert_eq!(root_icon_filename("myapp.PNG", "png").unwrap(), "myapp.PNG");
    }

    #[test]
    fn root_icon_filename_rejects_mismatch_and_invalid_values() {
        let mismatch = root_icon_filename("myapp.png", "svg")
            .unwrap_err()
            .to_string();
        assert!(mismatch.contains("must use .svg or omit the extension"));

        let invalid = root_icon_filename(".", "svg").unwrap_err().to_string();
        assert!(invalid.contains("invalid desktop Icon value"));
    }

    #[test]
    fn arch_and_digest_are_mapped() {
        assert_eq!(appimage_arch(Arch::X86), "i386");
        assert_eq!(appimage_arch(Arch::X86_64), "x86_64");
        assert_eq!(appimage_arch(Arch::Arm), "armhf");
        assert_eq!(appimage_arch(Arch::Aarch64), "aarch64");

        for arch in ["i386", "x86_64", "armhf", "aarch64"] {
            assert!(
                !linuxdeploy_digest(arch).is_empty(),
                "missing digest for {arch}"
            );
        }
        assert!(linuxdeploy_digest("sparc").is_empty());
    }

    #[test]
    fn config_validation_rejects_invalid_library_entries() {
        let root = tempdir().unwrap();
        let library = root.path().join("libcustom.so");
        fs::write(&library, "").unwrap();

        let config = Config {
            libraries: vec!["libcustom.so".to_string(), "bad\nname".to_string()],
            exclude_libraries: vec!["libcuda.so*".to_string(), "".to_string()],
        };
        let error = config.validate(root.path()).unwrap_err().to_string();
        assert!(error.contains("formats.appimage.libraries must not contain newlines"));
        assert!(error.contains("formats.appimage.exclude-libraries contains an empty value"));

        let missing = Config {
            libraries: vec!["missing.so".to_string()],
            exclude_libraries: Vec::new(),
        };
        let error = missing.validate(root.path()).unwrap_err().to_string();
        assert!(error.contains("formats.appimage.libraries file does not exist"));
    }

    #[test]
    fn verify_sha256_checks_streamed_file_contents() {
        let temp = tempdir().unwrap();
        let path = temp.path().join("linuxdeploy");
        fs::write(&path, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        verify_sha256(&path, abc).unwrap();

        let large = vec![b'a'; 200_000];
        fs::write(&path, &large).unwrap();
        let streaming = "2287d207f24a941ff3b56c04c8a25ad56b63e3023207b3bb5b4ac0c9869d74be";
        verify_sha256(&path, streaming).unwrap();

        let error = verify_sha256(&path, abc).unwrap_err().to_string();
        assert!(error.contains("linuxdeploy checksum mismatch: expected"));
        assert!(error.contains(streaming));

        let missing = temp.path().join("missing");
        let error = verify_sha256(&missing, abc).unwrap_err().to_string();
        assert!(error.contains("cannot checksum"));
    }

    #[test]
    fn resolve_output_ignores_linuxdeploy_and_accepts_single_candidate() {
        let temp = tempdir().unwrap();
        let out = temp.path().join("out");
        fs::create_dir_all(&out).unwrap();
        let expected = out.join("demo_1.0.0_x86_64.AppImage");
        let linuxdeploy = temp.path().join("linuxdeploy-x86_64.AppImage");
        let produced = temp.path().join("Demo-x86_64.AppImage");
        fs::write(&linuxdeploy, "tool").unwrap();
        fs::write(&produced, "app").unwrap();

        let resolved = resolve_output(&expected, temp.path(), &linuxdeploy).unwrap();
        assert_eq!(resolved, expected);
        assert_eq!(fs::read(&expected).unwrap(), b"app");
    }

    #[test]
    fn resolve_output_rejects_missing_or_ambiguous_candidates() {
        let temp = tempdir().unwrap();
        let out = temp.path().join("out");
        fs::create_dir_all(&out).unwrap();
        let expected = out.join("demo_1.0.0_x86_64.AppImage");
        let linuxdeploy = temp.path().join("linuxdeploy-x86_64.AppImage");
        fs::write(&linuxdeploy, "tool").unwrap();

        let missing = resolve_output(&expected, temp.path(), &linuxdeploy)
            .unwrap_err()
            .to_string();
        assert!(missing.contains("linuxdeploy did not produce"));

        fs::write(temp.path().join("a.AppImage"), "a").unwrap();
        fs::write(temp.path().join("b.AppImage"), "b").unwrap();
        let ambiguous = resolve_output(&expected, temp.path(), &linuxdeploy)
            .unwrap_err()
            .to_string();
        assert!(ambiguous.contains("linuxdeploy did not produce"));
    }
}
