mod arch;
mod build_config;
mod cancel;
mod cargo_manifest;
mod cli;
mod components;
mod config;
mod dependencies;
mod formats;
mod install;
mod interpolation;
mod linux;
mod output;
mod pipeline;
mod project;

/// The entry point that's used to invoke breadbox from a bin
pub fn start() {
    if let Err(error) = cli::run() {
        output::error(&error);
        std::process::exit(1);
    }
}
