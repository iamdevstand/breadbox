use std::fmt::Display;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::time::Duration;

use anstyle::{AnsiColor, Color, Style};

use crate::build_config::BuildConfig;
use crate::dependencies::MissingDependency;

const HEADER: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Cyan)));
const STEP: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Blue)));
const SUCCESS: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Green)));
const ERROR: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Red)));
const WARN: Style = Style::new()
    .bold()
    .fg_color(Some(Color::Ansi(AnsiColor::Yellow)));
const MUTED: Style = Style::new().dimmed();

const BANNER: &str = r#"
⠀⠀⠀⣠⣴⣶⣦⣤⡀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⢸⣿⣿⣿⢋⣴⣿⡷⣤⡀⠀⠀⠀⠀⠀⠀⠀
⠀⠀⣀⠻⣿⣿⣿⣿⣯⣴⣿⡿⣆⡀⣀⣀⣀⠀⠀
⠀⣴⠟⠀⠙⠿⠿⠿⠿⠿⠯⠴⠿⠷⠀⠀⠻⣦⠀  ██████╗ ██████╗ ███████╗ █████╗ ██████╗ ██████╗  ██████╗ ██╗  ██╗
⢸⣿⠿⠇⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠸⠿⣿⡇  ██╔══██╗██╔══██╗██╔════╝██╔══██╗██╔══██╗██╔══██╗██╔═══██╗╚██╗██╔╝
⢘⣛⢸⣿⣿⣿⡿⣫⣾⣿⣿⠟⣡⣾⣿⣿⠇⣛⡃  ██████╔╝██████╔╝█████╗  ███████║██║  ██║██████╔╝██║   ██║ ╚███╔╝
⢸⣿⢸⣿⡿⣫⣾⣿⣿⠟⣡⣾⣿⣿⢟⣵⡇⣿⡇  ██╔══██╗██╔══██╗██╔══╝  ██╔══██║██║  ██║██╔══██╗██║   ██║ ██╔██╗
⠸⠿⠸⢋⣴⣿⡿⢛⣥⣿⣿⣿⢟⣵⣿⣿⡇⠿⠇  ██████╔╝██║  ██║███████╗██║  ██║██████╔╝██████╔╝╚██████╔╝██╔╝ ██╗
⢸⣿⠰⠿⠿⠋⠴⠿⠿⠿⠟⠵⠿⠿⠿⠿⠇⣿⡇  ╚═════╝ ╚═╝  ╚═╝╚══════╝╚═╝  ╚═╝╚═════╝ ╚═════╝  ╚═════╝ ╚═╝  ╚═╝
⠸⠿⠿⠇⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠿⠸⠿⠿⠇
"#;

pub fn banner() {
    anstream::eprintln!("{HEADER}{}{HEADER:#}", BANNER.trim_matches('\n'));
}

pub fn config_summary(config: &BuildConfig) {
    let app_name = config.app_name();
    let formats = config
        .formats
        .iter()
        .map(|format| format.name())
        .collect::<Vec<_>>()
        .join(" ");
    anstream::println!("\n{HEADER}{app_name} bundle build config{HEADER:#}");
    field("formats", formats);
    field("root", config.project_root.display());
    field("version", &config.manifest.version);
}

pub fn info_header() {
    anstream::println!("\n{HEADER}breadbox project info{HEADER:#}");
}

pub fn field(label: &str, value: impl Display) {
    anstream::println!("  {MUTED}{label:<7}{MUTED:#}  {value}");
}

pub fn error_field(label: &str, value: impl Display) {
    anstream::eprintln!("  {MUTED}{label:<7}{MUTED:#}  {value}");
}

pub fn dependency_header() {
    anstream::println!("\n{HEADER}breadbox dependency check{HEADER:#}");
}

pub fn init_header() {
    anstream::println!("\n{HEADER}breadbox init{HEADER:#}");
}

pub fn dependency_ok(label: &str) {
    field("ok", label);
}

pub fn dependency_missing(dependency: &MissingDependency) {
    error_field("missing", dependency);
}

pub fn section(label: &str) {
    anstream::println!("\n{STEP}=> {label}{STEP:#}");
}

pub fn temp(path: &Path) {
    field("temp", path.display());
}

pub fn temp_kept(path: &Path) {
    field("temp", format!("kept {}", path.display()));
}

pub fn temp_preserved(path: &Path) {
    error_field("temp", format!("preserved {}", path.display()));
}

pub fn artifact(kind: &str, path: &Path) {
    anstream::println!("{SUCCESS}{kind}:{SUCCESS:#} {}", path.display());
}

pub fn success(label: &str, elapsed: Duration) {
    anstream::println!(
        "{SUCCESS}{label} done in {}{SUCCESS:#} \\(ᵔᵕᵔ)/",
        format_elapsed(elapsed)
    );
}

pub fn fail(label: &str, elapsed: Duration) {
    anstream::eprintln!(
        "{ERROR}{label} failed after {}{ERROR:#} (╯°□°）╯︵ ┻━┻",
        format_elapsed(elapsed)
    );
}

pub fn error(error: &anyhow::Error) {
    anstream::eprintln!("{ERROR}error:{ERROR:#} {error:#}");
}

pub fn warning(message: &str) {
    anstream::eprintln!("{WARN}warning:{WARN:#} {message}");
}

pub fn interrupted() {
    if io::stderr().is_terminal() {
        anstream::eprint!("\r\x1b[2K");
    }
    anstream::eprintln!("{WARN}interrupted:{WARN:#} stopped");
}

pub fn format_failures(failures: &[(String, anyhow::Error)]) {
    anstream::eprintln!(
        "{WARN}notice:{WARN:#} {} format{} failed:",
        failures.len(),
        if failures.len() == 1 { "" } else { "s" }
    );
    for (name, error) in failures {
        error_field(name, format!("{error:#}"));
    }
}

pub fn format_elapsed(elapsed: Duration) -> String {
    let total = elapsed.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;

    match (hours, minutes) {
        (0, 0) => format!("{seconds:02}s"),
        (0, _) => format!("{minutes:02}m {seconds:02}s"),
        _ => format!("{hours}h {minutes:02}m {seconds:02}s"),
    }
}
