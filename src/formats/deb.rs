use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::util;
use crate::formats::{Format, FormatsConfig, Host};
use crate::linux::install::FileRole;
use crate::linux::{install as linux_install, staging};
use crate::output;
use crate::pipeline::{self, BuildContext};
use crate::validation::Validation;

const DPKG_SHLIBDEPS: Dependency =
    Dependency::tool_with_message("dpkg-shlibdeps", "Install dpkg-dev on a dpkg-based system");
const DPKG_DEB: Dependency =
    Dependency::tool_with_message("dpkg-deb", "Install dpkg on a dpkg-based system");
const SHLIBDEPS_STAGING_WARNING: &str =
    "binaries to analyze should already be installed in their package's directory";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    extra_depends: Vec<String>,
    shlibdeps: bool,
    section: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            extra_depends: Vec::new(),
            shlibdeps: true,
            section: None,
        }
    }
}

impl Config {
    fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(util::validate_dependency_clauses(
            &self.extra_depends,
            "formats.deb.extra-depends",
            util::DependencyClausePolicy::NewlinesOnly,
        ));
        if let Some(section) = self.section() {
            validation.check(validate_section(section));
        }
        validation.finish()
    }

    fn extra_depends(&self) -> Vec<&str> {
        util::normalized_list(&self.extra_depends)
    }

    fn section(&self) -> Option<&str> {
        self.section
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

pub(crate) const SPEC: Format = Format {
    name: "deb",
    description: "Build a Debian package",
    host: Host::Linux,
    install_targets: &[linux_install::TARGET],
    validate_manifest: Some(validate_deb_manifest),
    validate_config: Some(validate_config),
    build: build_deb,
    dependencies: &[DPKG_DEB],
    config_dependencies: Some(config_dependencies),
};

fn validate_config(config: &BreadboxConfig, _root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    util::validate_required_fields(
        &mut validation,
        SPEC.name,
        &[
            ("description-short", config.description_short()),
            ("description-long", config.description_long()),
            ("publisher", config.publisher()),
        ],
    );
    validation.check(config.formats.deb.validate());
    validation.finish()
}

fn config_dependencies(formats: &FormatsConfig) -> &'static [Dependency] {
    if formats.deb.shlibdeps {
        &[DPKG_SHLIBDEPS]
    } else {
        &[]
    }
}

pub(crate) fn package_name(name: &str) -> Result<String> {
    util::sanitize_package_name(
        name,
        |character| matches!(character, '.' | '+' | '-'),
        &format!("package name '{name}' cannot be converted to a Debian package name"),
        Some((
            2,
            &format!("package name '{name}' must be at least two characters for deb builds"),
        )),
    )
}

fn validate_deb_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    Ok(())
}

fn build_deb(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let package = package_name(&config.manifest.package_name)?;
    let version = debian_version(&config.manifest.version);
    let arch = deb_arch(config.arch);

    let deb_dir = context.temp.join("deb");
    let debian_dir = deb_dir.join("debian");
    let stage = deb_dir.join("stage");
    fs::create_dir_all(&debian_dir)
        .with_context(|| format!("cannot create directory: {}", debian_dir.display()))?;
    fs::write(debian_dir.join("control"), "")
        .with_context(|| format!("cannot write {}", debian_dir.join("control").display()))?;

    let desktop = crate::linux::desktop::generate(context)?;
    let staged = staging::stage(&stage, context, &desktop.contents)?;
    let deb_settings = &config.breadbox.formats.deb;
    let extra_depends = deb_settings.extra_depends();
    let depends = if deb_settings.shlibdeps {
        let binaries = elf_paths(&staged)?;
        resolve_depends(&deb_dir, &binaries, &extra_depends)?
    } else {
        join_dependencies(&[], &extra_depends)
    };
    let control = control_contents(config, &stage, depends.as_deref(), deb_settings.section())?;
    let control_dir = stage.join("DEBIAN");
    linux_install::create_dirs(&control_dir)?;
    let control_path = control_dir.join("control");
    fs::write(&control_path, control)
        .with_context(|| format!("cannot write {}", control_path.display()))?;
    linux_install::set_mode(&control_path, linux_install::DEFAULT_FILE_MODE)?;
    write_conffiles(&control_dir, &stage, &staged)?;

    let destination = config
        .out_dir
        .join(format!("{package}_{version}_{arch}.deb"));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create directory: {}", parent.display()))?;
    }

    let mut command = Command::new("dpkg-deb");
    command
        .arg("--verbose")
        .arg("--root-owner-group")
        .arg("--build")
        .arg(&stage)
        .arg(&destination);
    pipeline::execute(&mut command)?;
    if !destination.is_file() {
        bail!("dpkg-deb did not produce {}", destination.display());
    }

    Ok(destination)
}

fn control_contents(
    config: &BuildConfig,
    stage: &Path,
    depends: Option<&str>,
    section: Option<&str>,
) -> Result<String> {
    let description = config
        .breadbox
        .description_short()
        .context("description-short is required for deb builds")?;
    let maintainer = config
        .breadbox
        .publisher()
        .context("publisher is required for deb builds")?;
    let homepage = config.breadbox.homepage();

    let mut lines = vec![
        format!("Package: {}", package_name(&config.manifest.package_name)?),
        format!(
            "Version: {}",
            debian_control_version(config.breadbox.linux.epoch(), &config.manifest.version)
        ),
        format!("Architecture: {}", deb_arch(config.arch)),
        format!("Maintainer: {maintainer}"),
        format!("Installed-Size: {}", directory_size_kib(stage)?),
    ];
    if let Some(section) = section {
        lines.push(format!("Section: {section}"));
    }
    if let Some(depends) = depends.filter(|value| !value.is_empty()) {
        lines.push(format!("Depends: {depends}"));
    }
    if let Some(homepage) = homepage {
        lines.push(format!("Homepage: {homepage}"));
    }
    lines.push(format!("Description: {description}"));
    let description_long = config
        .breadbox
        .description_long()
        .context("description-long is required for deb builds")?;
    for line in description_long.lines() {
        if line.is_empty() {
            lines.push(" .".to_string());
        } else {
            lines.push(format!(" {line}"));
        }
    }
    Ok(format!("{}\n", lines.join("\n")))
}

fn write_conffiles(control_dir: &Path, stage: &Path, staged: &staging::StagedPaths) -> Result<()> {
    let mut entries = BTreeSet::new();
    for file in &staged.files {
        if !matches!(file.role, FileRole::Config) {
            continue;
        }
        let relative = file
            .destination
            .strip_prefix(stage)
            .unwrap_or(&file.destination);
        let unix = relative.to_string_lossy().replace('\\', "/");
        let unix = unix.trim_start_matches('/');
        if !unix.is_empty() {
            entries.insert(format!("/{unix}"));
        }
    }
    if entries.is_empty() {
        return Ok(());
    }

    let path = control_dir.join("conffiles");
    let contents = format!("{}\n", entries.into_iter().collect::<Vec<_>>().join("\n"));
    fs::write(&path, contents).with_context(|| format!("cannot write {}", path.display()))?;
    linux_install::set_mode(&path, linux_install::DEFAULT_FILE_MODE)
}

fn elf_paths(staged: &staging::StagedPaths) -> Result<Vec<PathBuf>> {
    let mut candidates = BTreeSet::new();
    candidates.insert(staged.binary.clone());
    for file in &staged.files {
        candidates.insert(file.destination.clone());
    }

    let mut paths = Vec::new();
    for path in candidates {
        if !path.is_file() {
            continue;
        }
        let mut file = fs::File::open(&path)
            .with_context(|| format!("cannot open staged file: {}", path.display()))?;
        let mut magic = [0u8; 4];
        match file.read_exact(&mut magic) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("cannot read staged file: {}", path.display()));
            }
        }
        if magic == [0x7f, b'E', b'L', b'F'] {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn resolve_depends(root: &Path, binaries: &[PathBuf], extra: &[&str]) -> Result<Option<String>> {
    if binaries.is_empty() {
        return Ok(join_dependencies(&[], extra));
    }

    let mut command = Command::new("dpkg-shlibdeps");
    command.arg("-v").arg("-O");
    for binary in binaries {
        let relative = binary.strip_prefix(root).unwrap_or(binary);
        command.arg(if relative.is_absolute() {
            relative.to_path_buf()
        } else {
            Path::new(".").join(relative)
        });
    }
    let output = command
        .current_dir(root)
        .output()
        .context("failed to run dpkg-shlibdeps")?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        bail!(
            "dpkg-shlibdeps failed: {}",
            message.trim().lines().next().unwrap_or("unknown error")
        );
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stderr.lines() {
        if !line.trim().is_empty() && !line.contains(SHLIBDEPS_STAGING_WARNING) {
            output::tool_error_line(line);
        }
    }
    let stdout =
        String::from_utf8(output.stdout).context("dpkg-shlibdeps produced invalid output")?;
    let mut depends = None;
    for line in stdout.lines() {
        if let Some(value) = line.strip_prefix("shlibs:Depends=") {
            depends = Some(value.trim().to_string());
        } else if !line.trim().is_empty() {
            output::tool_line(line);
        }
    }
    let value = depends.unwrap_or_default();
    Ok(join_dependencies(&[&value], extra))
}

fn join_dependencies(values: &[&str], extra: &[&str]) -> Option<String> {
    let parts = values
        .iter()
        .chain(extra.iter())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn directory_size_kib(path: &Path) -> Result<u64> {
    let bytes = directory_size_bytes(path)?;
    Ok(bytes.div_ceil(1024))
}

fn directory_size_bytes(path: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in
        fs::read_dir(path).with_context(|| format!("cannot read directory: {}", path.display()))?
    {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            total += directory_size_bytes(&entry.path())?;
        } else if file_type.is_file() {
            total += entry.metadata()?.len();
        }
    }
    Ok(total)
}

fn deb_arch(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "i386",
        Arch::X86_64 => "amd64",
        Arch::Arm => "armhf",
        Arch::Aarch64 => "arm64",
    }
}

fn debian_version(version: &str) -> String {
    version.replace('-', "~")
}

fn debian_control_version(epoch: Option<NonZeroU32>, version: &str) -> String {
    let version = debian_version(version);
    match epoch {
        Some(epoch) => format!("{epoch}:{version}"),
        None => version,
    }
}

fn validate_section(section: &str) -> Result<()> {
    let mut parts = section.split('/');
    let first = parts.next().unwrap_or_default();
    let second = parts.next();
    let valid = parts.next().is_none()
        && valid_section_part(first)
        && second.is_none_or(valid_section_part);
    if !valid {
        bail!("formats.deb.section must be a Debian section name or area/section in deb builds");
    }
    Ok(())
}

fn valid_section_part(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::{debian_control_version, debian_version};

    #[test]
    fn converts_prerelease_versions_for_debian() {
        assert_eq!(debian_version("1.2.3-beta.1"), "1.2.3~beta.1");
    }

    #[test]
    fn prefixes_epoch_in_control_version_only() {
        assert_eq!(
            debian_control_version(NonZeroU32::new(2), "1.2.3-beta.1"),
            "2:1.2.3~beta.1"
        );
        assert_eq!(debian_version("1.2.3-beta.1"), "1.2.3~beta.1");
    }
}
