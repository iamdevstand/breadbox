use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct CargoManifest {
    pub package_name: String,
    pub version: String,
    pub binary_name: String,
}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<Package>,
}

#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    version: String,
    manifest_path: PathBuf,
    default_run: Option<String>,
    #[serde(default)]
    features: HashMap<String, Vec<String>>,
    targets: Vec<Target>,
}

#[derive(Debug, Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
    #[serde(rename = "required-features", default)]
    required_features: Vec<String>,
}

impl CargoManifest {
    pub fn load(manifest_path: &Path) -> Result<Self> {
        let output = Command::new("cargo")
            .arg("metadata")
            .arg("--format-version")
            .arg("1")
            .arg("--no-deps")
            .arg("--manifest-path")
            .arg(manifest_path)
            .current_dir(manifest_path.parent().unwrap_or_else(|| Path::new(".")))
            .output()
            .with_context(|| {
                format!("cannot run cargo metadata for {}", manifest_path.display())
            })?;

        if !output.status.success() {
            bail!(
                "cargo metadata failed (exit {}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }

        let metadata: CargoMetadata =
            serde_json::from_slice(&output.stdout).with_context(|| {
                format!(
                    "cannot parse cargo metadata for {}",
                    manifest_path.display()
                )
            })?;
        let package = metadata
            .packages
            .into_iter()
            .find(|package| package.manifest_path == manifest_path)
            .with_context(|| {
                format!(
                    "consumer package not found in cargo metadata: {}",
                    manifest_path.display()
                )
            })?;

        let binary_name = select_binary_name(&package)?;

        Ok(Self {
            package_name: package.name,
            version: package.version,
            binary_name,
        })
    }
}

fn select_binary_name(package: &Package) -> Result<String> {
    let enabled_features = default_enabled_features(&package.features);
    let binaries: Vec<&Target> = package
        .targets
        .iter()
        .filter(|target| is_bin(target) && is_buildable(target, &enabled_features))
        .collect();

    if let Some(default) = package.default_run.as_deref() {
        return binaries
            .iter()
            .find(|target| target.name == default)
            .map(|target| target.name.clone())
            .with_context(|| format!("package.default-run names unavailable binary '{default}'"));
    }

    match binaries.as_slice() {
        [] => bail!("no buildable binary target found in consumer manifest"),
        [target] => Ok(target.name.clone()),
        targets => {
            let mut names = targets
                .iter()
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>();
            names.sort_unstable();
            bail!(
                "multiple buildable binary targets found; set package.default-run to choose one: {}",
                names.join(", ")
            );
        }
    }
}

fn default_enabled_features(features: &HashMap<String, Vec<String>>) -> HashSet<String> {
    let mut enabled = HashSet::new();
    let mut pending = Vec::new();

    if features.contains_key("default") {
        pending.push("default".to_string());
    }

    while let Some(feature) = pending.pop() {
        if !enabled.insert(feature.clone()) {
            continue;
        }

        if let Some(requirements) = features.get(&feature) {
            pending.extend(requirements.iter().cloned());
        }
    }

    enabled
}

fn is_bin(target: &Target) -> bool {
    target.kind.iter().any(|kind| kind == "bin")
}

fn is_buildable(target: &Target, enabled_features: &HashSet<String>) -> bool {
    target
        .required_features
        .iter()
        .all(|feature| enabled_features.contains(feature))
}
