//! Test gate configuration.

use std::fmt;

use clap::ValueEnum;
use serde::Deserialize;

/// Controls whether/how `cargo test` runs before packaging.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
#[value(rename_all = "kebab-case")]
pub(crate) enum TestMode {
    /// Do not run tests before packaging.
    #[default]
    Off,
    /// Warn when tests fail but continue packaging.
    Warn,
    /// Stop packaging when tests fail.
    Block,
}

impl TestMode {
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

impl fmt::Display for TestMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// `[tests]` config section.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct TestConfig {
    pub(crate) mode: TestMode,
}
