use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::project::ProjectSnapshot;

const NAMESPACE_PREFIXES: [&str; 3] = ["config:", "manifest:", "build:"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FormatsInterpolation {
    None,
    ConfigOnly,
    Snapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Conversion {
    String,
    Integer,
    Float,
    Boolean,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    raw: &'a str,
    key: &'a str,
    conversion: Option<Conversion>,
}

impl<'a> Token<'a> {
    fn parse(raw: &'a str) -> Self {
        if let Some((key, suffix)) = raw.rsplit_once('|') {
            let conversion = match suffix {
                "str" => Some(Conversion::String),
                "int" => Some(Conversion::Integer),
                "float" => Some(Conversion::Float),
                "bool" => Some(Conversion::Boolean),
                _ => None,
            };
            if conversion.is_some() {
                return Self {
                    raw,
                    key,
                    conversion,
                };
            }
        }

        Self {
            raw,
            key: raw,
            conversion: None,
        }
    }
}

struct ExpansionContext<'a> {
    raw: toml::Value,
    snapshot: Option<&'a ProjectSnapshot>,
}

pub(crate) fn expand(
    root: &mut toml::Value,
    snapshot: Option<&ProjectSnapshot>,
    root_label: &str,
) -> Result<()> {
    let context = ExpansionContext {
        raw: root.clone(),
        snapshot,
    };
    let mut visiting = Vec::new();
    expand_value(root, root_label, &context, &mut visiting)
}

pub(crate) fn expand_formats_config_only(root: &mut toml::Value, root_label: &str) -> Result<()> {
    let context = ExpansionContext {
        raw: root.clone(),
        snapshot: None,
    };
    if let Some(formats) = root.get_mut("formats") {
        let mut visiting = Vec::new();
        expand_value(
            formats,
            &format!("{root_label}.formats"),
            &context,
            &mut visiting,
        )?;
    }
    Ok(())
}

pub(crate) fn formats_requirement(
    root: &toml::Value,
    root_label: &str,
) -> Result<FormatsInterpolation> {
    let Some(formats) = root.get("formats") else {
        return Ok(FormatsInterpolation::None);
    };
    let mut visiting = Vec::new();
    requirement_for_value(
        formats,
        root,
        &mut visiting,
        &format!("{root_label}.formats"),
    )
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

fn exact_token(input: &str) -> Option<&str> {
    let rest = input.strip_prefix("${")?;
    let end = find_token_end(rest)?;
    if end != rest.len() - 1 {
        return None;
    }
    let token = &rest[..end];
    is_recognized_token(token).then_some(token)
}

fn is_recognized_token(token: &str) -> bool {
    NAMESPACE_PREFIXES
        .iter()
        .any(|prefix| token.starts_with(prefix))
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

fn lookup_config<'a>(root: &'a toml::Value, key: &str) -> Result<&'a toml::Value> {
    let mut current = root;
    for segment in key.split('.') {
        if segment.is_empty() {
            bail!("invalid config key '{key}'");
        }
        current = match current {
            toml::Value::Table(table) => table
                .get(segment)
                .ok_or_else(|| anyhow!("unknown config key '{key}'"))?,
            toml::Value::Array(items) => {
                let index = segment.parse::<usize>().map_err(|_| {
                    anyhow!("config key '{key}' has non-numeric array segment '{segment}'")
                })?;
                items
                    .get(index)
                    .ok_or_else(|| anyhow!("config key '{key}' index '{index}' is out of range"))?
            }
            _ => bail!("config key '{key}' does not lead to a table or array"),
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

fn resolve_build(key: &str, context: &ExpansionContext) -> Result<toml::Value> {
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

fn requirement_for_value(
    value: &toml::Value,
    raw: &toml::Value,
    visiting: &mut Vec<String>,
    path: &str,
) -> Result<FormatsInterpolation> {
    match value {
        toml::Value::String(text) => requirement_for_string(text, raw, visiting, path),
        toml::Value::Array(items) => {
            let mut result = FormatsInterpolation::None;
            for (index, item) in items.iter().enumerate() {
                result = result.max(requirement_for_value(
                    item,
                    raw,
                    visiting,
                    &format!("{path}[{index}]"),
                )?);
            }
            Ok(result)
        }
        toml::Value::Table(table) => {
            let mut result = FormatsInterpolation::None;
            for (key, item) in table.iter() {
                result = result.max(requirement_for_value(
                    item,
                    raw,
                    visiting,
                    &format!("{path}.{key}"),
                )?);
            }
            Ok(result)
        }
        _ => Ok(FormatsInterpolation::None),
    }
}

fn requirement_for_string(
    input: &str,
    raw: &toml::Value,
    visiting: &mut Vec<String>,
    path: &str,
) -> Result<FormatsInterpolation> {
    let mut result = FormatsInterpolation::None;
    visit_tokens(path, input, |token| {
        let token = Token::parse(token);
        if token.key.starts_with("manifest:") || token.key.starts_with("build:") {
            result = FormatsInterpolation::Snapshot;
            return Ok(());
        }
        let Some(key) = token.key.strip_prefix("config:") else {
            return Ok(());
        };
        result = result.max(FormatsInterpolation::ConfigOnly);

        let full = format!("config:{key}");
        if visiting.iter().any(|entry| entry == &full) {
            return Ok(());
        }
        let Ok(value) = lookup_config(raw, key) else {
            return Ok(());
        };
        visiting.push(full);
        result = result.max(requirement_for_value(
            value,
            raw,
            visiting,
            &format!("config:{key}"),
        )?);
        visiting.pop();
        Ok(())
    })?;
    Ok(result)
}

fn visit_tokens<'a>(
    path: &str,
    input: &'a str,
    mut visit: impl FnMut(&'a str) -> Result<()>,
) -> Result<()> {
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        let run = dollar_run_before(rest, start) + 1;
        let tail = &rest[start + 2..];
        let end = find_token_end(tail);
        if end.is_none() && is_recognized_token(tail) && !run.is_multiple_of(2) {
            bail!("{path}: unterminated interpolation token in '{input}'");
        }
        let Some(end) = end else {
            break;
        };
        let token = &tail[..end];
        if is_recognized_token(token) && !run.is_multiple_of(2) {
            visit(token)?;
        }
        rest = &tail[end + 1..];
    }
    Ok(())
}

fn dollar_run_before(text: &str, index: usize) -> usize {
    let bytes = text.as_bytes();
    let mut run = 0usize;
    let mut position = index;
    while position > 0 && bytes[position - 1] == b'$' {
        run += 1;
        position -= 1;
    }
    run
}

fn push_dollars(output: &mut String, count: usize) {
    for _ in 0..count {
        output.push('$');
    }
}
