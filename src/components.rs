#[cfg(feature = "component-browser-registration")]
pub(crate) mod browser_registration;

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct ComponentsConfig {
    #[cfg(feature = "component-browser-registration")]
    pub browser_registration: browser_registration::Config,
}

pub(crate) trait Component: Sync {
    fn enabled(&self, config: &BuildConfig) -> bool;

    fn validate(&self, _config: &BreadboxConfig, _root: &Path) -> Result<()> {
        Ok(())
    }

    fn prepare(&self, _config: &BuildConfig, _temp: &Path) -> Result<()> {
        Ok(())
    }

    fn desktop_entries(&self, _config: &BuildConfig, _apply: &mut dyn FnMut(&str, &str)) {}
}

static COMPONENTS: &[&dyn Component] = &[
    #[cfg(feature = "component-browser-registration")]
    &browser_registration::BrowserRegistration,
];

pub(crate) fn validate(config: &BreadboxConfig, root: &Path) -> Result<()> {
    for component in COMPONENTS {
        component.validate(config, root)?;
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

pub(crate) fn desktop_entries(config: &BuildConfig, apply: &mut dyn FnMut(&str, &str)) {
    for component in COMPONENTS {
        if component.enabled(config) {
            component.desktop_entries(config, apply);
        }
    }
}
