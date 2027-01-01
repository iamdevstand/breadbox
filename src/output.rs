use std::fmt::Display;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anstyle::{AnsiColor, Color, Style};

use crate::build_config::BuildConfig;
use crate::dependencies::MissingDependency;
use crate::report::{BuildOutcome, BuildReport, StepRef, StepRow, StepStatus};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSummaryMode {
    Build,
    DryRun,
}

#[derive(Clone, Copy)]
enum ColumnKind {
    Name,
    Status,
    Duration,
    Details,
}

#[derive(Clone, Copy)]
struct Column {
    header: &'static str,
    kind: ColumnKind,
}

impl Column {
    const fn new(kind: ColumnKind, header: &'static str) -> Self {
        Self { header, kind }
    }
}

const SETUP_COLUMNS: &[Column] = &[
    Column::new(ColumnKind::Status, "Status"),
    Column::new(ColumnKind::Details, "Details"),
];
const STATUS_DURATION_COLUMNS: &[Column] = &[
    Column::new(ColumnKind::Status, "Status"),
    Column::new(ColumnKind::Duration, "Duration"),
];
const STATUS_DURATION_DETAILS_COLUMNS: &[Column] = &[
    Column::new(ColumnKind::Status, "Status"),
    Column::new(ColumnKind::Duration, "Duration"),
    Column::new(ColumnKind::Details, "Details"),
];
const FORMAT_COLUMNS: &[Column] = &[
    Column::new(ColumnKind::Name, "Format"),
    Column::new(ColumnKind::Status, "Status"),
    Column::new(ColumnKind::Duration, "Duration"),
    Column::new(ColumnKind::Details, "Details"),
];

struct TableRow {
    cells: Vec<String>,
    status: StepStatus,
}

impl TableRow {
    fn new(row: &StepRow, columns: &[Column], root: &Path) -> Self {
        let cells = columns
            .iter()
            .map(|column| match column.kind {
                ColumnKind::Name => row.name.clone(),
                ColumnKind::Status => row.status.label().to_string(),
                ColumnKind::Duration => row
                    .duration
                    .map(format_elapsed)
                    .unwrap_or_else(|| "—".to_string()),
                ColumnKind::Details => row.detail(root).unwrap_or_default(),
            })
            .collect();
        Self {
            cells,
            status: row.status,
        }
    }
}

pub(crate) fn build_summary(report: &BuildReport, outcome: BuildOutcome, config: &BuildConfig) {
    let total = format_elapsed(report.total_elapsed());

    if let Some(row) = report.setup() {
        let rows = [TableRow::new(row, SETUP_COLUMNS, &config.project_root)];
        print_table("Setup", SETUP_COLUMNS, &rows);
    }

    if let Some(row) = report.test() {
        let test_columns = if row.has_detail() {
            STATUS_DURATION_DETAILS_COLUMNS
        } else {
            STATUS_DURATION_COLUMNS
        };
        let test_rows = [TableRow::new(row, test_columns, &config.project_root)];
        print_table("Tests", test_columns, &test_rows);
    }

    if let Some(row) = report.clippy() {
        let clippy_columns = if row.has_detail() {
            STATUS_DURATION_DETAILS_COLUMNS
        } else {
            STATUS_DURATION_COLUMNS
        };
        let clippy_rows = [TableRow::new(row, clippy_columns, &config.project_root)];
        print_table("Clippy", clippy_columns, &clippy_rows);
    }

    let binary_columns = if report.binary().has_detail() {
        STATUS_DURATION_DETAILS_COLUMNS
    } else {
        STATUS_DURATION_COLUMNS
    };
    let binary_rows = [TableRow::new(
        report.binary(),
        binary_columns,
        &config.project_root,
    )];
    print_table("Binary", binary_columns, &binary_rows);

    let format_rows: Vec<TableRow> = report
        .formats()
        .iter()
        .map(|row| TableRow::new(row, FORMAT_COLUMNS, &config.project_root))
        .collect();
    if !format_rows.is_empty() {
        print_table("Formats", FORMAT_COLUMNS, &format_rows);
    }

    if let Some(temp) = report.temp() {
        anstream::println!(
            "{MUTED}temp kept ({}): {}{MUTED:#}",
            temp.reason(),
            temp.path().display()
        );
    }

    let app_name = config.app_name();
    let version = &config.manifest.version;
    match outcome {
        BuildOutcome::Succeeded => anstream::println!(
            "\n{SUCCESS}Built {app_name} {version} in {total}{SUCCESS:#} \\(ᵔᵕᵔ)/"
        ),
        BuildOutcome::Failed => anstream::println!(
            "\n{ERROR}Failed to build {app_name} {version} in {total}{ERROR:#} (╯°□°）╯︵ ┻━┻"
        ),
        BuildOutcome::Interrupted => {
            anstream::println!(
                "\n{WARN}Interrupted building {app_name} {version} after {total}{WARN:#}"
            );
        }
    }
    let _ = anstream::stdout().flush();
}

fn print_table(title: &str, columns: &[Column], rows: &[TableRow]) {
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(index, column)| {
            rows.iter()
                .map(|row| row.cells[index].chars().count())
                .max()
                .unwrap_or_default()
                .max(column.header.chars().count())
        })
        .collect();
    let line_width = widths.iter().sum::<usize>() + 2 * columns.len().saturating_sub(1);

    anstream::println!("\n{MUTED}{title}{MUTED:#}");
    anstream::print!("{MUTED}");
    for (index, column) in columns.iter().enumerate() {
        anstream::print!("  {:<width$}", column.header, width = widths[index]);
    }
    anstream::println!("{MUTED:#}");
    anstream::println!("{MUTED}  {}{MUTED:#}", "─".repeat(line_width));

    for row in rows {
        anstream::print!("  ");
        for (index, column) in columns.iter().enumerate() {
            let cell = &row.cells[index];
            match column.kind {
                ColumnKind::Duration => {
                    anstream::print!("{:>width$}", cell, width = widths[index]);
                }
                ColumnKind::Status => {
                    let style = status_style(row.status);
                    anstream::print!("{style}{:<width$}{style:#}", cell, width = widths[index]);
                }
                _ => anstream::print!("{:<width$}", cell, width = widths[index]),
            }
            if index + 1 < columns.len() {
                anstream::print!("  ");
            }
        }
        anstream::println!();
    }
}

fn status_style(status: StepStatus) -> Style {
    match status {
        StepStatus::Succeeded => SUCCESS,
        StepStatus::Failed => ERROR,
        StepStatus::NotRun => MUTED,
        StepStatus::Canceled => WARN,
    }
}

pub(crate) fn config_summary(config: &BuildConfig, mode: ConfigSummaryMode) {
    let app_name = config.app_name();
    let formats = config
        .formats
        .iter()
        .map(|format| format.name)
        .collect::<Vec<_>>()
        .join(", ");
    let heading = match mode {
        ConfigSummaryMode::Build => "build config",
        ConfigSummaryMode::DryRun => "dry run",
    };
    anstream::println!("\n{HEADER}{app_name} {heading}{HEADER:#}");
    field("formats", formats);
    field("root", config.project_root.display());
    field("out-dir", config.out_dir.display());
    field("version", &config.manifest.version);
    field("bin", &config.manifest.binary_name);
    field("profile", &config.profile);
    field("features", config.cargo_features.display());
    field("locked", if config.locked { "yes" } else { "no" });
    field("tests", config.test_mode);
    field("clippy", config.clippy_mode);
    field("keep-temp", if config.keep_temp { "yes" } else { "no" });
}

pub(crate) fn info_header() {
    anstream::println!("\n{HEADER}breadbox project info{HEADER:#}");
}

pub(crate) fn section(title: &str) {
    anstream::println!("\n{MUTED}{title}{MUTED:#}");
}

pub(crate) fn field(label: &str, value: impl Display) {
    field_width(label, value, 9);
}

pub(crate) fn field_width(label: &str, value: impl Display, width: usize) {
    anstream::println!("  {MUTED}{label:<width$}{MUTED:#}  {value}", width = width);
}

pub(crate) fn error_field(label: &str, value: impl Display) {
    anstream::eprintln!("  {MUTED}{label:<9}{MUTED:#}  {value}");
}

pub(crate) fn note(message: &str) {
    anstream::println!("{MUTED}  {message}{MUTED:#}");
    let _ = anstream::stdout().flush();
}

pub(crate) fn dependency_header() {
    anstream::println!("\n{HEADER}breadbox dependency check{HEADER:#}");
}

pub(crate) fn init_header() {
    anstream::println!("\n{HEADER}breadbox init{HEADER:#}");
}

pub(crate) fn dependency_ok(label: &str) {
    field("ok", label);
}

pub(crate) fn dependency_missing(dependency: &MissingDependency) {
    error_field("missing", dependency);
}

pub(crate) fn step_start(step: StepRef<'_>) {
    let message = match step {
        StepRef::Test => "running tests".to_string(),
        StepRef::Clippy => "running clippy".to_string(),
        StepRef::Binary => "building binary".to_string(),
        StepRef::Format(name) => format!("packaging {name}"),
    };
    anstream::println!("{STEP}→ {message}{STEP:#}");
    let _ = anstream::stdout().flush();
}

pub(crate) fn step_finish(step: StepRef<'_>, elapsed: Duration) {
    let StepRef::Format(name) = step else {
        return;
    };
    finish_banner(name, elapsed);
}

pub(crate) fn prepare_start(name: &str) {
    anstream::println!("{STEP}→ preparing component {name}{STEP:#}");
    let _ = anstream::stdout().flush();
}

pub(crate) fn prepare_finish(name: &str, elapsed: Duration) {
    finish_banner(name, elapsed);
}

fn finish_banner(name: &str, elapsed: Duration) {
    let label = format!("{name} finished in {}", format_elapsed(elapsed));
    let dashes = 64usize.saturating_sub(label.chars().count() + 4);
    anstream::println!("{MUTED}  ── {label} {}{MUTED:#}", "─".repeat(dashes));
    let _ = anstream::stdout().flush();
}

pub(crate) fn tool_line(line: &str) {
    anstream::println!("{line}");
    let _ = anstream::stdout().flush();
}

pub(crate) fn tool_error_line(line: &str) {
    anstream::eprintln!("{line}");
}

pub(crate) fn error(error: &anyhow::Error) {
    anstream::eprintln!("{ERROR}error:{ERROR:#} {error:#}");
}

pub(crate) fn warning(message: &str) {
    anstream::eprintln!("{WARN}warning:{WARN:#} {message}");
}

pub(crate) fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    if seconds < 60.0 {
        return format!("{seconds:.2}s");
    }

    let total = elapsed.as_secs();
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours == 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{hours}h {minutes:02}m {seconds:02}s")
    }
}
