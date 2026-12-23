use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::formats::Format;
use crate::install::{
    CommonInstallFile, CommonResolvedInstallFile, InstallSourceKind, InstallTarget,
    resolve_common_file, validate_common_file,
};
use crate::validation::Validation;

use super::config::InstallScope;
use super::environment::{self, EnvironmentEntry};
use super::feature::{
    self as windows_feature, WindowsFeature, ensure_feature_defined, merge_features,
    validate_features,
};
use super::registry::{self, RegistryValue};

pub(crate) static TARGET: InstallTarget = InstallTarget::new("windows", validate_destination);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum InstallRoot {
    #[default]
    App,
    UserDocuments,
    UserProfile,
    LocalAppData,
    AppData,
    ProgramFiles,
    CommonFiles,
    ProgramData,
}

impl InstallRoot {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::UserDocuments => "user-documents",
            Self::UserProfile => "user-profile",
            Self::LocalAppData => "local-app-data",
            Self::AppData => "app-data",
            Self::ProgramFiles => "program-files",
            Self::CommonFiles => "common-files",
            Self::ProgramData => "program-data",
        }
    }

    pub(crate) fn is_user_scope(self) -> bool {
        matches!(
            self,
            Self::UserDocuments | Self::UserProfile | Self::LocalAppData | Self::AppData
        )
    }

    pub(crate) fn is_machine_scope(self) -> bool {
        matches!(
            self,
            Self::ProgramFiles | Self::CommonFiles | Self::ProgramData
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum InstallFileCondition {
    #[default]
    Any,
    User,
    Admin,
}

impl InstallFileCondition {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::User => "user",
            Self::Admin => "admin",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedInstallFile {
    pub common: CommonResolvedInstallFile,
    pub feature: Option<String>,
    pub root: InstallRoot,
    pub condition: InstallFileCondition,
}

pub(crate) fn push(
    files: &mut Vec<ResolvedInstallFile>,
    id: &str,
    source: &Path,
    destination: &Path,
    kind: InstallSourceKind,
    force: bool,
    feature: Option<&str>,
) -> Result<()> {
    push_with(
        files,
        id,
        source,
        destination,
        kind,
        force,
        feature,
        InstallRoot::App,
        InstallFileCondition::Any,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_with(
    files: &mut Vec<ResolvedInstallFile>,
    id: &str,
    source: &Path,
    destination: &Path,
    kind: InstallSourceKind,
    force: bool,
    feature: Option<&str>,
    root: InstallRoot,
    condition: InstallFileCondition,
) -> Result<()> {
    let destination = destination
        .to_str()
        .with_context(|| format!("install file '{id}' destination is not valid UTF-8"))?;
    TARGET.validate_destination(destination, id)?;
    let source_exists = match kind {
        InstallSourceKind::File => source.is_file(),
        InstallSourceKind::Dir => source.is_dir(),
    };
    if !source_exists {
        bail!(
            "install file '{id}' source does not exist or has the wrong kind: {}",
            source.display()
        );
    }

    files.push(ResolvedInstallFile {
        common: CommonResolvedInstallFile {
            id: id.to_owned(),
            source: source.to_path_buf(),
            destination: PathBuf::from(destination),
            kind,
            force,
            formats: None,
        },
        feature: feature
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        root,
        condition,
    });
    Ok(())
}

pub(crate) fn collect_entries(
    context: &crate::pipeline::BuildContext,
    binary_destination: &Path,
) -> Result<Vec<ResolvedInstallFile>> {
    let config = context.config;
    let binary = config.binary_path();
    if !binary.is_file() {
        bail!(
            "binary not found for profile '{}': {}",
            config.profile,
            binary.display()
        );
    }

    let mut entries = Vec::new();
    push(
        &mut entries,
        "binary",
        binary,
        binary_destination,
        InstallSourceKind::File,
        false,
        None,
    )?;
    entries.extend(crate::components::windows_files(context)?);
    for file in config.resolved.windows_files_for(context.format) {
        entries.push((*file).clone());
    }
    validate_entries_for_scope(&entries, config.breadbox.windows.install_scope())?;
    normalize_entries(&mut entries)?;
    Ok(entries)
}

fn validate_entries_for_scope(entries: &[ResolvedInstallFile], scope: InstallScope) -> Result<()> {
    for entry in entries {
        validate_root_condition(&entry.common.id, entry.root, entry.condition, scope)?;
    }
    Ok(())
}

pub(crate) fn validate_root_conditions(config: &crate::config::BreadboxConfig) -> Result<()> {
    let mut validation = Validation::new();
    if let Some(files) = &config.install.windows {
        let scope = config.windows.install_scope();
        for (id, file) in &files.files {
            let field = format!("install.windows.files.{id}");
            validation.check(validate_root_condition(
                &field,
                file.root,
                file.condition,
                scope,
            ));
            if scope == InstallScope::Choose
                && file.root == InstallRoot::App
                && file.condition != InstallFileCondition::Any
            {
                crate::output::warning(&format!(
                    "{field} uses root 'app' with condition '{}'. It will be installed only for {} installs when install-scope = 'choose'",
                    file.condition.as_str(),
                    file.condition.as_str()
                ));
            }
        }
    }
    validation.finish()
}

fn validate_root_condition(
    id: &str,
    root: InstallRoot,
    condition: InstallFileCondition,
    scope: InstallScope,
) -> Result<()> {
    if root.is_user_scope() && condition == InstallFileCondition::Admin {
        bail!(
            "install file '{id}' cannot use condition '{}' with root '{}'",
            condition.as_str(),
            root.as_str()
        );
    }
    if root.is_machine_scope() && condition == InstallFileCondition::User {
        bail!(
            "install file '{id}' cannot use condition '{}' with root '{}'",
            condition.as_str(),
            root.as_str()
        );
    }
    if root.is_user_scope() && scope == InstallScope::Machine {
        bail!(
            "install file '{id}' root '{}' is not valid when install-scope = 'machine'",
            root.as_str()
        );
    }
    if root.is_machine_scope() && scope == InstallScope::User {
        bail!(
            "install file '{id}' root '{}' is not valid when install-scope = 'user'",
            root.as_str()
        );
    }
    match (scope, condition) {
        (InstallScope::User, InstallFileCondition::Admin) => bail!(
            "install file '{id}' cannot use condition '{}' when install-scope = 'user'",
            condition.as_str()
        ),
        (InstallScope::Machine, InstallFileCondition::User) => bail!(
            "install file '{id}' cannot use condition '{}' when install-scope = 'machine'",
            condition.as_str()
        ),
        _ => {}
    }
    if scope == InstallScope::Choose
        && root != InstallRoot::App
        && condition == InstallFileCondition::Any
    {
        bail!(
            "install file '{id}' root '{}' requires condition 'user' or 'admin' when install-scope = 'choose'",
            root.as_str()
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InstallFiles {
    #[serde(default)]
    files: BTreeMap<String, InstallFile>,
    #[serde(default)]
    registry: BTreeMap<String, RegistryValue>,
    #[serde(default)]
    environment: BTreeMap<String, EnvironmentEntry>,
    #[serde(default)]
    features: BTreeMap<String, WindowsFeature>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct InstallFile {
    #[serde(flatten)]
    common: CommonInstallFile,
    #[serde(default)]
    feature: Option<String>,
    #[serde(default)]
    root: InstallRoot,
    #[serde(default)]
    condition: InstallFileCondition,
}

impl InstallFiles {
    pub fn validate(&self) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(validate_features(&self.features));
        for (id, file) in &self.files {
            validation.check(validate_common_file(id, &file.common, TARGET, None).map(|_| ()));
            if file
                .feature
                .as_deref()
                .is_some_and(|feature| feature.trim().is_empty())
            {
                validation.push(anyhow::anyhow!(
                    "install.windows.files.{id} has empty feature"
                ));
            }
        }
        for (id, value) in &self.registry {
            validation.check(registry::validate_value(id, value));
        }
        for (id, entry) in &self.environment {
            validation.check(environment::validate_entry(id, entry));
        }
        validation.finish()
    }

    pub(crate) fn validate_feature_refs(
        &self,
        features: &BTreeMap<String, WindowsFeature>,
    ) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(environment::validate_feature_refs(self, features));
        for (id, file) in &self.files {
            if let Some(feature) = file
                .feature
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                validation.check(ensure_feature_defined(
                    features,
                    feature,
                    &format!("install.windows.files.{id}"),
                ));
            }
        }
        for (id, value) in &self.registry {
            if let Some(feature) = value.feature() {
                validation.check(ensure_feature_defined(
                    features,
                    feature,
                    &format!("install.windows.registry.{id}"),
                ));
            }
        }
        validation.finish()
    }

    pub(crate) fn features(&self) -> &BTreeMap<String, WindowsFeature> {
        &self.features
    }

    pub(crate) fn registry(&self) -> &BTreeMap<String, RegistryValue> {
        &self.registry
    }

    pub(crate) fn environment(&self) -> &BTreeMap<String, environment::EnvironmentEntry> {
        &self.environment
    }
}

pub fn resolve_files(
    root: &Path,
    target: InstallTarget,
    files: &InstallFiles,
    selected: &[Format],
) -> Result<Vec<ResolvedInstallFile>> {
    let mut resolved = Vec::new();
    for (id, file) in &files.files {
        let Some(validated) = validate_common_file(id, &file.common, target, Some(selected))?
        else {
            continue;
        };
        let feature = file
            .feature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|feature| {
                windows_feature::canonical_feature_id(files.features(), feature)
                    .unwrap_or(feature)
                    .to_owned()
            });
        resolved.push(ResolvedInstallFile {
            common: resolve_common_file(root, target, id, &file.common, validated)?,
            feature,
            root: file.root,
            condition: file.condition,
        });
    }
    Ok(resolved)
}

pub(crate) fn effective_features(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<BTreeMap<String, WindowsFeature>> {
    let mut features = config
        .install
        .windows
        .as_ref()
        .map(|files| files.features().clone())
        .unwrap_or_default();
    validate_features(&features)?;
    merge_features(
        &mut features,
        crate::components::windows_features(config, formats)?,
    )?;
    Ok(features)
}

pub(crate) fn validate_feature_refs(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<()> {
    let features = effective_features(config, formats)?;
    let mut validation = Validation::new();
    if let Some(files) = config.install.windows.as_ref() {
        validation.check(files.validate_feature_refs(&features));
    }
    validation.check(environment::validate_component_feature_refs(
        &crate::components::windows_environment(config, formats)?,
        &features,
    ));
    validation.finish()
}

pub(crate) fn collect_environment(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<Vec<environment::ResolvedEnvironmentEntry>> {
    let features = effective_features(config, formats)?;
    environment::resolve(config, &features, formats)
}

pub(crate) fn normalize_entries(entries: &mut Vec<ResolvedInstallFile>) -> Result<()> {
    let mut normalized = Vec::with_capacity(entries.len());
    for mut entry in entries.drain(..) {
        entry.common.destination =
            normalize_destination(&entry.common.destination, &entry.common.id)?;
        push_normalized(&mut normalized, entry)?;
    }
    *entries = normalized;
    Ok(())
}

fn push_normalized(
    entries: &mut Vec<ResolvedInstallFile>,
    entry: ResolvedInstallFile,
) -> Result<()> {
    let destination = entry.common.destination.clone();
    let kind = entry.common.kind;
    let id = entry.common.id.clone();
    let force = entry.common.force;

    if let Some(index) = entries
        .iter()
        .position(|existing| same_destination(existing, &entry))
    {
        match (kind, entries[index].common.kind) {
            (InstallSourceKind::File, InstallSourceKind::File) if force => {
                entries.remove(index);
            }
            (InstallSourceKind::File, InstallSourceKind::File) => {
                bail!(
                    "install file '{id}' would overwrite an already declared file: {}. Set force = true to overwrite",
                    destination.display()
                );
            }
            (InstallSourceKind::Dir, InstallSourceKind::Dir) if force => {
                entries.remove(index);
            }
            (InstallSourceKind::Dir, InstallSourceKind::Dir) => {
                bail!(
                    "install file '{id}' would duplicate an already declared directory: {}. Set force = true to replace it",
                    destination.display()
                );
            }
            (InstallSourceKind::File, InstallSourceKind::Dir) => {
                bail!(
                    "install file '{id}' cannot replace an already declared directory with a file: {}",
                    destination.display()
                );
            }
            (InstallSourceKind::Dir, InstallSourceKind::File) => {
                bail!(
                    "install file '{id}' cannot replace an already declared file with a directory: {}",
                    destination.display()
                );
            }
        }
    }

    if kind == InstallSourceKind::File
        && let Some(existing) = entries.iter().find(|existing| {
            existing.common.kind == InstallSourceKind::Dir && is_ancestor(existing, &entry)
        })
    {
        bail!(
            "install file '{id}' cannot be installed below an already declared directory: {}. Declare a more specific directory or file entry instead",
            existing.common.destination.display()
        );
    }

    if let Some(existing) = entries.iter().find(|existing| {
        existing.common.kind == InstallSourceKind::File && is_ancestor(existing, &entry)
    }) {
        bail!(
            "install file '{id}' cannot be installed below an already declared file: {}",
            existing.common.destination.display()
        );
    }

    if let Some(existing) = entries
        .iter()
        .find(|existing| is_ancestor(&entry, existing))
    {
        if kind == InstallSourceKind::File {
            bail!(
                "install file '{id}' cannot be installed at a path that contains an already declared entry: {}",
                existing.common.destination.display()
            );
        }
        if !force {
            bail!(
                "install file '{id}' would overwrite an already declared entry: {}. Set force = true to overwrite",
                existing.common.destination.display()
            );
        }
        entries.retain(|existing| !is_ancestor(&entry, existing));
    }

    entries.push(entry);
    Ok(())
}

fn same_destination(left: &ResolvedInstallFile, right: &ResolvedInstallFile) -> bool {
    destination_key(left) == destination_key(right)
}

fn is_ancestor(ancestor: &ResolvedInstallFile, path: &ResolvedInstallFile) -> bool {
    let ancestor = destination_key(ancestor);
    let path = destination_key(path);
    ancestor.0 == path.0 && path.1 != ancestor.1 && path.1.starts_with(&ancestor.1)
}

fn destination_key(entry: &ResolvedInstallFile) -> (InstallRoot, PathBuf) {
    (
        entry.root,
        PathBuf::from(entry.common.destination.to_string_lossy().to_lowercase()),
    )
}

pub(crate) fn normalize_destination(path: &Path, id: &str) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            _ => bail!(
                "install file '{id}' has invalid Windows destination: {}",
                path.display()
            ),
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    Ok(normalized)
}

fn validate_destination(destination: &str, id: &str) -> Result<()> {
    if destination.trim().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    let path = PathBuf::from(destination);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_)
                    | Component::RootDir
                    | Component::ParentDir
                    | Component::CurDir
            )
        })
    {
        bail!(
            "install file '{id}' destination must be relative and cannot contain '.' or '..' on Windows"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_condition_deserialize_from_kebab_case() {
        let value: InstallFile = toml::from_str(
            r#"
            source = "src"
            destination = "PowerShell/Modules/app"
            root = "user-documents"
            condition = "user"
            "#,
        )
        .unwrap();
        assert_eq!(value.root, InstallRoot::UserDocuments);
        assert_eq!(value.condition, InstallFileCondition::User);

        let value: InstallFile = toml::from_str(
            r#"
            source = "src"
            destination = "app/app.psm1"
            root = "common-files"
            condition = "admin"
            "#,
        )
        .unwrap();
        assert_eq!(value.root, InstallRoot::CommonFiles);
        assert_eq!(value.condition, InstallFileCondition::Admin);
    }

    #[test]
    fn root_and_condition_validate_against_scope() {
        use InstallFileCondition as C;
        use InstallRoot as R;
        use InstallScope as S;
        for (root, condition, scope) in [
            (R::UserDocuments, C::User, S::Choose),
            (R::UserProfile, C::User, S::Choose),
            (R::LocalAppData, C::User, S::Choose),
            (R::AppData, C::User, S::Choose),
            (R::ProgramFiles, C::Admin, S::Choose),
            (R::CommonFiles, C::Admin, S::Choose),
            (R::ProgramData, C::Admin, S::Choose),
            (R::UserDocuments, C::Any, S::User),
            (R::LocalAppData, C::Any, S::User),
            (R::CommonFiles, C::Any, S::Machine),
            (R::ProgramData, C::Any, S::Machine),
            (R::App, C::Admin, S::Machine),
            (R::App, C::User, S::User),
        ] {
            assert!(validate_root_condition("x", root, condition, scope).is_ok());
        }
        for (root, condition, scope) in [
            (R::UserDocuments, C::Any, S::Choose),
            (R::CommonFiles, C::Any, S::Choose),
            (R::UserDocuments, C::Admin, S::Choose),
            (R::CommonFiles, C::User, S::Choose),
            (R::LocalAppData, C::Any, S::Machine),
            (R::ProgramData, C::Any, S::User),
            (R::App, C::Admin, S::User),
            (R::App, C::User, S::Machine),
        ] {
            assert!(validate_root_condition("x", root, condition, scope).is_err());
        }
    }

    fn entry(id: &str, root: InstallRoot, destination: &str) -> ResolvedInstallFile {
        ResolvedInstallFile {
            common: CommonResolvedInstallFile {
                id: id.to_owned(),
                source: PathBuf::from("source"),
                destination: PathBuf::from(destination),
                kind: InstallSourceKind::File,
                force: false,
                formats: None,
            },
            feature: None,
            root,
            condition: InstallFileCondition::Any,
        }
    }

    #[test]
    fn config_validation_rejects_incompatible_root_and_scope() {
        let config: crate::config::BreadboxConfig = toml::from_str(
            r#"
            [windows]
            install-scope = "machine"
            [install.windows.files.x]
            source = "src"
            destination = "x"
            root = "user-documents"
            "#,
        )
        .unwrap();
        assert!(validate_root_conditions(&config).is_err());
    }

    #[test]
    fn collision_checks_are_per_root() {
        let dest = "PowerShell/Modules/app/app.psm1";
        let mut entries = vec![entry("app", InstallRoot::App, dest)];
        push_normalized(
            &mut entries,
            entry("user", InstallRoot::UserDocuments, dest),
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            push_normalized(&mut entries, entry("dup", InstallRoot::UserDocuments, dest)).is_err()
        );
    }
}
