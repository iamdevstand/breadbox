use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use shlex::try_quote;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::util;
use crate::formats::{Format, FormatsConfig, Host};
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

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    extra_depends: Vec<String>,
    optdepends: Vec<String>,
    provides: Vec<String>,
    conflicts: Vec<String>,
    replaces: Vec<String>,
    #[serde(default = "default_pkgrel")]
    pkgrel: String,
    namcap: bool,
}

fn default_pkgrel() -> String {
    "1".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            extra_depends: Vec::new(),
            optdepends: Vec::new(),
            provides: Vec::new(),
            conflicts: Vec::new(),
            replaces: Vec::new(),
            pkgrel: default_pkgrel(),
            namcap: false,
        }
    }
}

impl Config {
    fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(util::validate_dependency_clauses(
            &self.extra_depends,
            "formats.pkg.extra-depends",
            util::DependencyClausePolicy::AllowedChars(|character| {
                character.is_ascii_alphanumeric()
                    || matches!(
                        character,
                        '@' | '.' | '_' | '+' | '-' | '<' | '=' | '>' | ':'
                    )
            }),
        ));
        for (key, clauses) in self.newline_only_lists() {
            validation.check(util::validate_dependency_clauses(
                clauses,
                &format!("formats.pkg.{key}"),
                util::DependencyClausePolicy::NewlinesOnly,
            ));
        }
        validation.check(validate_pkgrel(self.pkgrel()));
        validation.finish()
    }

    fn extra_depends(&self) -> Vec<&str> {
        normalized_deduped(&self.extra_depends)
    }

    fn optdepends(&self) -> Vec<&str> {
        normalized_deduped(&self.optdepends)
    }

    fn provides(&self) -> Vec<&str> {
        normalized_deduped(&self.provides)
    }

    fn conflicts(&self) -> Vec<&str> {
        normalized_deduped(&self.conflicts)
    }

    fn replaces(&self) -> Vec<&str> {
        normalized_deduped(&self.replaces)
    }

    fn pkgrel(&self) -> &str {
        self.pkgrel.trim()
    }

    fn newline_only_lists(&self) -> [(&'static str, &[String]); 4] {
        [
            ("optdepends", &self.optdepends),
            ("provides", &self.provides),
            ("conflicts", &self.conflicts),
            ("replaces", &self.replaces),
        ]
    }
}

fn normalized_deduped(values: &[String]) -> Vec<&str> {
    util::normalized_deduped(values)
}

fn validate_pkgrel(pkgrel: &str) -> Result<()> {
    let valid = match pkgrel.split_once('.') {
        None => is_positive_integer(pkgrel),
        Some((head, tail)) => {
            !tail.contains('.') && is_positive_integer(head) && is_positive_integer(tail)
        }
    };
    if !valid {
        bail!("formats.pkg.pkgrel must be a positive integer release like 1 or 1.1");
    }
    Ok(())
}

fn is_positive_integer(value: &str) -> bool {
    let bytes = value.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    *first != b'0' && bytes.iter().all(u8::is_ascii_digit)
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
    util::sanitized_package_name(
        name,
        |character| matches!(character, '@' | '.' | '+' | '-'),
        "Arch",
        "pkg",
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
    let pkgrel = config.breadbox.formats.pkg.pkgrel();
    let expected = pkg_artifact_name(&name, config.breadbox.linux.epoch(), &version, pkgrel, arch);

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
        format!("pkgname={}", shell_quote(name)?),
        format!("pkgver={}", shell_quote(version)?),
        format!("pkgrel={}", shell_quote(format_config.pkgrel())?),
        format!("pkgdesc={}", shell_quote(description)?),
        format!("arch=({})", shell_quote(arch)?),
    ];
    if let Some(epoch) = epoch {
        lines.push(format!("epoch={epoch}"));
    }
    if let Some(url) = homepage {
        lines.push(format!("url={}", shell_quote(url)?));
    }
    lines.push(format!("license=({})", shell_quote(license)?));
    lines.push(format!(
        "depends=({})",
        shell_array(&format_config.extra_depends())?
    ));
    let optdepends = format_config.optdepends();
    if !optdepends.is_empty() {
        lines.push(format!("optdepends=({})", shell_array(&optdepends)?));
    }
    let provides = format_config.provides();
    if !provides.is_empty() {
        lines.push(format!("provides=({})", shell_array(&provides)?));
    }
    let conflicts = format_config.conflicts();
    if !conflicts.is_empty() {
        lines.push(format!("conflicts=({})", shell_array(&conflicts)?));
    }
    let replaces = format_config.replaces();
    if !replaces.is_empty() {
        lines.push(format!("replaces=({})", shell_array(&replaces)?));
    }
    lines.push("options=('!debug')".to_string());

    let backups = backup_entries(stage, staged);
    if !backups.is_empty() {
        lines.push(format!("backup=({})", shell_array(&backups)?));
    }
    lines.push(format!(
        "_breadbox_root={}",
        shell_quote(&stage.display().to_string())?
    ));
    lines.push("package() {".to_string());
    lines.push("  cp -a \"$_breadbox_root/.\" \"$pkgdir/\"".to_string());
    lines.push("}".to_string());
    Ok(format!("{}\n", lines.join("\n")))
}

fn shell_array<T: AsRef<str>>(values: &[T]) -> Result<String> {
    values
        .iter()
        .map(|value| shell_quote(value.as_ref()))
        .collect::<Result<Vec<_>>>()
        .map(|values| values.join(" "))
}

fn shell_quote(value: &str) -> Result<String> {
    try_quote(value)
        .with_context(|| format!("cannot shell-quote PKGBUILD value: {value}"))
        .map(|quoted| quoted.into_owned())
}

fn backup_entries(root: &Path, staged: &staging::StagedPaths) -> Vec<String> {
    staging::config_unix_paths(root, staged)
}

fn find_package(root: &Path, expected: &str) -> Option<PathBuf> {
    let path = root.join(expected);
    path.is_file().then_some(path)
}

fn pkg_artifact_name(
    name: &str,
    epoch: Option<NonZeroU32>,
    version: &str,
    pkgrel: &str,
    arch: &str,
) -> String {
    let version = match epoch {
        Some(epoch) => format!("{epoch}:{version}"),
        None => version.to_string(),
    };
    format!("{name}-{version}-{pkgrel}-{arch}.pkg.tar.zst")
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
    use std::path::Path;

    use crate::build_config::BuildConfig;
    use crate::test;

    use super::{
        Config, namcap_findings, package_name, pkg_artifact_name, pkg_version, pkgbuild,
        shell_quote, validate_pkg_manifest,
    };

    #[test]
    fn converts_versions_for_arch() {
        assert_eq!(pkg_version("1.2.3-beta+meta").unwrap(), "1.2.3_beta_meta");
        let error = pkg_version("1.2.3 beta").unwrap_err().to_string();
        assert!(error.contains("cannot be converted to an Arch package version"));
    }

    #[test]
    fn package_name_normalizes_and_rejects_invalid_values() {
        assert_eq!(package_name("My_App.Name").unwrap(), "my-app.name");
        let error = package_name("-bad").unwrap_err().to_string();
        assert!(error.contains("cannot be converted to an Arch package name"));
    }

    #[test]
    fn artifact_name_includes_epoch_and_pkgrel() {
        assert_eq!(
            pkg_artifact_name("myapp", NonZeroU32::new(2), "1.2.3", "2", "x86_64"),
            "myapp-2:1.2.3-2-x86_64.pkg.tar.zst"
        );
        assert_eq!(
            pkg_artifact_name("myapp", None, "1.2.3", "1", "x86_64"),
            "myapp-1.2.3-1-x86_64.pkg.tar.zst"
        );
    }

    #[test]
    fn pkgbuild_includes_epoch_and_pkgrel() {
        let mut config = BuildConfig {
            breadbox: test::breadbox_with_epoch(2),
            ..test::build_config()
        };
        config.breadbox.formats.pkg.pkgrel = "3".to_string();
        let staged = test::staged_paths();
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
        assert!(pkgbuild.lines().any(|line| line == "pkgrel=3"));
    }

    #[test]
    fn config_validates_and_dedupes_relations() {
        let config = Config {
            extra_depends: vec!["glibc".to_string(), "glibc".to_string()],
            optdepends: vec!["ffmpeg: media support".to_string()],
            provides: vec!["myapp".to_string()],
            conflicts: vec!["old-myapp".to_string()],
            replaces: vec!["old-myapp".to_string()],
            pkgrel: "1.2".to_string(),
            namcap: false,
        };
        config.validate().unwrap();
        assert_eq!(config.extra_depends(), vec!["glibc"]);
        assert_eq!(config.optdepends(), vec!["ffmpeg: media support"]);

        for pkgrel in ["-1", "abc", "1..2", "1.", ".1", "0", "01", "1.0", "1.01"] {
            let bad = Config {
                pkgrel: pkgrel.to_string(),
                ..Config::default()
            };
            let error = bad.validate().unwrap_err().to_string();
            assert!(
                error.contains(
                    "formats.pkg.pkgrel must be a positive integer release like 1 or 1.1"
                ),
                "unexpected error for {pkgrel}: {error}"
            );
        }

        let bad = Config {
            extra_depends: vec!["bad dep".to_string()],
            optdepends: vec!["bad\nline".to_string()],
            ..Config::default()
        };
        let error = bad.validate().unwrap_err().to_string();
        assert!(error.contains("formats.pkg.extra-depends contains an invalid dependency clause"));
        assert!(error.contains("formats.pkg.optdepends must not contain newlines"));
    }

    #[test]
    fn pkgbuild_renders_relations_and_quotes_values() {
        let mut config = crate::test::build_config();
        let breadbox: crate::config::BreadboxConfig = toml::from_str(
            r#"
app-name = "Demo"
description-short = "Demo app's build"
homepage = "https://example.com"
license-name = "MIT"
publisher = "Alice <alice@example.com>"

[linux]
identifier = "com.example.demo"

[formats.pkg]
extra-depends = ["glibc", "glibc"]
optdepends = ["ffmpeg: media support"]
provides = ["demo-alt"]
conflicts = ["demo-old"]
replaces = ["demo-old"]
"#,
        )
        .unwrap();
        config.breadbox = breadbox;
        let staged = test::staged_paths();

        let pkgbuild = pkgbuild(
            &config,
            Path::new("/stage"),
            &staged,
            "myapp",
            "1.2.3",
            None,
            "x86_64",
        )
        .unwrap();

        assert!(pkgbuild.contains("pkgdesc=\"Demo app's build\""));
        assert!(pkgbuild.contains("depends=(glibc)"));
        assert!(pkgbuild.contains("optdepends=('ffmpeg: media support')"));
        assert!(pkgbuild.contains("provides=(demo-alt)"));
        assert!(pkgbuild.contains("conflicts=(demo-old)"));
        assert!(pkgbuild.contains("replaces=(demo-old)"));
        assert_eq!(shell_quote("a'b").unwrap(), "\"a'b\"");
    }

    #[test]
    fn shell_quote_escapes_posix_metacharacters() {
        assert_eq!(shell_quote("plain").unwrap(), "plain");
        assert_eq!(shell_quote("a b").unwrap(), "'a b'");
        assert_eq!(shell_quote("Hi!").unwrap(), "'Hi!'");
        let metacharacters = "$HOME `id` \\x";
        assert_eq!(
            shlex::split(&shell_quote(metacharacters).unwrap()),
            Some(vec![metacharacters.to_string()])
        );
        assert_eq!(shell_quote("line1\nline2").unwrap(), "'line1\nline2'");
        assert!(shell_quote("bad\0value").is_err());
    }

    #[test]
    fn manifest_validation_rejects_invalid_pkg_version() {
        let mut manifest = crate::test::manifest();
        manifest.version = "1.2.3 beta".to_string();
        let error = validate_pkg_manifest(&manifest).unwrap_err().to_string();
        assert!(error.contains("cannot be converted to an Arch package version"));
    }

    #[test]
    fn namcap_findings_counts_errors_and_warnings() {
        let findings = namcap_findings(
            "demo E: ELF file outside of a valid path ('opt/demo').\ndemo W: Referenced library 'libfoo.so' is an uninstalled dependency\nnote: ignored\n",
        );
        assert_eq!(findings.errors, 1);
        assert_eq!(findings.warnings, 1);
    }
}
