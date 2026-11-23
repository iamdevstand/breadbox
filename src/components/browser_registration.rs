use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components::Component;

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

    fn desktop_entries(&self, config: &BuildConfig, apply: &mut dyn FnMut(&str, &str)) {
        apply("Exec", &format!("{} %u", config.manifest.binary_name));
        apply("MimeType", "x-scheme-handler/http;x-scheme-handler/https;");
    }
}
