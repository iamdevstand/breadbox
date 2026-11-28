use anyhow::Result;
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components::Component;
use crate::linux::desktop::DesktopEntries;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Config {
    pub enabled: bool,
}

pub struct BrowserRegistration;

impl Component for BrowserRegistration {
    fn enabled(&self, config: &BuildConfig) -> bool {
        config.breadbox.components.browser_registration.enabled
    }

    fn desktop_entries(&self, config: &BuildConfig, entries: &mut DesktopEntries) -> Result<()> {
        entries.set_scalar("Exec", format!("{} %u", config.manifest.binary_name))?;
        entries.extend_list(
            "MimeType",
            ["x-scheme-handler/http", "x-scheme-handler/https"],
        )?;
        Ok(())
    }
}
