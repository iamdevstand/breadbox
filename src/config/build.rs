//! `[build]` config section.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::Deserialize;

pub(crate) const DEFAULT_PROFILE: &str = "release";
pub(crate) const DEFAULT_OUT_DIR: &str = "dist";

/// Build settings from `breadbox.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct BuildSettings {
    profile: Option<String>,
    out_dir: Option<PathBuf>,
    bin: Option<String>,
}

/// Validated build settings with defaults applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedBuildSettings {
    pub(crate) profile: String,
    pub(crate) out_dir: PathBuf,
    pub(crate) bin: Option<String>,
}

impl BuildSettings {
    pub(crate) fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }

    pub(crate) fn resolve(&self) -> Result<ResolvedBuildSettings> {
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
            bail!("build.profile must not contain newlines");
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
            bail!("build.out-dir must not contain newlines");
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
            bail!("build.bin must not contain newlines");
        }

        Ok(ResolvedBuildSettings {
            profile: profile.to_string(),
            out_dir: out_dir.to_path_buf(),
            bin,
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
}
