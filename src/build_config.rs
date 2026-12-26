//! Fully resolved build inputs.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::clippy_gate::ClippyMode;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::install::ResolvedInstall;
use crate::output;
use crate::project::{ProjectSnapshot, ResolvedPaths};
use crate::test_gate::TestMode;

/// Resolved configuration for one `breadbox build`/doctor-style build run.
///
/// Constructed via [`BuildConfig::resolve`], which loads config/manifest data,
/// validates selected formats and resolves install inputs for the target OS.
#[derive(Debug, Clone)]
pub struct BuildConfig {
    pub project_root: PathBuf,
    pub manifest_path: PathBuf,
    pub out_dir: PathBuf,
    pub target_dir: PathBuf,
    pub manifest: CargoManifest,
    pub breadbox: BreadboxConfig,
    pub binary_path: PathBuf,
    pub resolved: ResolvedInstall,
    pub formats: Vec<Format>,
    pub arch: Arch,
    pub profile: String,
    pub locked: bool,
    pub keep_temp: bool,
    pub test_mode: TestMode,
    pub clippy_mode: ClippyMode,
}

impl BuildConfig {
    /// Resolves and validates a build configuration from CLI arguments.
    ///
    /// This reads Cargo/Breadbox metadata, enforces format allowlists and format
    /// manifest requirements, applies CLI gate overrides and resolves install files.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve(
        paths: &PathArgs,
        formats: &[Format],
        out_dir: Option<&Path>,
        profile: String,
        locked: bool,
        keep_temp: bool,
        test_mode: Option<TestMode>,
        clippy_mode: Option<ClippyMode>,
    ) -> Result<Self> {
        let resolved_paths = ResolvedPaths::resolve(paths)?;
        let formats = formats.to_vec();

        let snapshot = ProjectSnapshot::load_with_paths(resolved_paths.clone(), &profile, out_dir)?;
        let breadbox = snapshot.breadbox_config()?;
        breadbox.formats.ensure_allowed(&formats)?;
        crate::formats::validate_manifest(&snapshot.manifest, &formats)?;
        let test_mode = test_mode.unwrap_or(breadbox.tests.mode);
        let clippy_mode = clippy_mode.unwrap_or(breadbox.clippy.mode);
        let install =
            ResolvedInstall::resolve(&breadbox.install, &formats, &resolved_paths.project_root)?;
        breadbox.validate(&formats, &resolved_paths.project_root)?;

        Ok(Self {
            project_root: resolved_paths.project_root,
            manifest_path: resolved_paths.manifest_path,
            out_dir: snapshot.out_dir,
            target_dir: snapshot.manifest.target_directory.clone(),
            manifest: snapshot.manifest,
            breadbox,
            binary_path: snapshot.binary_path,
            resolved: install,
            formats,
            arch: snapshot.arch,
            profile,
            locked,
            keep_temp,
            test_mode,
            clippy_mode,
        })
    }

    pub fn app_name(&self) -> &str {
        self.breadbox.app_name(&self.manifest.package_name)
    }

    pub fn tests_enabled(&self) -> bool {
        self.test_mode.enabled()
    }

    pub fn clippy_enabled(&self) -> bool {
        self.clippy_mode.enabled()
    }

    pub fn target_dir(&self) -> &Path {
        &self.target_dir
    }

    pub fn binary_path(&self) -> &Path {
        &self.binary_path
    }

    pub fn print_config_summary(&self, mode: output::ConfigSummaryMode) {
        output::config_summary(self, mode);
    }
}
