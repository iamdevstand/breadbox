use std::path::PathBuf;

use anyhow::Result;
use clap::{Args as ClapArgs, ValueHint};

use super::{FormatArgs, PathArgs};
use crate::output::ConfigSummaryMode;
use crate::test_gate::TestMode;
use crate::{build_config::BuildConfig, cancel, pipeline};

#[derive(ClapArgs, Debug, Clone)]
pub struct BuildArgs {
    #[command(flatten)]
    pub selection: FormatArgs,

    #[arg(
        long = "out-dir",
        value_name = "PATH",
        value_hint = ValueHint::DirPath,
        help = "Output directory (default: dist in the project root)"
    )]
    pub out_dir: Option<PathBuf>,

    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        help = "Cargo profile used for the application binary"
    )]
    pub profile: String,

    #[arg(
        long = "no-locked",
        help = "Build without --locked (locked is the default)"
    )]
    pub no_locked: bool,

    #[arg(long = "keep-temp", help = "Keep the temporary build directory")]
    pub keep_temp: bool,

    #[arg(
        long = "tests",
        value_name = "MODE",
        value_enum,
        help = "Override the configured cargo test gate"
    )]
    pub tests: Option<TestMode>,

    #[arg(
        long = "dry-run",
        help = "Print resolved configuration without building"
    )]
    pub dry_run: bool,
}

impl BuildArgs {
    pub fn locked(&self) -> bool {
        !self.no_locked
    }

    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        let config = BuildConfig::resolve(
            paths,
            &self.selection.formats,
            self.out_dir.as_deref(),
            self.profile.clone(),
            self.locked(),
            self.keep_temp,
            self.tests,
        )?;
        let mode = if self.dry_run {
            ConfigSummaryMode::DryRun
        } else {
            ConfigSummaryMode::Build
        };
        config.print_config_summary(mode);
        if self.dry_run {
            return Ok(());
        }

        cancel::install()?;
        let result = pipeline::run(&config);
        if cancel::requested() {
            std::process::exit(130);
        }
        result
    }
}
