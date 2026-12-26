//! Build step reporting model used by the pipeline and CLI summary output.

use std::fmt::Display;
use std::iter;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Overall result of a build run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildOutcome {
    Succeeded,
    Failed,
    Interrupted,
}

/// Execution state for one reported step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepStatus {
    Succeeded,
    Failed,
    NotRun,
    Canceled,
}

impl StepStatus {
    /// Human-readable label used by CLI summary output.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Succeeded => "Succeeded",
            Self::Failed => "Failed",
            Self::NotRun => "Not run",
            Self::Canceled => "Canceled",
        }
    }
}

/// Identifies a mutable row in [`BuildReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepRef<'a> {
    Test,
    Clippy,
    Binary,
    Format(&'a str),
}

/// Extra per-step information shown in the summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepDetail {
    /// Produced artifact path.
    Artifact(PathBuf),
    /// Short error message.
    Error(String),
    /// Static explanatory note (e.g. why a step was not run).
    Note(&'static str),
}

impl StepDetail {
    pub(crate) fn text(&self, root: &Path) -> String {
        match self {
            Self::Artifact(path) => display_artifact(path, root),
            Self::Error(error) => error.clone(),
            Self::Note(note) => (*note).to_string(),
        }
    }
}

fn display_artifact(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|path| path.display().to_string())
        .unwrap_or_else(|_| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        })
}

/// One summary row for a setup/test/clippy/binary/format step.
#[derive(Debug)]
pub(crate) struct StepRow {
    pub(crate) name: String,
    pub(crate) status: StepStatus,
    pub(crate) duration: Option<Duration>,
    detail: Option<StepDetail>,
}

impl StepRow {
    fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            status: StepStatus::NotRun,
            duration: None,
            detail: None,
        }
    }

    pub(crate) fn has_detail(&self) -> bool {
        self.detail.is_some()
    }

    /// Formats the detail for display, making artifact paths relative to `root` when possible.
    pub(crate) fn detail(&self, root: &Path) -> Option<String> {
        self.detail.as_ref().map(|detail| detail.text(root))
    }
}

/// Records a retained temporary build directory and why it was kept.
#[derive(Debug)]
pub(crate) struct TempNote {
    reason: &'static str,
    path: PathBuf,
}

impl TempNote {
    pub(crate) fn reason(&self) -> &'static str {
        self.reason
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

/// Mutable build summary collected during pipeline execution.
#[derive(Debug)]
pub(crate) struct BuildReport {
    started: Instant,
    setup: Option<StepRow>,
    test: Option<StepRow>,
    clippy: Option<StepRow>,
    binary: StepRow,
    formats: Vec<StepRow>,
    temp: Option<TempNote>,
}

impl BuildReport {
    /// Creates a report with optional gate rows and one row per selected format.
    pub(crate) fn new(
        formats: impl IntoIterator<Item = impl Into<String>>,
        tests_enabled: bool,
        clippy_enabled: bool,
    ) -> Self {
        Self {
            started: Instant::now(),
            setup: None,
            test: tests_enabled.then(|| StepRow::new("tests")),
            clippy: clippy_enabled.then(|| StepRow::new("clippy")),
            binary: StepRow::new("binary"),
            formats: formats.into_iter().map(StepRow::new).collect(),
            temp: None,
        }
    }

    /// Marks a step as successful.
    pub(crate) fn succeed(&mut self, step: StepRef<'_>, duration: Duration) {
        let row = self.row_mut(step);
        row.status = StepStatus::Succeeded;
        row.duration = Some(duration);
    }

    /// Marks a step as failed and records a short error detail.
    pub(crate) fn fail(&mut self, step: StepRef<'_>, duration: Duration, error: impl Display) {
        let row = self.row_mut(step);
        row.status = StepStatus::Failed;
        row.duration = Some(duration);
        row.detail = Some(StepDetail::Error(error.to_string()));
    }

    /// Records a setup/preflight failure before normal step rows begin.
    pub(crate) fn fail_setup(&mut self, error: impl Display) {
        let mut row = StepRow::new("setup");
        row.status = StepStatus::Failed;
        row.detail = Some(StepDetail::Error(error.to_string()));
        self.setup = Some(row);
    }

    /// Marks a step as canceled.
    pub(crate) fn cancel(&mut self, step: StepRef<'_>, duration: Duration) {
        let row = self.row_mut(step);
        row.status = StepStatus::Canceled;
        row.duration = Some(duration);
    }

    /// Marks rows that never started as canceled after an interrupt.
    pub(crate) fn cancel_pending(&mut self) {
        for row in self.rows_mut() {
            if row.status == StepStatus::NotRun && row.duration.is_none() {
                row.status = StepStatus::Canceled;
            }
        }
    }

    /// Annotates rows that never started with a reason they were skipped.
    pub(crate) fn mark_unattempted(&mut self, reason: &'static str) {
        for row in self.rows_mut() {
            if row.status == StepStatus::NotRun && row.duration.is_none() {
                row.detail = Some(StepDetail::Note(reason));
            }
        }
    }

    pub(crate) fn has_format_failure(&self) -> bool {
        self.formats
            .iter()
            .any(|row| row.status == StepStatus::Failed)
    }

    pub(crate) fn is_test_failed(&self) -> bool {
        self.test
            .as_ref()
            .is_some_and(|row| row.status == StepStatus::Failed)
    }

    pub(crate) fn is_clippy_failed(&self) -> bool {
        self.clippy
            .as_ref()
            .is_some_and(|row| row.status == StepStatus::Failed)
    }

    pub(crate) fn is_binary_failed(&self) -> bool {
        self.binary.status == StepStatus::Failed
    }

    /// Stores a produced artifact path for a format row.
    pub(crate) fn artifact(&mut self, name: &str, path: &Path) {
        let row = self.row_mut(StepRef::Format(name));
        row.detail = Some(StepDetail::Artifact(path.to_path_buf()));
    }

    /// Records that the temporary build directory was intentionally retained.
    pub(crate) fn temp_retained(&mut self, path: &Path, reason: &'static str) {
        self.temp = Some(TempNote {
            reason,
            path: path.to_path_buf(),
        });
    }

    pub(crate) fn setup(&self) -> Option<&StepRow> {
        self.setup.as_ref()
    }

    pub(crate) fn test(&self) -> Option<&StepRow> {
        self.test.as_ref()
    }

    pub(crate) fn clippy(&self) -> Option<&StepRow> {
        self.clippy.as_ref()
    }

    pub(crate) fn binary(&self) -> &StepRow {
        &self.binary
    }

    pub(crate) fn formats(&self) -> &[StepRow] {
        &self.formats
    }

    pub(crate) fn temp(&self) -> Option<&TempNote> {
        self.temp.as_ref()
    }

    /// Total wall-clock time since report creation.
    pub(crate) fn total_elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn row_mut(&mut self, step: StepRef<'_>) -> &mut StepRow {
        match step {
            StepRef::Test => self.test.as_mut().expect("test step not enabled"),
            StepRef::Clippy => self.clippy.as_mut().expect("clippy step not enabled"),
            StepRef::Binary => &mut self.binary,
            StepRef::Format(name) => self
                .formats
                .iter_mut()
                .find(|row| row.name == name)
                .unwrap_or_else(|| panic!("unknown build step: {name}")),
        }
    }

    fn rows_mut(&mut self) -> impl Iterator<Item = &mut StepRow> {
        self.setup
            .iter_mut()
            .chain(self.test.iter_mut())
            .chain(self.clippy.iter_mut())
            .chain(iter::once(&mut self.binary))
            .chain(self.formats.iter_mut())
    }
}
