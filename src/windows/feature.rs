//! Windows installer feature definitions and merge/lookup helpers.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WindowsFeature {
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    default: bool,
}

impl WindowsFeature {
    pub(crate) fn new(
        title: impl Into<String>,
        description: Option<String>,
        default_enabled: bool,
    ) -> Self {
        Self {
            title: title.into(),
            description,
            default: default_enabled,
        }
    }

    pub(crate) fn title(&self) -> &str {
        self.title.trim()
    }

    pub(crate) fn description(&self) -> Option<&str> {
        self.description
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
    }

    pub(crate) fn default_enabled(&self) -> bool {
        self.default
    }
}

pub(crate) fn validate_features(features: &BTreeMap<String, WindowsFeature>) -> Result<()> {
    let mut seen = BTreeMap::<String, &str>::new();
    for (id, feature) in features {
        validate_feature(id, feature)?;
        let key = id.to_ascii_lowercase();
        if let Some(existing) = seen.insert(key, id.as_str()) {
            bail!(
                "windows feature '{id}' conflicts with '{existing}' (feature ids are case-insensitive)"
            );
        }
    }
    Ok(())
}

fn validate_feature(id: &str, feature: &WindowsFeature) -> Result<()> {
    validate_feature_id(id)?;
    if feature.title().is_empty() {
        bail!("windows feature '{id}' has empty title");
    }
    for value in [Some(feature.title()), feature.description()] {
        if let Some(value) = value
            && value
                .chars()
                .any(|character| matches!(character, '\r' | '\n'))
        {
            bail!("windows feature '{id}' title and description cannot contain newlines");
        }
    }
    Ok(())
}

pub(crate) fn merge_features(
    target: &mut BTreeMap<String, WindowsFeature>,
    source: BTreeMap<String, WindowsFeature>,
) -> Result<()> {
    for (id, feature) in source {
        validate_feature(&id, &feature)?;
        if let Some(existing) = target
            .keys()
            .find(|existing| existing.eq_ignore_ascii_case(&id))
            .cloned()
        {
            bail!(
                "windows feature '{id}' conflicts with '{existing}' (feature ids are case-insensitive)"
            );
        }
        target.insert(id, feature);
    }
    Ok(())
}

pub(crate) fn ensure_feature_defined(
    features: &BTreeMap<String, WindowsFeature>,
    feature: &str,
    context: &str,
) -> Result<()> {
    if canonical_feature_id(features, feature).is_none() {
        bail!("{context} references unknown windows feature '{feature}'");
    }
    Ok(())
}

pub(crate) fn canonical_feature_id<'a>(
    features: &'a BTreeMap<String, WindowsFeature>,
    feature: &str,
) -> Option<&'a str> {
    features
        .keys()
        .find(|existing| existing.eq_ignore_ascii_case(feature))
        .map(String::as_str)
}

fn validate_feature_id(id: &str) -> Result<()> {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        bail!("windows feature id cannot be empty");
    };
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        bail!(
            "windows feature id '{id}' must start with an ASCII letter or '_' and contain only ASCII letters, digits or '_'"
        );
    }
    if matches!(id.to_ascii_lowercase().as_str(), "not" | "and" | "or") {
        bail!("windows feature id '{id}' is reserved");
    }
    Ok(())
}
