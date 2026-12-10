use std::collections::HashSet;

use anyhow::{Error, Result};

#[derive(Default)]
pub(crate) struct Validation {
    errors: Vec<Error>,
    seen: HashSet<String>,
}

impl Validation {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn check(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.push(error);
        }
    }

    pub(crate) fn push(&mut self, error: Error) {
        match error.downcast::<ConfigErrors>() {
            Ok(errors) => {
                for error in errors.0 {
                    self.push(error);
                }
            }
            Err(error) => {
                if self.seen.insert(format!("{error:#}")) {
                    self.errors.push(error);
                }
            }
        }
    }

    pub(crate) fn finish(self) -> Result<()> {
        let Validation { mut errors, .. } = self;
        match errors.len() {
            0 => Ok(()),
            1 => Err(errors.remove(0)),
            _ => Err(Error::new(ConfigErrors(errors))),
        }
    }
}

#[derive(Debug)]
struct ConfigErrors(Vec<Error>);

impl std::fmt::Display for ConfigErrors {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "configuration has {} errors:", self.0.len())?;
        for error in &self.0 {
            write!(formatter, "\n  - {error:#}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}
