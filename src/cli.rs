use anyhow::Result;
use clap::{Args as ClapArgs, Parser, Subcommand};
use std::path::PathBuf;

use crate::build_config::BuildConfig;
use crate::formats::Format;
use crate::pipeline;

#[derive(ClapArgs, Debug, Clone, Default)]
pub struct PathArgs {
    #[arg(
        short = 'p',
        long = "project-root",
        value_name = "PATH",
        global = true,
        help = "Consumer project root (default: current directory)"
    )]
    pub project_root: Option<PathBuf>,

    #[arg(
        long = "manifest-path",
        value_name = "PATH",
        global = true,
        help = "Consumer Cargo.toml (default: <project-root>/Cargo.toml)"
    )]
    pub manifest_path: Option<PathBuf>,

    #[arg(
        long = "config",
        value_name = "PATH",
        global = true,
        help = "Breadbox config (optional; default: <project-root>/breadbox.toml)"
    )]
    pub config_path: Option<PathBuf>,
}

#[derive(ClapArgs, Debug, Clone)]
pub struct BuildArgs {
    #[arg(
        short = 'f',
        long = "format",
        value_delimiter = ',',
        num_args = 1..,
        value_name = "FORMAT",
        value_enum,
        help = "Format to build"
    )]
    pub formats: Vec<Format>,

    #[arg(long = "out-dir", value_name = "PATH", help = "Output directory")]
    pub out_dir: Option<PathBuf>,

    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        help = "Cargo profile used for the application binary"
    )]
    pub profile: String,

    #[arg(long = "no-locked", help = "Build without --locked")]
    pub no_locked: bool,

    #[arg(long = "keep-temp", help = "Keep the temporary build directory")]
    pub keep_temp: bool,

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
}

#[derive(ClapArgs, Debug)]
pub struct InfoArgs {
    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        help = "Cargo profile used for the binary path"
    )]
    pub profile: String,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = "Build a consumer project")]
    Build(BuildArgs),
    #[command(about = "Print resolved project metadata and paths")]
    Info(InfoArgs),
}

#[derive(Parser, Debug)]
#[command(
    name = "breadbox",
    version,
    about = "Package Rust desktop applications"
)]
pub struct Args {
    #[command(flatten)]
    pub paths: PathArgs,

    #[command(subcommand)]
    pub command: Command,
}

pub fn run() -> Result<()> {
    let args = Args::parse();
    match &args.command {
        Command::Build(build) => run_build(&args.paths, build),
        Command::Info(info) => crate::info::run(&args.paths, &info.profile),
    }
}

fn run_build(paths: &PathArgs, build: &BuildArgs) -> Result<()> {
    let config = BuildConfig::resolve(
        paths,
        &build.formats,
        build.out_dir.as_deref(),
        build.profile.clone(),
        build.locked(),
        build.keep_temp,
    )?;
    config.print_summary();
    if build.dry_run {
        return Ok(());
    }
    pipeline::run(&config)
}
