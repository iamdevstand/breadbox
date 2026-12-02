use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components::{Component, ComponentsConfig};
use crate::linux::desktop::DesktopEntries;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    enabled: bool,
}

pub(super) const SPEC: Component = Component {
    enabled,
    validate: None,
    prepare: None,
    stage_linux: None,
    desktop_entries: Some(desktop_entries),
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.browser_registration.enabled
}

fn desktop_entries(config: &BuildConfig, entries: &mut DesktopEntries) -> Result<()> {
    entries.set_scalar("Exec", format!("{} %u", config.manifest.binary_name))?;
    entries.extend_list(
        "MimeType",
        ["x-scheme-handler/http", "x-scheme-handler/https"],
    )?;
    Ok(())
}
