use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::components::{Component, ComponentsConfig, FormatSupport};
use crate::formats::Format;
use crate::install::InstallSourceKind;
use crate::linux::install::{self, FileRole};
use crate::linux::staging::{self, StagedInstallFile};
use crate::pipeline::BuildContext;
use crate::validation::Validation;
use crate::windows::config::InstallScope;
use crate::windows::feature::WindowsFeature;
use crate::windows::install::{
    self as windows_install, InstallFileCondition, InstallRoot, ResolvedInstallFile,
};

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    shells: Vec<String>,
    command: Option<Vec<String>>,
    name: Option<String>,
}

pub(super) const SPEC: Component = Component {
    name: "completions",
    enabled,
    format_support: FormatSupport::AnyPackage,
    validate: Some(validate),
    prepare: None,
    stage_linux: Some(stage_linux),
    windows_files: Some(windows_files),
    windows_registry: None,
    windows_features: Some(windows_features),
    windows_environment: None,
    desktop_entries: None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
    Elvish,
    Nushell,
    Pwsh,
}

impl Shell {
    fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bash" => Ok(Self::Bash),
            "zsh" => Ok(Self::Zsh),
            "fish" => Ok(Self::Fish),
            "elvish" => Ok(Self::Elvish),
            "nushell" | "nu" => Ok(Self::Nushell),
            "powershell" | "pwsh" => Ok(Self::Pwsh),
            _ => bail!(
                "components.completions.shells contains unsupported shell '{value}' (supported: bash, zsh, fish, elvish, nushell, powershell)"
            ),
        }
    }

    fn arg(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::Elvish => "elvish",
            Self::Nushell => "nushell",
            Self::Pwsh => "powershell",
        }
    }

    fn relative_path(self, format: Format, name: &str) -> PathBuf {
        match self {
            Self::Bash => PathBuf::from("usr/share/bash-completion/completions").join(name),
            Self::Zsh => {
                let dir = if format.name == "deb" {
                    "usr/share/zsh/vendor-completions"
                } else {
                    "usr/share/zsh/site-functions"
                };
                PathBuf::from(dir).join(format!("_{name}"))
            }
            Self::Fish => {
                PathBuf::from("usr/share/fish/vendor_completions.d").join(format!("{name}.fish"))
            }
            Self::Elvish => PathBuf::from("usr/share/elvish/lib").join(format!("{name}.elv")),
            Self::Nushell => {
                PathBuf::from("usr/share/nushell/vendor/autoload").join(format!("{name}.nu"))
            }
            Self::Pwsh => PathBuf::from("usr/local/share/powershell/Modules")
                .join(name)
                .join(format!("{name}.psm1")),
        }
    }
}

fn configured(components: &ComponentsConfig) -> bool {
    components.completions.as_ref().is_some_and(|config| {
        !config.shells.is_empty() || config.command.is_some() || config.name.is_some()
    })
}

fn enabled(components: &ComponentsConfig) -> bool {
    configured(components)
}

fn validate(
    config: &crate::config::BreadboxConfig,
    _root: &Path,
    _formats: &[Format],
) -> Result<()> {
    let Some(completions) = config.components.completions.as_ref() else {
        return Ok(());
    };
    if completions.shells.is_empty() {
        if completions.command.is_some() {
            bail!("components.completions.command requires components.completions.shells");
        }
        if completions.name.is_some() {
            bail!("components.completions.name requires components.completions.shells");
        }
        return Ok(());
    }

    let mut validation = Validation::new();
    let mut seen = Vec::new();
    for value in &completions.shells {
        match Shell::parse(value) {
            Ok(shell) => {
                if seen.contains(&shell) {
                    validation.push(anyhow::anyhow!(
                        "components.completions.shells contains duplicate shell '{}'",
                        shell.arg()
                    ));
                } else {
                    seen.push(shell);
                }
            }
            Err(error) => validation.push(error),
        }
    }

    let command = command_tokens(completions);
    if command.is_empty() {
        validation.push(anyhow::anyhow!(
            "components.completions.command must contain at least one argument"
        ));
    }
    for token in &command {
        if token.trim().is_empty() {
            validation.push(anyhow::anyhow!(
                "components.completions.command contains an empty argument"
            ));
        }
        if token.contains('\0') {
            validation.push(anyhow::anyhow!(
                "components.completions.command contains a NUL byte"
            ));
        }
    }

    if completions.name.is_some() {
        match completion_name(completions, "breadbox") {
            Ok(_) => {}
            Err(error) => validation.push(error),
        }
    }

    validation.finish()
}

fn command_tokens(config: &Config) -> Vec<String> {
    match &config.command {
        Some(command) => command.clone(),
        None => vec!["completions".to_string()],
    }
}

fn completion_name<'a>(config: &'a Config, default: &'a str) -> Result<&'a str> {
    let Some(name) = config.name.as_deref() else {
        return Ok(default);
    };
    let name = name.trim();
    if name.is_empty() {
        bail!("components.completions.name must not be empty");
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        bail!("components.completions.name must be a file name");
    }
    if name.chars().any(char::is_control) {
        bail!("components.completions.name must not contain control characters");
    }
    Ok(name)
}

fn render_command(config: &Config, shell: Shell) -> Vec<String> {
    let tokens = command_tokens(config);
    let mut rendered = Vec::with_capacity(tokens.len() + 1);
    let mut replaced = false;
    for token in tokens {
        if token.contains("{shell}") {
            replaced = true;
            rendered.push(token.replace("{shell}", shell.arg()));
        } else {
            rendered.push(token);
        }
    }
    if !replaced {
        rendered.push(shell.arg().to_string());
    }
    rendered
}

fn stage_linux(
    context: &BuildContext,
    root: &Path,
    files: &mut Vec<StagedInstallFile>,
) -> Result<()> {
    let Some(completions) = context.config.breadbox.components.completions.as_ref() else {
        return Ok(());
    };
    if completions.shells.is_empty() {
        return Ok(());
    }
    let name = completion_name(completions, &context.config.manifest.binary_name)?;

    for value in &completions.shells {
        let shell = Shell::parse(value)?;
        let script = generate_completion(context, completions, shell)?;
        let destination = root.join(shell.relative_path(context.format, name));
        if let Some(parent) = destination.parent() {
            install::create_dirs(parent)?;
        }
        fs::write(&destination, script).with_context(|| {
            format!(
                "cannot write {} completion script: {}",
                shell.arg(),
                destination.display()
            )
        })?;
        install::set_mode(&destination, install::DEFAULT_FILE_MODE)?;
        staging::push_file(files, destination, FileRole::Data);
    }

    Ok(())
}

const WINDOWS_FEATURE_ID: &str = "powershell_completion";

fn wants_powershell(config: &Config) -> bool {
    config
        .shells
        .iter()
        .any(|value| matches!(Shell::parse(value), Ok(Shell::Pwsh)))
}

fn windows_features(
    config: &crate::config::BreadboxConfig,
    formats: &[Format],
) -> Result<BTreeMap<String, WindowsFeature>> {
    let mut features = BTreeMap::new();
    if formats.iter().any(|format| format.is_windows_package())
        && config
            .components
            .completions
            .as_ref()
            .is_some_and(wants_powershell)
    {
        features.insert(
            WINDOWS_FEATURE_ID.to_owned(),
            WindowsFeature::new(
                "PowerShell completions",
                Some(
                    "Install PowerShell module files for tab completion (requires manual enable/import)"
                        .to_owned(),
                ),
                true,
            ),
        );
    }
    Ok(features)
}

fn windows_files(context: &BuildContext, files: &mut Vec<ResolvedInstallFile>) -> Result<()> {
    let Some(completions) = context.config.breadbox.components.completions.as_ref() else {
        return Ok(());
    };
    if !wants_powershell(completions) {
        return Ok(());
    }

    let name = completion_name(completions, &context.config.manifest.binary_name)?;
    let script = generate_completion(context, completions, Shell::Pwsh)?;
    let directory = context.temp.join("completions");
    fs::create_dir_all(&directory).with_context(|| {
        format!(
            "cannot create Windows completions directory: {}",
            directory.display()
        )
    })?;
    let source = directory.join(format!("{name}.psm1"));
    fs::write(&source, script).with_context(|| {
        format!(
            "cannot write PowerShell completion script: {}",
            source.display()
        )
    })?;

    let scope = context.config.breadbox.windows.install_scope();
    for entry in windows_entries(name, scope) {
        windows_install::push_with(
            files,
            entry.id,
            &source,
            &entry.destination,
            InstallSourceKind::File,
            false,
            Some(WINDOWS_FEATURE_ID),
            entry.root,
            entry.condition,
        )?;
    }

    Ok(())
}

struct WindowsCompletionEntry {
    id: &'static str,
    destination: PathBuf,
    root: InstallRoot,
    condition: InstallFileCondition,
}

fn windows_entries(name: &str, scope: InstallScope) -> Vec<WindowsCompletionEntry> {
    let module = format!("{name}.psm1");
    let mut entries = Vec::new();

    if matches!(scope, InstallScope::User | InstallScope::Choose) {
        entries.push(WindowsCompletionEntry {
            id: "completions-user-powershell",
            destination: PathBuf::from("PowerShell")
                .join("Modules")
                .join(name)
                .join(&module),
            root: InstallRoot::UserDocuments,
            condition: InstallFileCondition::User,
        });
        entries.push(WindowsCompletionEntry {
            id: "completions-user-windows-powershell",
            destination: PathBuf::from("WindowsPowerShell")
                .join("Modules")
                .join(name)
                .join(&module),
            root: InstallRoot::UserDocuments,
            condition: InstallFileCondition::User,
        });
    }
    if matches!(scope, InstallScope::Machine | InstallScope::Choose) {
        entries.push(WindowsCompletionEntry {
            id: "completions-admin-windows-powershell",
            destination: PathBuf::from("WindowsPowerShell")
                .join("Modules")
                .join(name)
                .join(&module),
            root: InstallRoot::ProgramFiles,
            condition: InstallFileCondition::Admin,
        });
        entries.push(WindowsCompletionEntry {
            id: "completions-admin-powershell",
            destination: PathBuf::from("PowerShell")
                .join("Modules")
                .join(name)
                .join(&module),
            root: InstallRoot::ProgramFiles,
            condition: InstallFileCondition::Admin,
        });
    }
    entries
}

fn generate_completion(context: &BuildContext, config: &Config, shell: Shell) -> Result<Vec<u8>> {
    let binary = context.config.binary_path();
    let args = render_command(config, shell);
    let mut command = Command::new(binary);
    command.args(&args);
    command.current_dir(&context.config.project_root);
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());

    let mut child = command.spawn().with_context(|| {
        format!(
            "cannot run completion generator for {}: {} {}",
            shell.arg(),
            binary.display(),
            args.join(" ")
        )
    })?;
    let mut stdout_pipe = child
        .stdout
        .take()
        .context("completion generator stdout missing")?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .context("completion generator stderr missing")?;
    let stdout_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });

    loop {
        if crate::cancel::requested() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            return Err(crate::cancel::interrupted());
        }
        if let Some(status) = child
            .try_wait()
            .with_context(|| format!("cannot check completion generator for {}", shell.arg()))?
        {
            let stdout = stdout_handle.join().unwrap_or_default();
            let stderr = stderr_handle.join().unwrap_or_default();
            if !status.success() {
                let stderr = String::from_utf8_lossy(&stderr);
                let stderr = stderr.trim();
                if stderr.is_empty() {
                    bail!(
                        "completion generator for {} failed with status {}: {} {}",
                        shell.arg(),
                        status,
                        binary.display(),
                        args.join(" ")
                    );
                }
                bail!(
                    "completion generator for {} failed with status {}: {} {}\n{stderr}",
                    shell.arg(),
                    status,
                    binary.display(),
                    args.join(" ")
                );
            }
            if stdout.is_empty() {
                bail!(
                    "completion generator for {} produced no output: {} {}",
                    shell.arg(),
                    binary.display(),
                    args.join(" ")
                );
            }
            return Ok(stdout);
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(shells: &[&str]) -> Config {
        Config {
            shells: shells.iter().map(|value| value.to_string()).collect(),
            command: None,
            name: None,
        }
    }

    #[test]
    fn parses_supported_shells() {
        assert_eq!(Shell::parse("bash").unwrap(), Shell::Bash);
        assert_eq!(Shell::parse("ZSH").unwrap(), Shell::Zsh);
        assert_eq!(Shell::parse("fish").unwrap(), Shell::Fish);
        assert_eq!(Shell::parse("elvish").unwrap(), Shell::Elvish);
        assert_eq!(Shell::parse("nushell").unwrap(), Shell::Nushell);
        assert_eq!(Shell::parse("nu").unwrap(), Shell::Nushell);
        assert_eq!(Shell::parse("powershell").unwrap(), Shell::Pwsh);
        assert_eq!(Shell::parse("pwsh").unwrap(), Shell::Pwsh);
    }

    #[test]
    fn rejects_unknown_shell() {
        let error = Shell::parse("xonsh").unwrap_err().to_string();
        assert!(error.contains("unsupported shell 'xonsh'"));
    }

    #[test]
    fn default_paths_match_expected_layout() {
        use std::str::FromStr;
        let name = "myapp";
        assert_eq!(
            Shell::Bash.relative_path(Format::from_str("deb").unwrap(), name),
            PathBuf::from("usr/share/bash-completion/completions/myapp")
        );
        assert_eq!(
            Shell::Zsh.relative_path(Format::from_str("deb").unwrap(), name),
            PathBuf::from("usr/share/zsh/vendor-completions/_myapp")
        );
        assert_eq!(
            Shell::Zsh.relative_path(Format::from_str("rpm").unwrap(), name),
            PathBuf::from("usr/share/zsh/site-functions/_myapp")
        );
        assert_eq!(
            Shell::Fish.relative_path(Format::from_str("pkg").unwrap(), name),
            PathBuf::from("usr/share/fish/vendor_completions.d/myapp.fish")
        );
        assert_eq!(
            Shell::Elvish.relative_path(Format::from_str("deb").unwrap(), name),
            PathBuf::from("usr/share/elvish/lib/myapp.elv")
        );
        assert_eq!(
            Shell::Nushell.relative_path(Format::from_str("deb").unwrap(), name),
            PathBuf::from("usr/share/nushell/vendor/autoload/myapp.nu")
        );
        assert_eq!(
            Shell::Pwsh.relative_path(Format::from_str("deb").unwrap(), name),
            PathBuf::from("usr/local/share/powershell/Modules/myapp/myapp.psm1")
        );
    }

    fn entry_summary(
        scope: InstallScope,
    ) -> Vec<(&'static str, InstallRoot, InstallFileCondition, String)> {
        windows_entries("myapp", scope)
            .into_iter()
            .map(|entry| {
                (
                    entry.id,
                    entry.root,
                    entry.condition,
                    entry.destination.to_string_lossy().replace('/', "\\"),
                )
            })
            .collect()
    }

    #[test]
    fn windows_entries_cover_admin_and_user_installs() {
        assert_eq!(
            entry_summary(InstallScope::Choose),
            vec![
                (
                    "completions-user-powershell",
                    InstallRoot::UserDocuments,
                    InstallFileCondition::User,
                    "PowerShell\\Modules\\myapp\\myapp.psm1".to_string()
                ),
                (
                    "completions-user-windows-powershell",
                    InstallRoot::UserDocuments,
                    InstallFileCondition::User,
                    "WindowsPowerShell\\Modules\\myapp\\myapp.psm1".to_string()
                ),
                (
                    "completions-admin-windows-powershell",
                    InstallRoot::ProgramFiles,
                    InstallFileCondition::Admin,
                    "WindowsPowerShell\\Modules\\myapp\\myapp.psm1".to_string()
                ),
                (
                    "completions-admin-powershell",
                    InstallRoot::ProgramFiles,
                    InstallFileCondition::Admin,
                    "PowerShell\\Modules\\myapp\\myapp.psm1".to_string()
                ),
            ]
        );
    }

    #[test]
    fn windows_entries_follow_install_scope() {
        let user = entry_summary(InstallScope::User);
        assert_eq!(user.len(), 2);
        assert!(user.iter().all(|(_, root, condition, _)| {
            *root == InstallRoot::UserDocuments && *condition == InstallFileCondition::User
        }));

        let machine = entry_summary(InstallScope::Machine);
        assert_eq!(machine.len(), 2);
        assert!(machine.iter().all(|(_, root, condition, _)| {
            *root == InstallRoot::ProgramFiles && *condition == InstallFileCondition::Admin
        }));
    }

    #[test]
    fn command_defaults_to_completions_subcommand() {
        let args = render_command(&config(&["bash"]), Shell::Bash);
        assert_eq!(args, vec!["completions", "bash"]);
    }

    #[test]
    fn command_supports_shell_placeholder() {
        let config = Config {
            shells: vec!["bash".to_string()],
            command: Some(vec![
                "completions".to_string(),
                "--shell".to_string(),
                "{shell}".to_string(),
            ]),
            name: None,
        };
        let args = render_command(&config, Shell::Nushell);
        assert_eq!(args, vec!["completions", "--shell", "nushell"]);
    }

    #[test]
    fn completion_name_defaults_and_validates() {
        assert_eq!(completion_name(&config(&["bash"]), "app").unwrap(), "app");
        let named = Config {
            shells: vec!["bash".to_string()],
            command: None,
            name: Some("my-app".to_string()),
        };
        assert_eq!(completion_name(&named, "app").unwrap(), "my-app");

        let bad = Config {
            shells: vec!["bash".to_string()],
            command: None,
            name: Some("../bad".to_string()),
        };
        assert!(completion_name(&bad, "app").is_err());
    }

    #[test]
    fn validate_rejects_partial_config_without_shells() {
        let mut config = crate::config::BreadboxConfig::default();
        config.components.completions = Some(Config {
            shells: Vec::new(),
            command: Some(vec!["completions".into()]),
            name: None,
        });
        let err = validate(&config, Path::new("."), &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("requires components.completions.shells"));

        let mut config = crate::config::BreadboxConfig::default();
        config.components.completions = Some(Config {
            shells: Vec::new(),
            command: None,
            name: Some("app".into()),
        });
        let err = validate(&config, Path::new("."), &[])
            .unwrap_err()
            .to_string();
        assert!(err.contains("requires components.completions.shells"));
    }

    #[test]
    fn configured_includes_partial_config() {
        let mut components = ComponentsConfig::default();
        assert!(!configured(&components));
        components.completions = Some(Config {
            shells: Vec::new(),
            command: None,
            name: Some("app".into()),
        });
        assert!(configured(&components));
    }
}
