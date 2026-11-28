use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components;
use crate::config::BreadboxConfig;
use crate::linux::config::DesktopConfig;

#[derive(Debug, Clone, Eq, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum DesktopValue {
    Scalar(String),
    List(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct DesktopFile {
    pub contents: String,
    pub icon: Option<String>,
}

pub(crate) fn validate_config(config: &DesktopConfig) -> Result<()> {
    if config
        .entries
        .keys()
        .any(|key| key.eq_ignore_ascii_case("template"))
    {
        bail!(
            "linux.desktop.template was removed; write desktop keys directly under [linux.desktop]"
        );
    }
    validate_values(&config.entries)?;
    for (id, values) in &config.actions {
        validate_action_id(id)?;
        validate_values(values)?;
    }
    Ok(())
}

fn validate_values(values: &BTreeMap<String, DesktopValue>) -> Result<()> {
    for (key, value) in values {
        validate_key(key).with_context(|| format!("invalid desktop entry key '{key}'"))?;
        match value {
            DesktopValue::Scalar(value) => validate_value(value)
                .with_context(|| format!("invalid desktop value for '{key}'"))?,
            DesktopValue::List(values) => {
                if values.is_empty() {
                    bail!("desktop entry '{key}' cannot be an empty list");
                }
                for value in values {
                    if value.trim().is_empty() {
                        bail!("desktop entry '{key}' has an empty list item");
                    }
                    validate_value(value)
                        .with_context(|| format!("invalid desktop value for '{key}'"))?;
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DesktopEntries {
    values: BTreeMap<String, DesktopValue>,
    actions: BTreeMap<String, DesktopEntries>,
}

impl DesktopEntries {
    pub(crate) fn set_scalar(&mut self, key: &str, value: impl AsRef<str>) -> Result<()> {
        validate_key(key)?;
        let value = value.as_ref().trim().to_string();
        validate_value(&value)?;
        self.values
            .insert(key.to_string(), DesktopValue::Scalar(value));
        Ok(())
    }

    pub(crate) fn extend_list<S: AsRef<str>>(
        &mut self,
        key: &str,
        values: impl IntoIterator<Item = S>,
    ) -> Result<()> {
        validate_key(key)?;
        let mut additions = Vec::new();
        for value in values {
            let value = value.as_ref().trim().to_string();
            validate_value(&value)?;
            if value.is_empty() {
                bail!("desktop entry '{key}' has an empty list item");
            }
            additions.push(value);
        }
        let entry = self
            .values
            .entry(key.to_string())
            .or_insert_with(|| DesktopValue::List(Vec::new()));
        let DesktopValue::List(items) = entry else {
            bail!("desktop entry '{key}' must be a string");
        };
        for value in additions {
            if !items.contains(&value) {
                items.push(value);
            }
        }
        Ok(())
    }

    fn apply(&mut self, key: &str, value: &DesktopValue) -> Result<()> {
        match value {
            DesktopValue::Scalar(value) => self.set_scalar(key, value),
            DesktopValue::List(values) => self.extend_list(key, values),
        }
    }

    fn scalar(&self, key: &str) -> Result<Option<&str>> {
        match self.values.get(key) {
            Some(DesktopValue::Scalar(value)) => Ok(Some(value)),
            Some(DesktopValue::List(_)) => bail!("desktop entry '{key}' must be a string"),
            None => Ok(None),
        }
    }

    fn icon(&self) -> Result<Option<String>> {
        Ok(self.scalar("Icon")?.map(str::to_string))
    }
}

pub fn generate(config: &BuildConfig) -> Result<DesktopFile> {
    let mut entries = generated_entries(config)?;
    components::desktop_entries(config, &mut entries)?;
    for (key, value) in &config.breadbox.linux.desktop.entries {
        entries.apply(key, value)?;
    }
    for (id, values) in &config.breadbox.linux.desktop.actions {
        let action = entries.actions.entry(id.clone()).or_default();
        for (key, value) in values {
            action
                .apply(key, value)
                .with_context(|| format!("invalid desktop action '{id}'"))?;
        }
    }
    let icon = entries.icon()?;
    let contents = render(&entries)?;
    Ok(DesktopFile { contents, icon })
}

pub fn configured_icon(config: &BreadboxConfig) -> Result<Option<String>> {
    let mut entries = DesktopEntries::default();
    if !config.linux.icons.is_empty() {
        entries.set_scalar("Icon", config.linux.identifier()?)?;
    }
    if let Some(value) = config.linux.desktop.entries.get("Icon") {
        entries.apply("Icon", value)?;
    }
    entries.icon()
}

fn generated_entries(config: &BuildConfig) -> Result<DesktopEntries> {
    let mut entries = DesktopEntries::default();
    entries.set_scalar(
        "Name",
        config.breadbox.app_name(&config.manifest.package_name),
    )?;
    entries.set_scalar("Exec", &config.manifest.binary_name)?;
    entries.set_scalar("Type", "Application")?;
    entries.extend_list(
        "Categories",
        parse_list_value(config.breadbox.linux.categories()?)?,
    )?;
    if let Some(comment) = config
        .manifest
        .description
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        entries.set_scalar("Comment", comment)?;
    }
    if !config.breadbox.linux.icons.is_empty() {
        entries.set_scalar("Icon", config.breadbox.linux.identifier()?)?;
    }
    entries.set_scalar("StartupWMClass", &config.manifest.binary_name)?;
    Ok(entries)
}

fn parse_list_value(value: &str) -> Result<Vec<String>> {
    let values = value
        .split(';')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if values.is_empty() {
        bail!("desktop list value cannot be empty");
    }
    Ok(values)
}

fn validate_final(entries: &DesktopEntries) -> Result<()> {
    let entry_type = entries
        .scalar("Type")?
        .context("desktop entry is missing Type")?;
    if entry_type != "Application" {
        bail!("desktop entry Type must be Application");
    }
    let name = entries
        .scalar("Name")?
        .context("desktop entry is missing Name")?;
    if name.is_empty() {
        bail!("desktop entry Name cannot be empty");
    }
    let dbus_activatable = entries
        .scalar("DBusActivatable")?
        .is_some_and(|value| value == "true");
    let exec = entries.scalar("Exec")?;
    if !dbus_activatable && exec.filter(|value| !value.is_empty()).is_none() {
        bail!("desktop entry is missing Exec");
    }

    let action_ids = action_ids(entries)?;
    for id in &action_ids {
        let action = entries.actions.get(id).with_context(|| {
            format!("desktop action '{id}' has no [linux.desktop.actions.{id}] table")
        })?;
        validate_action(id, action, dbus_activatable)?;
    }
    for id in entries.actions.keys() {
        if !action_ids.contains(id) {
            bail!("desktop action group '{id}' is not listed in Actions");
        }
    }
    Ok(())
}

fn action_ids(entries: &DesktopEntries) -> Result<Vec<String>> {
    let Some(value) = entries.values.get("Actions") else {
        return Ok(Vec::new());
    };
    let values = match value {
        DesktopValue::Scalar(value) => value
            .split(';')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect(),
        DesktopValue::List(values) => values.clone(),
    };
    let mut unique = Vec::new();
    for id in values {
        validate_action_id(&id)?;
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    Ok(unique)
}

fn validate_action(id: &str, action: &DesktopEntries, dbus_activatable: bool) -> Result<()> {
    action
        .scalar("Name")
        .with_context(|| format!("invalid desktop action '{id}'"))?
        .filter(|value| !value.is_empty())
        .with_context(|| format!("desktop action '{id}' is missing Name"))?;
    if !dbus_activatable
        && action
            .scalar("Exec")
            .with_context(|| format!("invalid desktop action '{id}'"))?
            .filter(|value| !value.is_empty())
            .is_none()
    {
        bail!("desktop action '{id}' is missing Exec");
    }
    Ok(())
}

fn render(entries: &DesktopEntries) -> Result<String> {
    validate_final(entries)?;
    let mut lines = Vec::new();
    push_group(&mut lines, "Desktop Entry", &entries.values);
    for id in action_ids(entries)? {
        let action = entries.actions.get(&id).with_context(|| {
            format!("desktop action '{id}' has no [linux.desktop.actions.{id}] table")
        })?;
        lines.push(String::new());
        push_group(&mut lines, &format!("Desktop Action {id}"), &action.values);
    }
    Ok(format!("{}\n", lines.join("\n")))
}

fn push_group(lines: &mut Vec<String>, name: &str, values: &BTreeMap<String, DesktopValue>) {
    lines.push(format!("[{name}]"));
    for (key, value) in values {
        let rendered = match value {
            DesktopValue::Scalar(value) => escape_scalar(value),
            DesktopValue::List(values) => escape_list(values),
        };
        lines.push(format!("{key}={rendered}"));
    }
}

pub(crate) fn validate_key(key: &str) -> Result<()> {
    let (base, locale) = match key.split_once('[') {
        Some((base, locale)) if locale.ends_with(']') => (base, Some(&locale[..locale.len() - 1])),
        _ => (key, None),
    };
    if base.is_empty()
        || !base
            .chars()
            .all(|value| value.is_ascii_alphanumeric() || value == '-')
    {
        bail!("desktop entry key '{key}' is invalid");
    }
    if let Some(locale) = locale
        && (locale.is_empty()
            || !locale.chars().all(|value| {
                value.is_ascii_alphanumeric() || matches!(value, '_' | '-' | '@' | '.')
            }))
    {
        bail!("desktop entry key '{key}' has an invalid locale");
    }
    Ok(())
}

fn validate_action_id(id: &str) -> Result<()> {
    if id.is_empty()
        || !id
            .chars()
            .all(|value| value.is_ascii_alphanumeric() || value == '-')
    {
        bail!("desktop action id '{id}' is invalid");
    }
    Ok(())
}

pub(crate) fn validate_value(value: &str) -> Result<()> {
    if value
        .chars()
        .any(|value| value.is_control() && !matches!(value, '\n' | '\r' | '\t'))
    {
        bail!("desktop entry value contains a control character");
    }
    Ok(())
}

fn escape_scalar(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for value in value.chars() {
        match value {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            value => escaped.push(value),
        }
    }
    escaped
}

fn escape_list(values: &[String]) -> String {
    let joined = values
        .iter()
        .map(|value| escape_scalar(value).replace(';', "\\;"))
        .collect::<Vec<_>>()
        .join(";");
    format!("{joined};")
}
