use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args as ClapArgs, CommandFactory, ValueHint};
use clap_complete::aot::{Shell, generate};

use super::Args;
use crate::output;

#[derive(ClapArgs, Debug)]
pub struct CompletionsArgs {
    #[arg(
        value_enum,
        value_name = "SHELL",
        help = "Shell to generate completions for"
    )]
    shell: Shell,

    #[arg(
        long = "install",
        help = "Write the script to the standard user location"
    )]
    install: bool,

    #[arg(
        long = "path",
        value_name = "PATH",
        requires = "install",
        value_hint = ValueHint::FilePath,
        help = "Install to PATH instead of the standard location"
    )]
    path: Option<PathBuf>,

    #[arg(
        long = "force",
        requires = "install",
        help = "Overwrite an existing completion script"
    )]
    force: bool,

    #[arg(
        long = "dry-run",
        requires = "install",
        help = "Show the install target without writing"
    )]
    dry_run: bool,
}

impl CompletionsArgs {
    pub(super) fn run(&self) -> Result<()> {
        let script = self.script();
        if !self.install {
            io::stdout()
                .write_all(&script)
                .context("cannot write completion script")?;
            return Ok(());
        }

        let target = match &self.path {
            Some(path) => path.clone(),
            None => default_target(self.shell)?,
        };
        let custom = self.path.is_some();

        if self.dry_run {
            let action = if !target.exists() {
                "would install"
            } else if self.force {
                "would replace"
            } else {
                "would skip"
            };
            output::field("dry-run", format!("{action} {}", target.display()));
            print_hint(self.shell, &target, custom);
            return Ok(());
        }

        if target.exists() && !self.force {
            output::field("skipped", target.display());
            output::note("use --force to overwrite");
            print_hint(self.shell, &target, custom);
            return Ok(());
        }

        let action = if target.exists() {
            "replaced"
        } else {
            "installed"
        };
        if let Some(parent) = parent_dir(&target) {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        fs::write(&target, script)
            .with_context(|| format!("cannot write file: {}", target.display()))?;
        output::field(action, target.display());
        print_hint(self.shell, &target, custom);
        Ok(())
    }

    fn script(&self) -> Vec<u8> {
        let mut command = Args::command();
        let mut script = Vec::new();
        generate(self.shell, &mut command, "breadbox", &mut script);
        script
    }
}

fn default_target(shell: Shell) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        match shell {
            Shell::PowerShell => Ok(home_dir()
                .context("cannot determine home directory for completion install")?
                .join("Documents/PowerShell/completions/breadbox.ps1")),
            _ => bail!(
                "automatic install is not supported for this shell on Windows; use --path <PATH>"
            ),
        }
    }
    #[cfg(unix)]
    {
        match shell {
            Shell::Bash => Ok(data_home()?.join("bash-completion/completions/breadbox")),
            Shell::Zsh => Ok(data_home()?.join("zsh/site-functions/_breadbox")),
            Shell::Fish => Ok(config_home()?.join("fish/completions/breadbox.fish")),
            _ => bail!("automatic install is not supported for this shell; use --path <PATH>"),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = shell;
        bail!("automatic install is not supported on this platform; use --path <PATH>")
    }
}

fn print_hint(shell: Shell, target: &Path, custom: bool) {
    if shell == Shell::PowerShell {
        output::note(&format!(
            "add to your PowerShell profile ($PROFILE): . \"{}\"",
            target.display()
        ));
        return;
    }

    if custom && shell != Shell::Zsh {
        output::note("add this script to your shell configuration to enable it");
        return;
    }

    match shell {
        Shell::Bash => output::note("bash-completion must be enabled for automatic loading"),
        Shell::Zsh => {
            let dir = parent_dir(target).unwrap_or_else(|| Path::new("."));
            output::note(&format!(
                "add to ~/.zshrc before compinit: fpath=(\"{}\" $fpath)",
                dir.display()
            ));
            output::note("then run: autoload -Uz compinit && compinit");
        }
        Shell::Fish => output::note("fish loads this file automatically"),
        _ => output::note("add this script to your shell configuration to enable it"),
    }
}

fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

#[cfg(windows)]
fn home_dir() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

#[cfg(unix)]
fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

#[cfg(unix)]
fn data_home() -> Result<PathBuf> {
    env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| home_dir().map(|home| home.join(".local/share")))
        .context("cannot determine data directory for completion install")
}

#[cfg(unix)]
fn config_home() -> Result<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| home_dir().map(|home| home.join(".config")))
        .context("cannot determine config directory for completion install")
}
