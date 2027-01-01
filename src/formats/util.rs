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

pub(super) fn validated_normalized_list<'a>(
    values: &'a [String],
    key: &str,
    validation: &mut Validation,
) -> Vec<&'a str> {
    let mut result = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() {
            validation.push(anyhow!("{key} contains an empty value"));
            continue;
        }
        if value
            .chars()
            .any(|character| matches!(character, '\n' | '\r'))
        {
            validation.push(anyhow!("{key} must not contain newlines"));
            continue;
        }
        result.push(value);
    }
    result
}

pub(super) fn normalized_deduped(values: &[String]) -> Vec<&str> {
    normalized_deduped_strs(normalized_list(values))
}

pub(super) fn normalized_deduped_strs<'a>(
    values: impl IntoIterator<Item = &'a str>,
) -> Vec<&'a str> {
    let mut result = Vec::new();
    for value in values
        .into_iter()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !result.contains(&value) {
            result.push(value);
        }
    }
    result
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

pub(super) fn sanitized_package_name(
    name: &str,
    is_allowed_extra: fn(char) -> bool,
    package_kind: &str,
    build_label: &str,
    min_length: Option<usize>,
) -> Result<String> {
    let article = match package_kind.chars().next() {
        Some('A' | 'E' | 'I' | 'O' | 'U' | 'R') => "an",
        _ => "a",
    };
    let conversion_error = format!(
        "package name '{name}' cannot be converted to {article} {package_kind} package name"
    );
    let min_length = min_length.map(|required_length| {
        let count = match required_length {
            1 => "one".to_string(),
            2 => "two".to_string(),
            3 => "three".to_string(),
            4 => "four".to_string(),
            5 => "five".to_string(),
            other => other.to_string(),
        };
        (
            required_length,
            format!(
                "package name '{name}' must be at least {count} characters for {build_label} builds"
            ),
        )
    });
    let min_length = min_length
        .as_ref()
        .map(|(required_length, message)| (*required_length, message.as_str()));
    sanitize_package_name(name, is_allowed_extra, &conversion_error, min_length)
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

#[cfg(test)]
mod tests {
    use crate::validation::Validation;

    use super::{
        DependencyClausePolicy, normalized_list, sanitize_package_name,
        validate_dependency_clauses, validate_required_field, validate_required_fields,
        validated_normalized_list,
    };

    fn list(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn allowed_clause_char(character: char) -> bool {
        character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '+')
    }

    fn allowed_name_char(character: char) -> bool {
        matches!(character, '.' | '+' | '-')
    }

    #[test]
    fn normalized_list_trims_and_drops_empty_entries() {
        let entries = list(&[" alpha ", "", "  ", "beta", "alpha"]);

        assert_eq!(normalized_list(&entries), ["alpha", "beta", "alpha"]);
    }

    #[test]
    fn validated_normalized_list_reports_empty_and_newline_values() {
        let mut validation = Validation::new();
        let entries = list(&[" ok ", "", "line\nbreak"]);
        let values =
            validated_normalized_list(&entries, "formats.appimage.libraries", &mut validation);

        assert_eq!(values, ["ok"]);
        let error = validation.finish().unwrap_err().to_string();
        assert!(error.contains("formats.appimage.libraries contains an empty value"));
        assert!(error.contains("formats.appimage.libraries must not contain newlines"));
    }

    #[test]
    fn dependency_clauses_reject_newlines() {
        assert!(
            validate_dependency_clauses(
                &list(&[" libc6 (>= 2.31) ", ""]),
                "formats.rpm.extra-requires",
                DependencyClausePolicy::NewlinesOnly,
            )
            .is_ok()
        );

        for clause in ["line\nbreak", "carriage\rreturn"] {
            let error = validate_dependency_clauses(
                &list(&["ok", clause]),
                "formats.rpm.extra-requires",
                DependencyClausePolicy::NewlinesOnly,
            )
            .unwrap_err()
            .to_string();

            assert_eq!(
                error,
                "formats.rpm.extra-requires must not contain newlines"
            );
        }
    }

    #[test]
    fn dependency_clauses_enforce_allowed_characters() {
        assert!(
            validate_dependency_clauses(
                &list(&["valid-clause.1", "  "]),
                "formats.deb.extra-depends",
                DependencyClausePolicy::AllowedChars(allowed_clause_char),
            )
            .is_ok()
        );

        let error = validate_dependency_clauses(
            &list(&["bad clause", "worse/clause"]),
            "formats.deb.extra-depends",
            DependencyClausePolicy::AllowedChars(allowed_clause_char),
        )
        .unwrap_err()
        .to_string();

        assert!(
            error.contains("configuration has 2 errors"),
            "unexpected error: {error}"
        );
        assert!(
            error.contains("contains an invalid dependency clause: 'bad clause'"),
            "unexpected error: {error}"
        );
        assert!(
            error.contains("contains an invalid dependency clause: 'worse/clause'"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn required_fields_reject_missing_and_blank_values() {
        assert!(validate_required_field("summary", Some("Demo"), "rpm").is_ok());
        assert!(validate_required_field("summary", Some("  "), "rpm").is_err());

        let error = validate_required_field("publisher", None, "deb")
            .unwrap_err()
            .to_string();

        assert_eq!(error, "publisher is required for deb builds");
    }

    #[test]
    fn required_fields_collect_all_missing_entries() {
        let mut validation = Validation::new();
        validate_required_fields(
            &mut validation,
            "rpm",
            &[
                ("description-short", Some("Summary")),
                ("description-long", None),
                ("license-name", Some(" ")),
            ],
        );

        let error = validation.finish().unwrap_err().to_string();

        assert_eq!(
            error,
            "configuration has 2 errors:\n  - description-long is required for rpm builds\n  - license-name is required for rpm builds"
        );
    }

    #[test]
    fn package_name_normalizes_case_and_underscores() {
        assert_eq!(
            sanitize_package_name("My_App.2", allowed_name_char, "invalid name", None).unwrap(),
            "my-app.2"
        );
    }

    #[test]
    fn package_name_rejects_invalid_and_leading_characters() {
        let error = sanitize_package_name("my app", allowed_name_char, "invalid name", None)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid name");

        for name in [".hidden", "-hidden", "_hidden", ""] {
            let error = sanitize_package_name(name, allowed_name_char, "invalid name", None)
                .unwrap_err()
                .to_string();
            assert_eq!(error, "invalid name", "unexpected error for '{name}'");
        }
    }

    #[test]
    fn package_name_enforces_minimum_length() {
        assert_eq!(
            sanitize_package_name(
                "ab",
                allowed_name_char,
                "invalid name",
                Some((2, "name is too short"))
            )
            .unwrap(),
            "ab"
        );

        let error = sanitize_package_name(
            "a",
            allowed_name_char,
            "invalid name",
            Some((2, "name is too short")),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(error, "name is too short");
    }
}
