use anyhow::{Result, bail};
use clap::Args as ClapArgs;

use super::{FormatArgs, PathArgs};
use crate::{
    dependencies,
    formats::required_dependencies,
    output,
    project::{ProjectSnapshot, ResolvedPaths},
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
        let resolved_paths = ResolvedPaths::resolve(&self.paths)?;
        let selected_formats = self.selection.resolve()?;

        if !dependencies::CARGO.is_available(&resolved_paths.project_root) {
            bail!(
                "cargo is required to load the breadbox config: {}",
                dependencies::CARGO_MESSAGE
            );
        }
        let snapshot = ProjectSnapshot::resolve_with_paths(resolved_paths, "release", None)?;
        let config = snapshot.breadbox_config()?;

        config.formats.ensure_allowed(&selected_formats)?;
        let required = required_dependencies(&selected_formats, &config.formats);
        let missing = dependencies::missing(&snapshot.paths.project_root, &required);
        output::dependency_header();
        let mut seen = Vec::new();
        for dependency in &required {
            let label = dependency.label();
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
