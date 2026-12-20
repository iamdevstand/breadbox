use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::components;
use crate::config::BreadboxConfig;
use crate::dependencies::{Dependency, ToolCandidate, preferred_tool_path};
use crate::formats::{Format, Host};
use crate::install::{CommonResolvedInstallFile, InstallSourceKind};
use crate::pipeline::{self, BuildContext};
use crate::project::resolve_path;
use crate::validation::Validation;
use crate::windows::install as windows_install;
use crate::windows::registry::{
    InstallBase, RegistryFlag, RegistryRoot, RegistryValue, RegistryValueData, RegistryValueKind,
    parse_binary_bytes, parse_integer,
};

const ISCC_LABEL: &str = "Inno Setup compiler";
const ISCC_MESSAGE: &str = "Install Inno Setup 6.3+ or set ISCC to the path of ISCC.exe";

const ISCC_CANDIDATES: &[ToolCandidate] = &[
    ToolCandidate::Env("ISCC"),
    ToolCandidate::ProgramFiles("ProgramFiles", r"Inno Setup 7\ISCC.exe"),
    ToolCandidate::ProgramFiles("ProgramFiles", r"Inno Setup 6\ISCC.exe"),
    ToolCandidate::ProgramFiles("ProgramFiles(x86)", r"Inno Setup 7\ISCC.exe"),
    ToolCandidate::ProgramFiles("ProgramFiles(x86)", r"Inno Setup 6\ISCC.exe"),
    ToolCandidate::ProgramFiles("ProgramW6432", r"Inno Setup 7\ISCC.exe"),
    ToolCandidate::ProgramFiles("ProgramW6432", r"Inno Setup 6\ISCC.exe"),
    ToolCandidate::Program("iscc"),
];

pub(crate) const ISCC: Dependency =
    Dependency::preferred_tool_with_message(ISCC_LABEL, ISCC_CANDIDATES, ISCC_MESSAGE);

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    license_file: Option<String>,
    wizard_image: Option<String>,
    wizard_small_image: Option<String>,
    changes_environment: bool,
}

impl Config {
    fn validate(&self, root: &Path) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(self.license_file_path(root).map(|_| ()));
        validation.check(self.wizard_image_path(root).map(|_| ()));
        validation.check(self.wizard_small_image_path(root).map(|_| ()));
        validation.finish()
    }

    fn license_file_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.license_file.as_deref(),
            "formats.inno.license-file",
            root,
        )
    }

    fn wizard_image_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.wizard_image.as_deref(),
            "formats.inno.wizard-image",
            root,
        )
    }

    fn wizard_small_image_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.wizard_small_image.as_deref(),
            "formats.inno.wizard-small-image",
            root,
        )
    }
}

pub(crate) const SPEC: Format = Format {
    name: "inno",
    description: "Build an Inno Setup installer",
    host: Host::Windows,
    install_targets: &[windows_install::TARGET],
    validate_manifest: None,
    validate_config: Some(validate_config),
    build: build_inno,
    dependencies: &[ISCC],
    config_dependencies: None,
};

struct InstallPlan {
    binary_destination: PathBuf,
    entries: Vec<InstallEntry>,
}

struct InstallEntry {
    source: PathBuf,
    destination: PathBuf,
    kind: InstallSourceKind,
}

fn validate_config(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    validation.check(config.formats.inno.validate(root));
    validation.check(validate_app_name(config.app_name("")));
    validation.finish()
}

fn validate_app_name(app_name: &str) -> Result<()> {
    if app_name
        .chars()
        .any(|character| matches!(character, '\n' | '\r'))
    {
        bail!("app-name must not contain newlines when building an Inno Setup installer");
    }
    Ok(())
}

fn build_inno(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let inno_dir = context.temp.join("inno");
    fs::create_dir_all(&inno_dir)
        .with_context(|| format!("cannot create directory: {}", inno_dir.display()))?;

    let plan = install_plan(context)?;
    let script = setup_script(context, &plan)?;
    let script_path = inno_dir.join("setup.iss");
    fs::write(&script_path, script)
        .with_context(|| format!("cannot write {}", script_path.display()))?;

    fs::create_dir_all(&config.out_dir)
        .with_context(|| format!("cannot create directory: {}", config.out_dir.display()))?;
    let stem = output_stem(config);
    let destination = config.out_dir.join(format!("{stem}.exe"));

    let iscc = iscc_path(&config.project_root)?;
    let mut command = Command::new(iscc);
    command.arg(&script_path);
    pipeline::execute(&mut command)?;

    if !destination.is_file() {
        bail!("Inno Setup did not produce {}", destination.display());
    }
    Ok(destination)
}

fn iscc_path(root: &Path) -> Result<PathBuf> {
    preferred_tool_path(root, ISCC_CANDIDATES)?.ok_or_else(|| anyhow::anyhow!(ISCC_MESSAGE))
}

fn install_plan(context: &BuildContext) -> Result<InstallPlan> {
    let config = context.config;
    let binary = config.binary_path();
    if !binary.is_file() {
        bail!(
            "binary not found for profile '{}': {}",
            config.profile,
            binary.display()
        );
    }

    let binary_destination =
        PathBuf::from("bin").join(format!("{}.exe", config.manifest.binary_name));
    let mut entries = Vec::new();
    add_file(
        &mut entries,
        binary.to_path_buf(),
        binary_destination.clone(),
        false,
        "binary",
    )?;

    let component_files = components::windows_files(context)?;
    for file in &component_files {
        add_install_file(&mut entries, file)?;
    }

    for file in config.resolved.windows_files_for(context.format) {
        add_install_file(&mut entries, file)?;
    }

    Ok(InstallPlan {
        binary_destination,
        entries,
    })
}

fn add_install_file(
    entries: &mut Vec<InstallEntry>,
    file: &CommonResolvedInstallFile,
) -> Result<()> {
    match file.kind {
        InstallSourceKind::File => add_file(
            entries,
            file.source.clone(),
            file.destination.clone(),
            file.force,
            &file.id,
        ),
        InstallSourceKind::Dir => add_dir(
            entries,
            file.source.clone(),
            file.destination.clone(),
            file.force,
            &file.id,
        ),
    }
}

fn add_file(
    entries: &mut Vec<InstallEntry>,
    source: PathBuf,
    destination: PathBuf,
    force: bool,
    id: &str,
) -> Result<()> {
    let destination = normalize_destination(&destination, id)?;

    if let Some(index) = entries
        .iter()
        .position(|entry| same_destination(&entry.destination, &destination))
    {
        match entries[index].kind {
            InstallSourceKind::File if force => {
                entries.remove(index);
            }
            InstallSourceKind::File => {
                bail!(
                    "install file '{id}' would overwrite an already declared file: {}. Set force = true to overwrite",
                    destination.display()
                );
            }
            InstallSourceKind::Dir => {
                bail!(
                    "install file '{id}' cannot replace an already declared directory with a file: {}",
                    destination.display()
                );
            }
        }
    }

    if let Some(entry) = entries.iter().find(|entry| {
        entry.kind == InstallSourceKind::Dir && is_ancestor(&entry.destination, &destination)
    }) {
        bail!(
            "install file '{id}' cannot be installed below an already declared directory: {}. Declare a more specific directory or file entry instead",
            entry.destination.display()
        );
    }

    if let Some(entry) = entries.iter().find(|entry| {
        entry.kind == InstallSourceKind::File && is_ancestor(&entry.destination, &destination)
    }) {
        bail!(
            "install file '{id}' cannot be installed below an already declared file: {}",
            entry.destination.display()
        );
    }

    if let Some(entry) = entries
        .iter()
        .find(|entry| is_ancestor(&destination, &entry.destination))
    {
        bail!(
            "install file '{id}' cannot be installed at a path that contains an already declared entry: {}",
            entry.destination.display()
        );
    }

    entries.push(InstallEntry {
        source,
        destination,
        kind: InstallSourceKind::File,
    });
    Ok(())
}

fn add_dir(
    entries: &mut Vec<InstallEntry>,
    source: PathBuf,
    destination: PathBuf,
    force: bool,
    id: &str,
) -> Result<()> {
    let destination = normalize_destination(&destination, id)?;

    if let Some(index) = entries
        .iter()
        .position(|entry| same_destination(&entry.destination, &destination))
    {
        match entries[index].kind {
            InstallSourceKind::Dir if force => {
                entries.remove(index);
            }
            InstallSourceKind::Dir => {
                bail!(
                    "install file '{id}' would duplicate an already declared directory: {}. Set force = true to replace it",
                    destination.display()
                );
            }
            InstallSourceKind::File => {
                bail!(
                    "install file '{id}' cannot replace an already declared file with a directory: {}",
                    destination.display()
                );
            }
        }
    }

    if let Some(entry) = entries.iter().find(|entry| {
        entry.kind == InstallSourceKind::File && is_ancestor(&entry.destination, &destination)
    }) {
        bail!(
            "install file '{id}' cannot be installed below an already declared file: {}",
            entry.destination.display()
        );
    }

    if let Some(entry) = entries
        .iter()
        .find(|entry| is_ancestor(&destination, &entry.destination))
    {
        if !force {
            bail!(
                "install file '{id}' would overwrite an already declared entry: {}. Set force = true to overwrite",
                entry.destination.display()
            );
        }
        entries.retain(|entry| !is_ancestor(&destination, &entry.destination));
    }

    entries.push(InstallEntry {
        source,
        destination,
        kind: InstallSourceKind::Dir,
    });
    Ok(())
}

fn same_destination(left: &Path, right: &Path) -> bool {
    destination_key(left) == destination_key(right)
}

fn is_ancestor(ancestor: &Path, path: &Path) -> bool {
    let ancestor = destination_key(ancestor);
    let path = destination_key(path);
    path != ancestor && path.starts_with(&ancestor)
}

fn destination_key(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn normalize_destination(path: &Path, id: &str) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            _ => bail!(
                "install file '{id}' has invalid Windows destination: {}",
                path.display()
            ),
        }
    }
    if normalized.as_os_str().is_empty() {
        bail!("install file '{id}' has empty destination");
    }
    Ok(normalized)
}

fn setup_script(context: &BuildContext, plan: &InstallPlan) -> Result<String> {
    let config = context.config;
    let app_name = config.app_name();
    let exe_name = plan
        .binary_destination
        .file_name()
        .context("binary destination has no filename")?
        .to_string_lossy()
        .into_owned();
    let app_id = config.breadbox.windows.app_id()?;
    let stem = output_stem(config);
    let icon = config.breadbox.windows.resolve_icon(&config.project_root)?;
    let wizard_image = config
        .breadbox
        .formats
        .inno
        .wizard_image_path(&config.project_root)?;
    let wizard_small_image = config
        .breadbox
        .formats
        .inno
        .wizard_small_image_path(&config.project_root)?;
    let license_file = config
        .breadbox
        .formats
        .inno
        .license_file_path(&config.project_root)?;
    let version_info = version_info_version(&config.manifest.version);

    let mut lines = vec![
        "[Setup]".to_string(),
        format!("AppId={}", inno_value(app_id)),
        format!("AppName={}", inno_value(app_name)),
        format!("AppVersion={}", inno_value(&config.manifest.version)),
        format!("AppVerName={}", inno_value(app_name)),
        format!("VersionInfoVersion={}", inno_value(&version_info)),
        format!("VersionInfoProductName={}", inno_value(app_name)),
        format!("VersionInfoProductVersion={}", inno_value(&version_info)),
        format!(
            "DefaultDirName=\"{{autopf}}\\{}\"",
            escape_inno_literal(app_name)
        ),
        format!("DefaultGroupName={}", inno_value(app_name)),
        format!(
            "OutputDir={}",
            inno_value(&config.out_dir.display().to_string())
        ),
        format!("OutputBaseFilename={}", inno_value(&stem)),
        format!(
            "UninstallDisplayIcon={{app}}\\bin\\{},0",
            escape_inno_literal(&exe_name)
        ),
        "Compression=lzma2/ultra64".to_string(),
        "SolidCompression=yes".to_string(),
        "LZMAUseSeparateProcess=yes".to_string(),
        "WizardStyle=dynamic".to_string(),
        "PrivilegesRequired=lowest".to_string(),
        "PrivilegesRequiredOverridesAllowed=dialog".to_string(),
        "CloseApplications=no".to_string(),
        "DisableProgramGroupPage=yes".to_string(),
    ];
    if config.breadbox.formats.inno.changes_environment {
        lines.push("ChangesEnvironment=yes".to_string());
    }

    if let Some(publisher) = config.breadbox.publisher() {
        lines.push(format!("AppPublisher={}", inno_value(publisher)));
        lines.push(format!("AppCopyright={}", inno_value(publisher)));
        lines.push(format!("VersionInfoCompany={}", inno_value(publisher)));
        lines.push(format!("VersionInfoCopyright={}", inno_value(publisher)));
    }
    if let Some(license_file) = license_file {
        lines.push(format!(
            "LicenseFile={}",
            inno_value(&license_file.display().to_string())
        ));
    }
    if let Some(homepage) = config.breadbox.homepage() {
        lines.push(format!("AppPublisherURL={}", inno_value(homepage)));
        lines.push(format!("AppSupportURL={}", inno_value(homepage)));
        lines.push(format!("AppUpdatesURL={}", inno_value(homepage)));
    }
    if let Some(icon) = icon {
        lines.push(format!(
            "SetupIconFile={}",
            inno_value(&icon.display().to_string())
        ));
    }
    if let Some(wizard_image) = wizard_image {
        lines.push(format!(
            "WizardImageFile={}",
            inno_value(&wizard_image.display().to_string())
        ));
        lines.push(format!(
            "WizardImageFileDynamicDark={}",
            inno_value(&wizard_image.display().to_string())
        ));
        lines.push("WizardImageStretch=yes".to_string());
        lines.push("WizardKeepAspectRatio=yes".to_string());
    }
    if let Some(wizard_small_image) = wizard_small_image {
        lines.push(format!(
            "WizardSmallImageFile={}",
            inno_value(&wizard_small_image.display().to_string())
        ));
        lines.push(format!(
            "WizardSmallImageFileDynamicDark={}",
            inno_value(&wizard_small_image.display().to_string())
        ));
    }
    lines.extend(architecture_lines(config.arch));

    lines.extend([
        String::new(),
        "[Languages]".to_string(),
        "Name: \"english\"; MessagesFile: \"compiler:Default.isl\"".to_string(),
    ]);

    let desktop_shortcut = config.breadbox.windows.allow_desktop_shortcut();
    let start_menu_shortcut = config.breadbox.windows.allow_start_menu_shortcut();
    if start_menu_shortcut || desktop_shortcut {
        lines.extend([String::new(), "[Tasks]".to_string()]);
        if start_menu_shortcut {
            lines.push("Name: \"startmenuicon\"; Description: \"Create a Start Menu shortcut\"; GroupDescription: \"{cm:AdditionalIcons}\"".to_string());
        }
        if desktop_shortcut {
            lines.push("Name: \"desktopicon\"; Description: \"{cm:CreateDesktopIcon}\"; GroupDescription: \"{cm:AdditionalIcons}\"; Flags: unchecked".to_string());
        }
    }

    if start_menu_shortcut || desktop_shortcut {
        lines.extend([String::new(), "[Icons]".to_string()]);
        if start_menu_shortcut {
            lines.push(format!(
                "Name: \"{{autoprograms}}\\{}\"; Filename: \"{{app}}\\bin\\{}\"; Tasks: startmenuicon",
                escape_inno_literal(app_name),
                escape_inno_literal(&exe_name)
            ));
        }
        if desktop_shortcut {
            lines.push(format!(
                "Name: \"{{autodesktop}}\\{}\"; Filename: \"{{app}}\\bin\\{}\"; Tasks: desktopicon",
                escape_inno_literal(app_name),
                escape_inno_literal(&exe_name)
            ));
        }
    }

    lines.extend([String::new(), "[Files]".to_string()]);

    for entry in &plan.entries {
        lines.push(file_line(entry)?);
    }

    let mut registry = config
        .breadbox
        .install
        .windows
        .as_ref()
        .map(|files| files.registry().values().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    registry.extend(components::windows_registry(context)?);
    registry.push(crate::windows::registry::install_marker(
        app_name,
        config.breadbox.publisher(),
        "inno",
    ));
    lines.push(String::new());
    lines.push("[Registry]".to_string());
    for entry in &registry {
        lines.push(registry_line(entry)?);
    }

    lines.extend([
        String::new(),
        "[Run]".to_string(),
        format!(
            "Filename: \"{{app}}\\bin\\{}\"; Description: \"Launch {}\"; Flags: nowait postinstall skipifsilent",
            escape_inno_literal(&exe_name),
            escape_inno_literal(app_name)
        ),
    ]);

    let marker_subkey =
        crate::windows::registry::install_marker_subkey(app_name, config.breadbox.publisher());
    lines.push(String::new());
    lines.push(running_app_code(app_name, &exe_name, &marker_subkey));

    Ok(format!("{}\n", lines.join("\n")))
}

fn file_line(entry: &InstallEntry) -> Result<String> {
    let source = entry.source.display().to_string();
    match entry.kind {
        InstallSourceKind::File => {
            let name = entry
                .destination
                .file_name()
                .context("file entry has no filename")?
                .to_string_lossy()
                .into_owned();
            let parent = entry.destination.parent().unwrap_or_else(|| Path::new(""));
            Ok(format!(
                "Source: {}; DestDir: \"{}\"; DestName: {}; Flags: ignoreversion",
                inno_value(&source),
                app_dir(parent),
                inno_value(&name)
            ))
        }
        InstallSourceKind::Dir => Ok(format!(
            "Source: {}; DestDir: \"{}\"; Flags: ignoreversion recursesubdirs createallsubdirs",
            inno_value(&format!("{source}\\*")),
            app_dir(&entry.destination)
        )),
    }
}

fn app_dir(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\");
    if path.is_empty() {
        "{app}".to_string()
    } else {
        format!("{{app}}\\{}", escape_inno_literal(path))
    }
}

fn output_stem(config: &BuildConfig) -> String {
    format!(
        "{}_{}_setup",
        config.manifest.package_name, config.manifest.version
    )
}

fn architecture_lines(arch: Arch) -> Vec<String> {
    match arch {
        Arch::X86 => vec!["ArchitecturesAllowed=x86compatible".to_string()],
        Arch::X86_64 => vec![
            "ArchitecturesAllowed=x64compatible".to_string(),
            "ArchitecturesInstallIn64BitMode=x64compatible".to_string(),
        ],
        Arch::Arm => vec!["ArchitecturesAllowed=arm32compatible".to_string()],
        Arch::Aarch64 => vec![
            "ArchitecturesAllowed=arm64".to_string(),
            "ArchitecturesInstallIn64BitMode=arm64".to_string(),
        ],
    }
}

fn registry_line(entry: &RegistryValue) -> Result<String> {
    let value = registry_value(entry)?;
    let mut line = format!(
        "Root: {}; Subkey: {}; ValueType: {}; ValueName: {}; ValueData: {}",
        registry_root(entry.root),
        inno_registry_text(&entry.subkey),
        registry_kind(entry.kind),
        inno_registry_text(entry.name.as_deref().unwrap_or("")),
        value
    );
    if !entry.flags.is_empty() {
        let flags = entry
            .flags
            .iter()
            .map(|flag| registry_flag(*flag))
            .collect::<Vec<_>>()
            .join(" ");
        line.push_str(&format!("; Flags: {flags}"));
    }
    Ok(line)
}

fn registry_value(entry: &RegistryValue) -> Result<String> {
    Ok(match &entry.value {
        RegistryValueData::Text(text) => match entry.kind {
            RegistryValueKind::Dword | RegistryValueKind::Qword => {
                inno_registry_text(&parse_integer(text)?.to_string())
            }
            RegistryValueKind::Binary => inno_registry_text(&parse_binary_bytes(text)?.join(" ")),
            RegistryValueKind::None => inno_registry_text(""),
            RegistryValueKind::String | RegistryValueKind::ExpandString => inno_registry_text(text),
        },
        RegistryValueData::InstalledPath(value) => {
            installed_path_value(value.base, &value.path, value.args.as_deref())
        }
    })
}

fn registry_root(root: RegistryRoot) -> &'static str {
    match root {
        RegistryRoot::Hkcr => "HKCR",
        RegistryRoot::Hkcr32 => "HKCR32",
        RegistryRoot::Hkcr64 => "HKCR64",
        RegistryRoot::Hkcu => "HKCU",
        RegistryRoot::Hkcu32 => "HKCU32",
        RegistryRoot::Hkcu64 => "HKCU64",
        RegistryRoot::Hklm => "HKLM",
        RegistryRoot::Hklm32 => "HKLM32",
        RegistryRoot::Hklm64 => "HKLM64",
        RegistryRoot::Hka => "HKA",
        RegistryRoot::Hka32 => "HKA32",
        RegistryRoot::Hka64 => "HKA64",
        RegistryRoot::Hku => "HKU",
        RegistryRoot::Hku32 => "HKU32",
        RegistryRoot::Hku64 => "HKU64",
        RegistryRoot::Hkcc => "HKCC",
        RegistryRoot::Hkcc32 => "HKCC32",
        RegistryRoot::Hkcc64 => "HKCC64",
    }
}

fn registry_kind(kind: RegistryValueKind) -> &'static str {
    match kind {
        RegistryValueKind::String => "string",
        RegistryValueKind::ExpandString => "expandsz",
        RegistryValueKind::Dword => "dword",
        RegistryValueKind::Qword => "qword",
        RegistryValueKind::Binary => "binary",
        RegistryValueKind::None => "none",
    }
}

fn registry_flag(flag: RegistryFlag) -> &'static str {
    match flag {
        RegistryFlag::CreateValueIfDoesntExist => "createvalueifdoesntexist",
        RegistryFlag::DeleteKey => "deletekey",
        RegistryFlag::DeleteValue => "deletevalue",
        RegistryFlag::NoError => "noerror",
        RegistryFlag::PreserveStringType => "preservestringtype",
        RegistryFlag::UninsDeleteKey => "uninsdeletekey",
        RegistryFlag::UninsDeleteKeyIfEmpty => "uninsdeletekeyifempty",
        RegistryFlag::UninsDeleteValue => "uninsdeletevalue",
    }
}

fn installed_path_value(base: InstallBase, path: &str, args: Option<&str>) -> String {
    let base = match base {
        InstallBase::App => "{app}",
        InstallBase::UserAppData => "{userappdata}",
        InstallBase::CommonAppData => "{commonappdata}",
    };
    let path = escape_inno_braces(path.replace('/', "\\"));
    match args.filter(|args| !args.is_empty()) {
        Some(args) => {
            let args = escape_inno_braces(args);
            let command = format!("\"{base}\\{path}\" {args}");
            format!("\"{}\"", command.replace('"', "\"\""))
        }
        None => {
            let value = format!("{base}\\{path}");
            format!("\"{}\"", value.replace('"', "\"\""))
        }
    }
}

fn inno_registry_text(value: &str) -> String {
    inno_value(value)
}

fn escape_inno_braces(value: impl AsRef<str>) -> String {
    value.as_ref().replace('{', "{{")
}

fn version_info_version(version: &str) -> String {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core
        .split('.')
        .map(|part| part.parse::<u16>().unwrap_or(0))
        .collect::<Vec<_>>();
    while parts.len() < 4 {
        parts.push(0);
    }
    parts.truncate(4);
    parts
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

fn running_app_code(app_name: &str, exe_name: &str, marker_subkey: &str) -> String {
    r#"[Code]

function DifferentFormatInstalledAt(RootKey: Integer; const SubKey: string; out Existing: string): Boolean;
var
  Value: string;
begin
  Result := False;
  if RegQueryStringValue(RootKey, SubKey, 'InstallFormat', Value) then
  begin
    Value := Trim(Value);
    if (Value <> '') and (Lowercase(Value) <> '@FORMAT@') then
    begin
      Existing := Value;
      Result := True;
    end;
  end;
end;

function FindDifferentInstallFormat(out Existing: string): Boolean;
var
  Names: TArrayOfString;
  I: Integer;
  SubKey: string;
begin
  Result := True;
  Existing := '';

  if IsWin64 then
  begin
    if DifferentFormatInstalledAt(HKLM64, '@MARKER_KEY@', Existing) then Exit;
    if DifferentFormatInstalledAt(HKLM32, '@MARKER_KEY@', Existing) then Exit;
    if DifferentFormatInstalledAt(HKCU64, '@MARKER_KEY@', Existing) then Exit;
    if DifferentFormatInstalledAt(HKCU32, '@MARKER_KEY@', Existing) then Exit;
  end
  else
  begin
    if DifferentFormatInstalledAt(HKLM, '@MARKER_KEY@', Existing) then Exit;
    if DifferentFormatInstalledAt(HKCU, '@MARKER_KEY@', Existing) then Exit;
  end;

  if RegGetSubkeyNames(HKU, '', Names) then
  begin
    for I := 0 to GetArrayLength(Names) - 1 do
    begin
      SubKey := Names[I] + '\@MARKER_KEY@';
      if DifferentFormatInstalledAt(HKU, SubKey, Existing) then Exit;
    end;
  end;

  Result := False;
end;

function InitializeSetup(): Boolean;
var
  Existing: string;
begin
  if FindDifferentInstallFormat(Existing) then
  begin
    MsgBox(
      'A different @APP@ installer format is already installed (' + Existing + ').' + #13#10#13#10 +
      'Please uninstall that version before installing this one.',
      mbError,
      MB_OK
    );
    Result := False;
    exit;
  end;

  Result := True;
end;

function IsAppRunning(): Boolean;
var
  ResultCode: Integer;
begin
  Result :=
    Exec(
      ExpandConstant('{cmd}'),
      '/C tasklist /FI "IMAGENAME eq @EXE@" | find /I "@EXE@" >nul',
      '',
      SW_HIDE,
      ewWaitUntilTerminated,
      ResultCode
    ) and (ResultCode = 0);
end;

function KillApp(): Boolean;
var
  ResultCode: Integer;
begin
  Result :=
    Exec(
      ExpandConstant('{cmd}'),
      '/C taskkill /IM "@EXE@" /F /T >nul 2>&1',
      '',
      SW_HIDE,
      ewWaitUntilTerminated,
      ResultCode
    ) and (ResultCode = 0);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';

  while IsAppRunning() do
  begin
    if MsgBox(
         '@APP@ is currently running.' + #13#10#13#10 +
         'Click Yes to close it and continue setup.' + #13#10 +
         'Click No to cancel setup.',
         mbConfirmation,
         MB_YESNO
       ) <> IDYES then
    begin
      Result := 'Setup was cancelled because @APP@ is still running.';
      Exit;
    end;

    if not KillApp() then
    begin
      Result := 'Setup was unable to close @APP@. Please close it manually and run Setup again.';
      Exit;
    end;
  end;
end;

function InitializeUninstall(): Boolean;
begin
  Result := True;

  while IsAppRunning() do
  begin
    if MsgBox(
         '@APP@ is currently running.' + #13#10#13#10 +
         'Click Yes to close it and continue uninstall.' + #13#10 +
         'Click No to cancel uninstall.',
         mbConfirmation,
         MB_YESNO
       ) <> IDYES then
    begin
      Result := False;
      Exit;
    end;

    if not KillApp() then
    begin
      MsgBox(
        'Uninstall was unable to close @APP@. Please close it manually and try again.',
        mbError,
        MB_OK
      );
      Result := False;
      Exit;
    end;
  end;
end;"#
        .replace("@APP@", &escape_pascal(app_name))
        .replace("@EXE@", &escape_pascal(exe_name))
        .replace("@MARKER_KEY@", &escape_pascal(marker_subkey))
        .replace("@FORMAT@", &escape_pascal("inno"))
        .trim_end()
        .to_string()
}

fn escape_pascal(value: &str) -> String {
    value.replace('\'', "''")
}

fn inno_value(value: &str) -> String {
    format!("\"{}\"", escape_inno_literal(value))
}

fn escape_inno_literal(value: impl AsRef<str>) -> String {
    value.as_ref().replace('"', "\"\"").replace('{', "{{")
}

fn resolve_optional_file(value: Option<&str>, key: &str, root: &Path) -> Result<Option<PathBuf>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = resolve_path(root, value);
    if !path.is_file() {
        bail!("{key} does not exist: {}", path.display());
    }
    Ok(Some(path))
}
