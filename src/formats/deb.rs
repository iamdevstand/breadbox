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
    pre_depends: Vec<String>,
    recommends: Vec<String>,
    suggests: Vec<String>,
    enhances: Vec<String>,
    conflicts: Vec<String>,
    breaks: Vec<String>,
    provides: Vec<String>,
    replaces: Vec<String>,
    shlibdeps: bool,
    section: Option<String>,
    priority: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            extra_depends: Vec::new(),
            pre_depends: Vec::new(),
            recommends: Vec::new(),
            suggests: Vec::new(),
            enhances: Vec::new(),
            conflicts: Vec::new(),
            breaks: Vec::new(),
            provides: Vec::new(),
            replaces: Vec::new(),
            shlibdeps: true,
            section: None,
            priority: None,
        }
    }
}

impl Config {
    fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        for (key, _, clauses) in self.relation_lists() {
            validation.check(util::validate_dependency_clauses(
                clauses,
                &format!("formats.deb.{key}"),
                util::DependencyClausePolicy::NewlinesOnly,
            ));
        }
        if let Some(section) = self.section() {
            validation.check(validate_section(section));
        }
        if let Some(priority) = self.priority() {
            validation.check(validate_priority(priority));
        }
        validation.finish()
    }

    fn extra_depends(&self) -> Vec<&str> {
        util::normalized_list(&self.extra_depends)
    }

    fn relation_lists(&self) -> [(&'static str, &'static str, &[String]); 9] {
        [
            ("extra-depends", "Depends", &self.extra_depends),
            ("pre-depends", "Pre-Depends", &self.pre_depends),
            ("recommends", "Recommends", &self.recommends),
            ("suggests", "Suggests", &self.suggests),
            ("enhances", "Enhances", &self.enhances),
            ("conflicts", "Conflicts", &self.conflicts),
            ("breaks", "Breaks", &self.breaks),
            ("provides", "Provides", &self.provides),
            ("replaces", "Replaces", &self.replaces),
        ]
    }

    fn relation_lines(&self, depends: Option<&str>) -> Vec<(&'static str, String)> {
        let mut lines = Vec::new();
        let extra_depends = self.extra_depends();
        if let Some(depends) = join_dependencies(&[depends.unwrap_or_default()], &extra_depends) {
            lines.push(("Depends", depends));
        }
        for (key, tag, clauses) in self.relation_lists() {
            if key == "extra-depends" {
                continue;
            }
            let values = util::normalized_list(clauses);
            if !values.is_empty() {
                lines.push((tag, values.join(", ")));
            }
        }
        lines
    }

    fn section(&self) -> Option<&str> {
        self.section
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    fn priority(&self) -> Option<&str> {
        self.priority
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
    let shlibdeps = if deb_settings.shlibdeps {
        let binaries = elf_paths(&staged)?;
        resolve_depends(&deb_dir, &binaries, &[])?
    } else {
        None
    };
    let control = control_contents(config, &stage, shlibdeps.as_deref())?;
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

fn control_contents(config: &BuildConfig, stage: &Path, depends: Option<&str>) -> Result<String> {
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
    if let Some(section) = config.breadbox.formats.deb.section() {
        lines.push(format!("Section: {section}"));
    }
    if let Some(priority) = config.breadbox.formats.deb.priority() {
        lines.push(format!("Priority: {priority}"));
    }
    for (tag, value) in config.breadbox.formats.deb.relation_lines(depends) {
        lines.push(format!("{tag}: {value}"));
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
        if line.trim().is_empty() {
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
    let mut parts = Vec::new();
    for value in values
        .iter()
        .chain(extra.iter())
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        if !parts.contains(&value) {
            parts.push(value);
        }
    }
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

fn validate_priority(priority: &str) -> Result<()> {
    if !matches!(priority, "required" | "important" | "standard" | "optional") {
        bail!("formats.deb.priority must be one of: required, important, standard, optional");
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
    use std::fs;
    use std::num::NonZeroU32;

    use tempfile::tempdir;

    use super::{
        Config, debian_control_version, debian_version, elf_paths, join_dependencies, package_name,
        validate_section,
    };
    use crate::linux::install::FileRole;
    use crate::linux::staging::{StagedInstallFile, StagedPaths};

    #[cfg(unix)]
    use super::write_conffiles;
    #[cfg(unix)]
    use crate::linux::install;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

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

    #[test]
    fn package_name_normalizes_and_enforces_minimum_length() {
        assert_eq!(package_name("My_App.Name").unwrap(), "my-app.name");
        let short = package_name("a").unwrap_err().to_string();
        assert!(short.contains("at least two characters"));
        let invalid = package_name("-bad").unwrap_err().to_string();
        assert!(invalid.contains("cannot be converted to a Debian package name"));
    }

    #[test]
    fn validates_section_format() {
        assert!(validate_section("utils").is_ok());
        assert!(validate_section("contrib/games").is_ok());
        assert!(validate_section("Utils").is_err());
        assert!(validate_section("bad/section/name").is_err());
        assert!(validate_section("bad section").is_err());
    }

    #[test]
    fn validates_priority() {
        assert!(super::validate_priority("optional").is_ok());
        let error = super::validate_priority("extra").unwrap_err().to_string();
        assert!(error.contains("formats.deb.priority must be one of"));
    }

    #[test]
    fn config_validates_relations_and_section() {
        let config = Config {
            extra_depends: vec!["libc6 (>= 2.34)".to_string()],
            pre_depends: vec!["dpkg (>= 1.16)".to_string()],
            recommends: vec!["fonts-noto".to_string()],
            suggests: vec!["xdg-utils".to_string()],
            enhances: vec!["browser".to_string()],
            conflicts: vec!["oldpkg".to_string()],
            breaks: vec!["olderpkg (<< 2)".to_string()],
            provides: vec!["virtual-demo".to_string()],
            replaces: vec!["oldpkg".to_string()],
            shlibdeps: true,
            section: Some("utils".to_string()),
            priority: Some("optional".to_string()),
        };
        config.validate().unwrap();

        let bad = Config {
            extra_depends: vec!["bad\nline".to_string()],
            section: Some("Bad Section".to_string()),
            priority: Some("extra".to_string()),
            ..Config::default()
        };
        let error = bad.validate().unwrap_err().to_string();
        assert!(error.contains("formats.deb.extra-depends must not contain newlines"));
        assert!(error.contains("formats.deb.section must be a Debian section name"));
        assert!(error.contains("formats.deb.priority must be one of"));
    }

    #[test]
    fn relation_lines_include_depends_and_custom_relations() {
        let config = Config {
            extra_depends: vec!["ca-certificates".to_string()],
            pre_depends: vec!["init-system-helpers (>= 1.54~)".to_string()],
            conflicts: vec!["old-demo".to_string()],
            ..Config::default()
        };
        let lines = config.relation_lines(Some("libc6 (>= 2.34)"));
        assert!(lines.contains(&("Depends", "libc6 (>= 2.34), ca-certificates".to_string())));
        assert!(lines.contains(&("Pre-Depends", "init-system-helpers (>= 1.54~)".to_string())));
        assert!(lines.contains(&("Conflicts", "old-demo".to_string())));
        assert!(!lines.iter().any(|(tag, _)| *tag == "Recommends"));
    }

    #[test]
    fn joins_dependencies_and_drops_empty_values() {
        assert_eq!(
            join_dependencies(
                &["libc6, libgtk-3-0", "ca-certificates", ""],
                &["ca-certificates", "  "]
            )
            .as_deref(),
            Some("libc6, libgtk-3-0, ca-certificates")
        );
        assert_eq!(join_dependencies(&["", "  "], &[]), None);
    }

    #[cfg(unix)]
    #[test]
    fn write_conffiles_lists_only_config_files() {
        let temp = tempdir().unwrap();
        let stage = temp.path().join("stage");
        let control_dir = stage.join("DEBIAN");
        let config_file = stage.join("etc/demo/config.toml");
        let data_file = stage.join("usr/bin/demo");
        fs::create_dir_all(config_file.parent().unwrap()).unwrap();
        fs::create_dir_all(data_file.parent().unwrap()).unwrap();
        fs::create_dir_all(&control_dir).unwrap();
        fs::write(&config_file, "").unwrap();
        fs::write(&data_file, "").unwrap();

        let staged = StagedPaths {
            binary: data_file.clone(),
            desktop: data_file.clone(),
            files: vec![
                StagedInstallFile {
                    destination: data_file,
                    role: FileRole::Data,
                },
                StagedInstallFile {
                    destination: config_file,
                    role: FileRole::Config,
                },
            ],
        };

        write_conffiles(&control_dir, &stage, &staged).unwrap();
        let contents = fs::read_to_string(control_dir.join("conffiles")).unwrap();
        assert_eq!(contents, "/etc/demo/config.toml\n");
        let mode = fs::metadata(control_dir.join("conffiles"))
            .unwrap()
            .permissions();

        assert_eq!(mode.mode() & 0o777, install::DEFAULT_FILE_MODE);
        let _ = mode;
    }

    #[test]
    fn elf_paths_selects_only_elf_files() {
        let temp = tempdir().unwrap();
        let root = temp.path();
        let elf = root.join("bin/demo");
        let text = root.join("etc/demo.conf");
        let short = root.join("short");
        fs::create_dir_all(elf.parent().unwrap()).unwrap();
        fs::create_dir_all(text.parent().unwrap()).unwrap();
        fs::write(&elf, [0x7f, b'E', b'L', b'F', 0x02]).unwrap();
        fs::write(&text, b"not elf").unwrap();
        fs::write(&short, [0x7f, b'E']).unwrap();

        let staged = StagedPaths {
            binary: elf.clone(),
            desktop: text.clone(),
            files: vec![
                StagedInstallFile {
                    destination: text,
                    role: FileRole::Data,
                },
                StagedInstallFile {
                    destination: short,
                    role: FileRole::Data,
                },
            ],
        };

        let paths = elf_paths(&staged).unwrap();
        assert_eq!(paths, vec![elf]);
    }

    #[test]
    fn control_contents_renders_relations_and_description() {
        let mut config = crate::test::build_config();
        let breadbox: crate::config::BreadboxConfig = toml::from_str(
            r#"
app-name = "Demo"
description-short = "Demo app"
description-long = "A demo application.\n   \nSecond paragraph."
homepage = "https://example.com"
license-name = "MIT"
publisher = "Alice <alice@example.com>"

[linux]
identifier = "com.example.demo"

[formats.deb]
extra-depends = ["ca-certificates"]
pre-depends = ["init-system-helpers (>= 1.54~)"]
recommends = ["fonts-noto"]
section = "utils"
priority = "optional"
"#,
        )
        .unwrap();
        config.breadbox = breadbox;

        let stage = tempdir().unwrap();
        let control =
            super::control_contents(&config, stage.path(), Some("libc6 (>= 2.34)")).unwrap();

        assert!(control.contains("Package: demo\n"));
        assert!(control.contains("Version: 1.2.3\n"));
        assert!(control.contains("Section: utils\n"));
        assert!(control.contains("Priority: optional\n"));
        assert!(control.contains("Depends: libc6 (>= 2.34), ca-certificates\n"));
        assert!(control.contains("Pre-Depends: init-system-helpers (>= 1.54~)\n"));
        assert!(control.contains("Recommends: fonts-noto\n"));
        assert!(control.contains("Homepage: https://example.com\n"));
        assert!(
            control
                .contains("Description: Demo app\n A demo application.\n .\n Second paragraph.\n")
        );
        assert!(control.ends_with('\n'));
    }
}
