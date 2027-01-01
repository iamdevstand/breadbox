use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::Args as ClapArgs;
use serde::Deserialize;

use super::PathArgs;
use crate::output;
use crate::project::{resolve_path, resolve_project_root};

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[command(flatten)]
    pub paths: PathArgs,

    #[arg(long, help = "Replace an existing config")]
    pub force_config: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitAction {
    Created,
    Replaced,
    Skipped,
}

#[derive(Deserialize)]
struct CargoMetadata {
    packages: Vec<CargoPackage>,
}

#[derive(Deserialize)]
struct CargoPackage {
    name: String,
    version: String,
    description: Option<String>,
    homepage: Option<String>,
    repository: Option<String>,
    documentation: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
    manifest_path: PathBuf,
}

impl InitArgs {
    pub(super) fn run(&self) -> Result<()> {
        let project_root = resolve_project_root(self.paths.project_root())?;
        let config_path = resolve_path(
            &project_root,
            self.paths
                .config_path()
                .unwrap_or(Path::new("breadbox.toml")),
        );
        let action = init_action(config_path.exists(), self.force_config);

        output::init_header();

        if action == InitAction::Skipped {
            output::field("skipped", config_path.display());
            output::note("existing config left unchanged; use --force-config to replace it");
            return Ok(());
        }

        let manifest_path = resolve_manifest_path(&project_root, self.paths.manifest_path())?;

        if self.paths.manifest_path().is_some() && !manifest_path.is_file() {
            bail!("Cargo manifest not found: {}", manifest_path.display());
        }

        let package = load_package(&manifest_path)?;
        let contents = package.as_ref().map(render_scaffold).unwrap_or_default();

        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        fs::write(&config_path, contents)
            .with_context(|| format!("cannot write file: {}", config_path.display()))?;

        match action {
            InitAction::Created => output::field("created", config_path.display()),
            InitAction::Replaced => output::field("replaced", config_path.display()),
            InitAction::Skipped => unreachable!(),
        }

        if let Some(package) = package {
            output::field("package", format!("{} {}", package.name, package.version));
            output::field(
                "next",
                format!("review {} before building", config_path.display()),
            );
        } else {
            output::note("Cargo.toml not found; wrote an empty config");
            output::field(
                "next",
                format!(
                    "add Cargo.toml and run breadbox init --force-config to fill in package metadata in {}",
                    config_path.display()
                ),
            );
        }

        Ok(())
    }
}

fn init_action(existed: bool, force: bool) -> InitAction {
    match (existed, force) {
        (false, _) => InitAction::Created,
        (true, true) => InitAction::Replaced,
        (true, false) => InitAction::Skipped,
    }
}

fn resolve_manifest_path(project_root: &Path, manifest_path: Option<&Path>) -> Result<PathBuf> {
    let path = resolve_path(
        project_root,
        manifest_path.unwrap_or(Path::new("Cargo.toml")),
    );
    if path.is_file() {
        path.canonicalize()
            .with_context(|| format!("cannot resolve Cargo manifest: {}", path.display()))
    } else {
        Ok(path)
    }
}

fn load_package(manifest_path: &Path) -> Result<Option<CargoPackage>> {
    if !manifest_path.is_file() {
        return Ok(None);
    }

    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .arg("--manifest-path")
        .arg(manifest_path)
        .output()
        .context("cannot run cargo metadata")?;

    if !output.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let metadata: CargoMetadata =
        serde_json::from_slice(&output.stdout).context("cannot read cargo metadata")?;

    let manifest_path = manifest_path
        .canonicalize()
        .unwrap_or_else(|_| manifest_path.into());
    let package = metadata
        .packages
        .into_iter()
        .find(|package| {
            package
                .manifest_path
                .canonicalize()
                .map(|path| path == manifest_path)
                .unwrap_or(false)
        })
        .with_context(|| {
            format!(
                "Cargo manifest does not describe a package: {}; pass a workspace member manifest",
                manifest_path.display()
            )
        })?;

    Ok(Some(package))
}

fn render_scaffold(package: &CargoPackage) -> String {
    let mut output =
        String::from("# Generated by breadbox init. Review these settings before building.\n\n");

    if has_value(&package.description) {
        output.push_str("description-short = \"${manifest:description}\"\n");
        output.push_str("description-long = \"${manifest:description}\"\n");
    } else {
        output.push_str("# description-short = \"...\"\n");
        output.push_str("# description-long = \"...\"\n");
        output.push_str("# Cargo.toml is missing package.description\n");
    }

    if has_value(&package.homepage) {
        output.push_str("homepage = \"${manifest:homepage}\"\n");
    } else if has_value(&package.repository) {
        output.push_str("homepage = \"${manifest:repository}\"\n");
    } else if has_value(&package.documentation) {
        output.push_str("homepage = \"${manifest:documentation}\"\n");
    } else {
        output.push_str("# homepage = \"https://example.com\"\n");
        output.push_str(
            "# Cargo.toml is missing package.homepage, package.repository and package.documentation\n",
        );
    }

    if let Some(index) = package
        .authors
        .iter()
        .position(|author| !author.trim().is_empty())
    {
        output.push_str(&format!("publisher = \"${{manifest:authors.{index}}}\"\n"));
    } else {
        output.push_str("# publisher = \"...\"\n");
        output.push_str("# Cargo.toml is missing package.authors\n");
    }

    output.push_str(
        "\n[build]\nprofile = \"release\"\nout-dir = \"dist\"\n# bin = \"...\"\n\n[linux]\nidentifier = \"${manifest:package-name}\"\n# epoch = 1\n",
    );
    output
}

fn has_value(value: &Option<String>) -> bool {
    value
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package() -> CargoPackage {
        CargoPackage {
            name: "example".into(),
            version: "0.1.0".into(),
            description: Some("Example app".into()),
            homepage: None,
            repository: Some("https://example.com/repo".into()),
            documentation: None,
            authors: vec!["A. User <a@example.com>".into()],
            manifest_path: PathBuf::from("/tmp/example/Cargo.toml"),
        }
    }

    #[test]
    fn init_action_creates_replaces_and_skips() {
        assert_eq!(init_action(false, false), InitAction::Created);
        assert_eq!(init_action(false, true), InitAction::Created);
        assert_eq!(init_action(true, true), InitAction::Replaced);
        assert_eq!(init_action(true, false), InitAction::Skipped);
    }

    #[test]
    fn scaffold_uses_manifest_interpolation() {
        let scaffold = render_scaffold(&package());

        assert!(scaffold.contains("description-short = \"${manifest:description}\""));
        assert!(scaffold.contains("homepage = \"${manifest:repository}\""));
        assert!(scaffold.contains("publisher = \"${manifest:authors.0}\""));
        assert!(scaffold.contains("identifier = \"${manifest:package-name}\""));
        assert!(scaffold.contains("# epoch = 1"));
        assert!(!scaffold.contains("license"));
    }

    #[test]
    fn scaffold_includes_build_defaults() {
        let scaffold = render_scaffold(&package());

        assert!(scaffold.contains("[build]"));
        assert!(scaffold.contains("profile = \"release\""));
        assert!(scaffold.contains("out-dir = \"dist\""));
    }

    #[test]
    fn scaffold_comments_missing_fields() {
        let mut package = package();
        package.description = None;
        package.repository = None;
        package.authors.clear();

        let scaffold = render_scaffold(&package);

        assert!(scaffold.contains("# Cargo.toml is missing package.description"));
        assert!(scaffold.contains("# Cargo.toml is missing package.homepage"));
        assert!(scaffold.contains("# Cargo.toml is missing package.authors"));
    }
}
