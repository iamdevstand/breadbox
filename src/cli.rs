mod build;
mod completions;
mod doctor;
mod info;
mod init;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Args as ClapArgs, Parser, Subcommand, ValueHint};

use crate::formats::Format;

use self::{
    build::BuildArgs, completions::CompletionsArgs, doctor::DoctorArgs, info::InfoArgs,
    init::InitArgs,
};

const PROJECT_OPTIONS_HEADING: &str = "Project options";

#[derive(ClapArgs, Debug, Clone, Default)]
pub(crate) struct ProjectRootArgs {
    #[arg(
        short = 'p',
        long = "project-root",
        value_name = "PATH",
        value_hint = ValueHint::DirPath,
        help_heading = PROJECT_OPTIONS_HEADING,
        help = "Project root (default: current directory)"
    )]
    pub(crate) project_root: Option<PathBuf>,
}

#[derive(ClapArgs, Debug, Clone, Default)]
pub(crate) struct ManifestArgs {
    #[arg(
        long = "manifest-path",
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help_heading = PROJECT_OPTIONS_HEADING,
        help = "Cargo manifest (default: Cargo.toml in project root)"
    )]
    pub(crate) manifest_path: Option<PathBuf>,
}

#[derive(ClapArgs, Debug, Clone, Default)]
pub(crate) struct ConfigArgs {
    #[arg(
        long = "config",
        value_name = "PATH",
        value_hint = ValueHint::FilePath,
        help_heading = PROJECT_OPTIONS_HEADING,
        help = "Config file (default: breadbox.toml in project root)"
    )]
    pub(crate) config_path: Option<PathBuf>,
}

#[derive(ClapArgs, Debug, Clone, Default)]
pub struct PathArgs {
    #[command(flatten)]
    pub(crate) project: ProjectRootArgs,

    #[command(flatten)]
    pub(crate) manifest: ManifestArgs,

    #[command(flatten)]
    pub(crate) config: ConfigArgs,
}

impl PathArgs {
    pub(crate) fn project_root(&self) -> Option<&Path> {
        self.project.project_root.as_deref()
    }

    pub(crate) fn manifest_path(&self) -> Option<&Path> {
        self.manifest.manifest_path.as_deref()
    }

    pub(crate) fn config_path(&self) -> Option<&Path> {
        self.config.config_path.as_deref()
    }
}

#[derive(ClapArgs, Debug, Clone, Default)]
pub struct InitPathArgs {
    #[command(flatten)]
    pub(crate) project: ProjectRootArgs,

    #[command(flatten)]
    pub(crate) config: ConfigArgs,
}

impl InitPathArgs {
    pub(crate) fn project_root(&self) -> Option<&Path> {
        self.project.project_root.as_deref()
    }

    pub(crate) fn config_path(&self) -> Option<&Path> {
        self.config.config_path.as_deref()
    }
}

#[derive(ClapArgs, Debug, Clone)]
pub(crate) struct OutputArgs {
    #[arg(
        long = "out-dir",
        value_name = "PATH",
        value_hint = ValueHint::DirPath,
        help = "Output directory (default: dist in the project root)"
    )]
    pub(crate) out_dir: Option<PathBuf>,

    #[arg(
        long = "profile",
        value_name = "NAME",
        default_value = "release",
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        help = "Cargo profile used for the application binary"
    )]
    pub(crate) profile: String,
}

#[derive(ClapArgs, Debug, Clone)]
pub(crate) struct FormatArgs {
    #[arg(
        short = 'f',
        long = "format",
        value_delimiter = ',',
        num_args = 1..,
        value_name = "FORMAT",
        value_parser = crate::formats::CliFormatParser,
        required = true,
        help = "Formats to select (repeatable or comma-separated)"
    )]
    pub(crate) formats: Vec<String>,
}

impl FormatArgs {
    pub(crate) fn resolve(&self) -> Result<Vec<Format>> {
        crate::formats::resolve_cli_formats(&self.formats)
    }
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = "Build the app for selected formats")]
    Build(BuildArgs),
    #[command(about = "Check host dependencies for selected formats")]
    Doctor(DoctorArgs),
    #[command(about = "Print resolved project metadata and paths")]
    Info(InfoArgs),
    #[command(about = "Create or replace breadbox.toml")]
    Init(InitArgs),
    #[command(about = "Generate shell completion scripts")]
    Completions(CompletionsArgs),
}

#[derive(Parser, Debug)]
#[command(
    name = "breadbox",
    version,
    about = "Build and package Rust desktop applications",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,
}

pub fn run() -> Result<()> {
    let args = Args::parse();
    match &args.command {
        Command::Build(build) => build.run(),
        Command::Doctor(doctor) => doctor.run(),
        Command::Info(info) => info.run(),
        Command::Init(init) => init.run(),
        Command::Completions(completions) => completions.run(),
    }
}
