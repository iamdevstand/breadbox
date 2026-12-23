use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::install::InstallSourceKind;
use crate::linux::install::{self, FileRole};
use crate::linux::staging::{self, StagedInstallFile};
use crate::pipeline::BuildContext;
use crate::project::resolve_path;
use crate::windows::install as windows_install;

const COMPONENT_NAME: &str = "third-party-licenses";
const DEFAULT_TEMPLATE: &str = "about.hbs";
const DEFAULT_CONFIG: &str = "about.toml";
const DEFAULT_OUTPUT_NAME: &str = "LICENSES.md";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    template: Option<String>,
    config: Option<String>,
    output_name: Option<String>,
}

impl Config {
    fn template(&self) -> &str {
        self.template.as_deref().unwrap_or(DEFAULT_TEMPLATE)
    }

    fn about_config(&self) -> &str {
        self.config.as_deref().unwrap_or(DEFAULT_CONFIG)
    }

    fn output_name(&self) -> &str {
        self.output_name.as_deref().unwrap_or(DEFAULT_OUTPUT_NAME)
    }

    fn resolve_paths(&self, root: &Path) -> Result<ResolvedPaths> {
        let template = require_path(
            root,
            "components.third-party-licenses.template",
            self.template(),
        )?;
        let about_config = require_path(
            root,
            "components.third-party-licenses.config",
            self.about_config(),
        )?;
        let output_name = validate_output_name(self.output_name())?;
        Ok(ResolvedPaths {
            template,
            about_config,
            output_name,
        })
    }
}

struct ResolvedPaths {
    template: PathBuf,
    about_config: PathBuf,
    output_name: String,
}

pub(super) const SPEC: Component = Component {
    name: COMPONENT_NAME,
    enabled,
    format_support: FormatSupport::AnyPackage,
    validate: Some(validate),
    prepare: Some(prepare),
    stage_linux: Some(stage_linux),
    windows_files: Some(windows_files),
    windows_registry: None,
    windows_features: None,
    windows_environment: None,
    desktop_entries: None,
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.third_party_licenses.is_some()
}

fn validate(config: &BreadboxConfig, root: &Path, _formats: &[Format]) -> Result<()> {
    let Some(config) = config.components.third_party_licenses.as_ref() else {
        return Ok(());
    };
    config.resolve_paths(root).map(|_| ())
}

fn prepare(config: &BuildConfig, dir: &Path) -> Result<()> {
    let Some(component) = config.breadbox.components.third_party_licenses.as_ref() else {
        return Ok(());
    };
    let resolved = component.resolve_paths(&config.project_root)?;
    let output = dir.join(&resolved.output_name);
    let target = rustc_host_target()?;

    let result = cargo_about_command(
        &config.project_root,
        &resolved.about_config,
        &target,
        &resolved.template,
        &output,
    )
    .status()
    .with_context(|| "cannot run cargo-about (is `cargo-about` installed?)")?;

    if !result.success() {
        bail!("cargo about generate failed with status {result}");
    }

    if !output.is_file() {
        bail!("cargo about generate did not create {}", output.display());
    }
    Ok(())
}

fn stage_linux(
    context: &BuildContext,
    root: &Path,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    let source = prepared_file(context)?;
    let name = file_name(&source)?;

    let (destination, role) = match context.format.name {
        "deb" => (
            root.join("usr/share/doc")
                .join(crate::formats::deb_package_name(
                    &context.config.manifest.package_name,
                )?)
                .join(name),
            FileRole::Doc,
        ),
        "rpm" => (
            root.join("usr/share/licenses")
                .join(crate::formats::rpm_package_name(
                    &context.config.manifest.package_name,
                )?)
                .join(name),
            FileRole::License,
        ),
        "pkg" => (
            root.join("usr/share/licenses")
                .join(crate::formats::pkg_package_name(
                    &context.config.manifest.package_name,
                )?)
                .join(name),
            FileRole::License,
        ),
        "appimage" => (root.join(name), FileRole::License),
        other => bail!("third-party-licenses component has no layout for format '{other}'"),
    };

    if let Some(parent) = destination.parent() {
        install::create_dirs(parent)?;
    }
    fs::copy(&source, &destination).with_context(|| {
        format!(
            "cannot stage third-party license file to {}",
            destination.display()
        )
    })?;
    install::set_mode(&destination, install::DEFAULT_FILE_MODE)?;
    staging::push_file(files, destination, role);
    Ok(())
}

fn windows_files(
    context: &BuildContext,
    files: &mut Vec<windows_install::ResolvedInstallFile>,
) -> Result<()> {
    let source = prepared_file(context)?;
    let name = file_name(&source)?;
    windows_install::push(
        files,
        COMPONENT_NAME,
        &source,
        Path::new(name),
        InstallSourceKind::File,
        false,
        None,
    )?;
    Ok(())
}

fn prepared_file(context: &BuildContext) -> Result<PathBuf> {
    let Some(component) = context
        .config
        .breadbox
        .components
        .third_party_licenses
        .as_ref()
    else {
        bail!("third-party-licenses component is not configured");
    };
    let output_name = validate_output_name(component.output_name())?;
    let path = context
        .temp
        .join("components")
        .join(COMPONENT_NAME)
        .join(output_name);
    if !path.is_file() {
        bail!(
            "third-party license file was not prepared: {}",
            path.display()
        );
    }
    Ok(path)
}

fn file_name(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow::anyhow!("third-party license output has no valid filename"))
}

fn require_path(root: &Path, field: &str, value: &str) -> Result<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        bail!("{field} must not be empty");
    }
    let path = resolve_path(root, Path::new(value));
    if !path.is_file() {
        bail!("{field} does not exist: {}", path.display());
    }
    Ok(path)
}

fn validate_output_name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        bail!("components.third-party-licenses.output-name must not be empty");
    }
    if value == "." || value == ".." || value.contains('/') || value.contains('\\') {
        bail!("components.third-party-licenses.output-name must be a file name");
    }
    Ok(value.to_string())
}

fn cargo_about_command(
    root: &Path,
    config: &Path,
    target: &str,
    template: &Path,
    output: &Path,
) -> Command {
    let mut command = Command::new("cargo");
    command
        .current_dir(root)
        .arg("about")
        .args(["-L", "info"])
        .arg("generate")
        .arg("-c")
        .arg(config)
        .arg("--target")
        .arg(target)
        .arg(template)
        .arg("-o")
        .arg(output);
    command
}

fn rustc_host_target() -> Result<String> {
    let output = Command::new("rustc")
        .args(["-vV"])
        .output()
        .context("cannot run rustc to detect host target")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("rustc -vV failed: {}", stderr.trim());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(host) = line.strip_prefix("host: ") {
            let host = host.trim();
            if !host.is_empty() {
                return Ok(host.to_string());
            }
        }
    }
    bail!("rustc -vV did not report a host target")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn cargo_about_command_uses_info_log_level_and_target() {
        let command = cargo_about_command(
            Path::new("/project"),
            Path::new("/project/about.toml"),
            "x86_64-pc-windows-msvc",
            Path::new("/project/about.hbs"),
            Path::new("/tmp/out/LICENSES.md"),
        );
        let args: Vec<&str> = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect();
        assert_eq!(
            args,
            [
                "about",
                "-L",
                "info",
                "generate",
                "-c",
                "/project/about.toml",
                "--target",
                "x86_64-pc-windows-msvc",
                "/project/about.hbs",
                "-o",
                "/tmp/out/LICENSES.md",
            ]
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/project")));
    }

    #[test]
    fn config_resolves_default_paths() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("about.hbs"), "").unwrap();
        fs::write(temp.path().join("about.toml"), "").unwrap();

        let resolved = Config::default().resolve_paths(temp.path()).unwrap();
        assert_eq!(resolved.template, temp.path().join("about.hbs"));
        assert_eq!(resolved.about_config, temp.path().join("about.toml"));
        assert_eq!(resolved.output_name, "LICENSES.md");
    }

    #[test]
    fn config_rejects_missing_template() {
        let temp = tempdir().unwrap();
        fs::write(temp.path().join("about.toml"), "").unwrap();

        let error = Config::default().resolve_paths(temp.path()).err().unwrap();
        assert!(error.to_string().contains("template does not exist"));
    }

    #[test]
    fn output_name_rejects_paths() {
        assert_eq!(
            validate_output_name(" LICENSES.md ").unwrap(),
            "LICENSES.md"
        );
        for value in ["", ".", "..", "a/b", "a\\b"] {
            assert!(validate_output_name(value).is_err(), "{value}");
        }
    }

    #[test]
    fn enabled_follows_component_presence() {
        assert!(!enabled(&ComponentsConfig::default()));
        assert!(enabled(&ComponentsConfig {
            third_party_licenses: Some(Config::default()),
            ..ComponentsConfig::default()
        }));
    }
}
