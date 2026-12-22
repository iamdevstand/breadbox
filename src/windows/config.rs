use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;

use crate::config::BreadboxConfig;
use crate::project::resolve_path;
use crate::validation::Validation;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum InstallScope {
    User,
    Machine,
    #[default]
    Choose,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WindowsConfig {
    app_id: Option<String>,
    icon: Option<String>,
    install_scope: InstallScope,
    allow_desktop_shortcut: bool,
    allow_start_menu_shortcut: bool,
}

impl Default for WindowsConfig {
    fn default() -> Self {
        Self {
            app_id: None,
            icon: None,
            install_scope: InstallScope::default(),
            allow_desktop_shortcut: false,
            allow_start_menu_shortcut: true,
        }
    }
}

impl WindowsConfig {
    pub(crate) fn app_id(&self) -> Result<&str> {
        let id = trimmed(self.app_id.as_deref())
            .ok_or_else(|| anyhow!("missing required config field: windows.app-id"))?;
        if !is_guid(id) {
            bail!("windows.app-id must be a GUID in 8-4-4-4-12 form");
        }
        Ok(id)
    }

    pub fn resolve_icon(&self, root: &Path) -> Result<Option<PathBuf>> {
        let Some(value) = trimmed(self.icon.as_deref()) else {
            return Ok(None);
        };
        let path = resolve_path(root, value);
        if !path.is_file() {
            bail!("windows.icon does not exist: {}", path.display());
        }
        let extension = path.extension().and_then(|value| value.to_str());
        if !extension.is_some_and(|value| value.eq_ignore_ascii_case("ico")) {
            bail!("windows.icon must be an .ico file");
        }
        Ok(Some(path))
    }

    pub fn has_icon(&self) -> bool {
        self.icon.as_deref().is_some_and(|icon| !icon.is_empty())
    }

    pub(crate) fn allow_desktop_shortcut(&self) -> bool {
        self.allow_desktop_shortcut
    }

    pub(crate) fn allow_start_menu_shortcut(&self) -> bool {
        self.allow_start_menu_shortcut
    }

    pub(crate) fn install_scope(&self) -> InstallScope {
        self.install_scope
    }
}

pub fn validate(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    validation.check(config.windows.app_id().map(|_| ()));
    validation.check(config.windows.resolve_icon(root).map(|_| ()));
    validation.finish()
}

fn is_guid(value: &str) -> bool {
    let value = value.trim();
    let mut groups = value.split('-');
    let lengths = [8, 4, 4, 4, 12];
    lengths.into_iter().all(|length| {
        groups.next().is_some_and(|group| {
            group.len() == length && group.chars().all(|character| character.is_ascii_hexdigit())
        })
    }) && groups.next().is_none()
}

fn trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}
