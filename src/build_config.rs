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

        let out_dir = match out_dir {
            Some(path) if path.is_absolute() => path.to_path_buf(),
            Some(path) => project_root.join(path),
            None => project_root.join("dist"),
        };

        let formats = if formats.is_empty() {
            crate::formats::enabled_formats()
        } else {
            deduplicate(formats)
        };
        if formats.is_empty() {
            bail!("this breadbox binary was compiled without formats");
        }

        let manifest = CargoManifest::load(&manifest_path)?;
        let breadbox = BreadboxConfig::load(config_path.as_deref())?;

        Ok(Self {
            project_root,
            manifest_path,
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
        match std::env::var_os("CARGO_TARGET_DIR") {
            Some(value) => {
                let path = PathBuf::from(value);
                if path.is_absolute() {
                    path
                } else {
                    self.project_root.join(path)
                }
            }
            None => self.project_root.join("target"),
        }
    }

    pub fn binary_path(&self) -> PathBuf {
        let name = if cfg!(windows) {
            format!("{}.exe", self.manifest.binary_name)
        } else {
            self.manifest.binary_name.clone()
        };
        let profile = match self.profile.as_str() {
            "dev" | "test" | "debug" => "debug",
            "release" | "bench" => "release",
            other => other,
        };
        self.target_dir().join(profile).join(name)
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

fn deduplicate(formats: &[Format]) -> Vec<Format> {
    let mut unique = Vec::new();
    for format in formats {
        if !unique.contains(format) {
            unique.push(*format);
        }
    }
    unique
}
