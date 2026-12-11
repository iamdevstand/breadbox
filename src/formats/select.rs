use std::str::FromStr;

use anyhow::{Result, bail};
use clap::builder::{PossibleValue, TypedValueParser};

use super::{Format, host_supported_formats};

#[derive(Clone, Copy, Debug)]
pub(crate) struct CliFormatParser;

impl TypedValueParser for CliFormatParser {
    type Value = String;

    fn parse_ref(
        &self,
        command: &clap::Command,
        _argument: Option<&clap::Arg>,
        value: &std::ffi::OsStr,
    ) -> std::result::Result<Self::Value, clap::Error> {
        value
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| invalid_format_value(command, "format must be valid UTF-8"))
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(cli_possible_values().into_iter()))
    }
}

fn invalid_format_value(command: &clap::Command, message: impl std::fmt::Display) -> clap::Error {
    let mut command = command.clone();
    command.error(clap::error::ErrorKind::InvalidValue, message)
}

fn cli_possible_values() -> Vec<PossibleValue> {
    host_supported_formats()
        .into_iter()
        .map(|format| PossibleValue::new(format.name).help(format.description))
        .collect()
}

pub(crate) fn resolve_cli_formats(values: &[String]) -> Result<Vec<Format>> {
    let supported = host_supported_formats();
    let mut formats = Vec::new();
    let mut unknown = Vec::new();
    let mut unsupported = Vec::new();

    for value in values {
        let value = value.trim();
        match Format::from_str(value) {
            Ok(format) if format.supports_host() => formats.push(format),
            Ok(format) => unsupported.push(format!(
                "{} (requires {})",
                format.name,
                format.host_label()
            )),
            Err(_) => unknown.push(unknown_format_detail(value, &supported)),
        }
    }

    let formats = deduplicate(&formats);
    if unknown.is_empty() && unsupported.is_empty() {
        return Ok(formats);
    }

    let supported_names = supported
        .iter()
        .map(|format| format.name)
        .collect::<Vec<_>>()
        .join(", ");
    let mut message = String::new();
    if !unknown.is_empty() {
        message.push_str(&format!("unknown format(s): {}", unknown.join("; ")));
    }
    if !unsupported.is_empty() {
        if !message.is_empty() {
            message.push('\n');
        }
        message.push_str(&format!(
            "format(s) not supported on host '{}': {}",
            std::env::consts::OS,
            unsupported.join(", ")
        ));
    }
    message.push_str(&format!("\nsupported on this host: {supported_names}"));
    bail!("{message}")
}

fn unknown_format_detail(value: &str, supported: &[Format]) -> String {
    let mut detail = format!("'{value}'");
    if let Some(suggestion) = suggestion(value, supported.iter().map(|format| format.name)) {
        detail.push_str(&format!(" (did you mean '{suggestion}'?)"));
    }
    detail
}

fn suggestion<'a>(value: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let value = value.to_ascii_lowercase();
    let mut best = None;
    let mut best_score = usize::MAX;
    let mut best_overlap = 0;
    for candidate in candidates {
        let score = edit_distance(&value, candidate);
        let overlap = longest_common_subsequence(&value, candidate);
        if score < best_score || (score == best_score && overlap > best_overlap) {
            best_score = score;
            best_overlap = overlap;
            best = Some(candidate);
        }
    }
    match best {
        Some(candidate) if best_score <= 3 && best_overlap >= 2 => Some(candidate),
        _ => None,
    }
}

fn longest_common_subsequence(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = vec![0; right.len() + 1];
    let mut current = vec![0; right.len() + 1];
    for left_char in left.chars() {
        current[0] = 0;
        for (j, right_char) in right.iter().copied().enumerate() {
            current[j + 1] = if left_char == right_char {
                previous[j] + 1
            } else {
                previous[j + 1].max(current[j])
            };
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut previous = (0..=right.len()).collect::<Vec<_>>();
    let mut current = vec![0; right.len() + 1];
    for (i, left_char) in left.chars().enumerate() {
        current[0] = i + 1;
        for (j, right_char) in right.iter().copied().enumerate() {
            let cost = usize::from(left_char != right_char);
            current[j + 1] = (previous[j + 1] + 1)
                .min(current[j] + 1)
                .min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

fn deduplicate(formats: &[Format]) -> Vec<Format> {
    let mut unique = Vec::new();
    for format in formats {
        if !unique.contains(format) {
            unique.push(*format);
        }
    }
    unique
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use clap::builder::TypedValueParser;

    use super::{
        CliFormatParser, deduplicate, edit_distance, longest_common_subsequence,
        resolve_cli_formats, suggestion, unknown_format_detail,
    };
    use crate::formats::{Format, host_supported_formats};

    fn format(name: &str) -> Format {
        name.parse().unwrap()
    }

    #[test]
    fn suggestion_finds_close_candidates() {
        let candidates = ["deb", "rpm", "raw"];

        assert_eq!(suggestion("de", candidates), Some("deb"));
        assert_eq!(suggestion("RPM", candidates), Some("rpm"));
        assert_eq!(
            suggestion("appimge", ["appimage", "deb", "rpm", "raw"]),
            Some("appimage")
        );
        assert_eq!(suggestion("anoter", ["another"]), Some("another"));
    }

    #[test]
    fn suggestion_rejects_distant_inputs() {
        let candidates = ["deb", "rpm", "raw"];

        assert_eq!(suggestion("zzz", candidates), None);
        assert_eq!(suggestion("x", candidates), None);
        assert_eq!(suggestion("", candidates), None);
    }

    #[test]
    fn unknown_format_detail_adds_suggestions() {
        assert_eq!(
            unknown_format_detail("appimge", &[format("appimage"), format("raw")]),
            "'appimge' (did you mean 'appimage'?)"
        );
        assert_eq!(unknown_format_detail("nope", &[format("deb")]), "'nope'");
    }

    #[test]
    fn rawr_suggests_raw() {
        assert_eq!(suggestion("rawr", ["deb", "rpm", "raw"]), Some("raw"));
    }

    #[test]
    fn edit_distance_computes_levenshtein() {
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("same", "same"), 0);
    }

    #[test]
    fn longest_common_subsequence_counts_chars() {
        assert_eq!(longest_common_subsequence("abcde", "ace"), 3);
        assert_eq!(longest_common_subsequence("kitten", "sitting"), 4);
        assert_eq!(longest_common_subsequence("", "abc"), 0);
    }

    #[test]
    fn deduplicate_preserves_first_occurrence_order() {
        let formats = [
            format("raw"),
            format("deb"),
            format("raw"),
            format("rpm"),
            format("deb"),
        ];

        let names = deduplicate(&formats)
            .iter()
            .map(|format| format.name)
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["raw", "deb", "rpm"]);
    }

    #[test]
    fn resolve_cli_formats_trims_and_deduplicates_any_host_formats() {
        let formats = resolve_cli_formats(&[" raw ".to_string(), "raw".to_string()]).unwrap();
        let names = formats.iter().map(|format| format.name).collect::<Vec<_>>();

        assert_eq!(names, vec!["raw"]);
    }

    #[test]
    fn resolve_cli_formats_rejects_unknown_formats() {
        let error = resolve_cli_formats(&["not-a-format".to_string()])
            .unwrap_err()
            .to_string();

        assert!(error.contains("unknown format(s): 'not-a-format'"));
        assert!(error.contains("supported on this host:"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn resolve_cli_formats_accepts_linux_formats() {
        let formats =
            resolve_cli_formats(&[" deb ".to_string(), "deb".to_string(), " raw ".to_string()])
                .unwrap();
        let names = formats.iter().map(|format| format.name).collect::<Vec<_>>();

        assert_eq!(names, vec!["deb", "raw"]);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn resolve_cli_formats_reports_host_unsupported_formats() {
        let error = resolve_cli_formats(&["deb".to_string()])
            .unwrap_err()
            .to_string();

        assert!(error.contains(&format!(
            "format(s) not supported on host '{}': deb (requires linux)",
            std::env::consts::OS
        )));
        assert!(error.contains("supported on this host:"));
    }

    #[test]
    fn cli_possible_values_lists_host_supported_formats() {
        let values = CliFormatParser
            .possible_values()
            .unwrap()
            .collect::<Vec<_>>();
        let names = values
            .iter()
            .map(|value| value.get_name())
            .collect::<Vec<_>>();
        let expected = host_supported_formats()
            .iter()
            .map(|format| format.name)
            .collect::<Vec<_>>();

        assert_eq!(names, expected);
    }

    #[test]
    fn cli_format_parser_accepts_utf8_values() {
        let command = clap::Command::new("test");
        let value = CliFormatParser
            .parse_ref(&command, None, OsStr::new("deb"))
            .unwrap();

        assert_eq!(value, "deb");
    }

    #[cfg(unix)]
    #[test]
    fn cli_format_parser_rejects_non_utf8_values() {
        use std::os::unix::ffi::OsStrExt;

        let command = clap::Command::new("test");
        let error = CliFormatParser
            .parse_ref(&command, None, OsStr::from_bytes(b"\xff"))
            .unwrap_err();

        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }
}
