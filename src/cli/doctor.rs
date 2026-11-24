use anyhow::{Result, bail};
use clap::Args as ClapArgs;

use super::{FormatArgs, PathArgs};
use crate::{
    dependencies,
    formats::{self, required_dependencies},
    output,
    project::resolve_project_root,
};

#[derive(ClapArgs, Debug)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub selection: FormatArgs,
}

impl DoctorArgs {
    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        let project_root = resolve_project_root(paths)?;
        let selected_formats = formats::resolve_selected(&self.selection.formats)?;
        let required = required_dependencies(&selected_formats);
        let missing = dependencies::missing(&project_root, &required);
        output::dependency_header();
        let mut seen = Vec::new();
        for dependency in &required {
            let label = dependency.label(&project_root);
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
