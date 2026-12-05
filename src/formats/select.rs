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
