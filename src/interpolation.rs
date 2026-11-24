use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::cargo_manifest::CargoManifest;
use crate::project::ProjectSnapshot;

const NAMESPACE_PREFIXES: [&str; 3] = ["config:", "manifest:", "build:"];

struct ExpansionContext<'a> {
    raw: toml::Value,
    snapshot: &'a ProjectSnapshot,
}

pub(crate) fn expand(root: &mut toml::Value, snapshot: &ProjectSnapshot) -> Result<()> {
    let context = ExpansionContext {
        raw: root.clone(),
        snapshot,
    };
    expand_value(root, "breadbox.toml", &context)
}

fn expand_value(value: &mut toml::Value, path: &str, context: &ExpansionContext) -> Result<()> {
    match value {
        toml::Value::String(text) => {
            let mut visiting = Vec::new();
            *text = expand_string(text, path, context, &mut visiting)?;
        }
        toml::Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                expand_value(item, &format!("{path}[{index}]"), context)?;
            }
        }
        toml::Value::Table(table) => {
            for (key, item) in table.iter_mut() {
                expand_value(item, &format!("{path}.{key}"), context)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn expand_string(
    input: &str,
    path: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<String> {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        let tail = &rest[start + 2..];
        if !NAMESPACE_PREFIXES
            .iter()
            .any(|prefix| tail.starts_with(prefix))
        {
            match find_token_end(tail) {
                Some(end) => {
                    let end = start + 2 + end + 1;
                    output.push_str(&rest[..end]);
                    rest = &rest[end..];
                }
                None => {
                    output.push_str(rest);
                    rest = "";
                }
            }
            continue;
        }
        output.push_str(&rest[..start]);
        let Some(end) = tail.find('}') else {
            bail!("{path}: unterminated interpolation token in '{input}'");
        };
        let token = &tail[..end];
        let value = resolve_token(token, context, visiting)
            .with_context(|| format!("{path}: cannot expand '${{{token}}}'"))?;
        output.push_str(&value);
        rest = &tail[end + 1..];
    }
    output.push_str(rest);
    Ok(output)
}

fn find_token_end(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut depth = 1usize;
    let mut index = 0usize;

    while index < bytes.len() {
        if bytes[index] == b'$' && index + 1 < bytes.len() && bytes[index + 1] == b'{' {
            depth += 1;
            index += 2;
        } else if bytes[index] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
            index += 1;
        } else {
            index += 1;
        }
    }

    None
}

fn resolve_token(
    token: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<String> {
    let Some((namespace, key)) = token.split_once(':') else {
        unreachable!("interpolation token passed prefix check without a ':'");
    };
    match namespace {
        "config" => resolve_config(key, context, visiting),
        "manifest" => resolve_manifest(key, &context.snapshot.manifest),
        "build" => resolve_build(key, context.snapshot),
        _ => bail!("unknown interpolation namespace '{namespace}'"),
    }
}

fn resolve_config(
    key: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<String> {
    let full = format!("config:{key}");
    if visiting.iter().any(|entry| entry == &full) {
        bail!("interpolation cycle: {} -> {}", visiting.join(" -> "), full);
    }
    let value = lookup_config(&context.raw, key)?;
    visiting.push(full);
    let result = match value {
        toml::Value::String(text) => {
            expand_string(text, &format!("config:{key}"), context, visiting)
        }
        toml::Value::Integer(number) => Ok(number.to_string()),
        toml::Value::Float(number) => Ok(number.to_string()),
        toml::Value::Boolean(boolean) => Ok(boolean.to_string()),
        toml::Value::Datetime(datetime) => Ok(datetime.to_string()),
        _ => Err(anyhow!("config key '{key}' is not a scalar value")),
    };
    visiting.pop();
    result
}

fn lookup_config<'a>(root: &'a toml::Value, key: &str) -> Result<&'a toml::Value> {
    let mut current = root;
    for segment in key.split('.') {
        let table = current
            .as_table()
            .ok_or_else(|| anyhow!("config key '{key}' does not lead to a table"))?;
        current = table
            .get(segment)
            .ok_or_else(|| anyhow!("unknown config key '{key}'"))?;
    }
    Ok(current)
}

fn resolve_manifest(key: &str, manifest: &CargoManifest) -> Result<String> {
    let (field, index) = split_index(key);
    match field {
        "package-name" => scalar(manifest.package_name.clone(), index, field),
        "version" => scalar(manifest.version.clone(), index, field),
        "description" => option(manifest.description.as_deref(), index, field),
        "repository" => option(manifest.repository.as_deref(), index, field),
        "license" => option(manifest.license.as_deref(), index, field),
        "authors" => list(&manifest.authors, index, field),
        "binary-name" => scalar(manifest.binary_name.clone(), index, field),
        "binary-source" => scalar(path_string(&manifest.binary_source), index, field),
        "binary-required-features" => list(&manifest.binary_required_features, index, field),
        "default-run" => option(manifest.default_run.as_deref(), index, field),
        "default-features" => list(&manifest.default_features, index, field),
        "workspace-root" => scalar(path_string(&manifest.workspace_root), index, field),
        "target-directory" => scalar(path_string(&manifest.target_directory), index, field),
        _ => bail!("unknown manifest field '{field}'"),
    }
}

fn resolve_build(key: &str, snapshot: &ProjectSnapshot) -> Result<String> {
    match key {
        "arch" => Ok(snapshot.arch.as_str().to_string()),
        "profile" => Ok(snapshot.profile.clone()),
        "project-root" => Ok(path_string(&snapshot.paths.project_root)),
        "out-dir" => Ok(path_string(&snapshot.out_dir)),
        "binary-path" => Ok(path_string(&snapshot.binary_path)),
        _ => bail!("unknown build value '{key}'"),
    }
}

fn split_index(key: &str) -> (&str, Option<usize>) {
    let Some((field, suffix)) = key.rsplit_once('.') else {
        return (key, None);
    };
    match suffix.parse::<usize>() {
        Ok(index) => (field, Some(index)),
        Err(_) => (key, None),
    }
}

fn scalar(value: String, index: Option<usize>, field: &str) -> Result<String> {
    if index.is_some() {
        bail!("manifest:{field} is not a list");
    }
    Ok(value)
}

fn option(value: Option<&str>, index: Option<usize>, field: &str) -> Result<String> {
    let value = value.ok_or_else(|| anyhow!("manifest:{field} is not set in Cargo.toml"))?;
    scalar(value.to_string(), index, field)
}

fn list(values: &[String], index: Option<usize>, field: &str) -> Result<String> {
    match index {
        Some(index) => values
            .get(index)
            .cloned()
            .ok_or_else(|| anyhow!("manifest:{field}.{index} is out of range")),
        None => Ok(values.join(", ")),
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
