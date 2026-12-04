use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use clap::Args as ClapArgs;

use super::InitPathArgs;
use crate::output;
use crate::project::{resolve_path, resolve_project_root};

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[command(flatten)]
    pub paths: InitPathArgs,

    #[arg(long, help = "Replace an existing config with an empty file")]
    pub force_config: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitAction {
    Created,
    Replaced,
    Skipped,
}

impl InitArgs {
    pub(super) fn run(&self) -> Result<()> {
        let project_root = resolve_project_root(self.paths.project_root())?;
        let config_path = resolve_path(
            &project_root,
            self.paths
                .config_path()
                .unwrap_or(Path::new("breadbox.toml")),
        );
        let existed = config_path.exists();
        let action = init_action(existed, self.force_config);

        output::init_header();

        if action != InitAction::Skipped {
            if let Some(parent) = config_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create directory: {}", parent.display()))?;
            }
            fs::write(&config_path, "")
                .with_context(|| format!("cannot write file: {}", config_path.display()))?;
        }

        match action {
            InitAction::Created => output::field("created", config_path.display()),
            InitAction::Replaced => output::field("replaced", config_path.display()),
            InitAction::Skipped => output::field("skipped", config_path.display()),
        }

        match action {
            InitAction::Skipped => {
                output::note("existing config left unchanged; use --force-config to replace it")
            }
            InitAction::Created | InitAction::Replaced => output::field(
                "next",
                format!(
                    "fill in required fields in {} before building",
                    config_path.display()
                ),
            ),
        }
        Ok(())
    }
}

fn init_action(existed: bool, force: bool) -> InitAction {
    match (existed, force) {
        (false, _) => InitAction::Created,
        (true, true) => InitAction::Replaced,
        (true, false) => InitAction::Skipped,
    }
}
