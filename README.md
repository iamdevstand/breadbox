# breadbox

A Rust build system for desktop applications.

> Early release: breadbox is at `0.0.1-alpha.2` while the CLI and config format are still changing. Expect breaking changes while it is `0.0.x`.

## Documentation

The [Breadbox Manual](https://breadbox.iamdevstand.com/) covers the CLI, config format and supported formats.

## Install

```sh
cargo install breadbox --version 0.0.1-alpha.2 --locked
```

Check that it is on your PATH:

```sh
breadbox --version
```

If you want to try the most recent changes you can also install directly from git.

```sh
cargo install --locked --git "https://github.com/iamdevstand/breadbox"
```

## Shell completions

Install completions for your shell into the standard user directory:

```sh
breadbox completions bash --install
```

`--install` supports Bash, Zsh and Fish on Unix, and PowerShell on Windows:

- Bash: `$XDG_DATA_HOME/bash-completion/completions/breadbox` or `~/.local/share/bash-completion/completions/breadbox`
- Zsh: `$XDG_DATA_HOME/zsh/site-functions/_breadbox` or `~/.local/share/zsh/site-functions/_breadbox`
- Fish: `$XDG_CONFIG_HOME/fish/completions/breadbox.fish` or `~/.config/fish/completions/breadbox.fish`
- Windows PowerShell: `%USERPROFILE%\Documents\PowerShell\completions\breadbox.ps1`

Fish loads the installed file automatically. Bash needs `bash-completion` enabled. Zsh prints the
`fpath` line to add to `~/.zshrc` before `compinit`. Windows PowerShell prints the `$PROFILE`
dot-source line to add to your profile. Bash, Zsh and Fish on Windows require `--path`.

Use `--dry-run` to show the target, `--force` to overwrite, and `--path` to choose a custom location:

```sh
breadbox completions zsh --install --path ~/.zfunc/_breadbox
```

Without `--install`, the script is printed to stdout for manual installation. Elvish also supports
stdout; use `--path` with `--install` for a custom location.

## Quick start

In an existing Rust project:

```sh
breadbox init
breadbox doctor --format raw
breadbox build --format raw
```

`breadbox init` reads `Cargo.toml` and writes a starter `breadbox.toml` using manifest interpolation. It fills package metadata when Cargo provides it and lists missing Cargo fields in comments. Existing configs are left unchanged. Use `--force-config` to replace one. `breadbox build --format raw` writes a binary-only artifact to `dist/` by default.

`breadbox build` passes `--locked` to Cargo by default. Use `--no-locked` when the build needs to update `Cargo.lock`, for example after changing dependencies.

`--format` is required for `build` and `doctor`. It accepts one or more comma-separated formats. Run `breadbox build --help` and `breadbox init --help` for all options.
