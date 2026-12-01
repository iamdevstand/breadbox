use std::collections::BTreeSet;
use std::fs;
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

const MAKEPKG: Dependency = Dependency::tool_with_message(
    "makepkg",
    "Install makepkg (usually provided by pacman on Arch-based systems)",
);
const FAKEROOT: Dependency = Dependency::tool_with_message(
    "fakeroot",
    "Install fakeroot (usually provided by base-devel on Arch-based systems)",
);
const NAMCAP: Dependency = Dependency::tool_with_message(
    "namcap",
    "Install namcap (usually provided by the namcap package on Arch-based systems)",
);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    extra_depends: Vec<String>,
    namcap: bool,
}

impl Config {
    fn validate(&self) -> Result<()> {
        validate_dependency_clauses(&self.extra_depends, "formats.pkg.extra-depends")
    }

    fn extra_depends(&self) -> Vec<&str> {
        normalized_list(&self.extra_depends)
    }
}

pub(super) static FORMAT: Format = Format {
    name: "pkg",
    description: "Build an Arch Linux package",
    hosts: &["linux"],
    capabilities: &[linux::LINUX_PACKAGE],
    install_targets: &[linux_install::TARGET],
    validate_manifest,
    validate_config,
    build,
    dependencies: &[MAKEPKG, FAKEROOT],
    config_dependencies,
};

pub(crate) fn package_name(name: &str) -> Result<String> {
    let mut output = String::new();
    for character in name.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_alphanumeric() || matches!(character, '@' | '.' | '+' | '-') {
            output.push(character);
        } else if character == '_' {
            output.push('-');
        } else {
            bail!("package name '{name}' cannot be converted to an Arch package name");
        }
    }
    if !output
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        bail!("package name '{name}' cannot be converted to an Arch package name");
    }
    Ok(output)
}

fn validate_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    pkg_version(&manifest.version)?;
    validate_pkg_field(
        "[package].description",
        manifest.description.as_deref(),
        true,
    )?;
    validate_pkg_field(
        "[package].repository",
        manifest.repository.as_deref(),
        false,
    )?;
    validate_pkg_field("[package].license", manifest.license.as_deref(), true)?;
    validate_pkg_field(
        "[package].authors[0]",
        manifest.authors.first().map(String::as_str),
        true,
    )
}

fn validate_config(breadbox: &BreadboxConfig, _root: &Path) -> Result<()> {
    pkg_config(&breadbox.formats)?.validate()
}

fn pkg_config(format_configs: &FormatsConfig) -> Result<Config> {
    Ok(format_configs.section("pkg")?.unwrap_or_default())
}

fn config_dependencies(format_configs: &FormatsConfig) -> Result<&'static [Dependency]> {
    if pkg_config(format_configs)?.namcap {
        Ok(&[NAMCAP])
    } else {
        Ok(&[])
    }
}

fn validate_pkg_field(name: &str, value: Option<&str>, required: bool) -> Result<()> {
    match value {
        Some(value) => {
            if value
                .chars()
                .any(|character| character == '\n' || character == '\r')
            {
                bail!("{name} must not contain newlines in pkg builds");
            }
            if required && value.trim().is_empty() {
                bail!("{name} is required for pkg builds");
            }
        }
        None if required => bail!("{name} is required for pkg builds"),
        None => {}
    }
    Ok(())
}

pub(super) fn build(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(config)?;
    let name = package_name(&config.manifest.package_name)?;
    let version = pkg_version(&config.manifest.version)?;
    let arch = pkg_arch(config.arch);
    let expected = format!("{name}-{version}-1-{arch}.pkg.tar.zst");

    let pkg_dir = context.temp.join("pkg");
    let work_dir = pkg_dir.join("build");
    let stage_dir = pkg_dir.join("stage");
    let artifact_dir = pkg_dir.join("artifacts");
    fs::create_dir_all(&work_dir)
        .with_context(|| format!("cannot create directory: {}", work_dir.display()))?;
    fs::create_dir_all(&stage_dir)
        .with_context(|| format!("cannot create directory: {}", stage_dir.display()))?;
    fs::create_dir_all(&artifact_dir)
        .with_context(|| format!("cannot create directory: {}", artifact_dir.display()))?;

    let staged = staging::stage(&stage_dir, config, &desktop.contents, context.format)?;
    let pkgbuild = pkgbuild(config, &stage_dir, &staged, &name, &version, arch)?;
    let pkgbuild_path = work_dir.join("PKGBUILD");
    fs::write(&pkgbuild_path, pkgbuild)
        .with_context(|| format!("cannot write {}", pkgbuild_path.display()))?;

    let mut command = Command::new("makepkg");
    command
        .arg("--skipinteg")
        .arg("--nodeps")
        .current_dir(&work_dir)
        .env("PKGEXT", ".pkg.tar.zst")
        .env("PKGDEST", &artifact_dir)
        .env(
            "PACKAGER",
            config
                .manifest
                .authors
                .first()
                .map(String::as_str)
                .unwrap_or_default()
                .trim(),
        );
    pipeline::execute(&mut command)?;

    let source = find_package(&artifact_dir, &expected)
        .or_else(|| find_package(&work_dir, &expected))
        .with_context(|| format!("makepkg produced no package for {name} {version}-1"))?;
    if pkg_config(&config.breadbox.formats)?.namcap {
        run_namcap(&source)?;
    }
    let destination = config.out_dir.join(&expected);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&source, &destination)
        .with_context(|| format!("cannot copy Arch package to {}", destination.display()))?;

    Ok(destination)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct NamcapFindings {
    errors: usize,
    warnings: usize,
}

fn run_namcap(package: &Path) -> Result<()> {
    let output = Command::new("namcap")
        .arg(package)
        .output()
        .with_context(|| "failed to run namcap")?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    for line in stdout.lines() {
        output::tool_line(line);
    }
    for line in stderr.lines() {
        output::tool_error_line(line);
    }

    if stdout
        .lines()
        .chain(stderr.lines())
        .any(|line| line.starts_with("Error:"))
    {
        bail!("namcap could not analyze the package");
    }

    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        bail!("namcap failed with exit code {code}");
    }

    let findings = namcap_findings(&stdout);
    let artifact_name = package
        .file_name()
        .unwrap_or(package.as_os_str())
        .to_string_lossy();
    if findings.warnings > 0 {
        output::warning(&format!(
            "namcap found {} warning(s) in {}",
            findings.warnings, artifact_name
        ));
    }
    if findings.errors > 0 {
        bail!(
            "namcap found {} error(s) in {}",
            findings.errors,
            artifact_name
        );
    }
    Ok(())
}

fn namcap_findings(output: &str) -> NamcapFindings {
    let mut findings = NamcapFindings::default();
    for line in output.lines() {
        match line.split_whitespace().nth(1) {
            Some("E:") => findings.errors += 1,
            Some("W:") => findings.warnings += 1,
            _ => {}
        }
    }
    findings
}

fn pkgbuild(
    config: &BuildConfig,
    stage: &Path,
    staged: &staging::StagedPaths,
    name: &str,
    version: &str,
    arch: &str,
) -> Result<String> {
    let description = config
        .manifest
        .description
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .context("[package].description is required for pkg builds")?;
    let license = config
        .manifest
        .license
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .context("[package].license is required for pkg builds")?;
    let format_config = pkg_config(&config.breadbox.formats)?;
    if format_config.namcap
        && config
            .manifest
            .repository
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        bail!("[package].repository is required for pkg builds when namcap is enabled");
    }

    let mut lines = vec![
        format!("pkgname={}", shell_quote(name)),
        format!("pkgver={}", shell_quote(version)),
        "pkgrel=1".to_string(),
        format!("pkgdesc={}", shell_quote(description)),
        format!("arch=({})", shell_quote(arch)),
    ];
    if let Some(url) = config
        .manifest
        .repository
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        lines.push(format!("url={}", shell_quote(url)));
    }
    lines.push(format!("license=({})", shell_quote(license)));
    lines.push(format!(
        "depends=({})",
        shell_array(&format_config.extra_depends())
    ));
    lines.push("options=('!debug')".to_string());

    let backups = backup_entries(stage, staged);
    if !backups.is_empty() {
        lines.push(format!("backup=({})", shell_array(&backups)));
    }
    lines.push(format!(
        "_breadbox_root={}",
        shell_quote(&stage.display().to_string())
    ));
    lines.push("package() {".to_string());
    lines.push("  cp -a \"$_breadbox_root/.\" \"$pkgdir/\"".to_string());
    lines.push("}".to_string());
    Ok(format!("{}\n", lines.join("\n")))
}

fn shell_array<T: AsRef<str>>(values: &[T]) -> String {
    values
        .iter()
        .map(|value| shell_quote(value.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn backup_entries(root: &Path, staged: &staging::StagedPaths) -> Vec<String> {
    let mut entries = BTreeSet::new();
    for file in &staged.files {
        if !matches!(file.role, FileRole::Config) {
            continue;
        }
        let relative = file
            .destination
            .strip_prefix(root)
            .unwrap_or(&file.destination);
        let unix = relative.to_string_lossy().replace('\\', "/");
        if !unix.is_empty() {
            entries.insert(unix);
        }
    }
    entries.into_iter().collect()
}

fn find_package(root: &Path, expected: &str) -> Option<PathBuf> {
    let path = root.join(expected);
    path.is_file().then_some(path)
}

fn pkg_version(version: &str) -> Result<String> {
    let mut output = String::with_capacity(version.len());
    for character in version.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_') {
            output.push(character);
        } else if matches!(character, '-' | '+') {
            output.push('_');
        } else {
            bail!("version '{version}' cannot be converted to an Arch package version");
        }
    }
    if !output
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        bail!("version '{version}' cannot be converted to an Arch package version");
    }
    Ok(output)
}

fn pkg_arch(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "i686",
        Arch::X86_64 => "x86_64",
        Arch::Arm => "armv7h",
        Arch::Aarch64 => "aarch64",
    }
}

fn normalized_list(values: &[String]) -> Vec<&str> {
    values
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect()
}

fn validate_dependency_clauses(values: &[String], label: &str) -> Result<()> {
    for value in normalized_list(values) {
        if value.chars().any(|character| {
            !(character.is_ascii_alphanumeric()
                || matches!(
                    character,
                    '@' | '.' | '_' | '+' | '-' | '<' | '=' | '>' | ':'
                ))
        }) {
            bail!("{label} contains an invalid dependency clause: '{value}'");
        }
    }
    Ok(())
}
