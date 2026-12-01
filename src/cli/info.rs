use std::path::Path;

use anyhow::Result;
use clap::Args as ClapArgs;

use crate::{
    cli::PathArgs,
    dependencies, output,
    project::{ProjectSnapshot, resolve_project_root},
};

#[derive(ClapArgs, Debug)]
pub struct InfoArgs {
    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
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
    let project_root = resolve_project_root(paths)?;
    dependencies::require(&project_root, &[dependencies::CARGO])?;
    let snapshot = ProjectSnapshot::resolve(paths, profile, None)?;
    let config = snapshot.breadbox_config()?;

    output::info_header();
    output::field("app", config.app_name(&snapshot.manifest.package_name));
    output::field("package", &snapshot.manifest.package_name);
    output::field("version", &snapshot.manifest.version);
    output::field("bin", &snapshot.manifest.binary_name);
    output::field("source", snapshot.manifest.binary_source.display());
    output::field(
        "run",
        display_option(snapshot.manifest.default_run.as_deref()),
    );
    output::field(
        "features",
        display_list(&snapshot.manifest.default_features),
    );
    output::field(
        "requires",
        display_list(&snapshot.manifest.binary_required_features),
    );
    output::field("arch", snapshot.arch.as_str());
    output::field("profile", profile);
    output::field(
        "formats",
        format!("host-supported: {}", display_host_formats()),
    );
    output::field("root", snapshot.paths.project_root.display());
    output::field("manifest", snapshot.paths.manifest_path.display());
    output::field(
        "config",
        display_path(snapshot.paths.config_path.as_deref()),
    );
    output::field("workspace", snapshot.manifest.workspace_root.display());
    output::field("out", snapshot.out_dir.display());
    output::field("target", snapshot.manifest.target_directory.display());
    output::field("exe", snapshot.binary_path().display());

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

fn display_host_formats() -> String {
    let mut names = crate::formats::host_supported_formats()
        .iter()
        .map(|format| format.name())
        .collect::<Vec<_>>();
    names.sort_unstable();
    display_list(&names)
}
