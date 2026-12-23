use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use crate::build_config::BuildConfig;
use crate::components;
use crate::config::BreadboxConfig;
use crate::linux::config::DesktopConfig;
use crate::pipeline::BuildContext;
use crate::validation::Validation;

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
    let mut validation = Validation::new();
    validation.check(validate_values(&config.entries));
    for (id, values) in &config.actions {
        validation.check(validate_action_id(id));
        validation.check(validate_values(values));
    }
    validation.finish()
}

fn validate_values(values: &BTreeMap<String, DesktopValue>) -> Result<()> {
    let mut validation = Validation::new();
    for (key, value) in values {
        validation
            .check(validate_key(key).with_context(|| format!("invalid desktop entry key '{key}'")));
        match value {
            DesktopValue::Scalar(value) => validation.check(
                validate_value(value).with_context(|| format!("invalid desktop value for '{key}'")),
            ),
            DesktopValue::List(values) => {
                if values.is_empty() {
                    validation.push(anyhow!("desktop entry '{key}' cannot be an empty list"));
                }
                for value in values {
                    if value.trim().is_empty() {
                        validation.push(anyhow!("desktop entry '{key}' has an empty list item"));
                    }
                    validation.check(
                        validate_value(value)
                            .with_context(|| format!("invalid desktop value for '{key}'")),
                    );
                }
            }
        }
    }
    validation.finish()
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

pub fn generate(context: &BuildContext) -> Result<DesktopFile> {
    let config = context.config;
    let mut entries = generated_entries(config)?;
    components::desktop_entries(context, &mut entries)?;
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
    if let Some(comment) = config.breadbox.description_short() {
        entries.set_scalar("Comment", comment)?;
    }
    if !config.breadbox.linux.icons.is_empty() {
        entries.set_scalar("Icon", config.breadbox.linux.identifier()?)?;
    }
    entries.set_scalar("StartupWMClass", &config.manifest.binary_name)?;
    Ok(entries)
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
    let mut items = values.iter().collect::<Vec<_>>();
    items.sort_by(|(left, _), (right, _)| desktop_key_cmp(name, left, right));
    for (key, value) in items {
        let rendered = match value {
            DesktopValue::Scalar(value) => escape_scalar(value),
            DesktopValue::List(values) => escape_list(values),
        };
        lines.push(format!("{key}={rendered}"));
    }
}

fn desktop_key_cmp(group: &str, left: &str, right: &str) -> std::cmp::Ordering {
    let left_base = desktop_key_base(left);
    let right_base = desktop_key_base(right);
    let left_priority = desktop_key_priority(group, left_base);
    let right_priority = desktop_key_priority(group, right_base);
    left_priority
        .cmp(&right_priority)
        .then_with(|| left_base.cmp(right_base))
        .then_with(|| left.cmp(right))
}

fn desktop_key_base(key: &str) -> &str {
    key.split_once('[').map_or(key, |(base, _)| base)
}

fn desktop_key_priority(group: &str, key: &str) -> usize {
    let order: &[&str] = match group {
        "Desktop Entry" => &[
            "Type",
            "Version",
            "Name",
            "GenericName",
            "Comment",
            "Icon",
            "Exec",
            "TryExec",
            "Path",
            "Terminal",
            "Categories",
            "MimeType",
            "Keywords",
            "Actions",
            "StartupNotify",
            "StartupWMClass",
            "DBusActivatable",
            "NoDisplay",
            "Hidden",
            "OnlyShowIn",
            "NotShowIn",
        ],
        _ if group.starts_with("Desktop Action ") => &["Name", "Exec", "Icon"],
        _ => &[],
    };
    order
        .iter()
        .position(|candidate| *candidate == key)
        .unwrap_or(order.len())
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        DesktopEntries, DesktopValue, action_ids, configured_icon, escape_list, escape_scalar,
        generated_entries, render, validate_action_id, validate_key, validate_value,
        validate_values,
    };

    fn required_entries() -> DesktopEntries {
        let mut entries = DesktopEntries::default();
        entries.set_scalar("Name", "Demo").unwrap();
        entries.set_scalar("Exec", "demo").unwrap();
        entries.set_scalar("Type", "Application").unwrap();
        entries
    }

    #[test]
    fn validates_desktop_keys() {
        for key in ["Name", "X-Custom-Key", "Name[de_DE]", "Comment[de-DE@euro]"] {
            assert!(validate_key(key).is_ok(), "expected valid key: {key}");
        }
        for key in [
            "",
            "Name[",
            "Name[]",
            "bad key",
            "Name[de DE]",
            "Name[de_DE]x",
        ] {
            assert!(validate_key(key).is_err(), "expected invalid key: {key}");
        }
    }

    #[test]
    fn validates_desktop_action_ids() {
        for id in ["new-window", "Action1", "a"] {
            assert!(validate_action_id(id).is_ok(), "expected valid id: {id}");
        }
        for id in ["", "new_window", "new.window", "new window", "new/window"] {
            assert!(validate_action_id(id).is_err(), "expected invalid id: {id}");
        }
    }

    #[test]
    fn validates_desktop_values() {
        for value in ["plain", "line\nbreak", "tab\tvalue", "carriage\rreturn"] {
            assert!(validate_value(value).is_ok(), "expected valid value");
        }
        for value in ["null\u{0}", "bell\u{7}", "escape\u{1b}"] {
            assert!(validate_value(value).is_err(), "expected invalid value");
        }
    }

    #[test]
    fn escapes_scalar_desktop_values() {
        assert_eq!(escape_scalar("C:\\Apps\nNext\r\t"), r"C:\\Apps\nNext\r\t");
    }

    #[test]
    fn escapes_desktop_lists() {
        assert_eq!(
            escape_list(&[
                "one".to_string(),
                "two;three".to_string(),
                "back\\slash".to_string()
            ]),
            r"one;two\;three;back\\slash;"
        );
    }

    #[test]
    fn list_entries_append_trim_and_deduplicate() {
        let mut entries = DesktopEntries::default();
        entries
            .extend_list("Categories", [" Utility ", "Network", "Utility"])
            .unwrap();
        entries
            .extend_list("Categories", ["Network", "Settings"])
            .unwrap();

        assert_eq!(
            entries.values.get("Categories"),
            Some(&DesktopValue::List(vec![
                "Utility".to_string(),
                "Network".to_string(),
                "Settings".to_string()
            ]))
        );
    }

    #[test]
    fn list_entries_reject_scalar_conflicts_and_empty_items() {
        let mut entries = DesktopEntries::default();
        entries.set_scalar("Name", "Demo").unwrap();
        let error = entries
            .extend_list("Name", ["Other"])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("must be a string"),
            "unexpected error: {error}"
        );

        let mut entries = DesktopEntries::default();
        let error = entries
            .extend_list("Categories", ["Utility", " "])
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("empty list item"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn validates_desktop_value_lists() {
        let mut values = BTreeMap::new();
        values.insert("Categories".to_string(), DesktopValue::List(Vec::new()));
        let error = validate_values(&values).unwrap_err().to_string();
        assert!(
            error.contains("cannot be an empty list"),
            "unexpected error: {error}"
        );

        let mut values = BTreeMap::new();
        values.insert(
            "Categories".to_string(),
            DesktopValue::List(vec!["Utility".to_string(), " ".to_string()]),
        );
        let error = validate_values(&values).unwrap_err().to_string();
        assert!(
            error.contains("empty list item"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn renders_desktop_entries_and_actions() {
        let mut entries = required_entries();
        entries.extend_list("Actions", ["new-window"]).unwrap();
        let mut action = DesktopEntries::default();
        action.set_scalar("Name", "New Window").unwrap();
        action.set_scalar("Exec", "demo --new").unwrap();
        entries.actions.insert("new-window".to_string(), action);

        assert_eq!(
            render(&entries).unwrap(),
            "[Desktop Entry]\nType=Application\nName=Demo\nExec=demo\nActions=new-window;\n\n[Desktop Action new-window]\nName=New Window\nExec=demo --new\n"
        );
    }

    #[test]
    fn renders_known_keys_before_unknown_keys() {
        let mut entries = required_entries();
        entries.set_scalar("X-Custom", "after").unwrap();
        entries.set_scalar("Comment", "Hello").unwrap();
        entries.set_scalar("Name[de]", "Demo DE").unwrap();

        assert_eq!(
            render(&entries).unwrap(),
            "[Desktop Entry]\nType=Application\nName=Demo\nName[de]=Demo DE\nComment=Hello\nExec=demo\nX-Custom=after\n"
        );
    }

    #[test]
    fn render_requires_desktop_entry_fields() {
        let mut entries = DesktopEntries::default();
        let error = render(&entries).unwrap_err().to_string();
        assert!(error.contains("missing Type"), "unexpected error: {error}");

        entries.set_scalar("Type", "Application").unwrap();
        let error = render(&entries).unwrap_err().to_string();
        assert!(error.contains("missing Name"), "unexpected error: {error}");

        entries.set_scalar("Name", "Demo").unwrap();
        let error = render(&entries).unwrap_err().to_string();
        assert!(error.contains("missing Exec"), "unexpected error: {error}");

        entries.set_scalar("DBusActivatable", "true").unwrap();
        assert!(render(&entries).is_ok());
    }

    #[test]
    fn render_requires_application_type() {
        let mut entries = required_entries();
        entries.set_scalar("Type", "Link").unwrap();
        let error = render(&entries).unwrap_err().to_string();
        assert!(
            error.contains("Type must be Application"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn render_requires_action_groups_and_listed_actions() {
        let mut entries = required_entries();
        entries.extend_list("Actions", ["new-window"]).unwrap();
        let error = render(&entries).unwrap_err().to_string();
        assert!(
            error.contains("has no [linux.desktop.actions.new-window] table"),
            "unexpected error: {error}"
        );

        let mut entries = required_entries();
        let mut action = DesktopEntries::default();
        action.set_scalar("Name", "Unused").unwrap();
        action.set_scalar("Exec", "demo --unused").unwrap();
        entries.actions.insert("unused".to_string(), action);
        let error = render(&entries).unwrap_err().to_string();
        assert!(
            error.contains("is not listed in Actions"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn render_validates_action_fields() {
        let mut entries = required_entries();
        entries.extend_list("Actions", ["new-window"]).unwrap();
        let mut action = DesktopEntries::default();
        action.set_scalar("Exec", "demo --new").unwrap();
        entries.actions.insert("new-window".to_string(), action);

        let error = render(&entries).unwrap_err().to_string();
        assert!(
            error.contains("desktop action 'new-window' is missing Name"),
            "unexpected error: {error}"
        );

        let action = entries.actions.get_mut("new-window").unwrap();
        action.set_scalar("Name", "New Window").unwrap();
        action.values.remove("Exec");

        let error = render(&entries).unwrap_err().to_string();
        assert!(
            error.contains("desktop action 'new-window' is missing Exec"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn action_ids_split_scalar_values_and_reject_invalid_ids() {
        let mut entries = DesktopEntries::default();
        entries
            .set_scalar("Actions", " new-window; new-window; other; ")
            .unwrap();
        assert_eq!(
            action_ids(&entries).unwrap(),
            vec!["new-window".to_string(), "other".to_string()]
        );

        let mut entries = DesktopEntries::default();
        entries.set_scalar("Actions", "bad_id").unwrap();
        assert!(action_ids(&entries).is_err());
    }

    #[test]
    fn generated_entries_use_build_defaults() {
        let entries = generated_entries(&crate::test::build_config()).unwrap();

        assert_eq!(entries.scalar("Name").unwrap(), Some("Demo"));
        assert_eq!(entries.scalar("Exec").unwrap(), Some("demo"));
        assert_eq!(entries.scalar("Type").unwrap(), Some("Application"));
        assert_eq!(entries.scalar("Comment").unwrap(), Some("Demo app"));
        assert_eq!(entries.scalar("StartupWMClass").unwrap(), Some("demo"));
        assert_eq!(entries.scalar("Icon").unwrap(), None);
    }

    #[test]
    fn configured_icon_uses_identifier_and_allows_override() {
        let mut config = crate::test::breadbox();
        assert_eq!(configured_icon(&config).unwrap(), None);

        config
            .linux
            .icons
            .insert("64x64".to_string(), "icon.png".to_string());
        assert_eq!(
            configured_icon(&config).unwrap(),
            Some("com.example.demo".to_string())
        );

        config.linux.desktop.entries.insert(
            "Icon".to_string(),
            DesktopValue::Scalar("custom".to_string()),
        );
        assert_eq!(
            configured_icon(&config).unwrap(),
            Some("custom".to_string())
        );
    }
}
