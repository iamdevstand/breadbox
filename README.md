# breadbox

A Rust build system for desktop applications.

> Early release: breadbox is at `0.0.1` while the CLI and config format are still changing. Expect breaking changes while it is `0.0.x`.

## Documentation

The [Breadbox Manual](https://breadbox.iamdevstand.com/) covers the CLI, config format and supported formats.

## Install

```sh
cargo install breadbox --locked
```

Check that it is on your PATH:

```sh
breadbox --version
```

## Quick start

In an existing Rust project:

```sh
breadbox init
breadbox doctor
breadbox build
```

`breadbox init` writes `breadbox.toml` when none exists and pins `breadbox-version`. Fill in the required fields before building. `breadbox build` writes artifacts to `dist/` by default.

Use `breadbox build --format raw` for a binary-only build. Use `breadbox doctor --format <format>` to check host dependencies for a specific format.

Run `breadbox build --help` and `breadbox init --help` for all options.
