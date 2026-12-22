use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::config::BreadboxConfig;
use crate::validation::Validation;

use super::config::InstallScope;
use super::feature::{self as windows_feature, WindowsFeature};
use super::install::{InstallFileCondition, InstallFiles};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EnvironmentScope {
    User,
    Machine,
}

impl EnvironmentScope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Machine => "machine",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EnvironmentPart {
    First,
    #[default]
    Last,
}

impl EnvironmentPart {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Last => "last",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct EnvironmentEntry {
    pub(crate) name: String,
    pub(crate) value: String,
    #[serde(default)]
    pub(crate) feature: Option<String>,
    #[serde(default)]
    pub(crate) part: Option<EnvironmentPart>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedEnvironmentEntry {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) scope: EnvironmentScope,
    pub(crate) feature: Option<String>,
    pub(crate) condition: InstallFileCondition,
    pub(crate) part: EnvironmentPart,
}

impl ResolvedEnvironmentEntry {
    pub(crate) fn is_path(&self) -> bool {
        is_path_name(&self.name)
    }
}

pub(crate) fn is_path_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("PATH")
}

pub(crate) fn wix_value(value: &str) -> String {
    value.replace("{app}", "[APPLICATIONFOLDER]")
}

pub(crate) fn validate_entry(id: &str, entry: &EnvironmentEntry) -> Result<()> {
    let field = format!("install.windows.environment.{id}");
    let mut validation = Validation::new();
    let name = entry.name.trim();
    if name.is_empty() {
        validation.push(anyhow!("{field} has empty name"));
    } else if name != entry.name
        || name.contains('=')
        || name.chars().any(|character| character.is_control())
    {
        validation.push(anyhow!(
            "{field} name must not contain '=' or control characters or surrounding whitespace"
        ));
    }
    validation.check(validate_value(&field, &entry.value));
    if entry.part.is_some() && !is_path_name(name) {
        validation.push(anyhow!("{field} part is only supported for PATH entries"));
    }
    if entry
        .feature
        .as_deref()
        .is_some_and(|feature| feature.trim().is_empty())
    {
        validation.push(anyhow!("{field} has empty feature"));
    }
    validation.finish()
}

pub(crate) fn resolve(
    config: &BreadboxConfig,
    features: &BTreeMap<String, WindowsFeature>,
) -> Result<Vec<ResolvedEnvironmentEntry>> {
    let Some(files) = &config.install.windows else {
        return Ok(Vec::new());
    };
    let install_scope = config.windows.install_scope();
    let variants = match install_scope {
        InstallScope::User => vec![(EnvironmentScope::User, InstallFileCondition::Any)],
        InstallScope::Machine => vec![(EnvironmentScope::Machine, InstallFileCondition::Any)],
        InstallScope::Choose => vec![
            (EnvironmentScope::User, InstallFileCondition::User),
            (EnvironmentScope::Machine, InstallFileCondition::Admin),
        ],
    };
    let mut resolved = Vec::new();
    for (id, entry) in files.environment() {
        let feature = entry
            .feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|feature| {
                windows_feature::canonical_feature_id(features, feature)
                    .unwrap_or(feature)
                    .to_owned()
            });
        let part = entry.part.unwrap_or_default();
        for &(scope, condition) in &variants {
            resolved.push(ResolvedEnvironmentEntry {
                id: id.clone(),
                name: entry.name.trim().to_owned(),
                value: entry.value.clone(),
                scope,
                feature: feature.clone(),
                condition,
                part,
            });
        }
    }
    Ok(resolved)
}

pub(crate) fn validate_feature_refs(
    files: &InstallFiles,
    features: &BTreeMap<String, WindowsFeature>,
) -> Result<()> {
    let mut validation = Validation::new();
    for (id, entry) in files.environment() {
        if let Some(feature) = entry
            .feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            validation.check(windows_feature::ensure_feature_defined(
                features,
                feature,
                &format!("install.windows.environment.{id}"),
            ));
        }
    }
    validation.finish()
}

fn validate_value(field: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() || value.chars().any(|character| character.is_control()) {
        bail!("{field} value must not be empty or contain control characters");
    }
    let mut rest = value;
    while let Some(index) = rest.find('{') {
        if !rest[index..].starts_with("{app}") {
            bail!("{field} value may only use the {{app}} install macro");
        }
        rest = &rest[index + 5..];
    }
    if rest.contains('}') {
        bail!("{field} value has an unmatched '}}'");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, value: &str) -> EnvironmentEntry {
        EnvironmentEntry {
            name: name.to_string(),
            value: value.to_string(),
            feature: None,
            part: None,
        }
    }

    #[test]
    fn validates_names_values_and_part() {
        assert!(validate_entry("path", &entry("PATH", "{app}\\bin")).is_ok());
        assert!(validate_entry("home", &entry("MYAPP_HOME", "{app}\\lib\\%DATA%")).is_ok());
        assert!(validate_entry("path", &entry("PATH", "{app}\\bin")).is_ok());
        let mut part = entry("PATH", "{app}\\bin");
        part.part = Some(EnvironmentPart::First);
        assert!(validate_entry("path", &part).is_ok());
        let mut bad_part = entry("MYAPP_HOME", "{app}");
        bad_part.part = Some(EnvironmentPart::First);
        assert!(validate_entry("home", &bad_part).is_err());
        assert!(validate_entry("bad", &entry("BAD=NAME", "{app}")).is_err());
        assert!(validate_entry("bad", &entry("", "{app}")).is_err());
        assert!(validate_entry("bad", &entry("NAME", "{localappdata}\\app")).is_err());
        assert!(validate_entry("bad", &entry("NAME", "unmatched }")).is_err());
        assert!(validate_entry("bad", &entry("NAME", "")).is_err());
        assert_eq!(wix_value("{app}\\bin"), "[APPLICATIONFOLDER]\\bin");
    }

    #[test]
    fn resolve_follows_install_scope() {
        let choose: BreadboxConfig = toml::from_str(
            r#"
            [windows]
            install-scope = "choose"

            [install.windows.features.add_to_path]
            title = "Add to PATH"

            [install.windows.environment.path]
            name = "PATH"
            value = '{app}\bin'
            feature = "add_to_path"
            part = "first"

            [install.windows.environment.home]
            name = "MYAPP_HOME"
            value = "{app}"
            "#,
        )
        .unwrap();
        let features = super::super::install::effective_features(&choose, &[]).unwrap();
        let resolved = resolve(&choose, &features).unwrap();
        assert_eq!(resolved.len(), 4);
        assert_eq!(resolved[0].name, "MYAPP_HOME");
        assert_eq!(resolved[0].scope, EnvironmentScope::User);
        assert_eq!(resolved[0].condition, InstallFileCondition::User);
        assert!(!resolved[0].is_path());
        assert_eq!(resolved[1].name, "MYAPP_HOME");
        assert_eq!(resolved[1].scope, EnvironmentScope::Machine);
        assert_eq!(resolved[1].condition, InstallFileCondition::Admin);
        assert_eq!(resolved[2].name, "PATH");
        assert_eq!(resolved[2].scope, EnvironmentScope::User);
        assert_eq!(resolved[2].condition, InstallFileCondition::User);
        assert_eq!(resolved[2].part, EnvironmentPart::First);
        assert_eq!(resolved[2].feature.as_deref(), Some("add_to_path"));
        assert!(resolved[2].is_path());
        assert_eq!(resolved[3].scope, EnvironmentScope::Machine);
        assert_eq!(resolved[3].condition, InstallFileCondition::Admin);

        for (install_scope, expected_scope) in [
            ("user", EnvironmentScope::User),
            ("machine", EnvironmentScope::Machine),
        ] {
            let config: BreadboxConfig = toml::from_str(&format!(
                r#"
                [windows]
                install-scope = "{install_scope}"

                [install.windows.environment.path]
                name = "PATH"
                value = '{{app}}\bin'
                "#
            ))
            .unwrap();
            let resolved = resolve(&config, &features).unwrap();
            assert_eq!(resolved.len(), 1);
            assert_eq!(resolved[0].scope, expected_scope);
            assert_eq!(resolved[0].condition, InstallFileCondition::Any);
        }
    }

    #[test]
    fn validates_feature_refs_and_rejects_removed_keys() {
        let valid: BreadboxConfig = toml::from_str(
            r#"
            [windows]
            install-scope = "choose"

            [install.windows.features.add_to_path]
            title = "Add to PATH"

            [install.windows.environment.path]
            name = "PATH"
            value = '{app}\bin'
            feature = "add_to_path"
            "#,
        )
        .unwrap();
        let features = super::super::install::effective_features(&valid, &[]).unwrap();
        assert!(validate_feature_refs(valid.install.windows.as_ref().unwrap(), &features).is_ok());

        let bad_feature: BreadboxConfig = toml::from_str(
            r#"
            [install.windows.environment.path]
            name = "PATH"
            value = '{app}\bin'
            feature = "missing"
            "#,
        )
        .unwrap();
        assert!(
            validate_feature_refs(bad_feature.install.windows.as_ref().unwrap(), &features)
                .is_err()
        );

        assert!(
            toml::from_str::<BreadboxConfig>(
                r#"
            [install.windows.environment.path]
            name = "PATH"
            value = '{app}\bin'
            scope = "user"
            "#
            )
            .is_err()
        );
        assert!(
            toml::from_str::<BreadboxConfig>(
                r#"
            [install.windows.environment.path]
            name = "PATH"
            value = '{app}\bin'
            condition = "admin"
            "#
            )
            .is_err()
        );
    }
}
