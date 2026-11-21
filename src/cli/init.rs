mod generate;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args as ClapArgs;

use super::PathArgs;
use crate::build_config::{resolve_path, resolve_project_root};
use crate::output;

use self::generate::{discover_breadbox_dir, discover_features, manifest_from_dir, render_shims};

#[derive(ClapArgs, Debug)]
pub struct InitArgs {
    #[arg(
        long,
        value_name = "PATH",
        help = "Breadbox directory relative to the project root"
    )]
    pub breadbox_dir: Option<String>,

    #[arg(
        long,
        value_name = "NAME",
        default_value = "release",
        help = "Cargo profile used by generated shims to run breadbox",
        long_help = "Cargo profile used by generated shims to run breadbox. \
release takes longer to compile once but produces a smaller, faster CLI and is the default \
for normal use. dev compiles faster with debug info and is best when changing breadbox itself. \
This does not change the app profile used by breadbox build/info."
    )]
    pub shim_profile: String,

    #[arg(
        long,
        value_name = "FEATURES",
        value_delimiter = ',',
        num_args = 1..,
        help = "Breadbox features for generated shims. Supplying features disables default features"
    )]
    pub features: Vec<String>,

    #[arg(long, help = "Skip generating build.sh")]
    pub no_sh: bool,

    #[arg(long, help = "Skip generating build.bat")]
    pub no_bat: bool,

    #[arg(long, help = "Require explicit arguments when calling a shim")]
    pub no_default_build: bool,

    #[arg(long, help = "Overwrite existing breadbox.toml with an empty config")]
    pub force_config: bool,

    #[arg(long, help = "Overwrite existing generated shims")]
    pub force_shims: bool,
}

#[derive(Debug)]
pub(crate) struct InitContext {
    pub(crate) project_root: PathBuf,
    pub(crate) config_path: PathBuf,
    pub(crate) breadbox_manifest: String,
    pub(crate) shim_profile: String,
    pub(crate) features: Vec<String>,
    pub(crate) generate_sh: bool,
    pub(crate) generate_bat: bool,
    pub(crate) default_build: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeneratedKind {
    Config,
    ExecutableShim,
    BatchShim,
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
        let breadbox_dir = optional_value(self.breadbox_dir.as_deref())
            .unwrap_or_else(|| discover_breadbox_dir(&project_root));
        let breadbox_manifest = manifest_from_dir(&breadbox_dir);
        let manifest_path = resolve_path(&project_root, Path::new(&breadbox_manifest));
        if !manifest_path.is_file() {
            bail!("breadbox Cargo.toml not found: {}", manifest_path.display());
        }

        let features = self
            .features
            .iter()
            .filter_map(|feature| optional_value(Some(feature)))
            .collect::<Vec<_>>();
        if !features.is_empty() {
            let available = discover_features(&project_root, &breadbox_manifest)?;
            let unknown = features
                .iter()
                .filter(|feature| !available.contains(feature))
                .cloned()
                .collect::<Vec<_>>();
            if !unknown.is_empty() {
                bail!("unknown breadbox features: {}", unknown.join(", "));
            }
        }

        let context = InitContext {
            project_root,
            config_path,
            breadbox_manifest,
            shim_profile: self.shim_profile.clone(),
            features,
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
            String::new(),
        );
        render_shims(&context, &mut files)?;

        write_files(files, self.force_config, self.force_shims)
    }
}

fn optional_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn write_files(files: GeneratedFiles, force_config: bool, force_shims: bool) -> Result<()> {
    for file in files.0 {
        let force = if file.kind.is_config() {
            force_config
        } else {
            force_shims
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
        if file.kind == GeneratedKind::ExecutableShim {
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
