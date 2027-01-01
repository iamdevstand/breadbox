use anyhow::Result;
use clap::Args as ClapArgs;

use crate::{cli::PathArgs, output, project::ProjectSnapshot};

const INFO_LABEL_WIDTH: usize = 17;

#[derive(ClapArgs, Debug)]
pub struct InfoArgs {
    #[command(flatten)]
    pub paths: PathArgs,
}

impl InfoArgs {
    pub(super) fn run(&self) -> Result<()> {
        let snapshot = ProjectSnapshot::load(&self.paths)?;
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
        let allowed = config.formats.allowed_formats()?;
        info_field("formats", host_formats_line(allowed.as_deref()));

        output::section("Build");
        info_field("profile", &snapshot.profile);
        info_field("features", config.build.resolve()?.cargo_features.display());
        info_field("tests", config.tests.mode);
        info_field("clippy", config.clippy.mode);
        info_field("output dir", snapshot.out_dir.display());
        info_field("binary path", snapshot.binary_path().display());

        output::section("Paths");
        info_field("project root", snapshot.paths.project_root.display());
        info_field("manifest", snapshot.paths.manifest_path.display());
        info_field("config", snapshot.paths.config_path.display());

        Ok(())
    }
}

fn info_field(label: &str, value: impl std::fmt::Display) {
    output::field_width(label, value, INFO_LABEL_WIDTH);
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

fn host_formats_line(allowed: Option<&[crate::formats::Format]>) -> String {
    let mut names = crate::formats::host_supported_formats()
        .iter()
        .map(|format| {
            let disallowed = allowed.is_some_and(|allowed| !allowed.contains(format));
            if disallowed {
                format!("{} (disallowed)", format.name)
            } else {
                format.name.to_string()
            }
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    if names.is_empty() {
        "<none>".to_string()
    } else {
        names.join(", ")
    }
}
