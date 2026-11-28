use std::cmp::Ordering;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

use crate::components::ComponentsConfig;
use crate::formats::Format;
use crate::formats::config::FormatsConfig;
use crate::install::InstallConfig;
use crate::interpolation::expand;
use crate::linux::config::LinuxConfig;
use crate::project::ProjectSnapshot;
use crate::test_gate::TestConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct BreadboxConfig {
    pub breadbox_version: Option<String>,
    pub app_name: Option<String>,
    pub components: ComponentsConfig,
    pub linux: LinuxConfig,
    pub install: InstallConfig,
    pub formats: FormatsConfig,
    pub tests: Option<TestConfig>,
}

impl BreadboxConfig {
    pub fn load(path: Option<&Path>, snapshot: &ProjectSnapshot) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };

        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read config: {}", path.display()))?;
        let mut raw: toml::Value = toml::from_str(&text)
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        expand(&mut raw, snapshot)
            .with_context(|| format!("cannot interpolate config: {}", path.display()))?;
        let config: Self = raw
            .try_into()
            .with_context(|| format!("cannot parse config: {}", path.display()))?;
        config.check_version()?;
        config.install.validate()?;
        Ok(config)
    }

    pub fn app_name<'a>(&'a self, fallback: &'a str) -> &'a str {
        value(self.app_name.as_deref()).unwrap_or(fallback)
    }

    fn check_version(&self) -> Result<()> {
        let Some(configured) = self
            .breadbox_version
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        else {
            crate::output::warning(
                "config has no usable breadbox-version, compatibility is unverified",
            );
            return Ok(());
        };
        let installed = env!("CARGO_PKG_VERSION");
        let configured_version = parse_version(configured)
            .ok_or_else(|| anyhow!("invalid breadbox-version: {configured}"))?;
        let installed_version = parse_version(installed)
            .ok_or_else(|| anyhow!("invalid installed breadbox version: {installed}"))?;

        match configured_version.cmp(&installed_version) {
            Ordering::Less => crate::output::warning(&format!(
                "config targets breadbox {configured}, but breadbox {installed} is installed"
            )),
            Ordering::Equal => {}
            Ordering::Greater => bail!(
                "config requires breadbox {configured} or newer, but breadbox {installed} is installed"
            ),
        }

        Ok(())
    }

    pub fn validate(&self, formats: &[Format], root: &Path) -> Result<()> {
        crate::components::validate(self, root, formats)?;
        crate::formats::validate_config(self, formats, root)
    }
}

fn value(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

#[derive(Debug, Clone, Eq, PartialEq)]
struct Version {
    core: (u64, u64, u64),
    pre: Vec<PreRelease>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
enum PreRelease {
    Numeric(u64),
    Text(String),
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.first(), other.pre.first()) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(_), Some(_)) => compare_pre_release(&self.pre, &other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_pre_release(left: &[PreRelease], right: &[PreRelease]) -> Ordering {
    for (left, right) in left.iter().zip(right) {
        let ordering = match (left, right) {
            (PreRelease::Numeric(left), PreRelease::Numeric(right)) => left.cmp(right),
            (PreRelease::Numeric(_), PreRelease::Text(_)) => Ordering::Less,
            (PreRelease::Text(_), PreRelease::Numeric(_)) => Ordering::Greater,
            (PreRelease::Text(left), PreRelease::Text(right)) => left.cmp(right),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn parse_version(input: &str) -> Option<Version> {
    let (without_build, build) = match input.split_once('+') {
        Some((without_build, build)) => (without_build, Some(build)),
        None => (input, None),
    };
    if let Some(build) = build
        && !valid_identifiers(build)
    {
        return None;
    }

    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let pre = match pre {
        None => Vec::new(),
        Some(pre) => {
            if !valid_identifiers(pre) {
                return None;
            }
            pre.split('.')
                .map(|identifier| {
                    if identifier.chars().all(|value| value.is_ascii_digit()) {
                        if identifier.len() > 1 && identifier.starts_with('0') {
                            return None;
                        }
                        identifier.parse().ok().map(PreRelease::Numeric)
                    } else {
                        Some(PreRelease::Text(identifier.to_string()))
                    }
                })
                .collect::<Option<Vec<_>>>()?
        }
    };

    Some(Version {
        core: (major, minor, patch),
        pre,
    })
}

fn valid_identifiers(input: &str) -> bool {
    !input.is_empty()
        && input.split('.').all(|identifier| {
            !identifier.is_empty()
                && identifier
                    .chars()
                    .all(|value| value.is_ascii_alphanumeric() || value == '-')
        })
}
