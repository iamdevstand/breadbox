//! Error-accumulation helper for config validation.

use std::collections::HashSet;

use anyhow::{Error, Result};

/// Collects multiple validation errors, deduplicating identical messages.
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

#[cfg(test)]
mod tests {
    use anyhow::anyhow;

    use super::Validation;

    #[test]
    fn finish_without_errors_is_ok() {
        assert!(Validation::new().finish().is_ok());
    }

    #[test]
    fn single_error_is_returned_unwrapped() {
        let mut validation = Validation::new();
        validation.push(anyhow!("first"));

        let error = validation.finish().unwrap_err();

        assert_eq!(error.to_string(), "first");
    }

    #[test]
    fn collects_and_deduplicates_errors() {
        let mut validation = Validation::new();
        validation.push(anyhow!("first"));
        validation.push(anyhow!("second"));
        validation.push(anyhow!("first"));

        let error = validation.finish().unwrap_err();

        assert_eq!(
            error.to_string(),
            "configuration has 2 errors:\n  - first\n  - second"
        );
    }

    #[test]
    fn flattens_nested_config_errors() {
        let mut nested = Validation::new();
        nested.push(anyhow!("shared"));
        nested.push(anyhow!("nested"));
        let nested_error = nested.finish().unwrap_err();

        let mut validation = Validation::new();
        validation.push(anyhow!("shared"));
        validation.push(nested_error);

        let error = validation.finish().unwrap_err();

        assert_eq!(
            error.to_string(),
            "configuration has 2 errors:\n  - shared\n  - nested"
        );
    }

    #[test]
    fn check_ignores_success_and_collects_failures() {
        let mut validation = Validation::new();
        validation.check(Ok(()));
        validation.check(Err(anyhow!("checked")));

        let error = validation.finish().unwrap_err();

        assert_eq!(error.to_string(), "checked");
    }
}
