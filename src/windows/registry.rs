use std::path::{Component, Path};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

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

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RegistryRoot {
    #[serde(alias = "HKCR")]
    Hkcr,
    #[serde(alias = "HKCR32")]
    Hkcr32,
    #[serde(alias = "HKCR64")]
    Hkcr64,
    #[serde(alias = "HKCU")]
    Hkcu,
    #[serde(alias = "HKCU32")]
    Hkcu32,
    #[serde(alias = "HKCU64")]
    Hkcu64,
    #[serde(alias = "HKLM")]
    Hklm,
    #[serde(alias = "HKLM32")]
    Hklm32,
    #[serde(alias = "HKLM64")]
    Hklm64,
    #[default]
    #[serde(alias = "HKA")]
    Hka,
    #[serde(alias = "HKA32")]
    Hka32,
    #[serde(alias = "HKA64")]
    Hka64,
    #[serde(alias = "HKU")]
    Hku,
    #[serde(alias = "HKU32")]
    Hku32,
    #[serde(alias = "HKU64")]
    Hku64,
    #[serde(alias = "HKCC")]
    Hkcc,
    #[serde(alias = "HKCC32")]
    Hkcc32,
    #[serde(alias = "HKCC64")]
    Hkcc64,
}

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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct InstalledPathValue {
    #[serde(default)]
    pub(crate) base: InstallBase,
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) args: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RegistryValueData {
    Text(String),
    InstalledPath(InstalledPathValue),
}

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
    pub(crate) fn feature(&self) -> Option<&str> {
        self.feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }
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
    let path = Path::new(value);
    if value.trim().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_)
                    | Component::RootDir
                    | Component::ParentDir
                    | Component::CurDir
            )
        })
    {
        bail!("install.windows.registry.{id} path must be a relative path without '.' or '..'");
    }
    Ok(())
}

pub(crate) fn parse_integer(value: &str) -> Result<u64> {
    parse_integer_radix(value).map(|(number, _)| number)
}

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

pub(crate) fn install_marker_subkey(app_name: &str, publisher: Option<&str>) -> String {
    let publisher = publisher.map(str::trim).filter(|value| !value.is_empty());
    match publisher {
        Some(publisher) => format!(r"Software\{publisher}\{app_name}"),
        None => format!(r"Software\{app_name}"),
    }
}
