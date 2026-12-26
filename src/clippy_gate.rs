//! Clippy gate configuration.

use std::fmt;

use clap::ValueEnum;
use serde::Deserialize;

/// Controls whether/how `cargo clippy` runs before packaging.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
#[value(rename_all = "kebab-case")]
pub(crate) enum ClippyMode {
    /// Do not run clippy before packaging.
    #[default]
    Off,
    /// Warn when clippy fails but continue packaging.
    Warn,
    /// Stop packaging when clippy fails.
    Block,
}

impl ClippyMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Block => "block",
        }
    }

    pub(crate) fn enabled(self) -> bool {
        self != Self::Off
    }
}

impl fmt::Display for ClippyMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// `[clippy]` config section.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct ClippyConfig {
    pub(crate) mode: ClippyMode,
}
