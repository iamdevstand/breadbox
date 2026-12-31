use anyhow::Result;
use clap::Args as ClapArgs;

use super::{FormatArgs, PathArgs};
use crate::clippy_gate::ClippyMode;
use crate::output::ConfigSummaryMode;
use crate::test_gate::TestMode;
use crate::{build_config::BuildConfig, cancel, pipeline};

#[derive(ClapArgs, Debug, Clone)]
pub struct BuildArgs {
    #[command(flatten)]
    pub paths: PathArgs,

    #[command(flatten)]
    pub selection: FormatArgs,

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
        long = "clippy",
        value_name = "MODE",
        value_enum,
        help = "Override the configured cargo clippy gate"
    )]
    pub clippy: Option<ClippyMode>,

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

    pub(super) fn run(&self) -> Result<()> {
        let formats = self.selection.resolve()?;
        let config = BuildConfig::resolve(
            &self.paths,
            &formats,
            self.locked(),
            self.keep_temp,
            self.tests,
            self.clippy,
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
