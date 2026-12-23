use anyhow::Result;
use serde::Deserialize;

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::linux::desktop::DesktopEntries;
use crate::pipeline::BuildContext;
use crate::windows::registry::{
    InstallBase, InstalledPathValue, RegistryFlag, RegistryRoot, RegistryValue, RegistryValueData,
    RegistryValueKind,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    enabled: bool,
}

pub(super) const SPEC: Component = Component {
    name: "browser-registration",
    enabled,
    format_support: FormatSupport::AnyPackage,
    validate: None,
    prepare: None,
    stage_linux: None,
    windows_files: None,
    windows_registry: Some(windows_registry),
    windows_features: None,
    windows_environment: None,
    desktop_entries: Some(desktop_entries),
};

fn enabled(components: &ComponentsConfig) -> bool {
    components.browser_registration.enabled
}

fn desktop_entries(context: &BuildContext, entries: &mut DesktopEntries) -> Result<()> {
    entries.set_scalar(
        "Exec",
        format!("{} %u", context.config.manifest.binary_name),
    )?;
    entries.extend_list(
        "MimeType",
        ["x-scheme-handler/http", "x-scheme-handler/https"],
    )?;
    Ok(())
}

fn windows_registry(context: &BuildContext, entries: &mut Vec<RegistryValue>) -> Result<()> {
    let app_name = context.config.app_name();
    let exe_name = format!("{}.exe", context.config.manifest.binary_name);
    let prog_id = browser_prog_id(app_name, &context.config.manifest.package_name);
    let client = format!(r"Software\Clients\StartMenuInternet\{app_name}");
    let capabilities = format!(r"{client}\Capabilities");
    let classes = format!(r"Software\Classes\{prog_id}");
    let icon = RegistryValueData::InstalledPath(InstalledPathValue {
        base: InstallBase::App,
        path: format!(r"bin\{exe_name},0"),
        args: None,
    });
    let description = format!("Open web links with {app_name}");
    let command = RegistryValueData::InstalledPath(InstalledPathValue {
        base: InstallBase::App,
        path: format!(r"bin\{exe_name}"),
        args: Some("\"%1\"".to_string()),
    });

    push(
        entries,
        r"Software\RegisteredApplications",
        Some(app_name),
        text(&capabilities),
        &[RegistryFlag::UninsDeleteValue],
    );
    push(
        entries,
        &client,
        None,
        text(app_name),
        &[RegistryFlag::UninsDeleteKey],
    );
    push(
        entries,
        format!(r"{client}\DefaultIcon"),
        None,
        icon.clone(),
        &[],
    );
    push(
        entries,
        format!(r"{client}\shell\open\command"),
        None,
        command.clone(),
        &[],
    );
    push(
        entries,
        &capabilities,
        Some("ApplicationName"),
        text(app_name),
        &[],
    );
    push(
        entries,
        &capabilities,
        Some("ApplicationDescription"),
        text(&description),
        &[],
    );
    push(
        entries,
        &capabilities,
        Some("ApplicationIcon"),
        icon.clone(),
        &[],
    );
    push(
        entries,
        format!(r"{capabilities}\URLAssociations"),
        Some("http"),
        text(&prog_id),
        &[],
    );
    push(
        entries,
        format!(r"{capabilities}\URLAssociations"),
        Some("https"),
        text(&prog_id),
        &[],
    );
    push(
        entries,
        format!(r"{capabilities}\FileAssociations"),
        Some(".htm"),
        text(&prog_id),
        &[],
    );
    push(
        entries,
        format!(r"{capabilities}\FileAssociations"),
        Some(".html"),
        text(&prog_id),
        &[],
    );
    push(
        entries,
        format!(r"{capabilities}\StartMenu"),
        Some("StartMenuInternet"),
        text(app_name),
        &[],
    );
    push(
        entries,
        &classes,
        None,
        text(format!("{app_name} HTML Document")),
        &[RegistryFlag::UninsDeleteKey],
    );
    push(entries, &classes, Some("URL Protocol"), text(""), &[]);
    push(
        entries,
        format!(r"{classes}\Application"),
        Some("ApplicationName"),
        text(app_name),
        &[],
    );
    push(
        entries,
        format!(r"{classes}\Application"),
        Some("ApplicationDescription"),
        text(&description),
        &[],
    );
    push(
        entries,
        format!(r"{classes}\Application"),
        Some("ApplicationIcon"),
        icon.clone(),
        &[],
    );
    if let Some(publisher) = context.config.breadbox.publisher() {
        push(
            entries,
            format!(r"{classes}\Application"),
            Some("ApplicationCompany"),
            text(publisher),
            &[],
        );
    }
    push(entries, format!(r"{classes}\DefaultIcon"), None, icon, &[]);
    push(
        entries,
        format!(r"{classes}\shell\open\command"),
        None,
        command,
        &[],
    );
    Ok(())
}

fn push(
    entries: &mut Vec<RegistryValue>,
    subkey: impl Into<String>,
    name: Option<&str>,
    value: RegistryValueData,
    flags: &[RegistryFlag],
) {
    entries.push(RegistryValue {
        root: RegistryRoot::Hka,
        subkey: subkey.into(),
        name: name.map(str::to_owned),
        value,
        kind: RegistryValueKind::String,
        flags: flags.to_vec(),
        feature: None,
    });
}

fn text(value: impl AsRef<str>) -> RegistryValueData {
    RegistryValueData::Text(value.as_ref().to_owned())
}

fn browser_prog_id(app_name: &str, package_name: &str) -> String {
    let stem = [app_name, package_name]
        .into_iter()
        .map(sanitize_prog_id_component)
        .find(|value| !value.is_empty())
        .unwrap_or_else(|| "App".to_string());
    format!("{stem}HTML")
}

fn sanitize_prog_id_component(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect()
}
