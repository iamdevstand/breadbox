mod build;
mod doctor;
mod info;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args as ClapArgs, Parser, Subcommand};

use crate::formats::Format;

use self::{build::BuildArgs, doctor::DoctorArgs, info::InfoArgs};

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
pub(crate) struct FormatArgs {
    #[arg(
        short = 'f',
        long = "format",
        value_delimiter = ',',
        num_args = 1..,
        value_name = "FORMAT",
        value_enum,
        help = "Format to build or check"
    )]
    pub(crate) formats: Vec<Format>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = "Build a consumer project")]
    Build(BuildArgs),
    #[command(about = "Check host dependencies for selected formats")]
    Doctor(DoctorArgs),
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
        Command::Build(build) => build.run(&args.paths),
        Command::Doctor(doctor) => doctor.run(&args.paths),
        Command::Info(info) => info.run(&args.paths),
    }
}
