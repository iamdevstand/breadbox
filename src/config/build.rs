use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Deserialize;

use crate::validation::Validation;

pub(crate) const DEFAULT_PROFILE: &str = "release";
pub(crate) const DEFAULT_OUT_DIR: &str = "dist";

fn default_true() -> bool {
    true
}

/// Build settings from `breadbox.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct BuildSettings {
    profile: Option<String>,
    out_dir: Option<PathBuf>,
    bin: Option<String>,
    features: Vec<String>,
    #[serde(default = "default_true")]
    default_features: bool,
    all_features: bool,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self {
            profile: None,
            out_dir: None,
            bin: None,
            features: Vec::new(),
            default_features: true,
            all_features: false,
        }
    }
}

/// Validated Cargo feature selection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ResolvedCargoFeatures {
    pub(crate) features: Vec<String>,
    pub(crate) no_default_features: bool,
    pub(crate) all_features: bool,
}

impl ResolvedCargoFeatures {
    pub(crate) fn display(&self) -> String {
        if self.all_features {
            return "all".to_string();
        }
        let mut parts = Vec::new();
        if !self.no_default_features {
            parts.push("default".to_string());
        }
        parts.extend(self.features.iter().cloned());
        if parts.is_empty() {
            "<none>".to_string()
        } else {
            parts.join(" + ")
        }
    }
}

/// Validated build settings with defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedBuildSettings {
    pub(crate) profile: String,
    pub(crate) out_dir: PathBuf,
    pub(crate) bin: Option<String>,
    pub(crate) cargo_features: ResolvedCargoFeatures,
}

impl BuildSettings {
    pub(crate) fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }

    pub(crate) fn resolve(&self) -> Result<ResolvedBuildSettings> {
        let mut validation = Validation::new();

        let profile = self
            .profile
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(DEFAULT_PROFILE);
        if profile
            .chars()
            .any(|character| matches!(character, '\n' | '\r'))
        {
            validation.push(anyhow::anyhow!("build.profile must not contain newlines"));
        }

        let out_dir = self
            .out_dir
            .as_deref()
            .filter(|value| !value.to_string_lossy().trim().is_empty())
            .unwrap_or_else(|| Path::new(DEFAULT_OUT_DIR));
        let out_dir_text = out_dir.to_string_lossy();
        if out_dir_text
            .chars()
            .any(|character| matches!(character, '\n' | '\r'))
        {
            validation.push(anyhow::anyhow!("build.out-dir must not contain newlines"));
        }

        let bin = self
            .bin
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if bin.as_deref().is_some_and(|value| {
            value
                .chars()
                .any(|character| matches!(character, '\n' | '\r'))
        }) {
            validation.push(anyhow::anyhow!("build.bin must not contain newlines"));
        }

        if self.all_features {
            if !self.features.is_empty() {
                validation.push(anyhow::anyhow!(
                    "build.all-features cannot be combined with explicit build features"
                ));
            }
            if !self.default_features {
                validation.push(anyhow::anyhow!(
                    "build.all-features cannot be combined with default-features = false"
                ));
            }
        }

        let mut seen = std::collections::BTreeSet::new();
        let mut features = Vec::new();
        for feature in &self.features {
            let feature = feature.trim().to_string();
            if feature.is_empty() {
                validation.push(anyhow::anyhow!("build feature names must not be empty"));
                continue;
            }
            if feature.chars().any(char::is_whitespace) || feature.contains(',') {
                validation.push(anyhow::anyhow!(
                    "build feature '{feature}' contains invalid characters"
                ));
                continue;
            }
            if seen.insert(feature.clone()) {
                features.push(feature);
            }
        }

        validation.finish()?;

        let cargo_features = ResolvedCargoFeatures {
            features: if self.all_features {
                Vec::new()
            } else {
                features
            },
            no_default_features: !self.default_features,
            all_features: self.all_features,
        };

        Ok(ResolvedBuildSettings {
            profile: profile.to_string(),
            out_dir: out_dir.to_path_buf(),
            bin,
            cargo_features,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Result<BuildSettings> {
        toml::from_str(input.trim_start_matches("[build]\n")).map_err(Into::into)
    }

    #[test]
    fn defaults_apply_when_section_is_empty_or_absent() {
        let empty = parse("").unwrap().resolve().unwrap();
        let section = parse("[build]\n").unwrap().resolve().unwrap();

        assert_eq!(
            empty,
            ResolvedBuildSettings {
                profile: "release".into(),
                out_dir: "dist".into(),
                bin: None,
                cargo_features: ResolvedCargoFeatures::default(),
            }
        );
        assert_eq!(section, empty);
    }

    #[test]
    fn configured_values_are_used() {
        let settings =
            parse("[build]\nprofile = \"dev\"\nout-dir = \"artifacts\"\nbin = \"demo\"\n")
                .unwrap()
                .resolve()
                .unwrap();

        assert_eq!(settings.profile, "dev");
        assert_eq!(settings.out_dir, PathBuf::from("artifacts"));
        assert_eq!(settings.bin.as_deref(), Some("demo"));
    }

    #[test]
    fn blank_values_fall_back_to_defaults() {
        let settings = parse("[build]\nprofile = \"  \"\nout-dir = \"\"\n")
            .unwrap()
            .resolve()
            .unwrap();

        assert_eq!(settings.profile, "release");
        assert_eq!(settings.out_dir, PathBuf::from("dist"));

        let settings = parse("[build]\nout-dir = \"   \"\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert_eq!(settings.out_dir, PathBuf::from("dist"));

        let settings = parse("[build]\nout-dir = \" a \"\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert_eq!(settings.out_dir, PathBuf::from(" a "));

        let settings = parse("[build]\nbin = \"  \"\n").unwrap().resolve().unwrap();
        assert_eq!(settings.bin, None);

        let settings = parse("[build]\nbin = \" demo \"\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert_eq!(settings.bin.as_deref(), Some("demo"));
    }

    #[test]
    fn newlines_are_rejected() {
        let error = parse("[build]\nprofile = \"re\\nlease\"\n")
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("build.profile must not contain newlines"));

        let error = parse("[build]\nout-dir = \"a\\nb\"\n")
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("build.out-dir must not contain newlines"));

        let error = parse("[build]\nbin = \"de\\nmo\"\n")
            .unwrap()
            .validate()
            .unwrap_err()
            .to_string();
        assert!(error.contains("build.bin must not contain newlines"));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let error = parse("[build]\nbinary = \"demo\"\n")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown field"));
    }

    #[test]
    fn features_resolve_without_duplicates() {
        let settings = parse("[build]\nfeatures = [\"a\", \"b\", \"a\"]\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert_eq!(settings.cargo_features.features, vec!["a", "b"]);
        assert!(!settings.cargo_features.no_default_features);
        assert_eq!(settings.cargo_features.display(), "default + a + b");
    }

    #[test]
    fn all_features_alone_is_allowed() {
        let settings = parse("[build]\nall-features = true\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert!(settings.cargo_features.all_features);
        assert!(settings.cargo_features.features.is_empty());
        assert_eq!(settings.cargo_features.display(), "all");
    }

    #[test]
    fn all_features_rejects_explicit_features() {
        let err = parse("[build]\nall-features = true\nfeatures=[\"x\"]\n")
            .unwrap()
            .resolve()
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be combined with explicit build features"));
    }

    #[test]
    fn all_features_rejects_disabled_default_features() {
        let err = parse("[build]\nall-features = true\ndefault-features = false\n")
            .unwrap()
            .resolve()
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be combined with default-features = false"));
    }

    #[test]
    fn default_features_can_be_disabled() {
        let settings = parse("[build]\ndefault-features = false\nfeatures = [\"gui\"]\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert!(settings.cargo_features.no_default_features);
        assert_eq!(settings.cargo_features.display(), "gui");

        let settings = parse("[build]\ndefault-features = false\n")
            .unwrap()
            .resolve()
            .unwrap();
        assert_eq!(settings.cargo_features.display(), "<none>");
    }

    #[test]
    fn invalid_feature_names_are_rejected() {
        let err = parse("[build]\nfeatures = [\"\"]\n")
            .unwrap()
            .resolve()
            .unwrap_err()
            .to_string();
        assert!(err.contains("must not be empty"));

        let err = parse("[build]\nfeatures = [\"a,b\"]\n")
            .unwrap()
            .resolve()
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid characters"));
    }
}
