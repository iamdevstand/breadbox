use std::collections::BTreeMap;

use anyhow::Result;
use serde::Deserialize;

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::config::BreadboxConfig;
use crate::formats::Format;
use crate::windows::environment::{ComponentEnvironmentEntry, EnvironmentEntry, EnvironmentPart};
use crate::windows::feature::WindowsFeature;

const FEATURE_ID: &str = "add_to_path";
const COMPONENT_ENV_ID: &str = "component_add_to_path";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    mode: Mode,
}

impl Config {
    fn default_enabled(&self) -> Option<bool> {
        match self.mode {
            Mode::Off | Mode::Forced => None,
            Mode::DefaultOff => Some(false),
            Mode::DefaultOn => Some(true),
        }
    }

    fn feature(&self) -> Option<&'static str> {
        match self.mode {
            Mode::Off => None,
            Mode::DefaultOff | Mode::DefaultOn => Some(FEATURE_ID),
            Mode::Forced => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Mode {
    Off,
    #[default]
    DefaultOff,
    DefaultOn,
    Forced,
}

pub(super) const SPEC: Component = Component {
    name: "add_to_path",
    enabled,
    format_support: FormatSupport::WindowsPackage,
    validate: None,
    prepare: None,
    stage_linux: None,
    windows_files: None,
    windows_registry: None,
    windows_features: Some(windows_features),
    windows_environment: Some(windows_environment),
    desktop_entries: None,
};

fn enabled(components: &ComponentsConfig) -> bool {
    components
        .add_to_path
        .as_ref()
        .is_some_and(|config| config.mode != Mode::Off)
}

fn has_windows_package(formats: &[Format]) -> bool {
    formats.iter().any(|format| format.is_windows_package())
}

fn windows_features(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<BTreeMap<String, WindowsFeature>> {
    let mut features = BTreeMap::new();
    if has_windows_package(formats)
        && let Some(default_enabled) = config
            .components
            .add_to_path
            .as_ref()
            .and_then(Config::default_enabled)
    {
        features.insert(
            FEATURE_ID.to_owned(),
            WindowsFeature::new(
                "Add to PATH",
                Some("Add the application directory to PATH".to_owned()),
                default_enabled,
            ),
        );
    }
    Ok(features)
}

fn windows_environment(
    config: &BreadboxConfig,
    formats: &[Format],
) -> Result<Vec<ComponentEnvironmentEntry>> {
    let Some(add_to_path) = config.components.add_to_path.as_ref() else {
        return Ok(Vec::new());
    };
    if add_to_path.mode == Mode::Off || !has_windows_package(formats) {
        return Ok(Vec::new());
    }
    Ok(vec![ComponentEnvironmentEntry {
        id: COMPONENT_ENV_ID.to_owned(),
        entry: EnvironmentEntry {
            name: "PATH".to_owned(),
            value: "{app}\\bin".to_owned(),
            feature: add_to_path.feature().map(str::to_owned),
            part: Some(EnvironmentPart::Last),
        },
    }])
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;
    use crate::windows::environment::is_path_name;

    fn breadbox(mode: Mode) -> BreadboxConfig {
        let mut config = BreadboxConfig::default();
        config.components.add_to_path = Some(Config { mode });
        config
    }

    #[test]
    fn mode_deserializes_from_kebab_case() {
        let config: BreadboxConfig = toml::from_str("[components.add-to-path]").unwrap();
        assert_eq!(
            config.components.add_to_path.as_ref().unwrap().mode,
            Mode::DefaultOff
        );

        for (value, expected) in [
            ("off", Mode::Off),
            ("default-off", Mode::DefaultOff),
            ("default-on", Mode::DefaultOn),
            ("forced", Mode::Forced),
        ] {
            let config: BreadboxConfig =
                toml::from_str(&format!("[components.add-to-path]\nmode = \"{value}\"")).unwrap();
            assert_eq!(
                config.components.add_to_path.as_ref().unwrap().mode,
                expected
            );
        }

        assert!(
            toml::from_str::<BreadboxConfig>("[components.add-to-path]\nmode = \"always\"")
                .is_err()
        );
        assert!(
            toml::from_str::<BreadboxConfig>("[components.add-to-path]\ndefault-enabled = true")
                .is_err()
        );
    }

    #[test]
    fn enabled_follows_component_mode() {
        let mut components = ComponentsConfig::default();
        assert!(!enabled(&components));

        for (mode, expected) in [
            (Mode::Off, false),
            (Mode::DefaultOff, true),
            (Mode::DefaultOn, true),
            (Mode::Forced, true),
        ] {
            components.add_to_path = Some(Config { mode });
            assert_eq!(enabled(&components), expected);
        }
    }

    #[test]
    fn windows_features_and_environment_follow_mode() {
        let windows = [Format::from_str("inno").unwrap()];
        let linux = [Format::from_str("deb").unwrap()];

        for (mode, feature_default, env_feature) in [
            (Mode::Off, None, None),
            (Mode::DefaultOff, Some(false), Some(FEATURE_ID)),
            (Mode::DefaultOn, Some(true), Some(FEATURE_ID)),
            (Mode::Forced, None, None),
        ] {
            let config = breadbox(mode);
            let features = windows_features(&config, &windows).unwrap();
            let entries = windows_environment(&config, &windows).unwrap();

            assert!(windows_features(&config, &linux).unwrap().is_empty());
            assert!(windows_environment(&config, &linux).unwrap().is_empty());

            match feature_default {
                Some(default_enabled) => {
                    let feature = features.get(FEATURE_ID).unwrap();
                    assert_eq!(feature.title(), "Add to PATH");
                    assert_eq!(feature.default_enabled(), default_enabled);
                }
                None => assert!(features.is_empty()),
            }

            if mode == Mode::Off {
                assert!(entries.is_empty());
                continue;
            }

            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].id, COMPONENT_ENV_ID);
            assert_eq!(entries[0].entry.name, "PATH");
            assert_eq!(entries[0].entry.value, "{app}\\bin");
            assert_eq!(entries[0].entry.feature.as_deref(), env_feature);
            assert_eq!(entries[0].entry.part, Some(EnvironmentPart::Last));
            assert!(is_path_name(&entries[0].entry.name));
        }
    }
}
