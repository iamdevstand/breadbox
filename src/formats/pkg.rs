use std::collections::BTreeSet;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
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
pub(crate) struct Config {
    extra_depends: Vec<String>,
    namcap: bool,
}

impl Config {
    fn validate(&self) -> Result<()> {
        util::validate_dependency_clauses(
            &self.extra_depends,
            "formats.pkg.extra-depends",
            util::DependencyClausePolicy::AllowedChars(|character| {
                character.is_ascii_alphanumeric()
                    || matches!(
                        character,
                        '@' | '.' | '_' | '+' | '-' | '<' | '=' | '>' | ':'
                    )
            }),
        )
    }

    fn extra_depends(&self) -> Vec<&str> {
        util::normalized_list(&self.extra_depends)
    }
}

pub(crate) const SPEC: Format = Format {
    name: "pkg",
    description: "Build an Arch Linux package",
    host: Host::Linux,
    install_targets: &[linux_install::TARGET],
    validate_manifest: Some(validate_pkg_manifest),
    validate_config: Some(validate_config),
    build: build_pkg,
    dependencies: &[MAKEPKG, FAKEROOT],
    config_dependencies: Some(config_dependencies),
};

fn validate_config(config: &BreadboxConfig, _root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    util::validate_required_fields(
        &mut validation,
        SPEC.name,
        &[
            ("description-short", config.description_short()),
            ("license-name", config.license_name()),
            ("publisher", config.publisher()),
        ],
    );
    validation.check(config.formats.pkg.validate());
    if config.formats.pkg.namcap && config.homepage().is_none() {
        validation.push(anyhow!(
            "homepage is required for pkg builds when namcap is enabled"
        ));
    }
    validation.finish()
}

fn config_dependencies(formats: &FormatsConfig) -> &'static [Dependency] {
    if formats.pkg.namcap { &[NAMCAP] } else { &[] }
}

pub(crate) fn package_name(name: &str) -> Result<String> {
    util::sanitize_package_name(
        name,
        |character| matches!(character, '@' | '.' | '+' | '-'),
        &format!("package name '{name}' cannot be converted to an Arch package name"),
        None,
    )
}

fn validate_pkg_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    pkg_version(&manifest.version)?;
    Ok(())
}

fn build_pkg(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(context)?;
    let name = package_name(&config.manifest.package_name)?;
    let version = pkg_version(&config.manifest.version)?;
    let arch = pkg_arch(config.arch);
    let expected = pkg_artifact_name(&name, config.breadbox.linux.epoch(), &version, arch);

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

    let staged = staging::stage(&stage_dir, context, &desktop.contents)?;
    let pkgbuild = pkgbuild(
        config,
        &stage_dir,
        &staged,
        &name,
        &version,
        config.breadbox.linux.epoch(),
        arch,
    )?;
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
        .env("PACKAGER", config.breadbox.publisher().unwrap_or_default());
    pipeline::execute(&mut command)?;

    let source = find_package(&artifact_dir, &expected)
        .or_else(|| find_package(&work_dir, &expected))
        .with_context(|| format!("makepkg produced no package named {expected}"))?;
    if config.breadbox.formats.pkg.namcap {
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
    epoch: Option<NonZeroU32>,
    arch: &str,
) -> Result<String> {
    let description = config
        .breadbox
        .description_short()
        .context("description-short is required for pkg builds")?;
    let license = config
        .breadbox
        .license_name()
        .context("license-name is required for pkg builds")?;
    let format_config = &config.breadbox.formats.pkg;
    let homepage = config.breadbox.homepage();

    let mut lines = vec![
        format!("pkgname={}", shell_quote(name)),
        format!("pkgver={}", shell_quote(version)),
        "pkgrel=1".to_string(),
        format!("pkgdesc={}", shell_quote(description)),
        format!("arch=({})", shell_quote(arch)),
    ];
    if let Some(epoch) = epoch {
        lines.push(format!("epoch={epoch}"));
    }
    if let Some(url) = homepage {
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

fn pkg_artifact_name(name: &str, epoch: Option<NonZeroU32>, version: &str, arch: &str) -> String {
    let version = match epoch {
        Some(epoch) => format!("{epoch}:{version}"),
        None => version.to_string(),
    };
    format!("{name}-{version}-1-{arch}.pkg.tar.zst")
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

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::path::{Path, PathBuf};

    use crate::arch::Arch;
    use crate::build_config::BuildConfig;
    use crate::cargo_manifest::CargoManifest;
    use crate::install::ResolvedInstall;
    use crate::linux::staging::StagedPaths;
    use crate::test_gate::TestMode;

    use super::{pkg_artifact_name, pkg_version, pkgbuild};

    #[test]
    fn converts_versions_for_arch() {
        assert_eq!(pkg_version("1.2.3-beta+meta").unwrap(), "1.2.3_beta_meta");
    }

    #[test]
    fn artifact_name_includes_epoch() {
        assert_eq!(
            pkg_artifact_name("myapp", NonZeroU32::new(2), "1.2.3", "x86_64"),
            "myapp-2:1.2.3-1-x86_64.pkg.tar.zst"
        );
        assert_eq!(
            pkg_artifact_name("myapp", None, "1.2.3", "x86_64"),
            "myapp-1.2.3-1-x86_64.pkg.tar.zst"
        );
    }

    #[test]
    fn pkgbuild_includes_epoch() {
        let config = build_config();
        let staged = StagedPaths {
            binary: PathBuf::new(),
            desktop: PathBuf::new(),
            files: Vec::new(),
        };
        let pkgbuild = pkgbuild(
            &config,
            Path::new("/stage"),
            &staged,
            "myapp",
            "1.2.3",
            config.breadbox.linux.epoch(),
            "x86_64",
        )
        .unwrap();

        assert!(pkgbuild.lines().any(|line| line == "epoch=2"));
    }

    fn build_config() -> BuildConfig {
        let breadbox = toml::from_str(
            r#"
description-short = "Example"
license-name = "MIT"

[linux]
identifier = "com.example.myapp"
epoch = 2
"#,
        )
        .unwrap();
        BuildConfig {
            project_root: PathBuf::new(),
            manifest_path: PathBuf::new(),
            out_dir: PathBuf::new(),
            target_dir: PathBuf::new(),
            manifest: CargoManifest {
                package_name: "myapp".to_string(),
                version: "1.2.3".to_string(),
                description: None,
                homepage: None,
                repository: None,
                documentation: None,
                license: None,
                authors: Vec::new(),
                binary_name: "myapp".to_string(),
                binary_source: PathBuf::new(),
                binary_required_features: Vec::new(),
                default_run: None,
                default_features: Vec::new(),
                workspace_root: PathBuf::new(),
                target_directory: PathBuf::new(),
            },
            breadbox,
            binary_path: PathBuf::new(),
            resolved: ResolvedInstall::default(),
            formats: Vec::new(),
            arch: Arch::X86_64,
            profile: "release".to_string(),
            locked: true,
            keep_temp: false,
            test_mode: TestMode::default(),
        }
    }
}
