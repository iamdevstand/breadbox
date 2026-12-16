use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::config::BreadboxConfig;
use crate::dependencies::Dependency;
use crate::formats::util;
use crate::formats::{Format, Host};
use crate::linux::install::FileRole;
use crate::linux::{install as linux_install, staging};
use crate::pipeline::{self, BuildContext};
use crate::validation::Validation;

const RPMBUILD: Dependency = Dependency::tool_with_message(
    "rpmbuild",
    "Install rpmbuild (usually provided by rpm-build/rpm-tools)",
);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    extra_requires: Vec<String>,
    provides: Vec<String>,
    conflicts: Vec<String>,
    obsoletes: Vec<String>,
    recommends: Vec<String>,
    suggests: Vec<String>,
    supplements: Vec<String>,
    enhances: Vec<String>,
    vendor: Option<String>,
}

impl Config {
    fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        for (key, _, clauses) in self.relation_lists() {
            validation.check(util::validate_dependency_clauses(
                clauses,
                &format!("formats.rpm.{key}"),
                util::DependencyClausePolicy::NewlinesOnly,
            ));
        }
        if let Some(vendor) = self.vendor()
            && vendor
                .chars()
                .any(|character| matches!(character, '\n' | '\r'))
        {
            validation.push(anyhow!("formats.rpm.vendor must not contain newlines"));
        }
        validation.finish()
    }

    fn relation_lists(&self) -> [(&'static str, &'static str, &[String]); 8] {
        [
            ("extra-requires", "Requires", &self.extra_requires),
            ("provides", "Provides", &self.provides),
            ("conflicts", "Conflicts", &self.conflicts),
            ("obsoletes", "Obsoletes", &self.obsoletes),
            ("recommends", "Recommends", &self.recommends),
            ("suggests", "Suggests", &self.suggests),
            ("supplements", "Supplements", &self.supplements),
            ("enhances", "Enhances", &self.enhances),
        ]
    }

    fn relation_lines(&self) -> Vec<(&'static str, &str)> {
        let mut lines = Vec::new();
        for (_, tag, clauses) in self.relation_lists() {
            for clause in util::normalized_list(clauses) {
                lines.push((tag, clause));
            }
        }
        lines
    }

    fn vendor(&self) -> Option<&str> {
        self.vendor
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

pub(crate) const SPEC: Format = Format {
    name: "rpm",
    description: "Build an RPM package",
    host: Host::Linux,
    install_targets: &[linux_install::TARGET],
    validate_manifest: Some(validate_rpm_manifest),
    validate_config: Some(validate_config),
    build: build_rpm,
    dependencies: &[RPMBUILD],
    config_dependencies: None,
};

fn validate_config(config: &BreadboxConfig, _root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    util::validate_required_fields(
        &mut validation,
        SPEC.name,
        &[
            ("description-short", config.description_short()),
            ("description-long", config.description_long()),
            ("license-name", config.license_name()),
        ],
    );
    validation.check(config.formats.rpm.validate());
    validation.finish()
}

pub(crate) fn package_name(name: &str) -> Result<String> {
    util::sanitize_package_name(
        name,
        |character| matches!(character, '.' | '+' | '-'),
        &format!("package name '{name}' cannot be converted to an RPM package name"),
        None,
    )
}

fn validate_rpm_manifest(manifest: &CargoManifest) -> Result<()> {
    package_name(&manifest.package_name)?;
    Ok(())
}

fn build_rpm(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let desktop = crate::linux::desktop::generate(context)?;
    let package_name = package_name(&config.manifest.package_name)?;
    let rpm_settings = &config.breadbox.formats.rpm;
    let (rpm_version, rpm_release) = rpm_version_release(&config.manifest.version);

    let rpmbuild_dir = context.temp.join("rpmbuild");
    for dir in ["SPECS", "BUILD", "RPMS", "SOURCES", "SRPMS"] {
        fs::create_dir_all(rpmbuild_dir.join(dir))
            .with_context(|| format!("cannot create rpmbuild directory: {dir}"))?;
    }
    let source_dir = rpmbuild_dir.join("SOURCES").join(&package_name);
    fs::create_dir_all(&source_dir)?;
    let staged = staging::stage(&source_dir, context, &desktop.contents)?;

    let description = config
        .breadbox
        .description_short()
        .context("description-short is required for rpm builds")?;
    let license_name = config
        .breadbox
        .license_name()
        .context("license-name is required for rpm builds")?;
    let long_description = config
        .breadbox
        .description_long()
        .context("description-long is required for rpm builds")?;

    let mut spec = vec![
        format!("Name:       {package_name}"),
        format!("Version:    {rpm_version}"),
    ];
    if let Some(epoch) = config.breadbox.linux.epoch() {
        spec.push(format!("Epoch:      {epoch}"));
    }
    spec.extend([
        format!("Release:    {rpm_release}%{{?dist}}"),
        format!("Summary:    {}", escape_spec_text(description)),
        format!("License:    {}", escape_spec_text(license_name)),
        format!("BuildArch:  {}", rpm_arch(config.arch)),
    ]);
    if let Some(publisher) = config.breadbox.publisher() {
        spec.push(format!("Packager:   {}", escape_spec_text(publisher)));
    }
    if let Some(vendor) = rpm_settings.vendor() {
        spec.push(format!("Vendor:     {}", escape_spec_text(vendor)));
    }
    if let Some(homepage) = config.breadbox.homepage() {
        spec.push(format!("URL:        {}", escape_spec_text(homepage)));
    }
    for (tag, clause) in rpm_settings.relation_lines() {
        spec.push(format!("{tag}:   {clause}"));
    }
    spec.extend([String::new(), "%description".to_string()]);
    spec.extend(description_lines(long_description));
    spec.extend([
        String::new(),
        "%install".to_string(),
        format!("cp -a \"%{{_sourcedir}}/{package_name}/.\" \"%{{buildroot}}/\""),
        String::new(),
        "%files".to_string(),
    ]);
    spec.extend(file_entries(&source_dir, &staged)?);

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

    let destination = find_rpm(
        &rpmbuild_dir.join("RPMS"),
        &config.out_dir,
        &package_name,
        &rpm_version,
        &rpm_release,
    )?;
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

fn file_entries(root: &Path, staged: &staging::StagedPaths) -> Result<Vec<String>> {
    let mut entries = Vec::new();
    for file in &staged.files {
        let relative = file
            .destination
            .strip_prefix(root)
            .unwrap_or(&file.destination);
        let unix = Path::new("/").join(relative).to_string_lossy().into_owned();
        let pattern = rpm_file_pattern(&unix);
        let mode = linux_install::mode_of(&file.destination)?;
        let attr = format!("%attr({mode:04o},root,root)");
        let entry = match file.role {
            FileRole::License | FileRole::Copyright => {
                format!("{attr} %license {pattern}")
            }
            FileRole::Doc => format!("{attr} %doc {pattern}"),
            FileRole::Config => format!("{attr} %config(noreplace) {pattern}"),
            FileRole::Data if unix.starts_with("/usr/share/licenses/") => {
                format!("{attr} %license {pattern}")
            }
            FileRole::Data => format!("{attr} {pattern}"),
        };
        entries.push(entry);
    }
    entries.sort();
    Ok(entries)
}

fn rpm_file_pattern(path: &str) -> String {
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

fn escape_spec_text(value: &str) -> String {
    value.replace('%', "%%")
}

fn description_lines(value: &str) -> Vec<String> {
    const ZERO_WIDTH_SPACE: &str = "\u{200b}";
    value
        .lines()
        .map(|line| {
            let escaped = escape_spec_text(line);
            if line.starts_with('%') {
                format!(" {escaped}")
            } else if line.starts_with('#') {
                format!("{ZERO_WIDTH_SPACE}{escaped}")
            } else {
                escaped
            }
        })
        .collect()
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

fn find_rpm(
    rpms_dir: &Path,
    out_dir: &Path,
    package_name: &str,
    version: &str,
    release: &str,
) -> Result<PathBuf> {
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
    let destination = out_dir.join(name);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&source, &destination)
        .with_context(|| format!("cannot copy rpm to {}", destination.display()))?;
    Ok(destination)
}

#[cfg(test)]
mod tests {
    use super::{Config, description_lines, escape_spec_text, rpm_version_release};

    #[test]
    fn splits_version_and_release() {
        assert_eq!(
            rpm_version_release("1.2.3"),
            ("1.2.3".to_string(), "1".to_string())
        );
        assert_eq!(
            rpm_version_release("1.2.3-beta.1"),
            ("1.2.3".to_string(), "0.beta.1".to_string())
        );
    }

    #[test]
    fn escapes_spec_text() {
        assert_eq!(escape_spec_text("100% \\ ready"), "100%% \\ ready");
        assert_eq!(escape_spec_text("%install"), "%%install");
    }

    #[test]
    fn keeps_description_lines_from_starting_sections() {
        assert_eq!(
            description_lines("First line.\n%install\n100% documented."),
            vec!["First line.", " %%install", "100%% documented."]
        );
    }

    #[test]
    fn keeps_description_lines_from_starting_comments() {
        assert_eq!(
            description_lines("First line.\n#1 detail\nDone."),
            vec!["First line.", "\u{200b}#1 detail", "Done."]
        );
    }

    #[test]
    fn rejects_vendor_newlines() {
        let config = Config {
            vendor: Some("Bad\nVendor".to_string()),
            ..Config::default()
        };

        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains("formats.rpm.vendor must not contain newlines"));
    }

    #[test]
    fn renders_relation_tags_in_order() {
        let config = Config {
            extra_requires: vec!["bash".to_string()],
            provides: vec!["myapp".to_string()],
            conflicts: vec!["oldapp".to_string()],
            ..Config::default()
        };
        assert_eq!(
            config.relation_lines(),
            vec![
                ("Requires", "bash"),
                ("Provides", "myapp"),
                ("Conflicts", "oldapp")
            ]
        );
    }
}
