use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::config::BreadboxConfig;
use crate::dependencies::{Dependency, ToolCandidate, preferred_tool_path};
use crate::formats::{Format, Host};
use crate::install::InstallSourceKind;
use crate::pipeline::{self, BuildContext};
use crate::project::resolve_path;
use crate::validation::Validation;
use crate::windows::install::{self as windows_install, InstallFileCondition, InstallRoot};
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
    feature: Option<String>,
    root: InstallRoot,
    condition: InstallFileCondition,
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
    let binary_destination =
        PathBuf::from("bin").join(format!("{}.exe", config.manifest.binary_name));
    let entries = windows_install::collect_entries(context, &binary_destination)?;

    Ok(InstallPlan {
        binary_destination,
        entries: entries
            .into_iter()
            .map(|entry| InstallEntry {
                source: entry.common.source,
                destination: entry.common.destination,
                kind: entry.common.kind,
                feature: entry.feature,
                root: entry.root,
                condition: entry.condition,
            })
            .collect(),
    })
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
    let scope = config.breadbox.windows.install_scope();
    let (default_dir_root, privileges_required, privileges_override) = inno_install_scope(scope);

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
            "DefaultDirName=\"{}\\{}\"",
            default_dir_root,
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
        format!("PrivilegesRequired={privileges_required}"),
    ];
    if let Some(privileges_override) = privileges_override {
        lines.push(format!(
            "PrivilegesRequiredOverridesAllowed={privileges_override}"
        ));
    }
    lines.extend([
        "CloseApplications=no".to_string(),
        "DisableProgramGroupPage=yes".to_string(),
    ]);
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

    let windows_features = windows_install::effective_features(&config.breadbox, &config.formats)?;
    if !windows_features.is_empty() {
        lines.extend([
            String::new(),
            "[Types]".to_string(),
            "Name: \"default\"; Description: \"Default installation\"".to_string(),
            "Name: \"custom\"; Description: \"Custom installation\"; Flags: iscustom".to_string(),
            String::new(),
            "[Components]".to_string(),
        ]);
        for (id, feature) in &windows_features {
            let description = feature.description().unwrap_or(feature.title());
            let types = if feature.default_enabled() {
                "; Types: default"
            } else {
                ""
            };
            lines.push(format!(
                "Name: {}; Description: {}{types}",
                inno_value(id),
                inno_value(description)
            ));
        }
    }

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
        lines.push(file_line(entry, &windows_features, scope)?);
    }

    let registry = crate::windows::registry::collect(context, "inno")?;
    lines.push(String::new());
    lines.push("[Registry]".to_string());
    for entry in &registry {
        lines.push(registry_line(entry, &windows_features)?);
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

fn file_line(
    entry: &InstallEntry,
    features: &std::collections::BTreeMap<String, crate::windows::feature::WindowsFeature>,
    scope: crate::windows::config::InstallScope,
) -> Result<String> {
    let source = entry.source.display().to_string();
    let mut line = match entry.kind {
        InstallSourceKind::File => {
            let name = entry
                .destination
                .file_name()
                .context("file entry has no filename")?
                .to_string_lossy()
                .into_owned();
            let parent = entry.destination.parent().unwrap_or_else(|| Path::new(""));
            format!(
                "Source: {}; DestDir: \"{}\"; DestName: {}; Flags: ignoreversion",
                inno_value(&source),
                root_dir(entry.root, parent),
                inno_value(&name)
            )
        }
        InstallSourceKind::Dir => format!(
            "Source: {}; DestDir: \"{}\"; Flags: ignoreversion recursesubdirs createallsubdirs",
            inno_value(&format!("{source}\\*")),
            root_dir(entry.root, &entry.destination)
        ),
    };
    if let Some(feature) = &entry.feature {
        let feature =
            crate::windows::feature::canonical_feature_id(features, feature).unwrap_or(feature);
        line.push_str(&format!("; Components: {}", inno_value(feature)));
    }
    if let Some(check) = file_condition(entry.condition, scope) {
        line.push_str(&format!("; Check: {check}"));
    }
    Ok(line)
}

fn file_condition(
    condition: InstallFileCondition,
    scope: crate::windows::config::InstallScope,
) -> Option<&'static str> {
    if scope != crate::windows::config::InstallScope::Choose {
        return None;
    }
    match condition {
        InstallFileCondition::Any => None,
        InstallFileCondition::User => Some("not IsAdminInstallMode"),
        InstallFileCondition::Admin => Some("IsAdminInstallMode"),
    }
}

fn root_dir(root: InstallRoot, path: &Path) -> String {
    let prefix = match root {
        InstallRoot::App => "{app}",
        InstallRoot::UserDocuments => "{userdocs}",
        InstallRoot::UserProfile => "{userprofile}",
        InstallRoot::LocalAppData => "{localappdata}",
        InstallRoot::AppData => "{userappdata}",
        InstallRoot::ProgramFiles => "{autopf}",
        InstallRoot::CommonFiles => "{autocf}",
        InstallRoot::ProgramData => "{commonappdata}",
    };
    let path = path.to_string_lossy().replace('/', "\\");
    if path.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}\\{}", escape_inno_literal(&path))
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

fn inno_install_scope(
    scope: crate::windows::config::InstallScope,
) -> (&'static str, &'static str, Option<&'static str>) {
    match scope {
        crate::windows::config::InstallScope::Choose => ("{autopf}", "lowest", Some("dialog")),
        crate::windows::config::InstallScope::User => ("{userpf}", "lowest", None),
        crate::windows::config::InstallScope::Machine => ("{autopf}", "admin", None),
    }
}

fn registry_line(
    entry: &RegistryValue,
    features: &std::collections::BTreeMap<String, crate::windows::feature::WindowsFeature>,
) -> Result<String> {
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
    if let Some(feature) = entry.feature() {
        let feature =
            crate::windows::feature::canonical_feature_id(features, feature).unwrap_or(feature);
        line.push_str(&format!("; Components: {}", inno_value(feature)));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        root: InstallRoot,
        condition: InstallFileCondition,
        destination: &str,
    ) -> InstallEntry {
        InstallEntry {
            source: PathBuf::from("source.psm1"),
            destination: PathBuf::from(destination),
            kind: InstallSourceKind::File,
            feature: None,
            root,
            condition,
        }
    }

    #[test]
    fn root_dirs_and_checks_follow_root_condition_and_scope() {
        let features = std::collections::BTreeMap::new();
        let scope = crate::windows::config::InstallScope::Choose;
        let user = file_line(
            &entry(
                InstallRoot::UserDocuments,
                InstallFileCondition::User,
                "PowerShell/Modules/breadbox/breadbox.psm1",
            ),
            &features,
            scope,
        )
        .unwrap();
        let admin = file_line(
            &entry(
                InstallRoot::CommonFiles,
                InstallFileCondition::Admin,
                "WindowsPowerShell/Modules/breadbox/breadbox.psm1",
            ),
            &features,
            scope,
        )
        .unwrap();
        let fixed = file_line(
            &entry(
                InstallRoot::UserDocuments,
                InstallFileCondition::User,
                "PowerShell/Modules/breadbox/breadbox.psm1",
            ),
            &features,
            crate::windows::config::InstallScope::User,
        )
        .unwrap();
        assert!(user.contains("DestDir: \"{userdocs}\\PowerShell\\Modules\\breadbox\""));
        assert!(user.contains("Check: not IsAdminInstallMode"));
        assert!(admin.contains("DestDir: \"{autocf}\\WindowsPowerShell\\Modules\\breadbox\""));
        assert!(admin.contains("Check: IsAdminInstallMode"));
        assert!(!fixed.contains("Check:"));
        assert_eq!(root_dir(InstallRoot::App, Path::new("")), "{app}");
        assert_eq!(
            root_dir(InstallRoot::ProgramFiles, Path::new("Breadbox")),
            "{autopf}\\Breadbox"
        );
        assert_eq!(
            root_dir(InstallRoot::ProgramData, Path::new("Breadbox")),
            "{commonappdata}\\Breadbox"
        );
        assert_eq!(
            root_dir(InstallRoot::LocalAppData, Path::new("Breadbox")),
            "{localappdata}\\Breadbox"
        );
        assert_eq!(
            root_dir(InstallRoot::UserProfile, Path::new(".config")),
            "{userprofile}\\.config"
        );
    }
}
