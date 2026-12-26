mod arch;
mod build_config;
mod cancel;
mod cargo_manifest;
mod cli;
mod clippy_gate;
mod components;
mod config;
mod dependencies;
mod formats;
mod install;
mod linux;
mod output;
mod pipeline;
mod platform;
mod project;
mod report;
#[cfg(test)]
mod test;
mod test_gate;
mod validation;
mod windows;

fn main() {
    if let Err(error) = cli::run() {
        output::error(&error);
        std::process::exit(1);
    }
}
