mod add_to_path;
mod browser_registration;
mod completions;
mod license;
pub(crate) mod runtime_dependencies;
mod third_party_licenses;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::cancel;
use crate::components::runtime_dependencies::RuntimeCheck;
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::linux::desktop::DesktopEntries;
use crate::linux::staging::StagedInstallFile;
use crate::output;
use crate::pipeline::BuildContext;
use crate::validation::Validation;
use crate::windows::environment::{self, ComponentEnvironmentEntry};
use crate::windows::feature::{WindowsFeature, merge_features};
use crate::windows::install::ResolvedInstallFile;
use crate::windows::registry::{self, RegistryValue};

static COMPONENTS: &[Component] = &[
    browser_registration::SPEC,
    license::SPEC,
    third_party_licenses::SPEC,
    completions::SPEC,
    add_to_path::SPEC,
    runtime_dependencies::SPEC,
];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct ComponentsConfig {
    pub(crate) browser_registration: browser_registration::Config,
    pub(crate) license: license::Config,
    pub(crate) third_party_licenses: Option<third_party_licenses::Config>,
    pub(crate) completions: Option<completions::Config>,
    pub(crate) add_to_path: Option<add_to_path::Config>,
    pub(crate) runtime_dependencies: Option<runtime_dependencies::Config>,
}

type ValidateFn = fn(&BreadboxConfig, &Path, &[Format]) -> Result<()>;
type PrepareFn = fn(&BuildConfig, &Path) -> Result<()>;
type StageLinuxFn = fn(&BuildContext, &Path, &mut Vec<StagedInstallFile>) -> Result<()>;
type WindowsFilesFn = fn(&BuildContext, &mut Vec<ResolvedInstallFile>) -> Result<()>;
type WindowsRegistryFn = fn(&BuildContext, &mut Vec<RegistryValue>) -> Result<()>;
type WindowsEnvironmentFn =
    fn(&BreadboxConfig, &[Format]) -> Result<Vec<ComponentEnvironmentEntry>>;
type DesktopEntriesFn = fn(&BuildContext, &mut DesktopEntries) -> Result<()>;
type WindowsFeaturesFn = fn(&BreadboxConfig, &[Format]) -> Result<BTreeMap<String, WindowsFeature>>;
type WindowsRuntimeChecksFn = fn(&BreadboxConfig, &[Format]) -> Result<Vec<RuntimeCheck>>;

#[derive(Clone, Copy)]
enum FormatSupport {
    AnyPackage,
    WindowsPackage,
}

impl FormatSupport {
    fn supports(self, format: Format) -> bool {
        match self {
            Self::AnyPackage => format.is_linux_package() || format.is_windows_package(),
            Self::WindowsPackage => format.is_windows_package(),
        }
    }
}

#[derive(Clone, Copy)]
struct Component {
    name: &'static str,
    enabled: fn(&ComponentsConfig) -> bool,
    format_support: FormatSupport,
    validate: Option<ValidateFn>,
    prepare: Option<PrepareFn>,
    stage_linux: Option<StageLinuxFn>,
    windows_files: Option<WindowsFilesFn>,
    windows_registry: Option<WindowsRegistryFn>,
    windows_features: Option<WindowsFeaturesFn>,
    windows_environment: Option<WindowsEnvironmentFn>,
    desktop_entries: Option<DesktopEntriesFn>,
    windows_runtime_checks: Option<WindowsRuntimeChecksFn>,
}

impl Component {
    // Base for `..Component::DEFAULT` in const SPEC literals: omitted hooks stay None,
    // so adding a hook only touches the component that implements it. This must be a
    // const because Default::default() cannot be called in const context. The placeholder
    // name/enabled values must never be used by real specs.
    const DEFAULT: Self = Self {
        name: "",
        enabled: |_| false,
        format_support: FormatSupport::AnyPackage,
        validate: None,
        prepare: None,
        stage_linux: None,
        windows_files: None,
        windows_registry: None,
        windows_features: None,
        windows_environment: None,
        windows_runtime_checks: None,
        desktop_entries: None,
    };

    fn temp(&self, temp: &Path) -> PathBuf {
        assert!(
            self.prepare.is_some(),
            "component '{}' has no prepare hook",
            self.name
        );
        temp.join("components").join(self.name)
    }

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
        let Some(prepare) = component.prepare else {
            continue;
        };
        cancel::abort_if_requested()?;
        let dir = component.temp(temp);
        fs::create_dir_all(&dir).with_context(|| {
            format!("cannot create component temp directory: {}", dir.display())
        })?;
        output::prepare_start(component.name);
        let started = Instant::now();
        let result = prepare(config, &dir);
        output::prepare_finish(component.name, started.elapsed());
        result?;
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

pub(crate) fn windows_files(context: &BuildContext) -> Result<Vec<ResolvedInstallFile>> {
    let mut files = Vec::new();
    let formats = std::slice::from_ref(&context.format);
    for component in enabled_components(&context.config.breadbox.components, formats) {
        if let Some(windows_files) = component.windows_files {
            windows_files(context, &mut files)?;
        }
    }
    Ok(files)
}

pub(crate) fn windows_registry(context: &BuildContext) -> Result<Vec<RegistryValue>> {
    let mut entries = Vec::new();
    let formats = std::slice::from_ref(&context.format);
    for component in enabled_components(&context.config.breadbox.components, formats) {
        if let Some(windows_registry) = component.windows_registry {
            windows_registry(context, &mut entries)?;
        }
    }
    for (index, entry) in entries.iter().enumerate() {
        registry::validate_value(&format!("component.{index}"), entry)?;
    }
    Ok(entries)
}

pub(crate) fn windows_features(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<BTreeMap<String, WindowsFeature>> {
    let mut features = BTreeMap::new();
    for component in enabled_components(&config.components, formats) {
        if let Some(windows_features) = component.windows_features {
            merge_features(&mut features, windows_features(config, formats)?)?;
        }
    }
    Ok(features)
}

pub(crate) fn windows_environment(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<Vec<ComponentEnvironmentEntry>> {
    let mut entries = Vec::new();
    for component in enabled_components(&config.components, formats) {
        if let Some(windows_environment) = component.windows_environment {
            entries.extend(windows_environment(config, formats)?);
        }
    }
    for entry in &entries {
        environment::validate_entry(&entry.id, &entry.entry)?;
    }
    Ok(entries)
}

pub(crate) fn windows_runtime_checks(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<Vec<RuntimeCheck>> {
    let mut checks = Vec::new();
    for component in enabled_components(&config.components, formats) {
        if let Some(runtime_checks) = component.windows_runtime_checks {
            checks.extend(runtime_checks(config, formats)?);
        }
    }
    Ok(checks)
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
