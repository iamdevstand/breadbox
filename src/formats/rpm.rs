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
use crate::formats::{Format, no_config_dependencies};
use crate::linux::install::FileRole;
use crate::linux::{self, install as linux_install, staging};
use crate::pipeline::{self, BuildContext};

const RPMBUILD: Dependency = Dependency::tool_with_message(
    "rpmbuild",
    "Install rpmbuild (usually provided by rpm-build/rpm-tools)",
);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    extra_requires: Vec<String>,
}

impl Config {
    fn validate(&self) -> Result<()> {
        validate_dependency_clauses(&self.extra_requires, "formats.rpm.extra-requires")
    }

    fn extra_requires(&self) -> Vec<&str> {
        normalized_list(&self.extra_requires)
    }
}

pub(super) static FORMAT: Format = Format {
    name: "rpm",
    hosts: &["linux"],
    capabilities: &[linux::LINUX_PACKAGE],
    install_targets: &[linux_install::TARGET],
    validate_manifest,
    validate_config,
    build,
    dependencies: &[RPMBUILD],
    config_dependencies: no_config_dependencies,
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
            bail!("package name '{name}' cannot be converted to an RPM package name");
        }
    }
    if !output
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        bail!("package name '{name}' cannot be converted to an RPM package name");
    }
    Ok(output)
}

fn validate_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    validate_spec_field(
        "[package].description",
        manifest.description.as_deref(),
        true,
    )?;
    validate_spec_field(
        "[package].repository",
        manifest.repository.as_deref(),
        false,
    )?;
    validate_spec_field("[package].license", manifest.license.as_deref(), true)?;
    validate_spec_field(
        "[package].authors[0]",
        manifest.authors.first().map(String::as_str),
        false,
    )
}

fn validate_config(breadbox: &BreadboxConfig, _root: &Path) -> Result<()> {
    let config = rpm_config(breadbox)?;
    config.validate()
}

fn rpm_config(breadbox: &BreadboxConfig) -> Result<Config> {
    Ok(breadbox.formats.section("rpm")?.unwrap_or_default())
}

fn validate_spec_field(name: &str, value: Option<&str>, required: bool) -> Result<()> {
    match value {
        Some(value) => {
            if value
                .chars()
                .any(|character| character == '\n' || character == '\r')
            {
                bail!("{name} must not contain newlines in rpm builds");
            }
            if required && value.trim().is_empty() {
                bail!("{name} is required for rpm builds");
            }
        }
        None if required => bail!("{name} is required for rpm builds"),
        None => {}
    }
    Ok(())
}

pub(super) fn build(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(config)?;
    let package_name = package_name(&config.manifest.package_name)?;
    let (rpm_version, rpm_release) = rpm_version_release(&config.manifest.version);

    let rpmbuild_dir = context.temp.join("rpmbuild");
    for dir in ["SPECS", "BUILD", "RPMS", "SOURCES", "SRPMS"] {
        fs::create_dir_all(rpmbuild_dir.join(dir))
            .with_context(|| format!("cannot create rpmbuild directory: {dir}"))?;
    }
    let source_dir = rpmbuild_dir.join("SOURCES").join(&package_name);
    fs::create_dir_all(&source_dir)?;
    let staged = staging::stage(&source_dir, config, &desktop.contents, context.format)?;

    let description = config.manifest.description.as_deref().unwrap_or("");
    let license_name = config.manifest.license.as_deref().unwrap_or("");
    let long_description = config.breadbox.linux.description_long()?;

    let mut spec = vec![
        format!("Name:       {package_name}"),
        format!("Version:    {rpm_version}"),
    ];
    if let Some(publisher) = config
        .manifest
        .authors
        .first()
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        spec.push(format!("Vendor:     {publisher}"));
    }
    spec.extend([
        format!("Release:    {rpm_release}%{{?dist}}"),
        format!("Summary:    {description}"),
        "Group:      Applications/Internet".to_string(),
        format!("License:    {license_name}"),
        format!("BuildArch:  {}", rpm_arch(config.arch)),
    ]);
    if let Some(homepage) = config
        .manifest
        .repository
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        spec.push(format!("URL:        {homepage}"));
    }
    for requires in rpm_config(&config.breadbox)?.extra_requires() {
        spec.push(format!("Requires:   {requires}"));
    }
    spec.extend([
        String::new(),
        "%description".to_string(),
        long_description.to_string(),
        String::new(),
        "%install".to_string(),
        format!("cp -a \"%{{_sourcedir}}/{package_name}/.\" \"%{{buildroot}}/\""),
        String::new(),
        "%files".to_string(),
    ]);
    spec.extend(file_entries(&source_dir, &staged));

    let spec_path = rpmbuild_dir
        .join("SPECS")
        .join(format!("{package_name}.spec"));
    fs::write(&spec_path, spec.join("\n") + "\n")
        .with_context(|| format!("cannot write spec file: {}", spec_path.display()))?;

    let mut command = Command::new("rpmbuild");
    command
        .arg("--define")
        .arg(format!("_topdir {}", rpmbuild_dir.display()))
        .arg("-bb")
        .arg(&spec_path);
    pipeline::execute(&mut command)?;

    let destination = find_rpm(&rpmbuild_dir.join("RPMS"), config)?;
    Ok(destination)
}

fn rpm_arch(arch: Arch) -> &'static str {
    match arch {
        Arch::X86 => "i686",
        Arch::X86_64 => "x86_64",
        Arch::Arm => "armv7hl",
        Arch::Aarch64 => "aarch64",
    }
}

fn file_entries(root: &Path, staged: &staging::StagedPaths) -> Vec<String> {
    let mut entries = Vec::new();
    for file in &staged.files {
        let relative = file
            .destination
            .strip_prefix(root)
            .unwrap_or(&file.destination);
        let unix = Path::new("/").join(relative).to_string_lossy().into_owned();
        let pattern = rpm_file_pattern(&unix);
        let entry = match file.role {
            FileRole::License | FileRole::Copyright => format!("%license {pattern}"),
            FileRole::Doc => format!("%doc {pattern}"),
            FileRole::Config => format!("%config(noreplace) {pattern}"),
            FileRole::Data if unix.starts_with("/usr/share/licenses/") => {
                format!("%license {pattern}")
            }
            FileRole::Data => pattern,
        };
        entries.push(entry);
    }
    entries.sort();
    entries
}

fn rpm_file_pattern(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

fn rpm_version_release(version: &str) -> (String, String) {
    let (base, pre) = match version.split_once('-') {
        Some((base, pre)) if !pre.is_empty() => (base, Some(pre)),
        _ => (version, None),
    };
    let base = sanitize_rpm_token(base, '.');
    let release = match pre {
        Some(pre) => format!("0.{}", sanitize_rpm_token(pre, '.')),
        None => "1".to_string(),
    };
    (base, release)
}

fn sanitize_rpm_token(value: &str, separator: char) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_sep = false;
    for ch in value.chars() {
        let mapped =
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '+' || ch == '~' {
                ch
            } else {
                separator
            };
        if mapped == separator {
            if !last_sep {
                out.push(mapped);
                last_sep = true;
            }
        } else {
            out.push(mapped);
            last_sep = false;
        }
    }
    let out = out.trim_matches(separator).to_string();
    if out.is_empty() { "0".to_string() } else { out }
}

fn find_rpm(rpms_dir: &Path, config: &BuildConfig) -> Result<PathBuf> {
    let package_name = package_name(&config.manifest.package_name)?;
    let (version, release) = rpm_version_release(&config.manifest.version);
    let prefix = format!("{package_name}-{version}-{release}");
    let mut candidates = Vec::new();
    for arch_entry in fs::read_dir(rpms_dir)
        .with_context(|| format!("cannot read directory: {}", rpms_dir.display()))?
    {
        let arch_dir = arch_entry?.path();
        if !arch_dir.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&arch_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if path.is_file() && name.starts_with(&prefix) && name.ends_with(".rpm") {
                candidates.push(path);
            }
        }
    }
    candidates.sort();
    let Some(source) = candidates.into_iter().next() else {
        bail!("rpmbuild produced no package for {package_name} {version}-{release}");
    };
    let name = source.file_name().context("rpm package has no file name")?;
    let destination = config.out_dir.join(name);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&source, &destination)
        .with_context(|| format!("cannot copy rpm to {}", destination.display()))?;
    Ok(destination)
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
        if value.contains('\n') || value.contains('\r') {
            bail!("{label} must not contain newlines");
        }
    }
    Ok(())
}
