mod build;
mod doctor;
mod info;
mod init;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args as ClapArgs, Parser, Subcommand};
use git_version::git_version;

use crate::formats::Format;

use self::{build::BuildArgs, doctor::DoctorArgs, info::InfoArgs, init::InitArgs};

fn cli_version() -> &'static str {
    let version = format!(
        "{} ({})",
        env!("CARGO_PKG_VERSION"),
        git_version!(fallback = "unknown")
    );
    Box::leak(version.into_boxed_str())
}

#[derive(ClapArgs, Debug, Clone, Default)]
pub struct PathArgs {
    #[arg(
        short = 'p',
        long = "project-root",
        value_name = "PATH",
        global = true,
        help = "Project root (default: current directory)"
    )]
    pub project_root: Option<PathBuf>,

    #[arg(
        long = "manifest-path",
        value_name = "PATH",
        global = true,
        help = "Cargo manifest (default: Cargo.toml in the project root)"
    )]
    pub manifest_path: Option<PathBuf>,

    #[arg(
        long = "config",
        value_name = "PATH",
        global = true,
        help = "Breadbox config (optional; default: breadbox.toml in the project root)"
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
    #[command(about = "Build the project")]
    Build(BuildArgs),
    #[command(about = "Check host dependencies for selected formats")]
    Doctor(DoctorArgs),
    #[command(about = "Print resolved project metadata and paths")]
    Info(InfoArgs),
    #[command(about = "Create breadbox.toml")]
    Init(InitArgs),
}

#[derive(Parser, Debug)]
#[command(
    name = "breadbox",
    version = cli_version(),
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
        Command::Init(init) => init.run(&args.paths),
    }
}
