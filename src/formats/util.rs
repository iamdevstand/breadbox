use anyhow::{Result, anyhow, bail};

use crate::validation::Validation;

pub(super) fn normalized_list(entries: &[String]) -> Vec<&str> {
    entries
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .collect()
}

#[derive(Clone, Copy)]
pub(super) enum DependencyClausePolicy {
    NewlinesOnly,
    AllowedChars(fn(char) -> bool),
}

pub(super) fn validate_dependency_clauses(
    clauses: &[String],
    config_key: &str,
    policy: DependencyClausePolicy,
) -> Result<()> {
    let mut validation = Validation::new();
    for clause in normalized_list(clauses) {
        match policy {
            DependencyClausePolicy::NewlinesOnly => {
                if clause
                    .chars()
                    .any(|character| matches!(character, '\n' | '\r'))
                {
                    validation.push(anyhow!("{config_key} must not contain newlines"));
                }
            }
            DependencyClausePolicy::AllowedChars(is_allowed) => {
                if clause.chars().any(|character| !is_allowed(character)) {
                    validation.push(anyhow!(
                        "{config_key} contains an invalid dependency clause: '{clause}'"
                    ));
                }
            }
        }
    }
    validation.finish()
}

pub(super) fn validate_required_field(
    field_name: &str,
    field_value: Option<&str>,
    format_name: &str,
) -> Result<()> {
    match field_value {
        Some(value) if !value.trim().is_empty() => Ok(()),
        _ => bail!("{field_name} is required for {format_name} builds"),
    }
}

pub(super) fn validate_required_fields(
    validation: &mut Validation,
    format_name: &str,
    fields: &[(&str, Option<&str>)],
) {
    for (field_name, field_value) in fields {
        validation.check(validate_required_field(
            field_name,
            *field_value,
            format_name,
        ));
    }
}

pub(super) fn sanitize_package_name(
    package_name: &str,
    is_allowed_extra: fn(char) -> bool,
    conversion_error: &str,
    min_length: Option<(usize, &str)>,
) -> Result<String> {
    let mut sanitized = String::new();
    for character in package_name.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_alphanumeric() || is_allowed_extra(character) {
            sanitized.push(character);
        } else if character == '_' {
            sanitized.push('-');
        } else {
            bail!("{conversion_error}");
        }
    }
    if !sanitized
        .chars()
        .next()
        .is_some_and(|character| character.is_ascii_alphanumeric())
    {
        bail!("{conversion_error}");
    }
    if let Some((required_length, too_short_error)) = min_length
        && sanitized.chars().count() < required_length
    {
        bail!("{too_short_error}");
    }
    Ok(sanitized)
}
