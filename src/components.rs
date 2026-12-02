mod browser_registration;
mod license;

use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::desktop::DesktopEntries;
use crate::linux::staging::StagedInstallFile;

static COMPONENTS: &[Component] = &[browser_registration::SPEC, license::SPEC];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct ComponentsConfig {
    pub(crate) browser_registration: browser_registration::Config,
    pub(crate) license: license::Config,
}

type ValidateFn = fn(&BreadboxConfig, &Path, &[Format]) -> Result<()>;
type PrepareFn = fn(&BuildConfig, &Path) -> Result<()>;
type StageLinuxFn = fn(&BuildConfig, &Path, Format, &mut Vec<StagedInstallFile>) -> Result<()>;
type DesktopEntriesFn = fn(&BuildConfig, &mut DesktopEntries) -> Result<()>;

#[derive(Clone, Copy)]
struct Component {
    enabled: fn(&ComponentsConfig) -> bool,
    validate: Option<ValidateFn>,
    prepare: Option<PrepareFn>,
    stage_linux: Option<StageLinuxFn>,
    desktop_entries: Option<DesktopEntriesFn>,
}

fn enabled_components(components: &ComponentsConfig) -> impl Iterator<Item = &'static Component> {
    COMPONENTS
        .iter()
        .filter(|component| (component.enabled)(components))
}

pub(crate) fn validate(config: &BreadboxConfig, root: &Path, formats: &[Format]) -> Result<()> {
    for component in enabled_components(&config.components) {
        if let Some(validate) = component.validate {
            validate(config, root, formats)?;
        }
    }
    Ok(())
}

pub(crate) fn prepare(config: &BuildConfig, temp: &Path) -> Result<()> {
    for component in enabled_components(&config.breadbox.components) {
        if let Some(prepare) = component.prepare {
            prepare(config, temp)?;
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
    for component in enabled_components(&config.breadbox.components) {
        if let Some(stage_linux) = component.stage_linux {
            stage_linux(config, root, format, files)?;
        }
    }
    Ok(())
}

pub(crate) fn desktop_entries(config: &BuildConfig, entries: &mut DesktopEntries) -> Result<()> {
    for component in enabled_components(&config.breadbox.components) {
        if let Some(desktop_entries) = component.desktop_entries {
            desktop_entries(config, entries)?;
        }
    }
    Ok(())
}
