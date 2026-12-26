use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::components::runtime_dependencies::RuntimeCheck;
use crate::config::BreadboxConfig;
use crate::dependencies::{Dependency, ToolCandidate, preferred_tool_path};
use crate::formats::{Format, Host};
use crate::install::InstallSourceKind;
use crate::pipeline::{self, BuildContext};
use crate::project::resolve_path;
use crate::validation::Validation;
use crate::windows::config::InstallScope;
use crate::windows::environment::{self as windows_environment, EnvironmentScope};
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
    validate_config: Some(validate_config),
    build: build_inno,
    dependencies: &[ISCC],
    ..Format::DEFAULT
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
    let environment = windows_install::collect_environment(&config.breadbox, &config.formats)?;
    let runtime_checks =
        crate::components::windows_runtime_checks(&config.breadbox, &config.formats)?;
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
    if config.breadbox.formats.inno.changes_environment || !environment.is_empty() {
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
    let mut code = String::from("[Code]\n\n");
    if !environment.is_empty() {
        code.push_str(&environment_code(app_id, scope, &environment));
        code.push('\n');
    }
    let runtime_code = runtime_checks_code(&runtime_checks);
    if !runtime_code.is_empty() {
        code.push_str(&runtime_code);
        code.push('\n');
    }
    code.push_str(&running_app_code(
        app_name,
        &exe_name,
        &marker_subkey,
        !runtime_checks.is_empty(),
    ));
    lines.push(String::new());
    lines.push(code.trim_end().to_string());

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
        inno_root(entry.root),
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

fn inno_root(root: RegistryRoot) -> &'static str {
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

fn runtime_checks_code(checks: &[RuntimeCheck]) -> String {
    if checks.is_empty() {
        return String::new();
    }
    let mut code = String::new();
    for (index, check) in checks.iter().enumerate() {
        code.push_str(&format!(
            "function RuntimePrereq{index}(): Boolean;\nvar\n  RuntimeValue: string;\nbegin\n  Result := False;\n"
        ));
        for probe in &check.probes {
            let root = inno_root(probe.root);
            let subkey = escape_pascal(&probe.subkey);
            let name = escape_pascal(&probe.name);
            let (indent, guard) = if probe.root.is_64bit() {
                ("    ", "  if IsWin64 then\n")
            } else {
                ("  ", "")
            };
            let mut condition = format!(
                "{indent}if RegQueryStringValue({root}, '{subkey}', '{name}', RuntimeValue) and (RuntimeValue <> '')"
            );
            if let Some(reject) = &probe.reject {
                condition.push_str(&format!(
                    " and (RuntimeValue <> '{}')",
                    escape_pascal(reject)
                ));
            }
            code.push_str(guard);
            code.push_str(&condition);
            code.push_str(&format!(
                " then\n{indent}begin\n{indent}  Result := True;\n{indent}  Exit;\n{indent}end;\n"
            ));
        }
        code.push_str("end;\n\n");
    }
    code.push_str("function CheckRuntimeDependencies(): Boolean;\nbegin\n  Result := True;\n");
    for (index, check) in checks.iter().enumerate() {
        code.push_str(&format!(
            "  if not RuntimePrereq{index}() then\n  begin\n    MsgBox('{}', mbError, MB_OK);\n    Result := False;\n    Exit;\n  end;\n",
            escape_pascal(&check.message)
        ));
    }
    code.push_str("end;");
    code
}

fn running_app_code(
    app_name: &str,
    exe_name: &str,
    marker_subkey: &str,
    runtime_checks: bool,
) -> String {
    let runtime_check_call = if runtime_checks {
        "  if not CheckRuntimeDependencies() then\n  begin\n    Result := False;\n    Exit;\n  end;\n\n"
    } else {
        ""
    };
    r#"function DifferentFormatInstalledAt(RootKey: Integer; const SubKey: string; out Existing: string): Boolean;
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

@RUNTIME_CHECK_CALL@  Result := True;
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
        .replace("@RUNTIME_CHECK_CALL@", runtime_check_call)
        .trim_end()
        .to_string()
}

fn environment_code(
    app_id: &str,
    scope: InstallScope,
    entries: &[windows_environment::ResolvedEnvironmentEntry],
) -> String {
    let state_key = format!(r"Software\Breadbox\UserInstall\{app_id}");
    let mut code = String::from("const\n");
    code.push_str(&format!(
        "  EnvInstallStateKey = '{}';\n",
        escape_pascal(&state_key)
    ));
    code.push_str(&format!(
        "  EnvMachineInstallStateKey = '{}';\n",
        escape_pascal(&format!(r"Software\Breadbox\MachineInstall\{app_id}"))
    ));
    code.push_str("  EnvKeyUser = 'Environment';\n");
    code.push_str(
        "  EnvKeySystem = 'SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment';\n",
    );
    for (index, entry) in entries.iter().enumerate() {
        let scope_value = match entry.scope {
            EnvironmentScope::User => "user",
            EnvironmentScope::Machine => "system",
        };
        let is_path = if entry.is_path() { "True" } else { "False" };
        let part = if entry.is_path() {
            entry.part.as_str()
        } else {
            ""
        };
        code.push_str(&format!(
            "  EnvName{index} = '{}';\n",
            escape_pascal(&entry.name)
        ));
        code.push_str(&format!(
            "  EnvValue{index} = '{}';\n",
            escape_pascal(&entry.value)
        ));
        code.push_str(&format!("  EnvScope{index} = '{scope_value}';\n"));
        code.push_str(&format!("  EnvIsPath{index} = {is_path};\n"));
        code.push_str(&format!("  EnvPart{index} = '{part}';\n"));
        code.push_str(&format!("  EnvFlag{index} = 'EnvSet{index}';\n"));
        if entry.is_path() {
            code.push_str(&format!("  EnvApplied{index} = 'EnvApplied{index}';\n"));
        }
    }
    code.push_str(
        r#"
function EnvKeyRoot(const Scope: string): Integer;
begin
  if Scope = 'system' then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvKeySubkey(const Scope: string): string;
begin
  if Scope = 'system' then
    Result := EnvKeySystem
  else
    Result := EnvKeyUser;
end;

function EnvPathContains(ExistingPath, DirToFind: string): Boolean;
begin
  Result := Pos(';' + Uppercase(DirToFind) + ';',
                ';' + Uppercase(ExistingPath) + ';') > 0;
end;

function EnvAddToPath(ExistingPath, DirToAdd, Part: string): string;
begin
  Result := ExistingPath;
  if EnvPathContains(Result, DirToAdd) then
    Exit;

  if Part = 'first' then
  begin
    if (Result <> '') and (Copy(Result, 1, 1) <> ';') then
      Result := ';' + Result;
    Result := DirToAdd + Result;
  end
  else
  begin
    if (Result <> '') and (Copy(Result, Length(Result), 1) <> ';') then
      Result := Result + ';';
    Result := Result + DirToAdd;
  end;
end;

function EnvRemoveFromPath(ExistingPath, DirToRemove: string): string;
var
  P: Integer;
begin
  Result := ExistingPath;
  P := Pos(';' + Uppercase(DirToRemove) + ';',
           ';' + Uppercase(Result) + ';');
  if P > 0 then
  begin
    if P = 1 then
      Delete(Result, 1, Length(DirToRemove) + 1)
    else
      Delete(Result, P - 1, Length(DirToRemove) + 1);
    while Pos(';;', Result) > 0 do
      StringChangeEx(Result, ';;', ';', True);
    if (Length(Result) > 0) and (Copy(Result, 1, 1) = ';') then
      Delete(Result, 1, 1);
    if (Length(Result) > 0) and (Copy(Result, Length(Result), 1) = ';') then
      Delete(Result, Length(Result), 1);
  end;
end;

procedure EnvApply(const Name, Value, Scope: string; IsPath: Boolean; const Part: string);
var
  RootKey: Integer;
  SubKey, Current, Updated: string;
begin
  RootKey := EnvKeyRoot(Scope);
  SubKey := EnvKeySubkey(Scope);
  if not RegQueryStringValue(RootKey, SubKey, Name, Current) then
    Current := '';

  if IsPath then
  begin
    Updated := EnvAddToPath(Current, Value, Part);
    if Updated <> Current then
      RegWriteExpandStringValue(RootKey, SubKey, Name, Updated);
  end
  else
    RegWriteExpandStringValue(RootKey, SubKey, Name, Value);
end;

procedure EnvRemove(const Name, Value, Scope: string; IsPath: Boolean);
var
  RootKey: Integer;
  SubKey, Current, Updated: string;
begin
  RootKey := EnvKeyRoot(Scope);
  SubKey := EnvKeySubkey(Scope);
  if IsPath then
  begin
    if RegQueryStringValue(RootKey, SubKey, Name, Current) then
    begin
      Updated := EnvRemoveFromPath(Current, Value);
      if Updated <> Current then
        RegWriteExpandStringValue(RootKey, SubKey, Name, Updated);
    end;
  end
  else
    RegDeleteValue(RootKey, SubKey, Name);
end;

procedure EnvStrip(const Name, Value, Scope: string; IsPath: Boolean);
var
  RootKey: Integer;
  SubKey, Current, Updated: string;
begin
  if (not IsPath) or (Value = '') then
    Exit;
  RootKey := EnvKeyRoot(Scope);
  SubKey := EnvKeySubkey(Scope);
  if not RegQueryStringValue(RootKey, SubKey, Name, Current) then
    Exit;
  Updated := EnvRemoveFromPath(Current, Value);
  if Updated <> Current then
    RegWriteExpandStringValue(RootKey, SubKey, Name, Updated);
end;

procedure EnvStateKey(const Scope: string; var RootKey: Integer; var Key: string);
begin
  if Scope = 'system' then
  begin
    RootKey := HKEY_LOCAL_MACHINE;
    Key := EnvMachineInstallStateKey;
  end
  else
  begin
    RootKey := HKEY_CURRENT_USER;
    Key := EnvInstallStateKey;
  end;
end;

procedure EnvSetFlag(const Scope, ValueName: string; Value: Boolean);
var
  RootKey: Integer;
  Key: string;
  Number: Cardinal;
begin
  EnvStateKey(Scope, RootKey, Key);
  if Value then
    Number := 1
  else
    Number := 0;
  RegWriteDWordValue(RootKey, Key, ValueName, Number);
end;

function EnvGetFlag(const Scope, ValueName: string): Boolean;
var
  RootKey: Integer;
  Key: string;
  Number: Cardinal;
begin
  EnvStateKey(Scope, RootKey, Key);
  Result := RegQueryDWordValue(RootKey, Key, ValueName, Number) and (Number = 1);
end;

procedure EnvSetState(const Scope, ValueName, Value: string);
var
  RootKey: Integer;
  Key: string;
begin
  EnvStateKey(Scope, RootKey, Key);
  RegWriteStringValue(RootKey, Key, ValueName, Value);
end;

function EnvGetState(const Scope, ValueName: string): string;
var
  RootKey: Integer;
  Key: string;
begin
  EnvStateKey(Scope, RootKey, Key);
  if not RegQueryStringValue(RootKey, Key, ValueName, Result) then
    Result := '';
end;

function EnvAppliedValue(const Scope, ValueName, Fallback: string): string;
begin
  Result := EnvGetState(Scope, ValueName);
  if Result = '' then
    Result := Fallback;
end;
"#,
    );
    let env_remove_call = |index: usize, entry: &windows_environment::ResolvedEnvironmentEntry| {
        if entry.is_path() {
            format!(
                "EnvRemove(EnvName{index}, EnvAppliedValue(EnvScope{index}, EnvApplied{index}, ExpandConstant(EnvValue{index})), EnvScope{index}, EnvIsPath{index});"
            )
        } else {
            format!("EnvRemove(EnvName{index}, '', EnvScope{index}, EnvIsPath{index});")
        }
    };
    code.push_str("\nprocedure CurStepChanged(CurStep: TSetupStep);\n");
    code.push_str("begin\n");
    code.push_str("  if CurStep = ssPostInstall then\n  begin\n");
    for (index, entry) in entries.iter().enumerate() {
        let mut selected = match &entry.feature {
            Some(feature) => format!("WizardIsComponentSelected('{}')", escape_pascal(feature)),
            None => "True".to_string(),
        };
        if scope == InstallScope::Choose {
            match entry.condition {
                InstallFileCondition::User => {
                    selected.push_str(" and (not IsAdminInstallMode)");
                }
                InstallFileCondition::Admin => {
                    selected.push_str(" and IsAdminInstallMode");
                }
                InstallFileCondition::Any => {}
            }
        }
        code.push_str(&format!("    if {selected} then\n    begin\n"));
        if entry.is_path() {
            code.push_str(&format!(
                "      if EnvGetFlag(EnvScope{index}, EnvFlag{index}) then\n"
            ));
            code.push_str(&format!(
                "        EnvStrip(EnvName{index}, EnvGetState(EnvScope{index}, EnvApplied{index}), EnvScope{index}, EnvIsPath{index});\n"
            ));
        }
        code.push_str(&format!(
            "      EnvApply(EnvName{index}, ExpandConstant(EnvValue{index}), EnvScope{index}, EnvIsPath{index}, EnvPart{index});\n"
        ));
        code.push_str(&format!(
            "      EnvSetFlag(EnvScope{index}, EnvFlag{index}, True);\n"
        ));
        if entry.is_path() {
            code.push_str(&format!(
                "      EnvSetState(EnvScope{index}, EnvApplied{index}, ExpandConstant(EnvValue{index}));\n"
            ));
        }
        code.push_str("    end\n");
        code.push_str(&format!(
            "    else if EnvGetFlag(EnvScope{index}, EnvFlag{index}) then\n    begin\n"
        ));
        code.push_str(&format!("      {}\n", env_remove_call(index, entry)));
        code.push_str(&format!(
            "      EnvSetFlag(EnvScope{index}, EnvFlag{index}, False);\n"
        ));
        if entry.is_path() {
            code.push_str(&format!(
                "      EnvSetState(EnvScope{index}, EnvApplied{index}, '');\n"
            ));
        }
        code.push_str("    end;\n");
    }
    code.push_str("  end;\nend;\n");

    code.push_str("\nprocedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);\n");
    code.push_str("begin\n");
    code.push_str("  if CurUninstallStep = usUninstall then\n  begin\n");
    for (index, entry) in entries.iter().enumerate() {
        code.push_str(&format!(
            "    if EnvGetFlag(EnvScope{index}, EnvFlag{index}) then\n    begin\n"
        ));
        code.push_str(&format!("      {}\n", env_remove_call(index, entry)));
        code.push_str(&format!(
            "      EnvSetFlag(EnvScope{index}, EnvFlag{index}, False);\n"
        ));
        if entry.is_path() {
            code.push_str(&format!(
                "      EnvSetState(EnvScope{index}, EnvApplied{index}, '');\n"
            ));
        }
        code.push_str("    end;\n");
    }
    code.push_str("  end;\nend;");
    code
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

    #[test]
    fn environment_code_follows_feature_scope_and_kind() {
        let entries = [
            windows_environment::ResolvedEnvironmentEntry {
                id: "path".to_string(),
                name: "PATH".to_string(),
                value: "{app}\\bin".to_string(),
                scope: EnvironmentScope::User,
                feature: Some("add_to_path".to_string()),
                condition: InstallFileCondition::User,
                part: windows_environment::EnvironmentPart::Last,
            },
            windows_environment::ResolvedEnvironmentEntry {
                id: "path".to_string(),
                name: "PATH".to_string(),
                value: "{app}\\bin".to_string(),
                scope: EnvironmentScope::Machine,
                feature: Some("add_to_path".to_string()),
                condition: InstallFileCondition::Admin,
                part: windows_environment::EnvironmentPart::Last,
            },
            windows_environment::ResolvedEnvironmentEntry {
                id: "home".to_string(),
                name: "APP_HOME".to_string(),
                value: "{app}".to_string(),
                scope: EnvironmentScope::User,
                feature: None,
                condition: InstallFileCondition::User,
                part: windows_environment::EnvironmentPart::Last,
            },
        ];
        let code = environment_code(
            "00000000-0000-0000-0000-000000000000",
            InstallScope::Choose,
            &entries,
        );
        assert!(code.contains(
            "EnvInstallStateKey = 'Software\\Breadbox\\UserInstall\\00000000-0000-0000-0000-000000000000';"
        ));
        assert!(code.contains(
            "EnvMachineInstallStateKey = 'Software\\Breadbox\\MachineInstall\\00000000-0000-0000-0000-000000000000';"
        ));
        assert!(code.contains("if Scope = 'system' then"));
        assert!(code.contains("EnvGetFlag(EnvScope1, EnvFlag1)"));
        assert!(code.contains("EnvName0 = 'PATH';"));
        assert!(code.contains("EnvValue0 = '{app}\\bin';"));
        assert!(code.contains("EnvScope0 = 'user';"));
        assert!(code.contains("EnvScope1 = 'system';"));
        assert!(code.contains("EnvIsPath0 = True;"));
        assert!(code.contains("EnvIsPath2 = False;"));
        assert!(code.contains(
            "if WizardIsComponentSelected('add_to_path') and (not IsAdminInstallMode) then"
        ));
        assert!(
            code.contains(
                "if WizardIsComponentSelected('add_to_path') and IsAdminInstallMode then"
            )
        );
        assert!(code.contains("if True and (not IsAdminInstallMode) then"));
        assert!(code.contains("if P = 1 then"));
        assert!(code.contains("RegDeleteValue(RootKey, SubKey, Name);"));
        assert!(code.contains("EnvApplied0 = 'EnvApplied0';"));
        assert!(!code.contains("EnvApplied2"));
        assert!(!code.contains("EnvOldValue"));
        assert!(!code.contains("EnvHadOld"));
        assert!(!code.contains("SubKey, Existing: string;"));
        assert!(code.contains("if EnvGetFlag(EnvScope2, EnvFlag2) then"));
        assert!(code.contains(
            "EnvStrip(EnvName0, EnvGetState(EnvScope0, EnvApplied0), EnvScope0, EnvIsPath0);"
        ));
        assert!(code.contains("EnvSetState(EnvScope0, EnvApplied0, ExpandConstant(EnvValue0));"));
        assert!(code.contains(
            "EnvRemove(EnvName0, EnvAppliedValue(EnvScope0, EnvApplied0, ExpandConstant(EnvValue0)), EnvScope0, EnvIsPath0);"
        ));
        assert!(code.contains("EnvRemove(EnvName2, '', EnvScope2, EnvIsPath2);"));
        assert!(!code.contains("[Code]"));

        let fixed = environment_code(
            "00000000-0000-0000-0000-000000000000",
            InstallScope::Machine,
            &entries[1..2],
        );
        assert!(fixed.contains("if WizardIsComponentSelected('add_to_path') then"));
        assert!(!fixed.contains("IsAdminInstallMode"));
    }

    #[test]
    fn inno_root_maps_registry_roots() {
        assert_eq!(inno_root(RegistryRoot::Hklm32), "HKLM32");
        assert_eq!(inno_root(RegistryRoot::Hka), "HKA");
        assert_eq!(inno_root(RegistryRoot::Hkcc64), "HKCC64");
    }

    #[test]
    fn runtime_checks_code_renders_webview2_probes_and_rejects() {
        use crate::windows::registry::RegistryProbe;

        const SUBKEY: &str =
            r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        let checks = [RuntimeCheck {
            message: "Microsoft Edge WebView2 Runtime is required. Please install it from https://go.microsoft.com/fwlink/p/?LinkId=2124703, then run this installer again.".to_string(),
            probes: [RegistryRoot::Hklm, RegistryRoot::Hklm32, RegistryRoot::Hkcu]
                .into_iter()
                .map(|root| RegistryProbe {
                    root,
                    subkey: SUBKEY.to_string(),
                    name: "pv".to_string(),
                    reject: Some("0.0.0.0".to_string()),
                })
                .collect(),
        }];
        let code = runtime_checks_code(&checks);
        assert!(code.contains("function RuntimePrereq0(): Boolean;"));
        for root in ["HKLM", "HKLM32", "HKCU"] {
            assert!(code.contains(&format!(
                r"RegQueryStringValue({root}, '{SUBKEY}', 'pv', RuntimeValue) and (RuntimeValue <> '') and (RuntimeValue <> '0.0.0.0') then"
            )));
        }
        assert!(!code.contains("RuntimePrereq1"));
        assert!(code.contains("if not RuntimePrereq0() then"));
        assert!(code.contains("MsgBox('Microsoft Edge WebView2 Runtime is required. Please install it from https://go.microsoft.com/fwlink/p/?LinkId=2124703, then run this installer again.', mbError, MB_OK);"));
        assert!(runtime_checks_code(&[]).is_empty());
        assert!(
            !running_app_code("App", "app.exe", "Software\\App", false)
                .contains("CheckRuntimeDependencies")
        );
        assert!(
            running_app_code("App", "app.exe", "Software\\App", true)
                .contains("CheckRuntimeDependencies")
        );

        let quoted = [RuntimeCheck {
            message: "Install 'Example'".to_string(),
            probes: vec![RegistryProbe {
                root: RegistryRoot::Hklm,
                subkey: "Software\\Example".to_string(),
                name: "Version".to_string(),
                reject: Some("0'0".to_string()),
            }],
        }];
        let code = runtime_checks_code(&quoted);
        assert!(code.contains("(RuntimeValue <> '0''0')"));
        assert!(code.contains("MsgBox('Install ''Example''', mbError, MB_OK);"));

        let guarded = [RuntimeCheck {
            message: "Example".to_string(),
            probes: vec![
                RegistryProbe {
                    root: RegistryRoot::Hklm64,
                    subkey: "Software\\Example".to_string(),
                    name: "pv".to_string(),
                    reject: None,
                },
                RegistryProbe {
                    root: RegistryRoot::Hklm,
                    subkey: "Software\\Example".to_string(),
                    name: "pv".to_string(),
                    reject: None,
                },
            ],
        }];
        let code = runtime_checks_code(&guarded);
        assert!(code.contains(
            "  if IsWin64 then\n    if RegQueryStringValue(HKLM64, 'Software\\Example', 'pv', RuntimeValue) and (RuntimeValue <> '') then\n    begin\n      Result := True;\n      Exit;\n    end;\n"
        ));
        assert!(code.contains(
            "  if RegQueryStringValue(HKLM, 'Software\\Example', 'pv', RuntimeValue) and (RuntimeValue <> '') then\n  begin\n    Result := True;\n    Exit;\n  end;\n"
        ));
    }
}
