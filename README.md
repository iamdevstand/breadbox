# breadbox

A Rust build system for desktop applications.

> Early release: breadbox is at `0.0.1-alpha.3` while the CLI and config format are still changing. Expect breaking changes while it is `0.0.x`.

## Documentation

The [Breadbox Manual](https://breadbox.iamdevstand.com/) covers installation details, the CLI, configuration and formats.

## Install

```sh
cargo install breadbox --version 0.0.1-alpha.3 --locked
```

```sh
breadbox --version
```

To install the latest changes from git:

```sh
cargo install --locked --git https://github.com/iamdevstand/breadbox
```

## Quick start

Run these commands in an existing Rust project:

```sh
breadbox init
breadbox doctor --format raw
breadbox build --format raw
```

`breadbox init` creates a starter `breadbox.toml` from `Cargo.toml`. A config file is required for `build`, `doctor`, and `info`; pass `--config <PATH>` to use a different one.

`breadbox build` passes `--locked` to Cargo by default. Use `--no-locked` when `Cargo.lock` needs to be updated.

For shell completions and format-specific setup, see the [manual](https://breadbox.iamdevstand.com/).

## License
MIT License - see [LICENSE](LICENSE) for full details.
