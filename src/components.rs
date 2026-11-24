#[cfg(feature = "component-browser-registration")]
pub(crate) mod browser_registration;
#[cfg(feature = "component-license")]
pub(crate) mod license;

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::staging::StagedInstallFile;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ComponentsConfig {
    #[cfg(feature = "component-browser-registration")]
    pub browser_registration: browser_registration::Config,
    #[cfg(feature = "component-license")]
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

    fn desktop_entries(&self, _config: &BuildConfig, _apply: &mut dyn FnMut(&str, &str)) {}
}

static COMPONENTS: &[&dyn Component] = &[
    #[cfg(feature = "component-browser-registration")]
    &browser_registration::BrowserRegistration,
    #[cfg(feature = "component-license")]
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

pub(crate) fn desktop_entries(config: &BuildConfig, apply: &mut dyn FnMut(&str, &str)) {
    for component in COMPONENTS {
        if component.enabled(config) {
            component.desktop_entries(config, apply);
        }
    }
}
