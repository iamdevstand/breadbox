use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::arch::Arch;
use crate::cargo_manifest::CargoManifest;
use crate::cli::PathArgs;
use crate::config::BreadboxConfig;
use crate::dependencies;
use crate::formats::Format;
use crate::install::ResolvedInstall;
use crate::output;
use crate::project::{ProjectSnapshot, ResolvedPaths};
use crate::test_gate::TestMode;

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
}

impl BuildConfig {
    pub fn resolve(
        paths: &PathArgs,
        formats: &[Format],
        out_dir: Option<&Path>,
        profile: String,
        locked: bool,
        keep_temp: bool,
        test_mode: Option<TestMode>,
    ) -> Result<Self> {
        let resolved_paths = ResolvedPaths::resolve(paths)?;
        let formats = crate::formats::resolve_selected(formats)?;

        dependencies::require(&resolved_paths.project_root, &[dependencies::CARGO])?;
        let snapshot = ProjectSnapshot::resolve(paths, &profile, out_dir)?;
        crate::formats::validate_manifest(&snapshot.manifest, &formats)?;
        let breadbox = snapshot.breadbox_config()?;
        let test_mode = test_mode.unwrap_or_else(|| {
            breadbox
                .tests
                .as_ref()
                .map(|tests| tests.mode)
                .unwrap_or(TestMode::Off)
        });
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
        })
    }

    pub fn app_name(&self) -> &str {
        self.breadbox.app_name(&self.manifest.package_name)
    }

    pub fn tests_enabled(&self) -> bool {
        self.test_mode.enabled()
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
