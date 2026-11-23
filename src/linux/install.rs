use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::install::InstallTarget;

pub(crate) static TARGET: InstallTarget =
    InstallTarget::new("linux", validate_base, validate_destination);

fn validate_base(base: Option<&str>, id: &str) -> Result<()> {
    if !base.is_none_or(|value| value.trim() == "app") {
        bail!(
            "install file '{id}' sets base='{}' but non-app bases are only supported for [install.windows.files]",
            base.unwrap_or_default()
        );
    }
    Ok(())
}

fn validate_destination(destination: &str, id: &str) -> Result<()> {
    if destination.trim().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    let path = PathBuf::from(destination);
    if !path.is_absolute() {
        bail!("install file '{id}' destination must be absolute on Linux");
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("install file '{id}' destination cannot contain '..'");
    }
    Ok(())
}
