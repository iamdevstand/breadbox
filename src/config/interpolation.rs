//! `${...}` interpolation for `breadbox.toml`.
//!
//! Supported namespaces:
//! - `config:` reads values from the current config (excluding `variables`).
//! - `manifest:` reads Cargo manifest-derived values.
//! - `build:` reads resolved build values (profile, arch, paths). While resolving
//!   `[build]` settings (`profile`, `out-dir`, `bin`), `manifest:` and `build:` tokens
//!   are unavailable. Only `var:` and `config:` tokens work there.
//! - `var:` reads from top-level `[variables]`.
//!
//! Whole-string tokens preserve typed TOML values. Embedded tokens stringify.
//! `$${...}` escapes a token literally. Conversions (`|str|int|float|bool`) are
//! supported for scalar coercion.

use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::project::ProjectSnapshot;

const NAMESPACE_PREFIXES: [&str; 4] = ["config:", "manifest:", "build:", "var:"];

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
    if context.bootstrap && matches!(key, "profile" | "out-dir" | "binary-path") {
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

#[cfg(test)]
mod tests {
    use crate::test;

    use super::*;

    fn parse(input: &str) -> toml::Value {
        toml::from_str(input).unwrap()
    }

    fn expand_toml(input: &str, snapshot: Option<&ProjectSnapshot>) -> Result<toml::Value> {
        let mut root = parse(input);
        expand(&mut root, snapshot, "test.toml")?;
        Ok(root)
    }

    fn get<'a>(root: &'a toml::Value, path: &[&str]) -> &'a toml::Value {
        path.iter().fold(root, |value, key| {
            value
                .get(*key)
                .unwrap_or_else(|| panic!("missing key {key}"))
        })
    }

    fn string(value: &str) -> toml::Value {
        toml::Value::String(value.to_string())
    }

    fn array(values: &[toml::Value]) -> toml::Value {
        toml::Value::Array(values.to_vec())
    }

    #[test]
    fn exact_scalar_token_becomes_string() {
        let root = expand_toml("value = \"${manifest:version}\"", Some(&test::snapshot())).unwrap();
        assert_eq!(get(&root, &["value"]), &string("1.2.3"));
    }

    #[test]
    fn exact_list_token_stays_list() {
        let root = expand_toml("value = \"${manifest:authors}\"", Some(&test::snapshot())).unwrap();
        assert_eq!(
            get(&root, &["value"]),
            &array(&[string("Alice"), string("Bob")])
        );
    }

    #[test]
    fn exact_list_element_token_becomes_string() {
        let root =
            expand_toml("value = \"${manifest:authors.1}\"", Some(&test::snapshot())).unwrap();
        assert_eq!(get(&root, &["value"]), &string("Bob"));
    }

    #[test]
    fn embedded_manifest_list_joins() {
        let root = expand_toml(
            "value = \"Authors: ${manifest:authors}\"",
            Some(&test::snapshot()),
        )
        .unwrap();
        assert_eq!(get(&root, &["value"]), &string("Authors: Alice, Bob"));
    }

    #[test]
    fn string_conversion_joins_list() {
        let root = expand_toml(
            "value = \"${manifest:authors|str}\"",
            Some(&test::snapshot()),
        )
        .unwrap();
        assert_eq!(get(&root, &["value"]), &string("Alice, Bob"));
    }

    #[test]
    fn conversions_parse_scalars() {
        let root = expand_toml(
            r#"
[values]
integer = 42
float = 3.25
boolean = true
integer-text = " 7 "
float-text = "2.5"
bool-text = "TrUe"

[outputs]
int-value = "${config:values.integer|int}"
int-text = "${config:values.integer-text|int}"
float-value = "${config:values.float|float}"
float-int = "${config:values.integer|float}"
float-text = "${config:values.float-text|float}"
bool-value = "${config:values.boolean|bool}"
bool-text = "${config:values.bool-text|bool}"
"#,
            None,
        )
        .unwrap();

        assert_eq!(
            get(&root, &["outputs", "int-value"]),
            &toml::Value::Integer(42)
        );
        assert_eq!(
            get(&root, &["outputs", "int-text"]),
            &toml::Value::Integer(7)
        );
        assert_eq!(
            get(&root, &["outputs", "float-value"]),
            &toml::Value::Float(3.25)
        );
        assert_eq!(
            get(&root, &["outputs", "float-int"]),
            &toml::Value::Float(42.0)
        );
        assert_eq!(
            get(&root, &["outputs", "float-text"]),
            &toml::Value::Float(2.5)
        );
        assert_eq!(
            get(&root, &["outputs", "bool-value"]),
            &toml::Value::Boolean(true)
        );
        assert_eq!(
            get(&root, &["outputs", "bool-text"]),
            &toml::Value::Boolean(true)
        );
    }

    #[test]
    fn string_conversion_stringifies_scalars_and_lists() {
        let root = expand_toml(
            r#"
[values]
integer = 42
float = 3.25
boolean = true
list = ["a", "b"]

[outputs]
int-str = "${config:values.integer|str}"
float-str = "${config:values.float|str}"
bool-str = "${config:values.boolean|str}"
list-str = "${config:values.list|str}"
"#,
            None,
        )
        .unwrap();

        assert_eq!(get(&root, &["outputs", "int-str"]), &string("42"));
        assert_eq!(get(&root, &["outputs", "float-str"]), &string("3.25"));
        assert_eq!(get(&root, &["outputs", "bool-str"]), &string("true"));
        assert_eq!(get(&root, &["outputs", "list-str"]), &string("a, b"));
    }

    #[test]
    fn invalid_conversions_error() {
        for input in [
            "value = \"${manifest:version|int}\"",
            "value = \"${manifest:version|float}\"",
            "value = \"${manifest:description|bool}\"",
            "value = \"${manifest:authors|int}\"",
        ] {
            let error = format!(
                "{:#}",
                expand_toml(input, Some(&test::snapshot())).unwrap_err()
            );
            assert!(
                error.contains("cannot be converted"),
                "unexpected error: {error}"
            );
        }
    }

    #[test]
    fn config_list_token_copies_typed_list() {
        let root = expand_toml(
            r#"
[formats.deb]
extra-depends = ["ca-certificates", "libgtk-3-0"]

[formats.rpm]
extra-requires = "${config:formats.deb.extra-depends}"
"#,
            None,
        )
        .unwrap();

        assert_eq!(
            get(&root, &["formats", "rpm", "extra-requires"]),
            &array(&[string("ca-certificates"), string("libgtk-3-0")])
        );
    }

    #[test]
    fn config_list_inside_array_becomes_nested() {
        let root = expand_toml(
            r#"
[formats.deb]
extra-depends = ["a", "b"]

[formats.rpm]
extra-requires = ["${config:formats.deb.extra-depends}"]
"#,
            None,
        )
        .unwrap();

        let dependencies = get(&root, &["formats", "rpm", "extra-requires"])
            .as_array()
            .unwrap();
        assert_eq!(dependencies.len(), 1);
        assert_eq!(&dependencies[0], &array(&[string("a"), string("b")]));
    }

    #[test]
    fn embedded_config_list_requires_str_conversion() {
        let mut root = parse(
            r#"
[formats.deb]
extra-depends = ["a", "b"]

[formats.rpm]
extra-requires = ["prefix ${config:formats.deb.extra-depends}"]
"#,
        );
        let error = expand(&mut root, None, "test.toml")
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a scalar"), "unexpected error: {error}");

        let root = expand_toml(
            r#"
[formats.deb]
extra-depends = ["a", "b"]

[formats.rpm]
extra-requires = ["prefix ${config:formats.deb.extra-depends|str}"]
"#,
            None,
        )
        .unwrap();
        assert_eq!(
            get(&root, &["formats", "rpm", "extra-requires"]),
            &array(&[string("prefix a, b")])
        );
    }

    #[test]
    fn config_values_expand_recursively() {
        let root = expand_toml(
            r#"
app-name = "${manifest:package-name}"

[formats.deb]
extra-depends = ["${config:app-name}"]
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert_eq!(get(&root, &["app-name"]), &string("demo"));
        assert_eq!(
            get(&root, &["formats", "deb", "extra-depends"]),
            &array(&[string("demo")])
        );
    }

    #[test]
    fn manifest_homepage_and_documentation_expand() {
        let root = expand_toml(
            r#"
homepage = "${manifest:homepage}"

[metadata]
support-url = "${manifest:documentation}"
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert_eq!(get(&root, &["homepage"]), &string("https://example.com"));
        assert_eq!(
            get(&root, &["metadata", "support-url"]),
            &string("https://docs.example.com/demo")
        );
    }

    #[test]
    fn manifest_package_metadata_expands() {
        let root = expand_toml(
            r#"
description-short = "${manifest:description}"
license-name = "${manifest:license}"
publisher = "Built by ${manifest:authors.0}"
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert_eq!(get(&root, &["description-short"]), &string("Demo app"));
        assert_eq!(get(&root, &["license-name"]), &string("MIT"));
        assert_eq!(get(&root, &["publisher"]), &string("Built by Alice"));
    }

    #[test]
    fn config_table_token_stays_table() {
        let root = expand_toml(
            r#"
[metadata]
owner = { name = "Alice" }

[formats.rpm]
extra-requires = "${config:metadata.owner}"
"#,
            None,
        )
        .unwrap();

        let owner = get(&root, &["formats", "rpm", "extra-requires"]);
        assert_eq!(owner.as_table().unwrap().len(), 1);
        assert_eq!(get(owner, &["name"]), &string("Alice"));
    }

    #[test]
    fn config_cycles_error() {
        let mut root = parse(
            r#"
[formats.deb]
extra-depends = ["${config:formats.rpm.extra-requires.0}"]

[formats.rpm]
extra-requires = ["${config:formats.deb.extra-depends.0}"]
"#,
        );
        let error = format!("{:#}", expand(&mut root, None, "test.toml").unwrap_err());
        assert!(
            error.contains("interpolation cycle"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn variables_expand_globally() {
        let root = expand_toml(
            r#"
publisher = "Built by ${var:company}"
description-short = "${var:tagline}"

[variables]
company = "Devstand"
app = "${manifest:package-name}"
tagline = "${var:app} ${manifest:version} link manager"
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert!(root.get("variables").is_none());
        let config: crate::config::BreadboxConfig = root.try_into().unwrap();
        assert_eq!(config.publisher(), Some("Built by Devstand"));
        assert_eq!(config.description_short(), Some("demo 1.2.3 link manager"));
    }

    #[test]
    fn variable_tokens_preserve_types() {
        let root = expand_toml(
            r#"
[variables]
integer = 42
boolean = true
list = ["a", "b"]

[outputs]
integer = "${var:integer|int}"
boolean = "${var:boolean|bool}"
list = "${var:list}"
text = "${var:integer|str}"
"#,
            None,
        )
        .unwrap();

        assert_eq!(
            get(&root, &["outputs", "integer"]),
            &toml::Value::Integer(42)
        );
        assert_eq!(
            get(&root, &["outputs", "boolean"]),
            &toml::Value::Boolean(true)
        );
        assert_eq!(
            get(&root, &["outputs", "list"]),
            &array(&[string("a"), string("b")])
        );
        assert_eq!(get(&root, &["outputs", "text"]), &string("42"));
    }

    #[test]
    fn variable_cycles_error() {
        let mut root = parse(
            r#"
[variables]
a = "${var:b}"
b = "${var:a}"

[outputs]
value = "${var:a}"
"#,
        );
        let error = format!("{:#}", expand(&mut root, None, "test.toml").unwrap_err());
        assert!(
            error.contains("interpolation cycle"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn unknown_variable_errors() {
        let error = format!(
            "{:#}",
            expand_toml(
                r#"
[variables]
known = "x"

[outputs]
value = "${var:missing}"
"#,
                None,
            )
            .unwrap_err()
        );
        assert!(
            error.contains("unknown variable 'missing'"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn invalid_variables_are_rejected() {
        let error = format!(
            "{:#}",
            expand_toml("variables = \"bad\"", None).unwrap_err()
        );
        assert!(
            error.contains("'variables' must be a table"),
            "unexpected error: {error}"
        );

        let error = format!(
            "{:#}",
            expand_toml(
                r#"
[variables]
name = "breadbox"

[outputs]
value = "${config:variables.name}"
"#,
                None,
            )
            .unwrap_err()
        );
        assert!(
            error.contains("cannot reference 'variables'"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn variables_expand_lazily() {
        let root = expand_toml(
            r#"
publisher = "ok"

[variables]
unused = "${config:formats.deb.shlibdeps}"
"#,
            None,
        )
        .unwrap();
        assert_eq!(get(&root, &["publisher"]), &string("ok"));

        let error = format!(
            "{:#}",
            expand_toml(
                r#"
publisher = "${var:broken}"

[variables]
broken = "${config:formats.deb.shlibdeps}"
"#,
                None,
            )
            .unwrap_err()
        );
        assert!(
            error.contains("unknown config key 'formats.deb.shlibdeps'"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn namespace_prefixes_have_resolvers() {
        for prefix in NAMESPACE_PREFIXES {
            let input = format!("value = \"${{{prefix}missing}}\"");
            let error = format!(
                "{:#}",
                expand_toml(&input, Some(&test::snapshot())).unwrap_err()
            );
            assert!(
                !error.contains("unknown interpolation namespace"),
                "missing resolver for '{prefix}': {error}"
            );
        }
    }

    #[test]
    fn escaped_tokens_keep_parity() {
        let root = expand_toml(
            r#"
literal = "$${manifest:version}"
leading = "$$${manifest:version}"
double = "$$$${manifest:version}"
plain = "cost $$ 5"
mixed = "${manifest:version} $${manifest:version} $$${manifest:version}"
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert_eq!(get(&root, &["literal"]), &string("${manifest:version}"));
        assert_eq!(get(&root, &["leading"]), &string("$1.2.3"));
        assert_eq!(get(&root, &["double"]), &string("$${manifest:version}"));
        assert_eq!(get(&root, &["plain"]), &string("cost $$ 5"));
        assert_eq!(
            get(&root, &["mixed"]),
            &string("1.2.3 ${manifest:version} $1.2.3")
        );
    }

    #[test]
    fn unterminated_token_errors() {
        let error = expand_toml("value = \"${manifest:version\"", Some(&test::snapshot()))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unterminated interpolation token"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn escaped_unterminated_token_is_literal() {
        let root = expand_toml("value = \"$${manifest:version\"", Some(&test::snapshot())).unwrap();
        assert_eq!(get(&root, &["value"]), &string("${manifest:version"));
    }

    #[test]
    fn build_settings_bootstrap_expands_variables() {
        let raw = parse(
            r#"
[variables]
prof = "dev"

[build]
profile = "${var:prof}"
out-dir = "out/${var:prof}"
"#,
        );
        let mut build = raw.get("build").unwrap().clone();

        expand_build_settings(&mut build, &raw, "breadbox.toml").unwrap();

        assert_eq!(get(&build, &["profile"]), &string("dev"));
        assert_eq!(get(&build, &["out-dir"]), &string("out/dev"));
    }

    #[test]
    fn build_settings_bootstrap_rejects_config_derived_tokens() {
        let raw = parse("[build]\nprofile = \"${build:profile}\"\n");
        let mut build = raw.get("build").unwrap().clone();

        let error = format!(
            "{:#}",
            expand_build_settings(&mut build, &raw, "breadbox.toml").unwrap_err()
        );

        assert!(error.contains("cannot be used while resolving [build] settings"));
    }

    #[test]
    fn build_settings_bootstrap_rejects_snapshot_dependent_tokens() {
        let raw = parse("[build]\nprofile = \"${build:arch}\"\n");
        let mut build = raw.get("build").unwrap().clone();

        let error = format!(
            "{:#}",
            expand_build_settings(&mut build, &raw, "breadbox.toml").unwrap_err()
        );

        assert!(error.contains("interpolation requires project metadata"));
    }

    #[test]
    fn build_tokens_resolve_against_snapshot() {
        let root = expand_toml(
            r#"
[values]
profile = "${build:profile}"
out-dir = "${build:out-dir}"
binary-path = "${build:binary-path}"
arch = "${build:arch}"
"#,
            Some(&test::snapshot()),
        )
        .unwrap();

        assert_eq!(get(&root, &["values", "profile"]), &string("release"));
        assert_eq!(get(&root, &["values", "out-dir"]), &string("/project/dist"));
        assert_eq!(
            get(&root, &["values", "binary-path"]),
            &string("/project/target/release/demo")
        );
        assert_eq!(get(&root, &["values", "arch"]), &string("x86_64"));
    }

    #[test]
    fn components_expand_typed_config_values() {
        let root = expand_toml(
            r#"
[formats.deb]
shlibdeps = true

[components.browser-registration]
enabled = "${config:formats.deb.shlibdeps|bool}"
"#,
            None,
        )
        .unwrap();

        assert_eq!(
            get(&root, &["components", "browser-registration", "enabled"]),
            &toml::Value::Boolean(true)
        );
        let _: crate::config::BreadboxConfig = root.try_into().unwrap();
    }
}
