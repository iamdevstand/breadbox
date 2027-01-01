//! Raw TOML config document handling.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;

use crate::project::ProjectSnapshot;

use super::{BuildSettings, interpolation};

/// Parsed but not-yet-deserialized `breadbox.toml`.
///
/// Keeping the raw TOML value allows interpolation to operate before strict
/// struct deserialization.
#[derive(Debug, Clone)]
pub(crate) struct ConfigDocument {
    path: PathBuf,
    value: toml::Value,
}

impl ConfigDocument {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        let value = toml::from_str(&text)
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            value,
        })
    }

    pub(crate) fn build_settings(&self) -> Result<BuildSettings> {
        let mut table = self
            .value
            .get("build")
            .cloned()
            .unwrap_or_else(|| toml::Value::Table(Default::default()));
        if let toml::Value::Table(ref mut entries) = table {
            for (key, value) in entries.iter_mut() {
                interpolation::expand_build_settings(
                    value,
                    &self.value,
                    &format!("{}.build.{key}", self.root_label()),
                )
                .with_context(|| format!("cannot interpolate [build] in {}", self.display()))?;
            }
        }
        table
            .try_into()
            .with_context(|| format!("cannot parse [build] in {}", self.display()))
    }

    pub(crate) fn interpolate(&mut self, snapshot: &ProjectSnapshot) -> Result<()> {
        let root_label = self.root_label();
        interpolation::expand(&mut self.value, Some(snapshot), &root_label)
            .with_context(|| format!("cannot interpolate config: {}", self.display()))
    }

    pub(crate) fn deserialize<T: DeserializeOwned>(&self) -> Result<T> {
        self.value
            .clone()
            .try_into()
            .with_context(|| format!("cannot parse config: {}", self.display()))
    }

    fn display(&self) -> String {
        self.path.display().to_string()
    }

    fn root_label(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "breadbox.toml".to_string())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::super::ResolvedCargoFeatures;
    use super::super::build::ResolvedBuildSettings;
    use super::*;

    fn document(text: &str) -> (tempfile::TempDir, ConfigDocument) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("breadbox.toml");
        std::fs::write(&path, text).unwrap();
        (dir, ConfigDocument::load(&path).unwrap())
    }

    #[test]
    fn build_settings_resolve_defaults_and_interpolation() {
        let (_dir, document) = document(
            r#"
[variables]
prof = "dev"

[build]
profile = "${var:prof}"
"#,
        );

        let settings = document.build_settings().unwrap().resolve().unwrap();

        assert_eq!(
            settings,
            ResolvedBuildSettings {
                profile: "dev".into(),
                out_dir: "dist".into(),
                bin: None,
                cargo_features: ResolvedCargoFeatures::default(),
            }
        );
    }

    #[test]
    fn build_settings_reject_self_references() {
        let (_dir, document) = document("[build]\nout-dir = \"${build:out-dir}\"\n");

        let error = format!("{:#}", document.build_settings().unwrap_err());

        assert!(error.contains("cannot be used while resolving [build] settings"));
    }
}
