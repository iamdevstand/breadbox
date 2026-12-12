use anyhow::{Result, bail};
use clap::Args as ClapArgs;

use super::{FormatArgs, PathArgs};
use crate::{
    config::BreadboxConfig,
    dependencies,
    formats::required_dependencies,
    output,
    project::{ConfigPaths, ProjectSnapshot},
};

#[derive(ClapArgs, Debug)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub paths: PathArgs,

    #[command(flatten)]
    pub selection: FormatArgs,
}

impl DoctorArgs {
    pub(super) fn run(&self) -> Result<()> {
        let paths = &self.paths;
        let config_paths = ConfigPaths::resolve(paths)?;
        let project_root = &config_paths.project_root;
        let selected_formats = self.selection.resolve()?;

        let config = if config_paths.config_path.is_some() {
            if !dependencies::CARGO.is_available(project_root) {
                bail!(
                    "cargo is required to load the breadbox config: {}",
                    dependencies::CARGO_MESSAGE
                );
            }
            ProjectSnapshot::resolve(paths, "release", None)?.breadbox_config()?
        } else {
            BreadboxConfig::default()
        };

        config.formats.ensure_allowed(&selected_formats)?;
        let required = required_dependencies(&selected_formats, &config.formats);
        let missing = dependencies::missing(project_root, &required);
        output::dependency_header();
        let mut seen = Vec::new();
        for dependency in &required {
            let label = dependency.label(project_root);
            if seen.contains(&label) {
                continue;
            }
            seen.push(label.clone());

            match missing.iter().find(|item| item.label == label) {
                Some(item) => output::dependency_missing(item),
                None => output::dependency_ok(&label),
            }
        }

        if missing.is_empty() {
            Ok(())
        } else {
            bail!("missing host dependencies")
        }
    }
}
