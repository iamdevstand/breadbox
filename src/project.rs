use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::config::BreadboxConfig;

#[derive(Debug, Clone)]
pub(crate) struct ResolvedPaths {
    pub(crate) project_root: PathBuf,
    pub(crate) manifest_path: PathBuf,
    pub(crate) config_path: Option<PathBuf>,
}

pub(crate) fn resolve_project_root(paths: &PathArgs) -> Result<PathBuf> {
    paths
        .project_root
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()))
        .canonicalize()
        .with_context(|| "cannot resolve project root")
}

pub(crate) fn resolve_path(root: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

impl ResolvedPaths {
    pub(crate) fn resolve(paths: &PathArgs) -> Result<Self> {
        let project_root = resolve_project_root(paths)?;

        let manifest_path = resolve_path(
            &project_root,
            paths
                .manifest_path
                .as_deref()
                .unwrap_or(Path::new("Cargo.toml")),
        )
        .canonicalize()
        .with_context(|| "cannot resolve Cargo manifest")?;

        let config_path = match paths.config_path.as_deref() {
            Some(path) => Some(
                resolve_path(&project_root, path)
                    .canonicalize()
                    .with_context(|| {
                        format!("cannot resolve breadbox config: {}", path.display())
                    })?,
            ),
            None => {
                let default = project_root.join("breadbox.toml");
                if default.is_file() {
                    Some(
                        default
                            .canonicalize()
                            .with_context(|| "cannot resolve breadbox config")?,
                    )
                } else {
                    None
                }
            }
        };

        Ok(Self {
            project_root,
            manifest_path,
            config_path,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ProjectSnapshot {
    pub(crate) paths: ResolvedPaths,
    pub(crate) manifest: CargoManifest,
    pub(crate) arch: Arch,
    pub(crate) out_dir: PathBuf,
    pub(crate) profile: String,
    pub(crate) binary_path: PathBuf,
}

impl ProjectSnapshot {
    pub(crate) fn resolve(paths: &PathArgs, profile: &str, out_dir: Option<&Path>) -> Result<Self> {
        let paths = ResolvedPaths::resolve(paths)?;
        let manifest = CargoManifest::load(&paths.manifest_path)?;
        let arch = Arch::detect()?;
        let out_dir = resolve_out_dir(&paths.project_root, out_dir);
        let binary_path =
            resolve_binary_path(&manifest.target_directory, profile, &manifest.binary_name);
        Ok(Self {
            paths,
            manifest,
            arch,
            out_dir,
            profile: profile.to_string(),
            binary_path,
        })
    }

    pub(crate) fn breadbox_config(&self) -> Result<BreadboxConfig> {
        BreadboxConfig::load(self.paths.config_path.as_deref(), self)
    }

    pub(crate) fn binary_path(&self) -> &Path {
        &self.binary_path
    }
}

fn resolve_out_dir(project_root: &Path, out_dir: Option<&Path>) -> PathBuf {
    resolve_path(project_root, out_dir.unwrap_or(Path::new("dist")))
}

fn resolve_binary_path(target_dir: &Path, profile: &str, binary_name: &str) -> PathBuf {
    let name = if cfg!(windows) {
        format!("{binary_name}.exe")
    } else {
        binary_name.to_string()
    };
    let profile = match profile {
        "dev" | "test" | "debug" => "debug",
        "release" | "bench" => "release",
        other => other,
    };
    target_dir.join(profile).join(name)
}
