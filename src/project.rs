use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::config::BreadboxConfig;
use crate::dependencies;

#[derive(Debug, Clone)]
pub(crate) struct ResolvedPaths {
    pub(crate) project_root: PathBuf,
    pub(crate) manifest_path: PathBuf,
    pub(crate) config_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub(crate) struct ConfigPaths {
    pub(crate) project_root: PathBuf,
    pub(crate) config_path: Option<PathBuf>,
}

impl ConfigPaths {
    pub(crate) fn resolve(paths: &PathArgs) -> Result<Self> {
        let project_root = resolve_project_root(paths.project_root())?;
        let config_path = resolve_config_path(&project_root, paths.config_path())?;
        Ok(Self {
            project_root,
            config_path,
        })
    }
}

pub(crate) fn resolve_project_root(project_root: Option<&Path>) -> Result<PathBuf> {
    let root = project_root
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    canonicalize_path(&root)
        .with_context(|| format!("cannot resolve project root: {}", root.display()))
}

pub(crate) fn resolve_path(root: &Path, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn resolve_config_path(project_root: &Path, config_path: Option<&Path>) -> Result<Option<PathBuf>> {
    match config_path {
        Some(path) => Ok(Some(
            canonicalize_path(&resolve_path(project_root, path))
                .with_context(|| format!("cannot resolve breadbox config: {}", path.display()))?,
        )),
        None => {
            let default = project_root.join("breadbox.toml");
            if default.is_file() {
                Ok(Some(
                    canonicalize_path(&default)
                        .with_context(|| "cannot resolve breadbox config")?,
                ))
            } else {
                Ok(None)
            }
        }
    }
}

fn canonicalize_path(path: &Path) -> Result<PathBuf> {
    Ok(strip_windows_verbatim_prefix(path.canonicalize()?))
}

#[cfg(windows)]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let mut components = path.components();
    let Some(std::path::Component::Prefix(prefix)) = components.next() else {
        return path;
    };

    let prefix_text = prefix.as_os_str().to_string_lossy();
    let mut stripped = PathBuf::new();
    if let Some(rest) = prefix_text.strip_prefix(r"\\?\UNC\") {
        stripped.push(format!(r"\\{rest}"));
    } else if let Some(rest) = prefix_text.strip_prefix(r"\\?\") {
        stripped.push(rest);
    } else {
        stripped.push(prefix.as_os_str());
    }
    for component in components {
        stripped.push(component.as_os_str());
    }
    stripped
}

#[cfg(not(windows))]
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

impl ResolvedPaths {
    pub(crate) fn resolve(paths: &PathArgs) -> Result<Self> {
        let project_root = resolve_project_root(paths.project_root())?;

        let manifest_path = canonicalize_path(&resolve_path(
            &project_root,
            paths.manifest_path().unwrap_or(Path::new("Cargo.toml")),
        ))
        .with_context(|| "cannot resolve Cargo manifest")?;

        let config_path = resolve_config_path(&project_root, paths.config_path())?;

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
    pub(crate) fn load(paths: &PathArgs, profile: &str, out_dir: Option<&Path>) -> Result<Self> {
        let paths = ResolvedPaths::resolve(paths)?;
        Self::load_with_paths(paths, profile, out_dir)
    }

    pub(crate) fn load_with_paths(
        paths: ResolvedPaths,
        profile: &str,
        out_dir: Option<&Path>,
    ) -> Result<Self> {
        dependencies::require(&paths.project_root, &[dependencies::CARGO])?;
        Self::resolve_with_paths(paths, profile, out_dir)
    }

    pub(crate) fn resolve(paths: &PathArgs, profile: &str, out_dir: Option<&Path>) -> Result<Self> {
        let paths = ResolvedPaths::resolve(paths)?;
        Self::resolve_with_paths(paths, profile, out_dir)
    }

    pub(crate) fn resolve_with_paths(
        paths: ResolvedPaths,
        profile: &str,
        out_dir: Option<&Path>,
    ) -> Result<Self> {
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
