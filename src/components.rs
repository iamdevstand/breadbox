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
use crate::pipeline::BuildContext;
use crate::validation::Validation;

static COMPONENTS: &[Component] = &[browser_registration::SPEC, license::SPEC];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct ComponentsConfig {
    pub(crate) browser_registration: browser_registration::Config,
    pub(crate) license: license::Config,
}

type ValidateFn = fn(&BreadboxConfig, &Path, &[Format]) -> Result<()>;
type PrepareFn = fn(&BuildConfig, &Path) -> Result<()>;
type StageLinuxFn = fn(&BuildContext, &Path, &mut Vec<StagedInstallFile>) -> Result<()>;
type DesktopEntriesFn = fn(&BuildContext, &mut DesktopEntries) -> Result<()>;

#[derive(Clone, Copy)]
enum FormatSupport {
    LinuxPackages,
    #[allow(dead_code)]
    Formats(&'static [Format]),
}

impl FormatSupport {
    fn supports(self, format: Format) -> bool {
        match self {
            Self::LinuxPackages => format.is_linux_package(),
            Self::Formats(formats) => formats.contains(&format),
        }
    }
}

#[derive(Clone, Copy)]
struct Component {
    enabled: fn(&ComponentsConfig) -> bool,
    format_support: FormatSupport,
    validate: Option<ValidateFn>,
    prepare: Option<PrepareFn>,
    stage_linux: Option<StageLinuxFn>,
    desktop_entries: Option<DesktopEntriesFn>,
}

impl Component {
    fn is_enabled(&self, components: &ComponentsConfig, formats: &[Format]) -> bool {
        (self.enabled)(components) && self.supports_any(formats)
    }

    fn supports_any(&self, formats: &[Format]) -> bool {
        formats.iter().any(|format| self.supports(*format))
    }

    fn supports(&self, format: Format) -> bool {
        self.format_support.supports(format)
    }
}

fn enabled_components<'a>(
    components: &'a ComponentsConfig,
    formats: &'a [Format],
) -> impl Iterator<Item = &'static Component> + 'a {
    COMPONENTS
        .iter()
        .filter(move |component| component.is_enabled(components, formats))
}

pub(crate) fn validate(config: &BreadboxConfig, root: &Path, formats: &[Format]) -> Result<()> {
    let mut validation = Validation::new();
    for component in enabled_components(&config.components, formats) {
        if let Some(validate) = component.validate {
            validation.check(validate(config, root, formats));
        }
    }
    validation.finish()
}

pub(crate) fn prepare(config: &BuildConfig, temp: &Path) -> Result<()> {
    for component in enabled_components(&config.breadbox.components, &config.formats) {
        if let Some(prepare) = component.prepare {
            prepare(config, temp)?;
        }
    }
    Ok(())
}

pub(crate) fn stage_linux(
    context: &BuildContext,
    root: &Path,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    let formats = std::slice::from_ref(&context.format);
    for component in enabled_components(&context.config.breadbox.components, formats) {
        if let Some(stage_linux) = component.stage_linux {
            stage_linux(context, root, files)?;
        }
    }
    Ok(())
}

pub(crate) fn desktop_entries(context: &BuildContext, entries: &mut DesktopEntries) -> Result<()> {
    let formats = std::slice::from_ref(&context.format);
    for component in enabled_components(&context.config.breadbox.components, formats) {
        if let Some(desktop_entries) = component.desktop_entries {
            desktop_entries(context, entries)?;
        }
    }
    Ok(())
}
