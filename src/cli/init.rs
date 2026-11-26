mod generate;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::Args as ClapArgs;

use super::PathArgs;
use crate::output;
use crate::project::{resolve_path, resolve_project_root};

use self::generate::render_launchers;

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[arg(long, help = "Skip generating build.sh")]
    pub no_sh: bool,

    #[arg(long, help = "Skip generating build.bat")]
    pub no_bat: bool,

    #[arg(
        long,
        help = "Skip the default build when a launcher script runs without arguments"
    )]
    pub no_default_build: bool,

    #[arg(
        long,
        help = "Overwrite existing breadbox.toml with a versioned config"
    )]
    pub force_config: bool,

    #[arg(
        long = "force-launchers",
        help = "Overwrite generated launcher scripts"
    )]
    pub force_launchers: bool,
}

#[derive(Debug)]
pub(crate) struct InitContext {
    pub(crate) project_root: PathBuf,
    pub(crate) config_path: PathBuf,
    pub(crate) config_arg: Option<PathBuf>,
    pub(crate) manifest_arg: Option<PathBuf>,
    pub(crate) generate_sh: bool,
    pub(crate) generate_bat: bool,
    pub(crate) default_build: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeneratedKind {
    Config,
    ShellLauncher,
    BatchLauncher,
}

impl GeneratedKind {
    fn is_config(self) -> bool {
        matches!(self, Self::Config)
    }
}

#[derive(Debug)]
pub(crate) struct GeneratedFile {
    pub(crate) path: PathBuf,
    pub(crate) contents: String,
    pub(crate) kind: GeneratedKind,
}

#[derive(Debug, Default)]
pub(crate) struct GeneratedFiles(pub(crate) Vec<GeneratedFile>);

impl GeneratedFiles {
    pub(crate) fn push(&mut self, kind: GeneratedKind, path: PathBuf, contents: impl Into<String>) {
        self.0.push(GeneratedFile {
            path,
            contents: contents.into(),
            kind,
        });
    }
}

impl InitArgs {
    pub(super) fn run(&self, paths: &PathArgs) -> Result<()> {
        let project_root = resolve_project_root(paths)?;
        let config_path = resolve_path(
            &project_root,
            paths
                .config_path
                .as_deref()
                .unwrap_or(Path::new("breadbox.toml")),
        );

        let context = InitContext {
            project_root,
            config_path,
            config_arg: paths.config_path.clone(),
            manifest_arg: paths.manifest_path.clone(),
            generate_sh: !self.no_sh,
            generate_bat: !self.no_bat,
            default_build: !self.no_default_build,
        };

        output::banner();
        output::init_header();

        let mut files = GeneratedFiles::default();
        files.push(
            GeneratedKind::Config,
            context.config_path.clone(),
            format!("breadbox-version = \"{}\"\n", env!("CARGO_PKG_VERSION")),
        );
        render_launchers(&context, &mut files);

        write_files(files, self.force_config, self.force_launchers)?;
        output::field(
            "next",
            format!(
                "fill in required fields in {} before building",
                context.config_path.display()
            ),
        );
        Ok(())
    }
}

fn write_files(files: GeneratedFiles, force_config: bool, force_launchers: bool) -> Result<()> {
    for file in files.0 {
        let force = if file.kind.is_config() {
            force_config
        } else {
            force_launchers
        };
        if file.path.exists() && !force {
            output::field("skipped", file.path.display());
            continue;
        }

        if let Some(parent) = file.path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create directory: {}", parent.display()))?;
        }
        fs::write(&file.path, file.contents)
            .with_context(|| format!("cannot write file: {}", file.path.display()))?;
        output::field("created", file.path.display());
        if file.kind == GeneratedKind::ShellLauncher {
            set_executable(&file.path)?;
        }
    }

    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)
        .with_context(|| format!("cannot read permissions: {}", path.display()))?
        .permissions();
    permissions.set_mode(permissions.mode() | 0o111);
    fs::set_permissions(path, permissions)
        .with_context(|| format!("cannot set permissions: {}", path.display()))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<()> {
    Ok(())
}
