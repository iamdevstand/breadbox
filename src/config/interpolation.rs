//! `${...}` interpolation for `breadbox.toml`.
//!
//! Supported namespaces:
//! - `config:` reads values from the current config (excluding `variables`).
//! - `manifest:` reads Cargo manifest-derived values.
//! - `build:` reads resolved build values (profile, arch, paths). While resolving
//!   `[build]` settings, `manifest:` and `build:` tokens are unavailable. Only
//!   `var:` and `config:` tokens work there.
//! - `var:` reads from top-level `[variables]`.
//!
//! Whole-string tokens preserve typed TOML values. Embedded tokens stringify.
//! `$${...}` escapes a token literally. Conversions (`|str|int|float|bool`) are
//! supported for scalar coercion.

mod expand;
mod parse;

#[cfg(test)]
mod tests;

pub(crate) use expand::{expand, expand_build_settings};

const NAMESPACE_PREFIXES: [&str; 4] = ["config:", "manifest:", "build:", "var:"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Conversion {
    String,
    Integer,
    Float,
    Boolean,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    raw: &'a str,
    key: &'a str,
    conversion: Option<Conversion>,
}
