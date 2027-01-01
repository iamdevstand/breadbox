//! Project path and metadata resolution.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::config::{BreadboxConfig, ConfigDocument};
use crate::dependencies;
use crate::platform::EXE_SUFFIX;

/// Canonicalized project, manifest and config paths.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedPaths {
    pub(crate) project_root: PathBuf,
    pub(crate) manifest_path: PathBuf,
    pub(crate) config_path: PathBuf,
}

/// Canonicalizes the project root (or current directory when unset).
pub(crate) fn resolve_project_root(project_root: Option<&Path>) -> Result<PathBuf> {
    let root = project_root
        .map(Path::to_path_buf)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    canonicalize_path(&root)
        .with_context(|| format!("cannot resolve project root: {}", root.display()))
}

/// Resolves `path` relative to `root` when it is not absolute.
pub(crate) fn resolve_path(root: &Path, path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

fn resolve_config_path(project_root: &Path, config_path: Option<&Path>) -> Result<PathBuf> {
    let path = resolve_path(
        project_root,
        config_path.unwrap_or(Path::new("breadbox.toml")),
    );
    if !path.is_file() {
        let hint = if config_path.is_some() {
            "check the path passed to --config"
        } else {
            "run `breadbox init` to create one (or pass --config <PATH>)"
        };
        bail!("breadbox config not found: {}; {hint}", path.display());
    }
    canonicalize_path(&path)
        .with_context(|| format!("cannot resolve breadbox config: {}", path.display()))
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
    /// Resolves and canonicalizes manifest/config paths from CLI path args.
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

/// Loaded project metadata needed by config interpolation and build resolution.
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
    /// Resolves paths and metadata and checks that Cargo is available.
    pub(crate) fn load(paths: &PathArgs) -> Result<Self> {
        let paths = ResolvedPaths::resolve(paths)?;
        Self::load_with_paths(paths)
    }

    /// Like [`Self::load`], but uses already-resolved paths.
    pub(crate) fn load_with_paths(paths: ResolvedPaths) -> Result<Self> {
        dependencies::require(&paths.project_root, &[dependencies::CARGO])?;
        Self::resolve_with_paths(paths)
    }

    /// Resolves `[build]` settings, then manifest/arch/output/binary-path metadata.
    pub(crate) fn resolve_with_paths(paths: ResolvedPaths) -> Result<Self> {
        let document = ConfigDocument::load(&paths.config_path)?;
        let settings = document.build_settings()?.resolve()?;
        let manifest = CargoManifest::load(
            &paths.manifest_path,
            settings.bin.as_deref(),
            &settings.cargo_features,
        )?;
        let arch = Arch::detect()?;
        let out_dir = resolve_path(&paths.project_root, &settings.out_dir);
        let binary_path = resolve_binary_path(
            &manifest.target_directory,
            &settings.profile,
            &manifest.binary_name,
        );
        Ok(Self {
            paths,
            manifest,
            arch,
            out_dir,
            profile: settings.profile,
            binary_path,
        })
    }

    /// Loads the resolved config file using this snapshot for interpolation.
    pub(crate) fn breadbox_config(&self) -> Result<BreadboxConfig> {
        let mut document = ConfigDocument::load(&self.paths.config_path)?;
        BreadboxConfig::load(&mut document, self)
    }

    /// Path to the built application binary for the resolved profile.
    pub(crate) fn binary_path(&self) -> &Path {
        &self.binary_path
    }
}

fn resolve_binary_path(target_dir: &Path, profile: &str, binary_name: &str) -> PathBuf {
    let name = format!("{binary_name}{EXE_SUFFIX}");
    let profile = match profile {
        "dev" | "test" | "debug" => "debug",
        "release" | "bench" => "release",
        other => other,
    };
    target_dir.join(profile).join(name)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn missing_default_config_errors_with_init_hint() {
        let root = tempdir().unwrap();

        let error = resolve_config_path(root.path(), None)
            .unwrap_err()
            .to_string();

        assert!(error.contains("breadbox config not found"));
        assert!(error.contains("breadbox init"));
    }

    #[test]
    fn missing_explicit_config_errors_with_config_hint() {
        let root = tempdir().unwrap();

        let error = resolve_config_path(root.path(), Some(Path::new("custom.toml")))
            .unwrap_err()
            .to_string();

        assert!(error.contains("breadbox config not found"));
        assert!(error.contains("check the path passed to --config"));
        assert!(!error.contains("breadbox init"));
    }

    #[test]
    fn existing_config_resolves_canonically() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("breadbox.toml"), "").unwrap();

        let default = resolve_config_path(root.path(), None).unwrap();
        let explicit = resolve_config_path(root.path(), Some(Path::new("breadbox.toml"))).unwrap();

        assert_eq!(
            default,
            canonicalize_path(&root.path().join("breadbox.toml")).unwrap()
        );
        assert_eq!(explicit, default);
    }
}
