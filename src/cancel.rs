//! Cooperative cancellation (Ctrl+C) support.

use std::error::Error as StdError;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn install() -> Result<()> {
    ctrlc::set_handler(|| INTERRUPTED.store(true, Ordering::SeqCst))
        .context("cannot install Ctrl+C handler")
}

pub(crate) fn requested() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

pub(crate) fn abort_if_requested() -> Result<()> {
    if requested() {
        Err(interrupted())
    } else {
        Ok(())
    }
}

#[derive(Debug)]
struct Interrupted;

impl fmt::Display for Interrupted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("interrupted")
    }
}

impl StdError for Interrupted {}

pub(crate) fn interrupted() -> anyhow::Error {
    anyhow::Error::new(Interrupted)
}

pub(crate) fn is_interrupted(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.downcast_ref::<Interrupted>().is_some())
}
