use std::path::Path;

use anyhow::Result;
use clap::Args as ClapArgs;

use crate::{
    arch::Arch,
    build_config::{ResolvedPaths, resolve_binary_path, resolve_out_dir, resolve_target_dir},
    cargo_manifest::CargoManifest,
    cli::PathArgs,
    config::BreadboxConfig,
    output,
};

#[derive(ClapArgs, Debug)]
pub struct InfoArgs {
    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        help = "Cargo profile used for the binary path"
    )]
    pub profile: String,
}

impl InfoArgs {
    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        run(paths, &self.profile)
    }
}

fn run(paths: &PathArgs, profile: &str) -> Result<()> {
    let paths = ResolvedPaths::resolve(paths)?;
    let manifest = CargoManifest::load(&paths.manifest_path)?;
    let config = BreadboxConfig::load(paths.config_path.as_deref())?;
    let arch = Arch::detect()?;

    let out_dir = resolve_out_dir(&paths.project_root, None);
    let target_dir = resolve_target_dir(&paths.project_root);
    let binary_path = resolve_binary_path(&target_dir, profile, &manifest.binary_name);

    output::info_header();
    output::field("app", config.app_name(&manifest.package_name));
    output::field("package", &manifest.package_name);
    output::field("version", &manifest.version);
    output::field("bin", &manifest.binary_name);
    output::field("source", manifest.binary_source.display());
    output::field("run", display_option(manifest.default_run.as_deref()));
    output::field("features", display_list(&manifest.default_features));
    output::field("requires", display_list(&manifest.binary_required_features));
    output::field("arch", arch.as_str());
    output::field("profile", profile);
    output::field("formats", display_formats());
    output::field("root", paths.project_root.display());
    output::field("manifest", paths.manifest_path.display());
    output::field("config", display_path(paths.config_path.as_deref()));
    output::field("workspace", manifest.workspace_root.display());
    output::field("out", out_dir.display());
    output::field("target", target_dir.display());
    output::field("ctarget", manifest.cargo_target_directory.display());
    output::field("exe", binary_path.display());

    Ok(())
}

fn display_path(path: Option<&Path>) -> String {
    path.map(|path| path.display().to_string())
        .unwrap_or_else(|| "<none>".to_string())
}

fn display_option(value: Option<&str>) -> String {
    value.unwrap_or("<none>").to_string()
}

fn display_list<T: AsRef<str>>(values: &[T]) -> String {
    if values.is_empty() {
        "<none>".to_string()
    } else {
        values
            .iter()
            .map(|value| value.as_ref())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn display_formats() -> String {
    let mut names = crate::formats::enabled_formats()
        .iter()
        .map(|format| format.name())
        .collect::<Vec<_>>();
    names.sort_unstable();
    display_list(&names)
}
