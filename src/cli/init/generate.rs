use std::path::Path;

use super::{GeneratedFiles, GeneratedKind, InitContext};

const INSTALL_COMMAND: &str = "cargo install breadbox --version 0.0.1-alpha.1 --locked";

pub(crate) fn render_launchers(context: &InitContext, files: &mut GeneratedFiles) {
    let sh_args = sh_path_args(context);
    let bat_args = bat_path_args(context);

    if context.generate_sh {
        let no_args = if context.default_build {
            "if [ \"$#\" -eq 0 ]; then\n  set -- build\nfi\n\n"
        } else {
            ""
        };
        let script = format!(
            r#"#!/usr/bin/env sh
set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$script_dir"

if ! command -v breadbox >/dev/null 2>&1; then
  echo "error: breadbox not found on PATH" >&2
  echo "install it with: {INSTALL_COMMAND}" >&2
  exit 1
fi

{no_args}exec breadbox{sh_args} "$@"
"#,
            no_args = no_args,
            sh_args = sh_args,
        );
        files.push(
            GeneratedKind::ShellLauncher,
            context.project_root.join("build.sh"),
            script,
        );
    }

    if context.generate_bat {
        let commands = if context.default_build {
            format!(
                r#"if "%~1"=="" goto no_args
breadbox{bat_args} %*
set "exit_code=%ERRORLEVEL%"
goto done

:no_args
breadbox{bat_args} build
set "exit_code=%ERRORLEVEL%"
"#,
                bat_args = bat_args,
            )
        } else {
            format!(
                r#"breadbox{bat_args} %*
set "exit_code=%ERRORLEVEL%"
"#,
                bat_args = bat_args,
            )
        };
        let script = format!(
            r#"@echo off
setlocal
pushd "%~dp0"

where breadbox >nul 2>nul
if errorlevel 1 (
  echo error: breadbox not found on PATH 1>&2
  echo install it with: {INSTALL_COMMAND} 1>&2
  popd
  endlocal
  exit /b 1
)

{commands}
:done
popd
endlocal & exit /b %exit_code%
"#,
            commands = commands,
        );
        files.push(
            GeneratedKind::BatchLauncher,
            context.project_root.join("build.bat"),
            script,
        );
    }
}

fn sh_path_args(context: &InitContext) -> String {
    let mut args = String::new();
    if let Some(path) = &context.manifest_arg {
        args.push_str(&format!(" --manifest-path {}", sh_quote(path)));
    }
    if let Some(path) = &context.config_arg {
        args.push_str(&format!(" --config {}", sh_quote(path)));
    }
    args
}

fn bat_path_args(context: &InitContext) -> String {
    let mut args = String::new();
    if let Some(path) = &context.manifest_arg {
        args.push_str(&format!(" --manifest-path {}", bat_quote(path)));
    }
    if let Some(path) = &context.config_arg {
        args.push_str(&format!(" --config {}", bat_quote(path)));
    }
    args
}

fn sh_quote(value: &Path) -> String {
    let value = value.to_string_lossy().replace('\'', "'\\''");
    format!("'{value}'")
}

fn bat_quote(value: &Path) -> String {
    let value = value
        .to_string_lossy()
        .replace('%', "%%")
        .replace('"', "\"\"");
    format!("\"{value}\"")
}
