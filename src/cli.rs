mod build;
mod completions;
mod doctor;
mod info;
mod init;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args as ClapArgs, Parser, Subcommand, ValueHint};

use crate::formats::Format;

use self::{
    build::BuildArgs, completions::CompletionsArgs, doctor::DoctorArgs, info::InfoArgs,
    init::InitArgs,
};

const GLOBAL_OPTIONS_HEADING: &str = "Global options";

#[derive(ClapArgs, Debug, Clone, Default)]
pub struct PathArgs {
    #[arg(
        short = 'p',
        long = "project-root",
        value_name = "PATH",
        global = true,
        value_hint = ValueHint::DirPath,
        help_heading = GLOBAL_OPTIONS_HEADING,
        help = "Project root (default: current directory)"
    )]
    pub project_root: Option<PathBuf>,

    #[arg(
        long = "manifest-path",
        value_name = "PATH",
        global = true,
        value_hint = ValueHint::FilePath,
        help_heading = GLOBAL_OPTIONS_HEADING,
        help = "Cargo manifest (default: Cargo.toml in the project root)"
    )]
    pub manifest_path: Option<PathBuf>,

    #[arg(
        long = "config",
        value_name = "PATH",
        global = true,
        value_hint = ValueHint::FilePath,
        help_heading = GLOBAL_OPTIONS_HEADING,
        help = "Breadbox config (default: breadbox.toml in the project root if present)"
    )]
    pub config_path: Option<PathBuf>,
}

#[derive(ClapArgs, Debug, Clone)]
#[command(after_help = crate::formats::host_formats_help())]
pub(crate) struct FormatArgs {
    #[arg(
        short = 'f',
        long = "format",
        value_delimiter = ',',
        num_args = 1..,
        value_name = "FORMAT",
        value_enum,
        required = true,
        help = "Format to build or check, repeatable or comma-separated"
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
    #[command(about = "Create or update breadbox.toml")]
    Init(InitArgs),
    #[command(about = "Generate shell completion scripts")]
    Completions(CompletionsArgs),
}

#[derive(Parser, Debug)]
#[command(
    name = "breadbox",
    version,
    about = "Package Rust desktop applications",
    propagate_version = true,
    arg_required_else_help = true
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
        Command::Completions(completions) => completions.run(),
    }
}
