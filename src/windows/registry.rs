//! Windows registry model shared by config, components and format backends.
//!
//! This module defines typed registry roots/kinds/values plus validation helpers.
//! Backend-specific rendering lives in format modules (Inno/WiX).

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::validation::Validation;

/// Base directory used by installed-path registry values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum InstallBase {
    #[default]
    App,
    #[serde(alias = "userappdata")]
    UserAppData,
    #[serde(alias = "commonappdata")]
    CommonAppData,
}

/// Registry hive/view selector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RegistryRoot {
    /// `HKEY_CLASSES_ROOT` using the target architecture's view.
    #[serde(alias = "HKCR")]
    Hkcr,
    /// `HKEY_CLASSES_ROOT` using the 32-bit view.
    #[serde(alias = "HKCR32")]
    Hkcr32,
    /// `HKEY_CLASSES_ROOT` using the 64-bit view.
    #[serde(alias = "HKCR64")]
    Hkcr64,
    /// `HKEY_CURRENT_USER` using the target architecture's view.
    #[serde(alias = "HKCU")]
    Hkcu,
    /// `HKEY_CURRENT_USER` using the 32-bit view.
    #[serde(alias = "HKCU32")]
    Hkcu32,
    /// `HKEY_CURRENT_USER` using the 64-bit view.
    #[serde(alias = "HKCU64")]
    Hkcu64,
    /// `HKEY_LOCAL_MACHINE` using the target architecture's view.
    #[serde(alias = "HKLM")]
    Hklm,
    /// `HKEY_LOCAL_MACHINE` using the 32-bit view.
    #[serde(alias = "HKLM32")]
    Hklm32,
    /// `HKEY_LOCAL_MACHINE` using the 64-bit view.
    #[serde(alias = "HKLM64")]
    Hklm64,
    /// Scope-dependent alias: `HKLM` per-machine or `HKCU` per-user. Valid only
    /// for registry values written by an installer, not for registry searches,
    /// which require a concrete hive.
    #[default]
    #[serde(alias = "HKA")]
    Hka,
    /// `HKA` using the 32-bit view.
    #[serde(alias = "HKA32")]
    Hka32,
    /// `HKA` using the 64-bit view.
    #[serde(alias = "HKA64")]
    Hka64,
    /// `HKEY_USERS` using the target architecture's view.
    #[serde(alias = "HKU")]
    Hku,
    /// `HKEY_USERS` using the 32-bit view.
    #[serde(alias = "HKU32")]
    Hku32,
    /// `HKEY_USERS` using the 64-bit view.
    #[serde(alias = "HKU64")]
    Hku64,
    /// `HKEY_CURRENT_CONFIG` (active hardware profile alias). Inno supports it.
    /// WiX/MSI supports neither writing nor searching it.
    #[serde(alias = "HKCC")]
    Hkcc,
    /// `HKCC` using the 32-bit view.
    #[serde(alias = "HKCC32")]
    Hkcc32,
    /// `HKCC` using the 64-bit view.
    #[serde(alias = "HKCC64")]
    Hkcc64,
}

impl RegistryRoot {
    pub(crate) fn is_64bit(self) -> bool {
        matches!(
            self,
            Self::Hkcr64 | Self::Hkcu64 | Self::Hklm64 | Self::Hka64 | Self::Hku64 | Self::Hkcc64
        )
    }
}

/// Registry value data type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RegistryValueKind {
    #[default]
    String,
    #[serde(alias = "expandsz")]
    ExpandString,
    Dword,
    Qword,
    Binary,
    None,
}

/// Backend-mapped registry write/delete behavior flags.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RegistryFlag {
    #[serde(alias = "createvalueifdoesntexist")]
    CreateValueIfDoesntExist,
    #[serde(alias = "deletekey")]
    DeleteKey,
    #[serde(alias = "deletevalue")]
    DeleteValue,
    #[serde(alias = "noerror")]
    NoError,
    #[serde(alias = "preservestringtype")]
    PreserveStringType,
    #[serde(alias = "uninsdeletekey")]
    UninsDeleteKey,
    #[serde(alias = "uninsdeletekeyifempty")]
    UninsDeleteKeyIfEmpty,
    #[serde(alias = "uninsdeletevalue")]
    UninsDeleteValue,
}

/// Path-based registry value payload resolved against an install base.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct InstalledPathValue {
    #[serde(default)]
    pub(crate) base: InstallBase,
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) args: Option<String>,
}

/// Registry value payload: literal text or installed-path reference.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RegistryValueData {
    Text(String),
    InstalledPath(InstalledPathValue),
}

/// A registry value entry to be written by a Windows installer.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct RegistryValue {
    #[serde(default)]
    pub(crate) root: RegistryRoot,
    pub(crate) subkey: String,
    #[serde(default)]
    pub(crate) name: Option<String>,
    pub(crate) value: RegistryValueData,
    #[serde(default)]
    pub(crate) kind: RegistryValueKind,
    #[serde(default)]
    pub(crate) flags: Vec<RegistryFlag>,
    #[serde(default)]
    pub(crate) feature: Option<String>,
}

impl RegistryValue {
    /// Returns the referenced Windows feature id, if any.
    pub(crate) fn feature(&self) -> Option<&str> {
        self.feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
}

/// A registry value probe used by runtime dependency checks.
///
/// Probes must use a concrete hive (not `HKA`) and are validated for safe
/// rendering into installer condition expressions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct RegistryProbe {
    pub(crate) root: RegistryRoot,
    pub(crate) subkey: String,
    pub(crate) name: String,
    pub(crate) reject: Option<String>,
}

/// Validates a registry probe for runtime-check usage.
pub(crate) fn validate_probe(field: &str, probe: &RegistryProbe) -> Result<()> {
    let mut validation = Validation::new();
    match probe.root {
        RegistryRoot::Hka | RegistryRoot::Hka32 | RegistryRoot::Hka64 => {
            validation.push(anyhow!(
                "{field}.root must be a concrete registry root. 'hka' is only valid for install values"
            ));
        }
        RegistryRoot::Hkcc | RegistryRoot::Hkcc32 | RegistryRoot::Hkcc64 => {
            validation.push(anyhow!(
                "{field}.root 'hkcc' cannot be used for registry probes. Use a concrete HKCR, HKCU, HKLM, or HKU root"
            ));
        }
        _ => {}
    }
    validation.check(validate_probe_text(
        &format!("{field}.subkey"),
        &probe.subkey,
    ));
    validation.check(validate_probe_text(&format!("{field}.name"), &probe.name));
    if let Some(reject) = &probe.reject {
        validation.check(validate_probe_text(&format!("{field}.reject"), reject));
        if reject.contains('"') {
            validation.push(anyhow!(
                "{field}.reject must not contain '\"' because MSI conditions cannot escape quotes"
            ));
        }
    }
    validation.finish()
}

fn validate_probe_text(field: &str, value: &str) -> Result<()> {
    validate_line(field, value)?;
    if value.trim().is_empty() || value != value.trim() || value.chars().any(char::is_control) {
        bail!("{field} must not be empty or contain surrounding whitespace or control characters");
    }
    Ok(())
}

pub(crate) fn validate_value(id: &str, value: &RegistryValue) -> Result<()> {
    if value
        .feature
        .as_deref()
        .is_some_and(|feature| feature.trim().is_empty())
    {
        bail!("install.windows.registry.{id} has empty feature");
    }
    validate_line(
        &format!("install.windows.registry.{id} subkey"),
        &value.subkey,
    )?;
    if value.subkey.trim().is_empty() {
        bail!("install.windows.registry.{id} has empty subkey");
    }
    if let Some(name) = &value.name {
        validate_line(&format!("install.windows.registry.{id} name"), name)?;
    }

    match &value.value {
        RegistryValueData::Text(text) => {
            validate_line(&format!("install.windows.registry.{id} value"), text)?;
            match value.kind {
                RegistryValueKind::Dword => {
                    if parse_integer(text)? > u64::from(u32::MAX) {
                        bail!("install.windows.registry.{id} dword value is out of range");
                    }
                }
                RegistryValueKind::Qword => {
                    parse_integer(text)?;
                }
                RegistryValueKind::Binary => {
                    parse_binary_bytes(text)?;
                }
                RegistryValueKind::String
                | RegistryValueKind::ExpandString
                | RegistryValueKind::None => {}
            }
        }
        RegistryValueData::InstalledPath(value_ref) => {
            if !matches!(
                value.kind,
                RegistryValueKind::String | RegistryValueKind::ExpandString
            ) {
                bail!("install.windows.registry.{id} installed-path value requires string kind");
            }
            validate_line(
                &format!("install.windows.registry.{id} path"),
                &value_ref.path,
            )?;
            if value_ref.path.trim().is_empty() {
                bail!("install.windows.registry.{id} has empty path");
            }
            validate_relative_path(id, &value_ref.path)?;
            if let Some(args) = &value_ref.args {
                validate_line(&format!("install.windows.registry.{id} args"), args)?;
            }
        }
    }
    Ok(())
}

fn validate_line(label: &str, value: &str) -> Result<()> {
    if value
        .chars()
        .any(|character| matches!(character, '\r' | '\n'))
    {
        bail!("{label} cannot contain newlines");
    }
    Ok(())
}

fn validate_relative_path(id: &str, value: &str) -> Result<()> {
    if !super::path::is_relative(value) {
        bail!("install.windows.registry.{id} path must be a relative path without '.' or '..'");
    }
    Ok(())
}

/// Parses a decimal or `0x`-prefixed unsigned integer.
pub(crate) fn parse_integer(value: &str) -> Result<u64> {
    parse_integer_radix(value).map(|(number, _)| number)
}

/// Parses an unsigned integer and reports whether hex notation was used.
pub(crate) fn parse_integer_radix(value: &str) -> Result<(u64, bool)> {
    let value = value.trim();
    let (parsed, hex) = if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        (u64::from_str_radix(hex, 16), true)
    } else {
        (value.parse::<u64>(), false)
    };
    parsed
        .map(|number| (number, hex))
        .map_err(|_| anyhow!("value '{value}' is not an unsigned integer"))
}

/// Parses a hex-byte list (comma/whitespace separated) into normalized lowercase bytes.
pub(crate) fn parse_binary_bytes(value: &str) -> Result<Vec<String>> {
    let bytes = value
        .split(|character: char| character == ',' || character.is_whitespace())
        .filter(|byte| !byte.is_empty())
        .collect::<Vec<_>>();
    if bytes.is_empty() {
        bail!("binary value is empty");
    }
    for byte in &bytes {
        if byte.len() != 2 || !byte.chars().all(|character| character.is_ascii_hexdigit()) {
            bail!("binary value has invalid byte '{byte}'");
        }
    }
    Ok(bytes.iter().map(|byte| byte.to_ascii_lowercase()).collect())
}

/// Creates the per-install-format marker registry value.
pub(crate) fn install_marker(
    app_name: &str,
    publisher: Option<&str>,
    format: &str,
) -> RegistryValue {
    RegistryValue {
        root: RegistryRoot::Hka,
        subkey: install_marker_subkey(app_name, publisher),
        name: Some("InstallFormat".to_string()),
        value: RegistryValueData::Text(format.to_string()),
        kind: RegistryValueKind::String,
        flags: vec![RegistryFlag::UninsDeleteValue],
        feature: None,
    }
}

/// Collects config, component and install-marker registry values for a Windows format.
pub(crate) fn collect(
    context: &crate::pipeline::BuildContext,
    format: &str,
) -> Result<Vec<RegistryValue>> {
    let mut registry = context
        .config
        .breadbox
        .install
        .windows
        .as_ref()
        .map(|files| files.registry().values().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    registry.extend(crate::components::windows_registry(context)?);
    registry.push(install_marker(
        context.config.app_name(),
        context.config.breadbox.publisher(),
        format,
    ));
    Ok(registry)
}

/// Computes the registry subkey used for install marker values.
pub(crate) fn install_marker_subkey(app_name: &str, publisher: Option<&str>) -> String {
    let publisher = publisher.map(str::trim).filter(|value| !value.is_empty());
    match publisher {
        Some(publisher) => format!(r"Software\{publisher}\{app_name}"),
        None => format!(r"Software\{app_name}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_is_64bit() {
        assert!(RegistryRoot::Hklm64.is_64bit());
        assert!(!RegistryRoot::Hklm32.is_64bit());
        assert!(!RegistryRoot::Hklm.is_64bit());
    }

    #[test]
    fn validates_probes() {
        let valid = RegistryProbe {
            root: RegistryRoot::Hklm32,
            subkey: "SOFTWARE\\Example".to_string(),
            name: "pv".to_string(),
            reject: Some("0.0.0.0".to_string()),
        };
        validate_probe("probe", &valid).unwrap();

        for mutated in [
            RegistryProbe {
                root: RegistryRoot::Hka,
                ..valid.clone()
            },
            RegistryProbe {
                root: RegistryRoot::Hkcc,
                ..valid.clone()
            },
            RegistryProbe {
                root: RegistryRoot::Hkcc64,
                ..valid.clone()
            },
            RegistryProbe {
                subkey: " ".to_string(),
                ..valid.clone()
            },
            RegistryProbe {
                name: "pv\n".to_string(),
                ..valid.clone()
            },
            RegistryProbe {
                reject: Some("0\"0".to_string()),
                ..valid
            },
        ] {
            assert!(validate_probe("probe", &mutated).is_err());
        }
    }
}
