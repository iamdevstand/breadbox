use anyhow::{Result, bail};
use clap::Args as ClapArgs;

use super::{FormatArgs, PathArgs};
use crate::{
    config::{ConfigDocument, FormatsInterpolation},
    dependencies,
    formats::{self, FormatsConfig, required_dependencies},
    output,
    project::{ConfigPaths, ProjectSnapshot},
};

#[derive(ClapArgs, Debug)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub selection: FormatArgs,
}

impl DoctorArgs {
    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        let config_paths = ConfigPaths::resolve(paths)?;
        let project_root = &config_paths.project_root;
        let selected_formats = formats::resolve_selected(&self.selection.formats)?;
        let mut document = ConfigDocument::load(config_paths.config_path.as_deref())?;

        let format_configs = match document.as_mut() {
            None => FormatsConfig::default(),
            Some(document) => match document.formats_interpolation()? {
                FormatsInterpolation::None | FormatsInterpolation::ConfigOnly => {
                    document.interpolate_formats_config_only()?;
                    document.formats()?
                }
                FormatsInterpolation::Snapshot => {
                    if !dependencies::CARGO.is_available(project_root) {
                        bail!("cargo is required to interpolate [formats] in the breadbox config");
                    }
                    let snapshot = ProjectSnapshot::resolve(paths, "release", None)?;
                    document.interpolate(&snapshot)?;
                    document.formats()?
                }
            },
        };

        let required = required_dependencies(&selected_formats, &format_configs);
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
