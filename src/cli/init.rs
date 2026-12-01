use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::Args as ClapArgs;

use super::PathArgs;
use crate::output;
use crate::project::{resolve_path, resolve_project_root};

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[arg(long, help = "Reset existing breadbox.toml to a versioned config")]
    pub force_config: bool,

    #[arg(
        long = "update-version",
        conflicts_with = "force_config",
        help = "Update breadbox-version in an existing config"
    )]
    pub update_version: bool,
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

        if self.update_version {
            if !config_path.exists() {
                bail!(
                    "cannot update version: config does not exist: {}",
                    config_path.display()
                );
            }
            update_config_version(&config_path)?;
            output::field("updated", config_path.display());
            return Ok(());
        }

        if config_path.exists() && !self.force_config {
            output::field("skipped", config_path.display());
        } else {
            if let Some(parent) = config_path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create directory: {}", parent.display()))?;
            }
            fs::write(&config_path, format!("{}\n", version_line()))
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

fn version_line() -> String {
    format!("breadbox-version = \"{}\"", env!("CARGO_PKG_VERSION"))
}

fn update_config_version(path: &Path) -> Result<()> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read file: {}", path.display()))?;
    let replacement = version_line();
    let mut replaced = false;
    let mut updated = String::with_capacity(text.len() + replacement.len());

    for line in text.split_inclusive('\n') {
        let (content, ending) = split_line_ending(line);
        let key = content.split_once('=').map(|(key, _)| key.trim());
        if !replaced && key == Some("breadbox-version") {
            updated.push_str(&replacement);
            updated.push_str(ending);
            replaced = true;
        } else {
            updated.push_str(line);
        }
    }
    if !replaced {
        updated.insert_str(0, &format!("{replacement}\n"));
    }

    fs::write(path, updated).with_context(|| format!("cannot write file: {}", path.display()))
}

fn split_line_ending(line: &str) -> (&str, &str) {
    if let Some(content) = line.strip_suffix("\r\n") {
        (content, "\r\n")
    } else if let Some(content) = line.strip_suffix('\n') {
        (content, "\n")
    } else {
        (line, "")
    }
}
