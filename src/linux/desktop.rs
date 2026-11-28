use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::build_config::BuildConfig;
use crate::components;
use crate::config::BreadboxConfig;

pub fn generate(config: &BuildConfig) -> Result<String> {
    let mut entries = if let Some(template) = config
        .breadbox
        .linux
        .desktop_template_path(&config.project_root)
    {
        parse_desktop(
            &fs::read_to_string(&template)
                .with_context(|| format!("cannot read desktop template: {}", template.display()))?,
        )
    } else {
        default_entries(config)?
    };

    components::desktop_entries(config, &mut |key, value| {
        upsert(&mut entries, key, value);
    });

    for (key, value) in &config.breadbox.linux.desktop.extra {
        if key == "template" || !valid_key(key) {
            continue;
        }
        upsert(&mut entries, key, value);
    }

    let mut lines = vec!["[Desktop Entry]".to_string()];
    for (key, value) in entries {
        lines.push(format!("{key}={}", sanitize(&value)));
    }
    Ok(format!("{}\n", lines.join("\n")))
}

pub fn icon_value(config: &BreadboxConfig, root: &Path) -> Result<Option<String>> {
    let template = config.linux.desktop_template_path(root);
    let mut value = if template.is_none() {
        Some(config.linux.identifier()?.to_string())
    } else {
        None
    };
    if let Some(template) = template {
        let contents = fs::read_to_string(&template)
            .with_context(|| format!("cannot read desktop template: {}", template.display()))?;
        for (key, entry) in parse_desktop(&contents) {
            if key == "Icon" {
                value = Some(entry);
            }
        }
    }
    if let Some(entry) = config.linux.desktop.extra.get("Icon") {
        value = Some(entry.clone());
    }
    Ok(value.map(|value| sanitize(&value)))
}

fn default_entries(config: &BuildConfig) -> Result<Vec<(String, String)>> {
    let app_name = config.breadbox.app_name(&config.manifest.package_name);
    let categories = config.breadbox.linux.categories()?;
    let comment = config.manifest.description.as_deref().unwrap_or("");
    let mut entries = vec![
        ("Name".into(), app_name.to_string()),
        ("Exec".into(), config.manifest.binary_name.clone()),
        ("Type".into(), "Application".to_string()),
        ("Categories".into(), categories.to_string()),
        ("Comment".into(), comment.to_string()),
        ("StartupWMClass".into(), config.manifest.binary_name.clone()),
    ];
    if !config.breadbox.linux.icons.is_empty() {
        entries.insert(
            2,
            (
                "Icon".into(),
                config.breadbox.linux.identifier()?.to_string(),
            ),
        );
    }
    Ok(entries)
}

fn parse_desktop(contents: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for line in contents.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !valid_key(key) {
            continue;
        }
        upsert(&mut entries, key, value.trim());
    }
    entries
}

fn upsert(entries: &mut Vec<(String, String)>, key: &str, value: &str) {
    match entries
        .iter_mut()
        .find(|(existing, _)| existing.as_str() == key)
    {
        Some(entry) => entry.1 = value.to_string(),
        None => entries.push((key.to_string(), value.to_string())),
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && !key
            .chars()
            .any(|character| matches!(character, '=' | '[' | ']' | '\n' | '\r'))
}

fn sanitize(value: &str) -> String {
    value.replace(['\r', '\n'], " ")
}
