//! Cargo metadata loading and binary-target selection.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::config::ResolvedCargoFeatures;

/// Cargo package metadata used by config interpolation and packaging.
#[derive(Debug, Clone)]
pub struct CargoManifest {
    pub package_name: String,
    pub version: String,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub documentation: Option<String>,
    pub license: Option<String>,
    pub authors: Vec<String>,
    pub binary_name: String,
    pub binary_source: PathBuf,
    pub binary_required_features: Vec<String>,
    pub default_run: Option<String>,
    pub default_features: Vec<String>,
    pub workspace_root: PathBuf,
    pub target_directory: PathBuf,
}

#[derive(Debug, Deserialize)]
struct CargoMetadata {
    packages: Vec<Package>,
    workspace_root: PathBuf,
    target_directory: PathBuf,
}

#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    version: String,
    description: Option<String>,
    homepage: Option<String>,
    repository: Option<String>,
    documentation: Option<String>,
    license: Option<String>,
    #[serde(default)]
    authors: Vec<String>,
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
    src_path: PathBuf,
}

impl CargoManifest {
    /// Loads package metadata via `cargo metadata --no-deps` and selects a binary target.
    ///
    /// Selection prefers `selected_bin` from `[build] bin`, then `package.default-run`.
    /// Otherwise requires exactly one buildable `bin` target given the selected Cargo features.
    pub fn load(
        manifest_path: &Path,
        selected_bin: Option<&str>,
        selected_features: &ResolvedCargoFeatures,
    ) -> Result<Self> {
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
                    "package not found in Cargo metadata: {}",
                    manifest_path.display()
                )
            })?;

        let enabled_features = selected_enabled_features(&package.features, selected_features);
        let default_features = package_default_features(&package.features);
        let binary = select_binary(&package, &enabled_features, selected_bin)?;
        let binary_name = binary.name.clone();
        let binary_source = binary.src_path.clone();
        let mut binary_required_features = binary.required_features.clone();
        binary_required_features.sort_unstable();
        let mut default_features = default_features.into_iter().collect::<Vec<_>>();
        default_features.sort_unstable();

        Ok(Self {
            package_name: package.name,
            version: package.version,
            description: package.description,
            homepage: package.homepage,
            repository: package.repository,
            documentation: package.documentation,
            license: package.license,
            authors: package.authors,
            binary_name,
            binary_source,
            binary_required_features,
            default_run: package.default_run,
            default_features,
            workspace_root: metadata.workspace_root,
            target_directory: metadata.target_directory,
        })
    }
}

fn select_binary<'a>(
    package: &'a Package,
    enabled_features: &HashSet<String>,
    selected_bin: Option<&str>,
) -> Result<&'a Target> {
    if let Some(name) = selected_bin {
        let bins: Vec<&Target> = package
            .targets
            .iter()
            .filter(|target| is_bin(target))
            .collect();
        let target = bins
            .iter()
            .copied()
            .find(|target| target.name == name)
            .with_context(|| {
                if bins.is_empty() {
                    format!(
                        "build.bin names unknown binary '{name}'. No binary targets found in Cargo.toml"
                    )
                } else {
                    let mut names = bins
                        .iter()
                        .map(|target| target.name.as_str())
                        .collect::<Vec<_>>();
                    names.sort_unstable();
                    format!(
                        "build.bin names unknown binary '{name}'. Available binary targets: {}",
                        names.join(", ")
                    )
                }
            })?;
        let mut missing = target
            .required_features
            .iter()
            .map(String::as_str)
            .filter(|feature| !enabled_features.contains(*feature))
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            missing.sort_unstable();
            bail!(
                "build.bin '{}' requires features not enabled by selected features: {}",
                name,
                missing.join(", ")
            );
        }
        return Ok(target);
    }

    let binaries: Vec<&Target> = package
        .targets
        .iter()
        .filter(|target| is_bin(target) && is_buildable(target, enabled_features))
        .collect();

    if let Some(default) = package.default_run.as_deref() {
        return binaries
            .into_iter()
            .find(|target| target.name == default)
            .with_context(|| format!("package.default-run names unavailable binary '{default}'"));
    }

    match binaries.as_slice() {
        [] => bail!("no buildable binary target found in Cargo.toml"),
        [target] => Ok(*target),
        targets => {
            let mut names = targets
                .iter()
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>();
            names.sort_unstable();
            bail!(
                "multiple buildable binary targets found; set [build] bin in breadbox.toml or package.default-run in Cargo.toml to choose one: {}",
                names.join(", ")
            );
        }
    }
}

fn package_default_features(package_features: &HashMap<String, Vec<String>>) -> HashSet<String> {
    if package_features.contains_key("default") {
        expand_enabled_features(package_features, &["default".to_string()])
    } else {
        HashSet::new()
    }
}

fn selected_enabled_features(
    package_features: &HashMap<String, Vec<String>>,
    selected: &ResolvedCargoFeatures,
) -> HashSet<String> {
    if selected.all_features {
        return expand_enabled_features(
            package_features,
            &package_features.keys().cloned().collect::<Vec<_>>(),
        );
    }

    let mut roots = Vec::new();
    if !selected.no_default_features && package_features.contains_key("default") {
        roots.push("default".to_string());
    }
    roots.extend(selected.features.iter().cloned());
    expand_enabled_features(package_features, &roots)
}

fn expand_enabled_features(
    features: &HashMap<String, Vec<String>>,
    roots: &[String],
) -> HashSet<String> {
    let mut enabled = HashSet::new();
    let mut pending = roots.to_vec();

    while let Some(feature) = pending.pop() {
        if !enabled.insert(feature.clone()) {
            continue;
        }

        if let Some(requirements) = features.get(&feature) {
            for requirement in requirements {
                if requirement.contains(':') {
                    continue;
                }
                match requirement.split_once('/') {
                    Some((dependency, _)) if !dependency.ends_with('?') => {
                        enabled.insert(requirement.clone());
                        if features.contains_key(dependency) {
                            pending.push(dependency.to_string());
                        }
                    }
                    Some(_) => {}
                    None => pending.push(requirement.clone()),
                }
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, required_features: &[&str]) -> Target {
        Target {
            name: name.into(),
            kind: vec!["bin".into()],
            required_features: required_features
                .iter()
                .map(|feature| feature.to_string())
                .collect(),
            src_path: PathBuf::from(name),
        }
    }

    fn package(
        features: &[(&str, &[&str])],
        default_run: Option<&str>,
        targets: Vec<Target>,
    ) -> Package {
        let mut map = features
            .iter()
            .map(|(name, requirements)| {
                (
                    (*name).to_string(),
                    requirements.iter().map(|req| (*req).to_string()).collect(),
                )
            })
            .collect::<HashMap<_, _>>();
        if !map.contains_key("dep") {
            map.insert("dep".into(), vec!["dep:dep".into()]);
        }
        Package {
            name: "demo".into(),
            version: "0.1.0".into(),
            description: None,
            homepage: None,
            repository: None,
            documentation: None,
            license: None,
            authors: Vec::new(),
            manifest_path: PathBuf::new(),
            default_run: default_run.map(str::to_string),
            features: map,
            targets,
        }
    }

    #[test]
    fn explicit_bin_overrides_default_run_and_reports_unknown_names() {
        let manifest = package(
            &[],
            Some("gui"),
            vec![target("gui", &[]), target("cli", &[])],
        );
        let enabled =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());

        assert_eq!(
            select_binary(&manifest, &enabled, Some("cli"))
                .unwrap()
                .name,
            "cli"
        );
        assert_eq!(
            select_binary(&manifest, &enabled, None).unwrap().name,
            "gui"
        );
        let error = select_binary(&manifest, &enabled, Some("missing"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("cli, gui"));

        let manifest = package(
            &[("default", &["dep/feat"])],
            Some("gui"),
            vec![target("gui", &["dep"])],
        );
        let enabled =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());
        assert_eq!(
            select_binary(&manifest, &enabled, None).unwrap().name,
            "gui"
        );
    }

    #[test]
    fn feature_gated_binary_selection_tracks_selected_features() {
        let manifest = package(
            &[("default", &["gui"]), ("gui", &[])],
            None,
            vec![target("demo", &["gui"])],
        );

        let with_default =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());
        assert_eq!(
            select_binary(&manifest, &with_default, None).unwrap().name,
            "demo"
        );

        let without_default = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                no_default_features: true,
                ..Default::default()
            },
        );
        assert!(select_binary(&manifest, &without_default, None).is_err());

        let with_gui = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                no_default_features: true,
                features: vec!["gui".to_string()],
                ..Default::default()
            },
        );
        assert_eq!(
            select_binary(&manifest, &with_gui, None).unwrap().name,
            "demo"
        );

        let all = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                all_features: true,
                ..Default::default()
            },
        );
        assert_eq!(select_binary(&manifest, &all, None).unwrap().name, "demo");
    }

    #[test]
    fn explicit_bin_requires_selected_features() {
        let manifest = package(
            &[("default", &[]), ("gui", &[])],
            None,
            vec![target("cli", &[]), target("demo", &["gui"])],
        );
        let enabled =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());
        let error = select_binary(&manifest, &enabled, Some("demo"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("requires features not enabled"));

        let with_gui = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                features: vec!["gui".to_string()],
                ..Default::default()
            },
        );
        assert_eq!(
            select_binary(&manifest, &with_gui, Some("demo"))
                .unwrap()
                .name,
            "demo"
        );
    }

    #[test]
    fn missing_default_feature_is_not_reported_as_enabled() {
        let manifest = package(&[], None, vec![target("demo", &[])]);
        assert!(!manifest.features.contains_key("default"));

        let enabled =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());
        assert!(enabled.is_empty());

        let default_features = package_default_features(&manifest.features);
        assert!(default_features.is_empty());
        assert_eq!(
            select_binary(&manifest, &enabled, None).unwrap().name,
            "demo"
        );
    }

    #[test]
    fn dep_feature_requirements_are_propagated() {
        let manifest = package(
            &[
                ("default", &["serde/derive"]),
                ("serde", &["dep:serde"]),
                ("weak", &["serde?/derive"]),
            ],
            None,
            vec![target("demo", &["serde/derive"])],
        );

        let with_default =
            selected_enabled_features(&manifest.features, &ResolvedCargoFeatures::default());
        assert!(with_default.contains("serde/derive"));
        assert_eq!(
            select_binary(&manifest, &with_default, None).unwrap().name,
            "demo"
        );

        let without_default = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                no_default_features: true,
                ..Default::default()
            },
        );
        assert!(select_binary(&manifest, &without_default, None).is_err());

        let with_weak_only = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                no_default_features: true,
                features: vec!["weak".to_string()],
                ..Default::default()
            },
        );
        assert!(!with_weak_only.contains("serde/derive"));
        assert!(select_binary(&manifest, &with_weak_only, None).is_err());

        let all = selected_enabled_features(
            &manifest.features,
            &ResolvedCargoFeatures {
                all_features: true,
                ..Default::default()
            },
        );
        assert!(all.contains("serde/derive"));
        assert_eq!(select_binary(&manifest, &all, None).unwrap().name, "demo");
    }
}
