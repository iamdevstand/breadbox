mod build;
mod doctor;
mod info;
mod init;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args as ClapArgs, CommandFactory, FromArgMatches, Parser, Subcommand};

use crate::formats::Format;

use self::{build::BuildArgs, doctor::DoctorArgs, info::InfoArgs, init::InitArgs};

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
    #[command(about = "Create breadbox config and wrapper shims")]
    Init(InitArgs),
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

pub(crate) fn invocation() -> String {
    std::env::var("BREADBOX_INVOCATION")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            std::env::args_os()
                .next()
                .map(|arg| {
                    std::path::Path::new(&arg)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| arg.to_string_lossy().into_owned())
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "breadbox".to_string())
        })
}

pub fn run() -> Result<()> {
    let matches = Args::command().bin_name(invocation()).get_matches();
    let args = Args::from_arg_matches(&matches)?;
    match &args.command {
        Command::Build(build) => build.run(&args.paths),
        Command::Doctor(doctor) => doctor.run(&args.paths),
        Command::Info(info) => info.run(&args.paths),
        Command::Init(init) => init.run(&args.paths),
    }
}
