use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::output;

#[derive(Debug, Clone)]
pub struct BuildConfig {
    pub project_root: PathBuf,
    pub manifest_path: PathBuf,
    pub out_dir: PathBuf,
    pub manifest: CargoManifest,
    pub breadbox: BreadboxConfig,
    pub formats: Vec<Format>,
    pub arch: Arch,
    pub profile: String,
    pub locked: bool,
    pub keep_temp: bool,
}

impl BuildConfig {
    pub fn resolve(
        paths: &PathArgs,
        formats: &[Format],
        out_dir: Option<&Path>,
        profile: String,
        locked: bool,
        keep_temp: bool,
    ) -> Result<Self> {
        let resolved = ResolvedPaths::resolve(paths)?;
        let out_dir = resolve_out_dir(&resolved.project_root, out_dir);

        let formats = if formats.is_empty() {
            crate::formats::enabled_formats()
        } else {
            deduplicate(formats)
        };
        if formats.is_empty() {
            bail!("this breadbox binary was compiled without formats");
        }

        let manifest = CargoManifest::load(&resolved.manifest_path)?;
        let breadbox = BreadboxConfig::load(resolved.config_path.as_deref())?;

        Ok(Self {
            project_root: resolved.project_root,
            manifest_path: resolved.manifest_path,
            out_dir,
            manifest,
            breadbox,
            formats,
            arch: Arch::detect()?,
            profile,
            locked,
            keep_temp,
        })
    }

    pub fn app_name(&self) -> &str {
        self.breadbox.app_name(&self.manifest.package_name)
    }

    pub fn target_dir(&self) -> PathBuf {
        resolve_target_dir(&self.project_root)
    }

    pub fn binary_path(&self) -> PathBuf {
        resolve_binary_path(
            &self.target_dir(),
            &self.profile,
            &self.manifest.binary_name,
        )
    }

    pub fn print_summary(&self) {
        output::config_summary(
            self.app_name(),
            &self
                .formats
                .iter()
                .map(|format| format.name())
                .collect::<Vec<_>>()
                .join(" "),
            &self.project_root,
            &self.manifest.version,
        );
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedPaths {
    pub(crate) project_root: PathBuf,
    pub(crate) manifest_path: PathBuf,
    pub(crate) config_path: Option<PathBuf>,
}

impl ResolvedPaths {
    pub(crate) fn resolve(paths: &PathArgs) -> Result<Self> {
        let project_root = paths
            .project_root
            .clone()
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()))
            .canonicalize()
            .with_context(|| "cannot resolve project root")?;

        let manifest_path = match paths.manifest_path.clone() {
            Some(path) if path.is_absolute() => path,
            Some(path) => project_root.join(path),
            None => project_root.join("Cargo.toml"),
        }
        .canonicalize()
        .with_context(|| "cannot resolve consumer manifest")?;

        let config_path = match paths.config_path.clone() {
            Some(path) => {
                let resolved = if path.is_absolute() {
                    path
                } else {
                    project_root.join(path)
                };
                Some(
                    resolved
                        .canonicalize()
                        .with_context(|| "cannot resolve breadbox config")?,
                )
            }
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

pub(crate) fn resolve_out_dir(project_root: &Path, out_dir: Option<&Path>) -> PathBuf {
    match out_dir {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => project_root.join(path),
        None => project_root.join("dist"),
    }
}

pub(crate) fn resolve_target_dir(project_root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(value) => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                project_root.join(path)
            }
        }
        None => project_root.join("target"),
    }
}

pub(crate) fn resolve_binary_path(target_dir: &Path, profile: &str, binary_name: &str) -> PathBuf {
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

fn deduplicate(formats: &[Format]) -> Vec<Format> {
    let mut unique = Vec::new();
    for format in formats {
        if !unique.contains(format) {
            unique.push(*format);
        }
    }
    unique
}
