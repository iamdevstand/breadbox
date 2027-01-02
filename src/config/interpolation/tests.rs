use anyhow::Result;

use super::NAMESPACE_PREFIXES;
use super::expand::{expand, expand_build_settings};
use crate::project::ProjectSnapshot;
use crate::test;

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
    let root = expand_toml("value = \"${manifest:authors.1}\"", Some(&test::snapshot())).unwrap();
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
    let raw = parse("[build]\nfeatures = [\"${build:arch}\"]\n");
    let mut build = raw.get("build").unwrap().clone();

    let error = format!(
        "{:#}",
        expand_build_settings(&mut build, &raw, "breadbox.toml").unwrap_err()
    );

    assert!(error.contains("cannot be used while resolving [build] settings"));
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
