pub(crate) mod browser_registration;
pub(crate) mod license;

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::desktop::DesktopEntries;
use crate::linux::staging::StagedInstallFile;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ComponentsConfig {
    pub browser_registration: browser_registration::Config,
    pub license: license::Config,
}

pub(crate) trait Component: Sync {
    fn enabled(&self, config: &BuildConfig) -> bool;

    fn validate(&self, _config: &BreadboxConfig, _root: &Path, _formats: &[Format]) -> Result<()> {
        Ok(())
    }

    fn prepare(&self, _config: &BuildConfig, _temp: &Path) -> Result<()> {
        Ok(())
    }

    fn stage_linux(
        &self,
        _config: &BuildConfig,
        _root: &Path,
        _format: Format,
        _files: &mut Vec<StagedInstallFile>,
    ) -> Result<()> {
        Ok(())
    }

    fn desktop_entries(&self, _config: &BuildConfig, _entries: &mut DesktopEntries) -> Result<()> {
        Ok(())
    }
}

static COMPONENTS: &[&dyn Component] = &[
    &browser_registration::BrowserRegistration,
    &license::License,
];

pub(crate) fn validate(config: &BreadboxConfig, root: &Path, formats: &[Format]) -> Result<()> {
    for component in COMPONENTS {
        component.validate(config, root, formats)?;
    }
    Ok(())
}

pub(crate) fn prepare(config: &BuildConfig, temp: &Path) -> Result<()> {
    for component in COMPONENTS {
        if component.enabled(config) {
            component.prepare(config, temp)?;
        }
    }
    Ok(())
}

pub(crate) fn stage_linux(
    config: &BuildConfig,
    root: &Path,
    format: Format,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    for component in COMPONENTS {
        if component.enabled(config) {
            component.stage_linux(config, root, format, files)?;
        }
    }
    Ok(())
}

pub(crate) fn desktop_entries(config: &BuildConfig, entries: &mut DesktopEntries) -> Result<()> {
    for component in COMPONENTS {
        if component.enabled(config) {
            component.desktop_entries(config, entries)?;
        }
    }
    Ok(())
}
