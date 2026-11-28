use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use clap::Args as ClapArgs;

use super::PathArgs;
use crate::output;
use crate::project::{resolve_path, resolve_project_root};

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[arg(
        long,
        help = "Overwrite existing breadbox.toml with a versioned config"
    )]
    pub force_config: bool,
}

impl InitArgs {
    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        let project_root = resolve_project_root(paths)?;
        let config_path = resolve_path(
            &project_root,
            paths
                .config_path
                .as_deref()
                .unwrap_or(Path::new("breadbox.toml")),
        );

        output::init_header();

        if config_path.exists() && !self.force_config {
            output::field("skipped", config_path.display());
        } else {
            if let Some(parent) = config_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create directory: {}", parent.display()))?;
            }
            fs::write(
                &config_path,
                format!("breadbox-version = \"{}\"\n", env!("CARGO_PKG_VERSION")),
            )
            .with_context(|| format!("cannot write file: {}", config_path.display()))?;
            output::field("created", config_path.display());
        }

        output::field(
            "next",
            format!(
                "fill in required fields in {} before building",
                config_path.display()
            ),
        );
        Ok(())
    }
}
