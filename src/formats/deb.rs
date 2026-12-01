use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::Format;
use crate::formats::config::FormatsConfig;
use crate::linux::install::FileRole;
use crate::linux::{self, install as linux_install, staging};
use crate::output;
use crate::pipeline::{self, BuildContext};

const DPKG_SHLIBDEPS: Dependency =
    Dependency::tool_with_message("dpkg-shlibdeps", "Install dpkg-dev on a dpkg-based system");
const DPKG_DEB: Dependency =
    Dependency::tool_with_message("dpkg-deb", "Install dpkg on a dpkg-based system");
const SHLIBDEPS_STAGING_WARNING: &str =
    "binaries to analyze should already be installed in their package's directory";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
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
        validate_dependency_clauses(&self.extra_depends, "formats.deb.extra-depends")?;
        validate_field("formats.deb.section", self.section.as_deref(), false)?;
        if let Some(section) = self.section() {
            validate_section(section)?;
        }
        Ok(())
    }

    fn extra_depends(&self) -> Vec<&str> {
        normalized_list(&self.extra_depends)
    }

    fn section(&self) -> Option<&str> {
        self.section
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

pub(super) static FORMAT: Format = Format {
    name: "deb",
    description: "Build a Debian package",
    hosts: &["linux"],
    capabilities: &[linux::LINUX_PACKAGE],
    install_targets: &[linux_install::TARGET],
    validate_manifest,
    validate_config,
    build,
    dependencies: &[DPKG_DEB],
    config_dependencies,
};

pub(crate) fn package_name(name: &str) -> Result<String> {
    let mut output = String::new();
    for character in name.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '+' | '-') {
            output.push(character);
        } else if character == '_' {
            output.push('-');
        } else {
            bail!("package name '{name}' cannot be converted to a Debian package name");
        }
    }
    if !output
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        bail!("package name '{name}' cannot be converted to a Debian package name");
    }
    if output.chars().count() < 2 {
        bail!("package name '{name}' must be at least two characters for deb builds");
    }
    Ok(output)
}

fn validate_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    validate_field(
        "[package].description",
        manifest.description.as_deref(),
        true,
    )?;
    validate_field(
        "[package].repository",
        manifest.repository.as_deref(),
        false,
    )?;
    validate_field(
        "[package].authors[0]",
        manifest.authors.first().map(String::as_str),
        true,
    )
}

fn validate_config(breadbox: &BreadboxConfig, _root: &Path) -> Result<()> {
    deb_config(&breadbox.formats)?.validate()
}

fn deb_config(format_configs: &FormatsConfig) -> Result<Config> {
    Ok(format_configs.section("deb")?.unwrap_or_default())
}

fn config_dependencies(format_configs: &FormatsConfig) -> Result<&'static [Dependency]> {
    if deb_config(format_configs)?.shlibdeps {
        Ok(&[DPKG_SHLIBDEPS])
    } else {
        Ok(&[])
    }
}

fn build(context: &BuildContext) -> Result<PathBuf> {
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

    let desktop = crate::linux::desktop::generate(config)?;
    let staged = staging::stage(&stage, config, &desktop.contents, context.format)?;
    let deb_settings = deb_config(&config.breadbox.formats)?;
    let extra_depends = deb_settings.extra_depends();
    let depends = if deb_settings.shlibdeps {
        let binaries = elf_paths(&staged)?;
        resolve_depends(&deb_dir, &binaries, &extra_depends)?
    } else {
        join_dependencies(&[], &extra_depends)
    };
    let control = control_contents(config, &stage, depends.as_deref(), deb_settings.section())?;
    let control_dir = stage.join("DEBIAN");
    fs::create_dir_all(&control_dir)
        .with_context(|| format!("cannot create directory: {}", control_dir.display()))?;
    fs::write(control_dir.join("control"), control)
        .with_context(|| format!("cannot write {}", control_dir.join("control").display()))?;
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
        .manifest
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .context("[package].description is required for deb builds")?;
    let maintainer = config
        .manifest
        .authors
        .first()
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .context("[package].authors[0] is required for deb builds")?;
    let homepage = config
        .manifest
        .repository
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let mut lines = vec![
        format!("Package: {}", package_name(&config.manifest.package_name)?),
        format!("Version: {}", debian_version(&config.manifest.version)),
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
    for line in config.breadbox.linux.description_long()?.lines() {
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
    fs::write(&path, contents).with_context(|| format!("cannot write {}", path.display()))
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

fn validate_field(name: &str, value: Option<&str>, required: bool) -> Result<()> {
    match value {
        Some(value) => {
            if value
                .chars()
                .any(|character| character == '\n' || character == '\r')
            {
                bail!("{name} must not contain newlines in deb builds");
            }
            if required && value.trim().is_empty() {
                bail!("{name} is required for deb builds");
            }
        }
        None if required => bail!("{name} is required for deb builds"),
        None => {}
    }
    Ok(())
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

fn validate_dependency_clauses(values: &[String], label: &str) -> Result<()> {
    for value in normalized_list(values) {
        if value.contains('\n') || value.contains('\r') {
            bail!("{label} must not contain newlines");
        }
    }
    Ok(())
}

fn normalized_list(values: &[String]) -> Vec<&str> {
    values
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect()
}
