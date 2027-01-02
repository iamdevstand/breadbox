use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use super::parse::{
    dollar_run_before, exact_token, find_token_end, is_recognized_token, push_dollars,
};
use super::{Conversion, Token};
use crate::project::ProjectSnapshot;

struct ExpansionContext<'a> {
    raw: toml::Value,
    snapshot: Option<&'a ProjectSnapshot>,
    bootstrap: bool,
}

/// Expands interpolation tokens in-place and removes the `[variables]` table.
pub(crate) fn expand(
    root: &mut toml::Value,
    snapshot: Option<&ProjectSnapshot>,
    root_label: &str,
) -> Result<()> {
    validate_variables(root)?;
    let context = ExpansionContext {
        raw: root.clone(),
        snapshot,
        bootstrap: false,
    };
    remove_variables(root);
    let mut visiting = Vec::new();
    expand_value(root, root_label, &context, &mut visiting)
}

/// Expands `[build]` values before project metadata is available.
///
/// Only `var:` and `config:` tokens can be used here. Tokens depending on
/// config-derived build values would be circular.
pub(crate) fn expand_build_settings(
    value: &mut toml::Value,
    raw: &toml::Value,
    path: &str,
) -> Result<()> {
    validate_variables(raw)?;
    let context = ExpansionContext {
        raw: raw.clone(),
        snapshot: None,
        bootstrap: true,
    };
    let mut visiting = Vec::new();
    expand_value(value, path, &context, &mut visiting)
}

fn remove_variables(root: &mut toml::Value) {
    if let toml::Value::Table(table) = root {
        table.remove("variables");
    }
}

fn validate_variables(root: &toml::Value) -> Result<()> {
    let toml::Value::Table(table) = root else {
        return Ok(());
    };
    if table
        .get("variables")
        .is_some_and(|variables| !variables.is_table())
    {
        bail!("'variables' must be a table");
    }
    Ok(())
}

fn expand_value(
    value: &mut toml::Value,
    path: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<()> {
    if let toml::Value::String(text) = value {
        let original = std::mem::take(text);
        *value = expand_string_value(&original, path, context, visiting)?;
        return Ok(());
    }

    match value {
        toml::Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                expand_value(item, &format!("{path}[{index}]"), context, visiting)?;
            }
        }
        toml::Value::Table(table) => {
            for (key, item) in table.iter_mut() {
                expand_value(item, &format!("{path}.{key}"), context, visiting)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn expand_string_value(
    input: &str,
    path: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<toml::Value> {
    if let Some(token) = exact_token(input) {
        let parsed = Token::parse(token);
        let value = resolve_token_value(token, context, visiting)
            .with_context(|| format!("{path}: cannot expand '${{{token}}}'"))?;
        let keep_typed = matches!(&value, toml::Value::Array(_) | toml::Value::Table(_));
        if parsed.conversion.is_none() && !keep_typed {
            return Ok(toml::Value::String(scalar_to_string(&value, token)?));
        }
        return Ok(value);
    }
    Ok(toml::Value::String(expand_string(
        input, path, context, visiting,
    )?))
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
        let run = dollar_run_before(rest, start) + 1;
        let prefix_end = start - (run - 1);
        let tail = &rest[start + 2..];
        let end = find_token_end(tail);
        let recognized = is_recognized_token(tail);

        if recognized && !run.is_multiple_of(2) {
            let Some(end) = end else {
                bail!("{path}: unterminated interpolation token in '{input}'");
            };
            output.push_str(&rest[..prefix_end]);
            push_dollars(&mut output, (run - 1) / 2);
            let token = &tail[..end];
            let value = resolve_token_value(token, context, visiting)
                .with_context(|| format!("{path}: cannot expand '${{{token}}}'"))?;
            output.push_str(&embedded_string(&value, token)?);
            rest = &tail[end + 1..];
            continue;
        }

        if recognized && run.is_multiple_of(2) {
            output.push_str(&rest[..prefix_end]);
            push_dollars(&mut output, run / 2);
            output.push('{');
            match end {
                Some(end) => {
                    output.push_str(&tail[..end]);
                    output.push('}');
                    rest = &tail[end + 1..];
                }
                None => {
                    output.push_str(tail);
                    rest = "";
                }
            }
            continue;
        }

        output.push_str(&rest[..start]);
        output.push_str("${");
        match end {
            Some(end) => {
                output.push_str(&tail[..end]);
                output.push('}');
                rest = &tail[end + 1..];
            }
            None => {
                output.push_str(tail);
                rest = "";
            }
        }
    }
    output.push_str(rest);
    Ok(output)
}

fn resolve_token_value(
    token: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<toml::Value> {
    let parsed = Token::parse(token);
    let Some((namespace, key)) = parsed.key.split_once(':') else {
        unreachable!("interpolation token passed prefix check without a ':'");
    };
    let value = match namespace {
        "config" => resolve_config(key, context, visiting),
        "manifest" => resolve_manifest(key, context),
        "build" => resolve_build(key, context),
        "var" => resolve_variable(key, context, visiting),
        _ => bail!("unknown interpolation namespace '{namespace}'"),
    }?;

    match parsed.conversion {
        Some(conversion) => convert_value(value, conversion, parsed.raw),
        None => Ok(value),
    }
}

fn resolve_config(
    key: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<toml::Value> {
    if key == "variables" || key.starts_with("variables.") {
        bail!("cannot reference 'variables' through the config namespace. Use the 'var' namespace");
    }
    let full = format!("config:{key}");
    if visiting.iter().any(|entry| entry == &full) {
        bail!("interpolation cycle: {} -> {}", visiting.join(" -> "), full);
    }

    let mut value = lookup_config(&context.raw, key)?.clone();
    visiting.push(full);
    let result =
        expand_value(&mut value, &format!("config:{key}"), context, visiting).map(|()| value);
    visiting.pop();
    result
}

fn resolve_variable(
    key: &str,
    context: &ExpansionContext,
    visiting: &mut Vec<String>,
) -> Result<toml::Value> {
    let full = format!("var:{key}");
    if visiting.iter().any(|entry| entry == &full) {
        bail!("interpolation cycle: {} -> {}", visiting.join(" -> "), full);
    }

    let variables = context
        .raw
        .get("variables")
        .ok_or_else(|| anyhow!("unknown variable '{key}'"))?;
    let mut value = lookup_path(variables, key, "variable")?.clone();
    visiting.push(full);
    let result = expand_value(&mut value, &format!("var:{key}"), context, visiting).map(|()| value);
    visiting.pop();
    result
}

fn lookup_config<'a>(root: &'a toml::Value, key: &str) -> Result<&'a toml::Value> {
    lookup_path(root, key, "config key")
}

fn lookup_path<'a>(root: &'a toml::Value, key: &str, label: &str) -> Result<&'a toml::Value> {
    let mut current = root;
    for segment in key.split('.') {
        if segment.is_empty() {
            bail!("invalid {label} '{key}'");
        }
        current = match current {
            toml::Value::Table(table) => table
                .get(segment)
                .ok_or_else(|| anyhow!("unknown {label} '{key}'"))?,
            toml::Value::Array(items) => {
                let index = segment.parse::<usize>().map_err(|_| {
                    anyhow!("{label} '{key}' has non-numeric array segment '{segment}'")
                })?;
                items
                    .get(index)
                    .ok_or_else(|| anyhow!("{label} '{key}' index '{index}' is out of range"))?
            }
            _ => bail!("{label} '{key}' does not lead to a table or array"),
        };
    }
    Ok(current)
}

fn resolve_manifest(key: &str, context: &ExpansionContext) -> Result<toml::Value> {
    let manifest = &snapshot(context)?.manifest;
    let (field, index) = split_index(key);
    match field {
        "package-name" => scalar(manifest.package_name.clone(), index, field),
        "version" => scalar(manifest.version.clone(), index, field),
        "description" => option(manifest.description.as_deref(), index, field),
        "homepage" => option(manifest.homepage.as_deref(), index, field),
        "repository" => option(manifest.repository.as_deref(), index, field),
        "documentation" => option(manifest.documentation.as_deref(), index, field),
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

fn resolve_build(key: &str, context: &ExpansionContext) -> Result<toml::Value> {
    if context.bootstrap {
        bail!("build:{key} cannot be used while resolving [build] settings");
    }
    let snapshot = snapshot(context)?;
    let value = match key {
        "arch" => snapshot.arch.as_str().to_string(),
        "profile" => snapshot.profile.clone(),
        "project-root" => path_string(&snapshot.paths.project_root),
        "out-dir" => path_string(&snapshot.out_dir),
        "binary-path" => path_string(&snapshot.binary_path),
        _ => bail!("unknown build value '{key}'"),
    };
    Ok(toml::Value::String(value))
}

fn snapshot<'a>(context: &'a ExpansionContext<'_>) -> Result<&'a ProjectSnapshot> {
    context
        .snapshot
        .ok_or_else(|| anyhow!("interpolation requires project metadata"))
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

fn scalar(value: String, index: Option<usize>, field: &str) -> Result<toml::Value> {
    if index.is_some() {
        bail!("manifest:{field} is not a list");
    }
    Ok(toml::Value::String(value))
}

fn option(value: Option<&str>, index: Option<usize>, field: &str) -> Result<toml::Value> {
    let value = value.ok_or_else(|| anyhow!("manifest:{field} is not set in Cargo.toml"))?;
    scalar(value.to_string(), index, field)
}

fn list(values: &[String], index: Option<usize>, field: &str) -> Result<toml::Value> {
    match index {
        Some(index) => values
            .get(index)
            .cloned()
            .map(toml::Value::String)
            .ok_or_else(|| anyhow!("manifest:{field}.{index} is out of range")),
        None => Ok(toml::Value::Array(
            values.iter().cloned().map(toml::Value::String).collect(),
        )),
    }
}

fn convert_value(value: toml::Value, conversion: Conversion, token: &str) -> Result<toml::Value> {
    match conversion {
        Conversion::String => match value {
            toml::Value::Array(items) => Ok(toml::Value::String(join_array(&items, token)?)),
            toml::Value::Table(_) => bail!("'${{{token}}}' cannot be converted to a string"),
            value => Ok(toml::Value::String(scalar_to_string(&value, token)?)),
        },
        Conversion::Integer => match value {
            toml::Value::Integer(number) => Ok(toml::Value::Integer(number)),
            toml::Value::String(text) => text
                .trim()
                .parse::<i64>()
                .map(toml::Value::Integer)
                .with_context(|| format!("'${{{token}}}' cannot be converted to an integer")),
            _ => bail!("'${{{token}}}' cannot be converted to an integer"),
        },
        Conversion::Float => match value {
            toml::Value::Float(number) => Ok(toml::Value::Float(number)),
            toml::Value::Integer(number) => Ok(toml::Value::Float(number as f64)),
            toml::Value::String(text) => text
                .trim()
                .parse::<f64>()
                .map(toml::Value::Float)
                .with_context(|| format!("'${{{token}}}' cannot be converted to a float")),
            _ => bail!("'${{{token}}}' cannot be converted to a float"),
        },
        Conversion::Boolean => match value {
            toml::Value::Boolean(boolean) => Ok(toml::Value::Boolean(boolean)),
            toml::Value::String(text) => {
                let text = text.trim();
                if text.eq_ignore_ascii_case("true") {
                    Ok(toml::Value::Boolean(true))
                } else if text.eq_ignore_ascii_case("false") {
                    Ok(toml::Value::Boolean(false))
                } else {
                    bail!("'${{{token}}}' cannot be converted to a boolean")
                }
            }
            _ => bail!("'${{{token}}}' cannot be converted to a boolean"),
        },
    }
}

fn embedded_string(value: &toml::Value, token: &str) -> Result<String> {
    match value {
        toml::Value::Array(items) if token.starts_with("manifest:") => join_array(items, token),
        toml::Value::Array(_) | toml::Value::Table(_) => bail!(
            "'${{{token}}}' is not a scalar value; use the token as the entire string to insert an array or table, or add '|str' to join a list"
        ),
        value => scalar_to_string(value, token),
    }
}

fn scalar_to_string(value: &toml::Value, token: &str) -> Result<String> {
    match value {
        toml::Value::String(text) => Ok(text.clone()),
        toml::Value::Integer(number) => Ok(number.to_string()),
        toml::Value::Float(number) => Ok(number.to_string()),
        toml::Value::Boolean(boolean) => Ok(boolean.to_string()),
        toml::Value::Datetime(datetime) => Ok(datetime.to_string()),
        toml::Value::Array(_) | toml::Value::Table(_) => {
            bail!("'${{{token}}}' contains a non-scalar value")
        }
    }
}

fn join_array(items: &[toml::Value], token: &str) -> Result<String> {
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(scalar_to_string(item, token)?);
    }
    Ok(values.join(", "))
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
