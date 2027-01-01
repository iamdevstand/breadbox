use std::path::PathBuf;

use crate::arch::Arch;
use crate::build_config::{BuildConfig, ResolvedCargoFeatures};
use crate::cargo_manifest::CargoManifest;
use crate::clippy_gate::ClippyMode;
use crate::config::BreadboxConfig;
use crate::install::ResolvedInstall;
use crate::linux::staging::StagedPaths;
use crate::project::{ProjectSnapshot, ResolvedPaths};
use crate::test_gate::TestMode;

pub(crate) fn manifest() -> CargoManifest {
    CargoManifest {
        package_name: "demo".to_string(),
        version: "1.2.3".to_string(),
        description: Some("Demo app".to_string()),
        homepage: Some("https://example.com".to_string()),
        repository: Some("https://example.com/demo".to_string()),
        documentation: Some("https://docs.example.com/demo".to_string()),
        license: Some("MIT".to_string()),
        authors: vec!["Alice".to_string(), "Bob".to_string()],
        binary_name: "demo".to_string(),
        binary_source: PathBuf::from("/project/src/main.rs"),
        binary_required_features: vec!["feat-b".to_string(), "feat-a".to_string()],
        default_run: Some("demo".to_string()),
        default_features: vec!["default".to_string(), "gui".to_string()],
        workspace_root: PathBuf::from("/project"),
        target_directory: PathBuf::from("/project/target"),
    }
}

pub(crate) fn resolved_paths() -> ResolvedPaths {
    ResolvedPaths {
        project_root: PathBuf::from("/project"),
        manifest_path: PathBuf::from("/project/Cargo.toml"),
        config_path: PathBuf::from("/project/breadbox.toml"),
    }
}

pub(crate) fn snapshot() -> ProjectSnapshot {
    ProjectSnapshot {
        paths: resolved_paths(),
        manifest: manifest(),
        arch: Arch::X86_64,
        out_dir: PathBuf::from("/project/dist"),
        profile: "release".to_string(),
        binary_path: PathBuf::from("/project/target/release/demo"),
    }
}

pub(crate) fn breadbox() -> BreadboxConfig {
    parse_breadbox(None)
}

pub(crate) fn breadbox_with_epoch(epoch: u32) -> BreadboxConfig {
    parse_breadbox(Some(epoch))
}

pub(crate) fn build_config() -> BuildConfig {
    build_config_with(breadbox())
}

pub(crate) fn staged_paths() -> StagedPaths {
    StagedPaths {
        binary: PathBuf::from("/stage/usr/bin/demo"),
        desktop: PathBuf::from("/stage/usr/share/applications/com.example.demo.desktop"),
        files: Vec::new(),
    }
}

fn build_config_with(breadbox: BreadboxConfig) -> BuildConfig {
    let snapshot = snapshot();
    BuildConfig {
        project_root: snapshot.paths.project_root,
        manifest_path: snapshot.paths.manifest_path,
        out_dir: snapshot.out_dir,
        target_dir: snapshot.manifest.target_directory.clone(),
        manifest: snapshot.manifest,
        breadbox,
        binary_path: snapshot.binary_path,
        resolved: ResolvedInstall::default(),
        formats: Vec::new(),
        arch: snapshot.arch,
        profile: snapshot.profile,
        locked: true,
        keep_temp: false,
        test_mode: TestMode::default(),
        clippy_mode: ClippyMode::default(),
        cargo_features: ResolvedCargoFeatures::default(),
    }
}

fn parse_breadbox(epoch: Option<u32>) -> BreadboxConfig {
    let epoch = epoch
        .map(|epoch| format!("epoch = {epoch}\n"))
        .unwrap_or_default();
    toml::from_str(&format!(
        r#"
app-name = "Demo"
description-short = "Demo app"
description-long = "A demo application."
homepage = "https://example.com"
license-name = "MIT"
publisher = "Alice <alice@example.com>"

[linux]
identifier = "com.example.demo"
{epoch}"#
    ))
    .expect("valid breadbox test fixture")
}
