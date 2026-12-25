use std::path::Path;

use anyhow::Result;
use clap::Args as ClapArgs;

use crate::{
    cli::{OutputArgs, PathArgs},
    output,
    project::ProjectSnapshot,
};

const INFO_LABEL_WIDTH: usize = 17;

#[derive(ClapArgs, Debug)]
pub struct InfoArgs {
    #[command(flatten)]
    pub paths: PathArgs,

    #[command(flatten)]
    pub output: OutputArgs,
}

impl InfoArgs {
    pub(super) fn run(&self) -> Result<()> {
        run(
            &self.paths,
            &self.output.profile,
            self.output.out_dir.as_deref(),
        )
    }
}

fn run(paths: &PathArgs, profile: &str, out_dir: Option<&Path>) -> Result<()> {
    let snapshot = ProjectSnapshot::load(paths, profile, out_dir)?;
    let config = snapshot.breadbox_config()?;

    output::info_header();

    output::section("App");
    let app_name = config.app_name(&snapshot.manifest.package_name);
    info_field("name", app_name);
    if app_name != snapshot.manifest.package_name {
        info_field("package", &snapshot.manifest.package_name);
    }
    info_field("version", &snapshot.manifest.version);

    output::section("Binary");
    info_field("binary", &snapshot.manifest.binary_name);
    info_field("source", snapshot.manifest.binary_source.display());
    info_field(
        "default run",
        display_option(snapshot.manifest.default_run.as_deref()),
    );
    info_field(
        "default features",
        display_list(&snapshot.manifest.default_features),
    );
    info_field(
        "required features",
        display_list(&snapshot.manifest.binary_required_features),
    );

    output::section("Host");
    info_field("formats", display_list(&host_format_names()));

    output::section("Build");
    info_field("profile", &snapshot.profile);
    info_field("tests", config.tests.mode);
    info_field("clippy", config.clippy.mode);
    info_field("output dir", snapshot.out_dir.display());
    info_field("binary path", snapshot.binary_path().display());

    output::section("Paths");
    info_field("project root", snapshot.paths.project_root.display());
    info_field("manifest", snapshot.paths.manifest_path.display());
    info_field(
        "config",
        display_path(snapshot.paths.config_path.as_deref()),
    );

    Ok(())
}

fn info_field(label: &str, value: impl std::fmt::Display) {
    output::field_width(label, value, INFO_LABEL_WIDTH);
}

fn display_path(path: Option<&Path>) -> String {
    path.map(|path| path.display().to_string())
        .unwrap_or_else(|| "<none>".to_string())
}

fn display_option(value: Option<&str>) -> String {
    value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("<none>")
        .to_string()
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

fn host_format_names() -> Vec<String> {
    let mut names = crate::formats::host_supported_formats()
        .iter()
        .map(|format| format.name.to_string())
        .collect::<Vec<_>>();
    names.sort_unstable();
    names
}
