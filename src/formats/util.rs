use anyhow::{Result, bail};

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
    for clause in normalized_list(clauses) {
        match policy {
            DependencyClausePolicy::NewlinesOnly => {
                if clause
                    .chars()
                    .any(|character| matches!(character, '\n' | '\r'))
                {
                    bail!("{config_key} must not contain newlines");
                }
            }
            DependencyClausePolicy::AllowedChars(is_allowed) => {
                if clause.chars().any(|character| !is_allowed(character)) {
                    bail!("{config_key} contains an invalid dependency clause: '{clause}'");
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate_metadata_field(
    field_name: &str,
    field_value: Option<&str>,
    required: bool,
    format_name: &str,
) -> Result<()> {
    match field_value {
        Some(field_value) => {
            if field_value
                .chars()
                .any(|character| matches!(character, '\n' | '\r'))
            {
                bail!("{field_name} must not contain newlines in {format_name} builds");
            }
            if required && field_value.trim().is_empty() {
                bail!("{field_name} is required for {format_name} builds");
            }
        }
        None if required => bail!("{field_name} is required for {format_name} builds"),
        None => {}
    }
    Ok(())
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
