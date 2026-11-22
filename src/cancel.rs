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

pub(crate) fn interrupted() -> anyhow::Error {
    anyhow::anyhow!("interrupted")
}
