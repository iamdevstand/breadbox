use std::hash::{Hash, Hasher};
use std::str::FromStr;

use anyhow::{Result, bail};
use clap::ValueEnum;

use crate::dependencies::{CARGO, Dependency};
use crate::pipeline::BuildContext;

#[cfg(feature = "raw")]
mod raw;

static FORMATS: &[Format] = &[
    #[cfg(feature = "raw")]
    raw::FORMAT,
];

#[derive(Clone, Copy)]
pub struct Format {
    name: &'static str,
    build: fn(&BuildContext) -> Result<()>,
    dependencies: &'static [Dependency],
}

impl Format {
    pub fn name(self) -> &'static str {
        self.name
    }

    pub(crate) fn dependencies(self) -> &'static [Dependency] {
        self.dependencies
    }

    pub(crate) fn build(self, context: &BuildContext) -> Result<()> {
        (self.build)(context)
    }
}

impl std::fmt::Debug for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Format")
            .field("name", &self.name)
            .finish()
    }
}

impl PartialEq for Format {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Format {}

impl Hash for Format {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl FromStr for Format {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        <Self as ValueEnum>::from_str(value, false)
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name)
    }
}

impl ValueEnum for Format {
    fn value_variants<'a>() -> &'a [Self] {
        FORMATS
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(clap::builder::PossibleValue::new(self.name))
    }

    fn from_str(input: &str, ignore_case: bool) -> std::result::Result<Self, String> {
        FORMATS
            .iter()
            .copied()
            .find(|format| {
                if ignore_case {
                    format.name.eq_ignore_ascii_case(input)
                } else {
                    format.name == input
                }
            })
            .ok_or_else(|| format!("unknown format '{input}'"))
    }
}

pub(crate) fn enabled_formats() -> Vec<Format> {
    FORMATS.to_vec()
}

pub(crate) fn required_dependencies(formats: &[Format]) -> Vec<Dependency> {
    let mut dependencies = vec![CARGO];
    for format in formats {
        dependencies.extend_from_slice(format.dependencies());
    }
    dependencies
}

pub(crate) fn resolve_selected(formats: &[Format]) -> Result<Vec<Format>> {
    let formats = if formats.is_empty() {
        enabled_formats()
    } else {
        deduplicate(formats)
    };
    if formats.is_empty() {
        bail!("this breadbox binary was compiled without formats");
    }
    Ok(formats)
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
