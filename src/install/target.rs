//! Install target definitions used by format specs.

use anyhow::Result;

/// A named install destination namespace (e.g. `linux`, `windows`) with
/// target-specific destination validation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct InstallTarget {
    key: &'static str,
    validate_destination: fn(&str, &str) -> Result<()>,
}

impl InstallTarget {
    pub(crate) const fn new(
        key: &'static str,
        validate_destination: fn(&str, &str) -> Result<()>,
    ) -> Self {
        Self {
            key,
            validate_destination,
        }
    }

    pub(crate) fn key(self) -> &'static str {
        self.key
    }

    pub(crate) fn validate_destination(self, destination: &str, id: &str) -> Result<()> {
        (self.validate_destination)(destination, id)
    }
}

impl PartialEq for InstallTarget {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for InstallTarget {}
