use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::validation::Validation;
use crate::windows::registry::{self, RegistryProbe};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    checks: BTreeMap<String, CustomCheck>,
}

impl Config {
    pub(crate) fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        for (id, check) in &self.checks {
            let field = format!("components.runtime-dependencies.checks.{id}");
            validation.check(validate_text(&field, id));
            if let Some(label) = &check.label {
                validation.check(validate_text(&format!("{field}.label"), label));
            }
            if let Some(message) = &check.message {
                validation.check(validate_text(&format!("{field}.message"), message));
            }
            if let Some(url) = &check.url {
                validation.check(validate_url(&format!("{field}.url"), url));
            }
            if check.registry.is_empty() {
                validation.push(anyhow!("{field}.registry must not be empty"));
            }
            for (index, probe) in check.registry.iter().enumerate() {
                let probe_field = format!("{field}.registry[{index}]");
                validation.check(registry::validate_probe(&probe_field, probe));
            }
        }
        validation.finish()
    }

    fn runtime_checks(&self) -> Vec<RuntimeCheck> {
        self.checks
            .iter()
            .map(|(id, check)| custom_check(id, check))
            .collect()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct CustomCheck {
    label: Option<String>,
    message: Option<String>,
    url: Option<String>,
    registry: Vec<RegistryProbe>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeCheck {
    pub(crate) message: String,
    pub(crate) probes: Vec<RegistryProbe>,
}

pub(super) const SPEC: Component = Component {
    name: "runtime_dependencies",
    enabled,
    format_support: FormatSupport::WindowsPackage,
    validate: Some(validate),
    windows_runtime_checks: Some(windows_runtime_checks),
    ..Component::DEFAULT
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.runtime_dependencies.is_some()
}

fn validate(config: &BreadboxConfig, _root: &Path, _formats: &[Format]) -> Result<()> {
    match &config.components.runtime_dependencies {
        Some(checks) => checks.validate(),
        None => Ok(()),
    }
}

fn windows_runtime_checks(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<Vec<RuntimeCheck>> {
    if !formats.iter().copied().any(Format::is_windows_package) {
        return Ok(Vec::new());
    }
    Ok(match &config.components.runtime_dependencies {
        Some(checks) => checks.runtime_checks(),
        None => Vec::new(),
    })
}

fn custom_check(id: &str, check: &CustomCheck) -> RuntimeCheck {
    let label = check.label.as_deref().unwrap_or(id);
    let mut message = check
        .message
        .clone()
        .unwrap_or_else(|| format!("{label} is required."));
    if let Some(url) = &check.url {
        message.push_str(&format!(
            " Please install it from {url}, then run this installer again."
        ));
    }
    RuntimeCheck {
        message,
        probes: check.registry.clone(),
    }
}

fn validate_text(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() || value != value.trim() || value.chars().any(char::is_control) {
        bail!("{field} must not be empty or contain surrounding whitespace or control characters");
    }
    Ok(())
}

fn validate_url(field: &str, value: &str) -> Result<()> {
    validate_text(field, value)?;
    if !value.starts_with("https://") {
        bail!("{field} must start with https://");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;
    use crate::windows::registry::RegistryRoot;

    const WEBVIEW2: &str = r#"
        [components.runtime-dependencies.checks.webview2]
        label = "Microsoft Edge WebView2 Runtime"
        url = "https://go.microsoft.com/fwlink/p/?LinkId=2124703"

        [[components.runtime-dependencies.checks.webview2.registry]]
        root = "hklm"
        subkey = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
        name = "pv"
        reject = "0.0.0.0"

        [[components.runtime-dependencies.checks.webview2.registry]]
        root = "hklm32"
        subkey = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
        name = "pv"
        reject = "0.0.0.0"

        [[components.runtime-dependencies.checks.webview2.registry]]
        root = "hkcu"
        subkey = 'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
        name = "pv"
        reject = "0.0.0.0"
    "#;

    fn windows() -> [Format; 1] {
        [Format::from_str("inno").unwrap()]
    }

    fn linux() -> [Format; 1] {
        [Format::from_str("deb").unwrap()]
    }

    #[test]
    fn parses_declarative_webview2_check() {
        let config: BreadboxConfig = toml::from_str(WEBVIEW2).unwrap();
        let runtime = config.components.runtime_dependencies.as_ref().unwrap();
        runtime.validate().unwrap();
        let checks = windows_runtime_checks(&config, &windows()).unwrap();
        assert_eq!(checks.len(), 1);
        assert_eq!(
            checks[0].message,
            "Microsoft Edge WebView2 Runtime is required. Please install it from https://go.microsoft.com/fwlink/p/?LinkId=2124703, then run this installer again."
        );
        assert_eq!(checks[0].probes.len(), 3);
        assert_eq!(checks[0].probes[0].root, RegistryRoot::Hklm);
        assert_eq!(checks[0].probes[1].root, RegistryRoot::Hklm32);
        assert_eq!(checks[0].probes[2].root, RegistryRoot::Hkcu);
        assert!(
            checks[0]
                .probes
                .iter()
                .all(|probe| probe.name == "pv" && probe.reject.as_deref() == Some("0.0.0.0"))
        );
        assert!(
            windows_runtime_checks(&config, &linux())
                .unwrap()
                .is_empty()
        );
        crate::components::validate(&config, Path::new("/project"), &windows()).unwrap();
        assert_eq!(
            crate::components::windows_runtime_checks(&config, &windows()).unwrap(),
            checks
        );
    }

    #[test]
    fn accepts_uppercase_root_aliases_and_quoted_messages() {
        let config: BreadboxConfig = toml::from_str(
            r#"
            [components.runtime-dependencies.checks.custom]
            message = 'Install "Example Runtime" before continuing.'
            url = "https://example.com/download"

            [[components.runtime-dependencies.checks.custom.registry]]
            root = "HKLM64"
            subkey = 'SOFTWARE\Example'
            name = "Version"
            "#,
        )
        .unwrap();
        let runtime = config.components.runtime_dependencies.as_ref().unwrap();
        runtime.validate().unwrap();
        let checks = windows_runtime_checks(&config, &windows()).unwrap();
        assert_eq!(checks[0].probes[0].root, RegistryRoot::Hklm64);
        assert_eq!(
            checks[0].message,
            "Install \"Example Runtime\" before continuing. Please install it from https://example.com/download, then run this installer again."
        );
        assert_eq!(checks[0].probes[0].reject, None);
    }

    #[test]
    fn enabled_follows_component_presence() {
        let mut components = ComponentsConfig::default();
        assert!(!enabled(&components));
        components.runtime_dependencies = Some(Config::default());
        assert!(enabled(&components));
    }

    #[test]
    fn accepts_hyphenated_and_reserved_check_ids() {
        let config: BreadboxConfig = toml::from_str(
            r#"
            [components.runtime-dependencies.checks.webview2-runtime]
            [[components.runtime-dependencies.checks.webview2-runtime.registry]]
            root = "hklm"
            subkey = "Software\\Example"
            name = "pv"

            [components.runtime-dependencies.checks.or]
            [[components.runtime-dependencies.checks.or.registry]]
            root = "hkcu"
            subkey = "Software\\Example"
            name = "pv"
            "#,
        )
        .unwrap();
        let runtime = config.components.runtime_dependencies.as_ref().unwrap();
        runtime.validate().unwrap();
        assert_eq!(
            windows_runtime_checks(&config, &windows()).unwrap().len(),
            2
        );
    }

    #[test]
    fn rejects_invalid_checks() {
        for source in [
            "[components.runtime-dependencies.checks.\" \"]",
            "[components.runtime-dependencies.checks.\"bad\\nname\"]",
            "[components.runtime-dependencies.checks.bad]\nurl = \"http://example.com\"",
            "[components.runtime-dependencies.checks.bad]\nlabel = \"it\\n's bad\"",
            "[components.runtime-dependencies.checks.bad]",
            "[components.runtime-dependencies.checks.bad]\n[[components.runtime-dependencies.checks.bad.registry]]\nsubkey = \"Software\"\nname = \"pv\"",
            "[components.runtime-dependencies.checks.bad]\n[[components.runtime-dependencies.checks.bad.registry]]\nroot = \"hka\"\nsubkey = \"Software\"\nname = \"pv\"",
            "[components.runtime-dependencies.checks.bad]\n[[components.runtime-dependencies.checks.bad.registry]]\nsubkey = \" \"\nname = \"pv\"",
            "[components.runtime-dependencies.checks.bad]\n[[components.runtime-dependencies.checks.bad.registry]]\nsubkey = \"Software\"\nname = \"pv\"\nreject = '0\"0'",
        ] {
            let config: BreadboxConfig = toml::from_str(source).unwrap();
            assert!(
                config
                    .components
                    .runtime_dependencies
                    .as_ref()
                    .unwrap()
                    .validate()
                    .is_err(),
                "expected error for {source}"
            );
        }
    }
}
