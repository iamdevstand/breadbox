use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use quick_xml::escape::escape as xml_escape;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, Event};
use quick_xml::writer::Writer;
use serde::Deserialize;

use crate::arch::Arch;
use crate::build_config::BuildConfig;
use crate::cargo_manifest::CargoManifest;
use crate::components::runtime_dependencies::RuntimeCheck;
use crate::config::BreadboxConfig;
use crate::dependencies::{Dependency, ToolCandidate, preferred_tool_path};
use crate::formats::{Format, Host};
use crate::install::InstallSourceKind;
use crate::pipeline::{self, BuildContext};
use crate::validation::Validation;
use crate::windows::config::InstallScope;
use crate::windows::environment::{self as windows_environment, EnvironmentScope};
use crate::windows::feature::{self as windows_feature, WindowsFeature};
use crate::windows::install::{self as windows_install, InstallFileCondition, InstallRoot};
use crate::windows::registry::{
    InstallBase, RegistryFlag, RegistryRoot, RegistryValue, RegistryValueData, RegistryValueKind,
    parse_binary_bytes, parse_integer,
};

const WIX_LABEL: &str = "WiX toolset CLI";
const WIX_UI_LABEL: &str = "WiX UI extension";
const WIX_MESSAGE: &str = "Install WiX toolset CLI and UI extension (dotnet tool install --global wix; wix extension add WixToolset.UI.wixext)";

const WIX_CANDIDATES: &[ToolCandidate] =
    &[ToolCandidate::Env("WIX"), ToolCandidate::Program("wix")];

pub(crate) const WIX: Dependency =
    Dependency::preferred_tool_with_message(WIX_LABEL, WIX_CANDIDATES, WIX_MESSAGE);
const WIX_UI_EXTENSION: Dependency = Dependency::preferred_tool_command_with_message(
    WIX_UI_LABEL,
    WIX_CANDIDATES,
    &["extension", "list", "--global"],
    "WixToolset.UI.wixext",
    WIX_MESSAGE,
);

const CHOOSE_SCOPE_UI: &str = r#"    <Property Id="BREADBOX_INSTALLSCOPE" Secure="yes" Value="User" />
    <Property Id="BREADBOX_SCOPE_CHOSEN" Secure="yes" Value="0" />
    <Property Id="APPLICATIONFOLDER" Secure="yes" />
    <CustomAction Id="BreadboxSetUserAllUsers" Property="ALLUSERS" Value="2" />
    <CustomAction Id="BreadboxSetUserInstallPerUser" Property="MSIINSTALLPERUSER" Value="1" />
    <CustomAction Id="BreadboxClearInstallPerUser" Property="MSIINSTALLPERUSER" Value="" />
    <CustomAction Id="BreadboxSetMachineAllUsers" Property="ALLUSERS" Value="1" />
    <CustomAction Id="BreadboxSetPerUserFolder" Property="APPLICATIONFOLDER" Value="[LocalAppDataFolder]Programs\[ApplicationFolderName]" />
    <CustomAction Id="BreadboxSetPerMachineFolder" Property="APPLICATIONFOLDER" Value="[{machine_folder}][ApplicationFolderName]" />
    <InstallUISequence>
      <Custom Action="BreadboxSetUserAllUsers" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Custom Action="BreadboxSetUserInstallPerUser" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Custom Action="BreadboxSetMachineAllUsers" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Custom Action="BreadboxClearInstallPerUser" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Custom Action="BreadboxSetPerUserFolder" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot; AND APPLICATIONFOLDER = &quot;&quot;" />
      <Custom Action="BreadboxSetPerMachineFolder" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot; AND APPLICATIONFOLDER = &quot;&quot;" />
    </InstallUISequence>
    <InstallExecuteSequence>
      <Custom Action="BreadboxSetUserAllUsers" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Custom Action="BreadboxSetUserInstallPerUser" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Custom Action="BreadboxSetMachineAllUsers" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Custom Action="BreadboxClearInstallPerUser" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Custom Action="BreadboxSetPerUserFolder" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot; AND APPLICATIONFOLDER = &quot;&quot;" />
      <Custom Action="BreadboxSetPerMachineFolder" Before="CostFinalize" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot; AND APPLICATIONFOLDER = &quot;&quot;" />
    </InstallExecuteSequence>
    <UI>
      <Dialog Id="BreadboxScopeDlg" Width="370" Height="270" Title="!(loc.InstallScopeDlg_Title)" KeepModeless="yes">
        <Control Id="BannerBitmap" Type="Bitmap" X="0" Y="0" Width="370" Height="44" TabSkip="no" Text="!(loc.InstallScopeDlgBannerBitmap)" />
        <Control Id="BannerLine" Type="Line" X="0" Y="44" Width="373" Height="0" />
        <Control Id="BottomLine" Type="Line" X="0" Y="234" Width="373" Height="0" />
        <Control Id="Description" Type="Text" X="25" Y="23" Width="280" Height="20" Transparent="yes" NoPrefix="yes" Text="!(loc.InstallScopeDlgDescription)" />
        <Control Id="Title" Type="Text" X="15" Y="6" Width="200" Height="15" Transparent="yes" NoPrefix="yes" Text="!(loc.InstallScopeDlgTitle)" />
        <Control Id="BothScopes" Type="RadioButtonGroup" X="20" Y="55" Width="330" Height="120" Property="BREADBOX_INSTALLSCOPE" Hidden="yes" ShowCondition="Privileged">
          <RadioButtonGroup Property="BREADBOX_INSTALLSCOPE">
            <RadioButton Value="User" X="0" Y="0" Width="295" Height="16" Text="!(loc.InstallScopeDlgPerUser)" />
            <RadioButton Value="Machine" X="0" Y="60" Width="295" Height="16" Text="!(loc.InstallScopeDlgPerMachine)" />
          </RadioButtonGroup>
        </Control>
        <Control Id="PerUserDescription" Type="Text" X="33" Y="70" Width="300" Height="36" Hidden="yes" NoPrefix="yes" Text="!(loc.InstallScopeDlgPerUserDescription)" ShowCondition="1" />
        <Control Id="PerMachineDescription" Type="Text" X="33" Y="131" Width="300" Height="36" Hidden="yes" NoPrefix="yes" Text="!(loc.InstallScopeDlgPerMachineDescription)" ShowCondition="Privileged" />
        <Control Id="Back" Type="PushButton" X="180" Y="243" Width="56" Height="17" Text="!(loc.WixUIBack)" />
        <Control Id="Next" Type="PushButton" X="236" Y="243" Width="56" Height="17" Default="yes" Text="!(loc.WixUINext)" />
        <Control Id="Cancel" Type="PushButton" X="304" Y="243" Width="56" Height="17" Cancel="yes" Text="!(loc.WixUICancel)">
          <Publish Event="SpawnDialog" Value="CancelDlg" />
        </Control>
      </Dialog>
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Property="BREADBOX_SCOPE_CHOSEN" Value="1" Order="1" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Property="ALLUSERS" Value="2" Order="2" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Property="MSIINSTALLPERUSER" Value="1" Order="3" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Property="MSIINSTALLPERUSER" Order="4" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Property="ALLUSERS" Value="1" Order="5" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Event="DoAction" Value="BreadboxSetPerUserFolder" Order="6" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;User&quot;" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Event="DoAction" Value="BreadboxSetPerMachineFolder" Order="7" Condition="BREADBOX_SCOPE_CHOSEN = &quot;1&quot; AND BREADBOX_INSTALLSCOPE = &quot;Machine&quot;" />
      <Publish Dialog="WelcomeDlg" Control="Next" Event="NewDialog" Value="BreadboxScopeDlg" Order="100" Condition="NOT Installed" />
      <Publish Dialog="BreadboxScopeDlg" Control="Back" Event="NewDialog" Value="WelcomeDlg" Order="100" />
      <Publish Dialog="BreadboxScopeDlg" Control="Next" Event="NewDialog" Value="{license_target}" Order="100" />
      <Publish Dialog="LicenseAgreementDlg" Control="Back" Event="NewDialog" Value="BreadboxScopeDlg" Order="100" Condition="NOT Installed" />
      <Publish Dialog="CustomizeDlg" Control="Back" Event="NewDialog" Value="{customize_back_target}" Order="100" Condition="NOT Installed" />
    </UI>
"#;

const NO_LICENSE_UI: &str = r#"    <UI>
      <Publish Dialog="WelcomeDlg" Control="Next" Event="NewDialog" Value="CustomizeDlg" Order="100" Condition="NOT Installed" />
      <Publish Dialog="CustomizeDlg" Control="Back" Event="NewDialog" Value="WelcomeDlg" Order="100" Condition="NOT Installed" />
    </UI>
"#;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub(crate) struct Config {
    license_file: Option<String>,
    banner_image: Option<String>,
    dialog_image: Option<String>,
}

impl Config {
    fn validate(&self, root: &Path) -> Result<()> {
        let mut validation = Validation::new();
        validation.check(self.license_file_path(root).map(|_| ()));
        validation.check(self.banner_image_path(root).map(|_| ()));
        validation.check(self.dialog_image_path(root).map(|_| ()));
        validation.finish()
    }

    fn license_file_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.license_file.as_deref(),
            "formats.wix.license-file",
            root,
            Some("rtf"),
        )
    }

    fn banner_image_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.banner_image.as_deref(),
            "formats.wix.banner-image",
            root,
            None,
        )
    }

    fn dialog_image_path(&self, root: &Path) -> Result<Option<PathBuf>> {
        resolve_optional_file(
            self.dialog_image.as_deref(),
            "formats.wix.dialog-image",
            root,
            None,
        )
    }
}

pub(crate) const SPEC: Format = Format {
    name: "wix",
    description: "Build a WiX MSI installer",
    host: Host::Windows,
    install_targets: &[windows_install::TARGET],
    validate_manifest: Some(validate_manifest),
    validate_config: Some(validate_config),
    build: build_wix,
    dependencies: &[WIX, WIX_UI_EXTENSION],
    ..Format::DEFAULT
};

fn validate_manifest(manifest: &CargoManifest) -> Result<()> {
    msi_version(&manifest.version).map(|_| ())
}

fn validate_config(config: &BreadboxConfig, root: &Path) -> Result<()> {
    let mut validation = Validation::new();
    validation.check(config.formats.wix.validate(root));
    validation.check(validate_app_name(config.app_name("")));
    validation.check(
        config
            .windows
            .has_icon()
            .then_some(())
            .ok_or_else(|| anyhow::anyhow!("windows.icon is required for wix builds")),
    );
    if let Some(windows) = &config.install.windows {
        for (id, value) in windows.registry() {
            validation.check(validate_registry_kind(id, value));
            validation.check(validate_registry_flags(
                &format!("install.windows.registry.{id}"),
                value,
            ));
        }
    }
    validation.finish()
}

fn validate_app_name(app_name: &str) -> Result<()> {
    if app_name
        .chars()
        .any(|character| matches!(character, '\n' | '\r'))
    {
        bail!("app-name must not contain newlines when building a WiX installer");
    }
    Ok(())
}

fn validate_registry_kind(id: &str, value: &RegistryValue) -> Result<()> {
    match value.kind {
        RegistryValueKind::Qword | RegistryValueKind::None => bail!(
            "install.windows.registry.{id} kind is not supported by wix: {:?}",
            value.kind
        ),
        _ => Ok(()),
    }
}

fn validate_registry_flags(label: &str, value: &RegistryValue) -> Result<()> {
    if let Some(flag) = value
        .flags
        .iter()
        .copied()
        .find(|flag| !wix_registry_flag_supported(*flag))
    {
        bail!("{label} flag {flag:?} is not supported by wix");
    }
    Ok(())
}

fn wix_registry_flag_supported(flag: RegistryFlag) -> bool {
    matches!(
        flag,
        RegistryFlag::DeleteKey
            | RegistryFlag::DeleteValue
            | RegistryFlag::UninsDeleteKey
            | RegistryFlag::UninsDeleteValue
    )
}

fn build_wix(context: &BuildContext) -> Result<PathBuf> {
    let config = context.config;
    let wix_dir = context.temp.join("wix");
    fs::create_dir_all(&wix_dir)
        .with_context(|| format!("cannot create directory: {}", wix_dir.display()))?;

    let exe_name = format!("{}.exe", config.manifest.binary_name);
    let binary_destination = PathBuf::from("bin").join(&exe_name);
    let files = windows_install::collect_entries(context, &binary_destination)?;
    let registry = crate::windows::registry::collect(context, "wix")?;
    let features = windows_install::effective_features(&config.breadbox, &config.formats)?;
    let environment = windows_install::collect_environment(&config.breadbox, &config.formats)?;

    let wxs = package_wxs(
        context,
        &exe_name,
        &files,
        &registry,
        &environment,
        &features,
    )?;
    let wxs_path = wix_dir.join("setup.wxs");
    fs::write(&wxs_path, wxs).with_context(|| format!("cannot write {}", wxs_path.display()))?;

    fs::create_dir_all(&config.out_dir)
        .with_context(|| format!("cannot create directory: {}", config.out_dir.display()))?;
    let stem = output_stem(config);
    let destination = config.out_dir.join(format!("{stem}.msi"));

    let wix = wix_path(&config.project_root)?;
    let mut command = Command::new(wix);
    command.arg("build");
    command.arg(&wxs_path);
    command.args(["-ext", "WixToolset.UI.wixext"]);
    command.args(["-arch", wix_arch(config.arch)?]);
    command.args(["-bindpath", &config.project_root.display().to_string()]);
    command.args(["-o", &destination.display().to_string()]);
    command.args(["-pdbtype", "none"]);
    command.arg("-v");
    pipeline::execute(&mut command)?;

    if !destination.is_file() {
        bail!("WiX did not produce {}", destination.display());
    }
    Ok(destination)
}

fn wix_path(root: &Path) -> Result<PathBuf> {
    preferred_tool_path(root, WIX_CANDIDATES)?.ok_or_else(|| anyhow!(WIX_MESSAGE))
}

fn icon_path(config: &BuildConfig) -> Result<PathBuf> {
    config
        .breadbox
        .windows
        .resolve_icon(&config.project_root)?
        .ok_or_else(|| anyhow!("windows.icon is required for wix builds"))
}
fn output_stem(config: &BuildConfig) -> String {
    format!(
        "{}_{}_setup",
        config.manifest.package_name, config.manifest.version
    )
}

fn package_wxs(
    context: &BuildContext,
    exe_name: &str,
    files: &[windows_install::ResolvedInstallFile],
    registry: &[RegistryValue],
    environment: &[windows_environment::ResolvedEnvironmentEntry],
    features: &BTreeMap<String, WindowsFeature>,
) -> Result<String> {
    let config = context.config;
    let app_name = config.app_name();
    let publisher = config.breadbox.publisher().unwrap_or(app_name);
    let app_id = config.breadbox.windows.app_id()?;
    let icon = icon_path(config)?;
    let license = config
        .breadbox
        .formats
        .wix
        .license_file_path(&config.project_root)?;
    let has_license = license.is_some();
    let banner = config
        .breadbox
        .formats
        .wix
        .banner_image_path(&config.project_root)?;
    let dialog = config
        .breadbox
        .formats
        .wix
        .dialog_image_path(&config.project_root)?;

    let version = msi_version(&config.manifest.version)?;
    let icon_source = icon.display().to_string();
    let mut xml = WxsWriter::new();
    xml.declaration()?;
    xml.start(
        0,
        "Wix",
        &[
            ("xmlns", "http://wixtoolset.org/schemas/v4/wxs"),
            ("xmlns:ui", "http://wixtoolset.org/schemas/v4/wxs/ui"),
        ],
    )?;
    xml.start_multiline(
        2,
        "Package",
        &[
            ("Name", app_name),
            ("Manufacturer", publisher),
            ("Version", &version),
            ("UpgradeCode", app_id),
            ("Compressed", "yes"),
            (
                "Scope",
                wix_package_scope(config.breadbox.windows.install_scope()),
            ),
        ],
    );
    xml.empty(
        4,
        "MajorUpgrade",
        &[(
            "DowngradeErrorMessage",
            "A newer version is already installed.",
        )],
    );
    xml.empty(
        4,
        "MediaTemplate",
        &[("EmbedCab", "yes"), ("CompressionLevel", "high")],
    );
    xml.empty(
        4,
        "Icon",
        &[("Id", "AppIcon.ico"), ("SourceFile", &icon_source)],
    );
    xml.empty(
        4,
        "Property",
        &[("Id", "ARPPRODUCTICON"), ("Value", "AppIcon.ico")],
    );
    if let Some(homepage) = config.breadbox.homepage() {
        xml.empty(4, "Property", &[("Id", "ARPHELPLINK"), ("Value", homepage)]);
        xml.empty(
            4,
            "Property",
            &[("Id", "ARPURLINFOABOUT"), ("Value", homepage)],
        );
    }
    xml.empty(
        4,
        "Property",
        &[("Id", "DISABLEADVTSHORTCUTS"), ("Value", "1")],
    );
    xml.empty(
        4,
        "Property",
        &[("Id", "ApplicationFolderName"), ("Value", app_name)],
    );
    xml.empty(
        4,
        "ui:WixUI",
        &[(
            "Id",
            if has_license {
                "WixUI_Mondo"
            } else {
                "WixUI_FeatureTree"
            },
        )],
    );
    xml.empty(
        4,
        "Property",
        &[("Id", "WIXUI_INSTALLDIR"), ("Value", "APPLICATIONFOLDER")],
    );
    if let Some(license) = &license {
        xml.empty(
            4,
            "WixVariable",
            &[
                ("Id", "WixUILicenseRtf"),
                ("Value", &license.display().to_string()),
            ],
        );
    }
    if let Some(banner) = &banner {
        xml.empty(
            4,
            "WixVariable",
            &[
                ("Id", "WixUIBannerBmp"),
                ("Value", &banner.display().to_string()),
            ],
        );
    }
    if let Some(dialog) = &dialog {
        xml.empty(
            4,
            "WixVariable",
            &[
                ("Id", "WixUIDialogBmp"),
                ("Value", &dialog.display().to_string()),
            ],
        );
    }
    xml.raw("\n");

    xml.raw(&directory_tree(
        config.arch,
        app_name,
        config.breadbox.windows.install_scope(),
        files,
    )?);
    xml.start(4, "StandardDirectory", &[("Id", "ProgramMenuFolder")])?;
    xml.empty(
        6,
        "Directory",
        &[("Id", "ApplicationProgramsFolder"), ("Name", app_name)],
    );
    xml.end(4, "StandardDirectory")?;
    xml.empty(4, "StandardDirectory", &[("Id", "DesktopFolder")]);
    xml.raw("\n");

    let marker_subkey =
        crate::windows::registry::install_marker_subkey(app_name, config.breadbox.publisher());
    xml.raw(&marker_search_xml(&marker_subkey)?);
    xml.empty(
        4,
        "Launch",
        &[
            (
                "Condition",
                "Installed OR WIX_UPGRADE_DETECTED OR NOT OTHER_INSTALL_FORMAT OR OTHER_INSTALL_FORMAT ~= \"wix\"",
            ),
            (
                "Message",
                "A different installer format for [ProductName] is already installed. Please uninstall it before installing this version.",
            ),
        ],
    );
    xml.raw("\n");
    xml.raw(&runtime_checks_xml(
        config.arch,
        &crate::components::windows_runtime_checks(&config.breadbox, &config.formats)?,
    )?);

    xml.raw(&file_components_xml(
        config.arch,
        app_id,
        files,
        features,
        config.breadbox.windows.install_scope(),
    )?);

    let cleanup = user_profile_cleanup_xml(
        config.arch,
        app_id,
        files,
        features,
        config.breadbox.windows.install_scope(),
    )?;
    for group in cleanup.values() {
        xml.raw(group);
    }

    xml.raw(&registry_components_xml(config.arch, registry, features)?);

    let environment_groups = environment_components_xml(
        config.arch,
        app_id,
        environment,
        features,
        config.breadbox.windows.install_scope(),
    )?;
    for group in environment_groups.values() {
        xml.raw(group);
    }

    let start_menu_shortcut = config.breadbox.windows.allow_start_menu_shortcut();
    let desktop_shortcut = config.breadbox.windows.allow_desktop_shortcut();
    xml.raw(&shortcuts_xml(
        app_name,
        publisher,
        exe_name,
        start_menu_shortcut,
        desktop_shortcut,
    )?);

    xml.start(
        4,
        "Feature",
        &[
            ("Id", "MainFeature"),
            ("Title", app_name),
            ("Level", "1"),
            ("Display", "expand"),
            ("ConfigurableDirectory", "APPLICATIONFOLDER"),
        ],
    )?;
    if files
        .iter()
        .any(|file| canonical_feature(file.feature.as_deref(), features).is_none())
    {
        xml.empty(6, "ComponentGroupRef", &[("Id", "InstallFiles")]);
    }
    if registry
        .iter()
        .any(|entry| canonical_feature(entry.feature(), features).is_none())
    {
        xml.empty(6, "ComponentGroupRef", &[("Id", "RegistryEntries")]);
    }
    if cleanup.get(&None).is_some_and(|group| !group.is_empty()) {
        xml.empty(6, "ComponentGroupRef", &[("Id", "RemoveUserFolders")]);
    }
    if environment_groups
        .get(&None)
        .is_some_and(|group| !group.is_empty())
    {
        xml.empty(6, "ComponentGroupRef", &[("Id", "EnvironmentEntries")]);
    }
    for (feature_id, feature) in features {
        let has_files = files.iter().any(|file| {
            canonical_feature(file.feature.as_deref(), features) == Some(feature_id.as_str())
        });
        let has_registry = registry
            .iter()
            .any(|entry| canonical_feature(entry.feature(), features) == Some(feature_id.as_str()));
        let level = if feature.default_enabled() { 1 } else { 4 };
        let mut attrs = vec![
            ("Id", feature_element_id(feature_id)),
            ("Title", feature.title().to_string()),
            ("Level", level.to_string()),
            ("AllowAdvertise", "no".to_string()),
        ];
        if let Some(description) = feature.description() {
            attrs.push(("Description", description.to_string()));
        }
        let attr_refs: Vec<(&str, &str)> = attrs
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        xml.start(6, "Feature", &attr_refs)?;
        if has_files {
            xml.empty(
                8,
                "ComponentGroupRef",
                &[("Id", &feature_file_group_id(feature_id))],
            );
        }
        if has_registry {
            xml.empty(
                8,
                "ComponentGroupRef",
                &[("Id", &feature_registry_group_id(feature_id))],
            );
        }
        if cleanup
            .get(&Some(feature_id.clone()))
            .is_some_and(|group| !group.is_empty())
        {
            xml.empty(
                8,
                "ComponentGroupRef",
                &[("Id", &feature_cleanup_group_id(feature_id))],
            );
        }
        if environment_groups
            .get(&Some(feature_id.clone()))
            .is_some_and(|group| !group.is_empty())
        {
            xml.empty(
                8,
                "ComponentGroupRef",
                &[("Id", &feature_environment_group_id(feature_id))],
            );
        }
        xml.end(6, "Feature")?;
    }

    if start_menu_shortcut {
        xml.start(
            6,
            "Feature",
            &[
                ("Id", "StartMenuShortcutsFeature"),
                ("Title", "Start Menu Shortcut"),
                ("Level", "1"),
                ("AllowAdvertise", "no"),
            ],
        )?;
        xml.empty(8, "ComponentRef", &[("Id", "ApplicationShortcuts")]);
        xml.end(6, "Feature")?;
    }
    if desktop_shortcut {
        xml.start(
            6,
            "Feature",
            &[
                ("Id", "DesktopShortcutFeature"),
                ("Title", "Desktop Shortcut"),
                ("Level", "4"),
                ("AllowAdvertise", "no"),
            ],
        )?;
        xml.empty(8, "ComponentRef", &[("Id", "DesktopShortcut")]);
        xml.end(6, "Feature")?;
    }
    xml.end(4, "Feature")?;

    if !has_license {
        xml.raw(no_license_ui_xml(config.breadbox.windows.install_scope()));
    }
    xml.raw(&choose_scope_ui_xml(
        config.arch,
        config.breadbox.windows.install_scope(),
        has_license,
    ));

    xml.end(2, "Package")?;
    xml.end(0, "Wix")?;
    Ok(xml.finish())
}
fn msi_version(version: &str) -> Result<String> {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core
        .split('.')
        .map(|part| {
            part.parse::<u64>()
                .with_context(|| format!("version '{version}' cannot be used by wix"))
        })
        .collect::<Result<Vec<_>>>()?;
    while parts.len() < 3 {
        parts.push(0);
    }
    parts.truncate(3);
    if parts[0] > 255 || parts[1] > 255 || parts[2] > 65535 {
        bail!(
            "version '{version}' is out of range for wix (major/minor must be <= 255 and patch <= 65535)"
        );
    }
    Ok(format!("{}.{}.{}", parts[0], parts[1], parts[2]))
}

fn wix_arch(arch: Arch) -> Result<&'static str> {
    match arch {
        Arch::X86 => Ok("x86"),
        Arch::X86_64 => Ok("x64"),
        Arch::Aarch64 => Ok("arm64"),
        Arch::Arm => bail!("wix does not support arm packages"),
    }
}

fn wix_package_scope(scope: crate::windows::config::InstallScope) -> &'static str {
    match scope {
        crate::windows::config::InstallScope::User => "perUser",
        crate::windows::config::InstallScope::Machine => "perMachine",
        crate::windows::config::InstallScope::Choose => "perUserOrMachine",
    }
}

fn install_scope_id(scope: crate::windows::config::InstallScope, arch: Arch) -> &'static str {
    match scope {
        crate::windows::config::InstallScope::User => "LocalAppDataFolder",
        crate::windows::config::InstallScope::Machine
        | crate::windows::config::InstallScope::Choose => match arch {
            Arch::X86 | Arch::Arm => "ProgramFilesFolder",
            Arch::X86_64 | Arch::Aarch64 => "ProgramFiles64Folder",
        },
    }
}

fn no_license_ui_xml(scope: InstallScope) -> &'static str {
    match scope {
        InstallScope::Choose => "",
        InstallScope::User | InstallScope::Machine => NO_LICENSE_UI,
    }
}

fn choose_scope_ui_xml(arch: Arch, scope: InstallScope, has_license: bool) -> String {
    if scope != InstallScope::Choose {
        return String::new();
    }

    let machine_folder = match arch {
        Arch::X86 | Arch::Arm => "ProgramFilesFolder",
        Arch::X86_64 | Arch::Aarch64 => "ProgramFiles64Folder",
    };
    let (license_target, customize_back_target) = if has_license {
        ("LicenseAgreementDlg", "LicenseAgreementDlg")
    } else {
        ("CustomizeDlg", "BreadboxScopeDlg")
    };
    CHOOSE_SCOPE_UI
        .replace("{machine_folder}", machine_folder)
        .replace("{license_target}", license_target)
        .replace("{customize_back_target}", customize_back_target)
}

fn bitness_attr(arch: Arch) -> &'static str {
    match arch {
        Arch::X86_64 | Arch::Aarch64 => "always64",
        _ => "always32",
    }
}

fn registry_bitness_attr(arch: Arch, root: RegistryRoot) -> Result<&'static str> {
    match root {
        RegistryRoot::Hkcr32
        | RegistryRoot::Hkcu32
        | RegistryRoot::Hklm32
        | RegistryRoot::Hka32
        | RegistryRoot::Hku32
        | RegistryRoot::Hkcc32 => Ok("always32"),
        RegistryRoot::Hkcr64
        | RegistryRoot::Hkcu64
        | RegistryRoot::Hklm64
        | RegistryRoot::Hka64
        | RegistryRoot::Hku64
        | RegistryRoot::Hkcc64 => {
            if matches!(arch, Arch::X86_64 | Arch::Aarch64) {
                Ok("always64")
            } else {
                bail!("64-bit registry roots require a 64-bit WiX package architecture")
            }
        }
        _ => Ok(bitness_attr(arch)),
    }
}

fn wix_root(root: RegistryRoot) -> &'static str {
    match root {
        RegistryRoot::Hkcr | RegistryRoot::Hkcr32 | RegistryRoot::Hkcr64 => "HKCR",
        RegistryRoot::Hkcu | RegistryRoot::Hkcu32 | RegistryRoot::Hkcu64 => "HKCU",
        RegistryRoot::Hklm | RegistryRoot::Hklm32 | RegistryRoot::Hklm64 => "HKLM",
        RegistryRoot::Hka | RegistryRoot::Hka32 | RegistryRoot::Hka64 => "HKMU",
        RegistryRoot::Hku | RegistryRoot::Hku32 | RegistryRoot::Hku64 => "HKU",
        RegistryRoot::Hkcc | RegistryRoot::Hkcc32 | RegistryRoot::Hkcc64 => "HKCC",
    }
}

fn registry_uninstall_removes(entry: &RegistryValue) -> bool {
    entry.flags.iter().any(|flag| {
        matches!(
            flag,
            RegistryFlag::UninsDeleteValue | RegistryFlag::UninsDeleteKey
        )
    })
}

fn directory_tree(
    arch: Arch,
    app_name: &str,
    scope: crate::windows::config::InstallScope,
    files: &[windows_install::ResolvedInstallFile],
) -> Result<String> {
    let mut by_root: BTreeMap<InstallRoot, BTreeSet<PathBuf>> =
        BTreeMap::from([(InstallRoot::App, BTreeSet::from([PathBuf::new()]))]);
    for entry in files {
        let file = &entry.common;
        let dirs = by_root
            .entry(entry.root)
            .or_insert_with(|| BTreeSet::from([PathBuf::new()]));
        let destinations: Vec<PathBuf> = match file.kind {
            InstallSourceKind::File => vec![windows_install::normalize_destination(
                &file.destination,
                &file.id,
            )?],
            InstallSourceKind::Dir => {
                let base = windows_install::normalize_destination(&file.destination, &file.id)?;
                let mut collected = Vec::new();
                collect_dir_files(&file.source, &mut collected)?;
                let mut out = Vec::new();
                for src in collected {
                    let rel = src.strip_prefix(&file.source).with_context(|| {
                        format!("cannot stage directory {}", file.source.display())
                    })?;
                    out.push(base.join(rel));
                }
                out
            }
        };
        for dest in destinations {
            let mut cur = PathBuf::new();
            if let Some(parent) = dest.parent() {
                for comp in parent.components() {
                    if let Component::Normal(p) = comp {
                        cur.push(p);
                        dirs.insert(cur.clone());
                    }
                }
            }
        }
    }

    let mut xml = WxsWriter::new();
    for (root, dirs) in &by_root {
        let node = tree_node(dirs);
        match root {
            InstallRoot::App => {
                xml.start(
                    4,
                    "StandardDirectory",
                    &[("Id", install_scope_id(scope, arch))],
                )?;
                xml.start(
                    6,
                    "Directory",
                    &[("Id", "APPLICATIONFOLDER"), ("Name", app_name)],
                )?;
                render_tree(*root, &node, Path::new(""), &mut xml)?;
                xml.end(6, "Directory")?;
                xml.end(4, "StandardDirectory")?;
                xml.raw("\n");
            }
            InstallRoot::UserProfile => {
                xml.start(
                    4,
                    "Directory",
                    &[("Id", "TARGETDIR"), ("Name", "SourceDir")],
                )?;
                xml.start(6, "Directory", &[("Id", "BREADBOX_USERPROFILE")])?;
                render_tree(*root, &node, Path::new(""), &mut xml)?;
                xml.end(6, "Directory")?;
                xml.end(4, "Directory")?;
                xml.raw("\n");
            }
            _ => {
                xml.start(4, "StandardDirectory", &[("Id", root_directory_id(*root))])?;
                render_tree(*root, &node, Path::new(""), &mut xml)?;
                xml.end(4, "StandardDirectory")?;
                xml.raw("\n");
            }
        }
    }
    if by_root.contains_key(&InstallRoot::UserProfile) {
        xml.empty(
            4,
            "SetProperty",
            &[
                ("Id", "BREADBOX_USERPROFILE"),
                ("Value", "[%USERPROFILE]"),
                ("Before", "CostFinalize"),
                ("Sequence", "both"),
                ("Condition", "NOT BREADBOX_USERPROFILE AND %USERPROFILE"),
            ],
        );
        xml.raw("\n");
    }
    Ok(xml.finish())
}

#[derive(Default)]
struct TreeNode {
    children: BTreeMap<String, TreeNode>,
}

fn tree_node(dirs: &BTreeSet<PathBuf>) -> TreeNode {
    let mut root = TreeNode::default();
    for dir in dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let mut node = &mut root;
        for comp in dir.components() {
            if let Component::Normal(p) = comp {
                let name = p.to_string_lossy().to_string();
                node = node.children.entry(name).or_default();
            }
        }
    }
    root
}

fn render_tree(root: InstallRoot, node: &TreeNode, path: &Path, xml: &mut WxsWriter) -> Result<()> {
    for (name, child) in &node.children {
        let child_path = path.join(name);
        let id = dir_id(root, &child_path);
        xml.start(8, "Directory", &[("Id", &id), ("Name", name)])?;
        render_tree(root, child, &child_path, xml)?;
        xml.end(8, "Directory")?;
    }
    Ok(())
}

fn root_directory_id(root: InstallRoot) -> &'static str {
    match root {
        InstallRoot::App => "APPLICATIONFOLDER",
        InstallRoot::UserDocuments => "PersonalFolder",
        InstallRoot::UserProfile => "BREADBOX_USERPROFILE",
        InstallRoot::LocalAppData => "LocalAppDataFolder",
        InstallRoot::AppData => "AppDataFolder",
        InstallRoot::ProgramFiles => "ProgramFiles6432Folder",
        InstallRoot::CommonFiles => "CommonFiles6432Folder",
        InstallRoot::ProgramData => "CommonAppDataFolder",
    }
}

fn dir_id(root: InstallRoot, path: &Path) -> String {
    if path.as_os_str().is_empty() {
        return root_directory_id(root).to_string();
    }
    let mut id = String::from("Dir_");
    for ch in path.to_string_lossy().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            id.push(ch);
        } else {
            id.push('_');
        }
    }
    let key = format!("{:?}:{}", root, path.to_string_lossy().to_lowercase());
    let hash = format!("{:016x}", stable_hash(&key));
    if id.len() > 39 {
        id.truncate(39);
    }
    id.push('_');
    id.push_str(&hash);
    id
}

fn component_condition(
    condition: InstallFileCondition,
    scope: crate::windows::config::InstallScope,
) -> Option<&'static str> {
    if scope != crate::windows::config::InstallScope::Choose {
        return None;
    }
    match condition {
        InstallFileCondition::Any => None,
        InstallFileCondition::User => Some("NOT ALLUSERS = \"1\""),
        InstallFileCondition::Admin => Some("ALLUSERS = \"1\""),
    }
}

fn file_components_xml(
    arch: Arch,
    app_id: &str,
    files: &[windows_install::ResolvedInstallFile],
    features: &BTreeMap<String, WindowsFeature>,
    scope: InstallScope,
) -> Result<String> {
    let mut groups: BTreeMap<String, Vec<&windows_install::ResolvedInstallFile>> = BTreeMap::new();
    for file in files {
        let key = canonical_feature(file.feature.as_deref(), features)
            .unwrap_or("__main__")
            .to_string();
        groups.entry(key).or_default().push(file);
    }

    let mut xml = WxsWriter::new();
    for (group, entries) in &groups {
        let group_id = if group == "__main__" {
            "InstallFiles".to_string()
        } else {
            feature_file_group_id(group)
        };

        xml.start(4, "ComponentGroup", &[("Id", &group_id)])?;
        for entry in entries {
            let file = &entry.common;
            let root = entry.root;
            let dest = windows_install::normalize_destination(&file.destination, &file.id)?;
            match file.kind {
                InstallSourceKind::File => {
                    let dir = dest.parent().unwrap_or_else(|| Path::new(""));
                    let dir_ref = dir_id(root, dir);
                    let file_name = dest.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                        anyhow!("install file '{}' has invalid filename", file.id)
                    })?;
                    let key = component_resource_key(root, &dest);
                    write_file_component(
                        &mut xml,
                        arch,
                        app_id,
                        root,
                        &key,
                        &dir_ref,
                        &file.source.display().to_string(),
                        file_name,
                        entry.condition,
                        scope,
                    )?;
                }
                InstallSourceKind::Dir => {
                    let base_dest = dest;
                    let mut collected = Vec::new();
                    collect_dir_files(&file.source, &mut collected)?;
                    collected.sort();
                    for src in &collected {
                        let rel = src.strip_prefix(&file.source).with_context(|| {
                            format!("cannot stage directory {}", file.source.display())
                        })?;
                        let final_dest = base_dest.join(rel);
                        let dir = final_dest.parent().unwrap_or_else(|| Path::new(""));
                        let dir_ref = dir_id(root, dir);
                        let file_name = final_dest
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or_else(|| {
                                anyhow!("install file '{}' has invalid filename", file.id)
                            })?;
                        let key = component_resource_key(root, &final_dest);
                        write_file_component(
                            &mut xml,
                            arch,
                            app_id,
                            root,
                            &key,
                            &dir_ref,
                            &src.display().to_string(),
                            file_name,
                            entry.condition,
                            scope,
                        )?;
                    }
                }
            }
        }
        xml.end(4, "ComponentGroup")?;
        xml.raw("\n");
    }
    Ok(xml.finish())
}

#[allow(clippy::too_many_arguments)]
fn write_file_component(
    xml: &mut WxsWriter,
    arch: Arch,
    app_id: &str,
    root: InstallRoot,
    key: &str,
    dir_ref: &str,
    source: &str,
    file_name: &str,
    condition: InstallFileCondition,
    scope: InstallScope,
) -> Result<()> {
    let comp_id = stable_component_id("Cmp", key);
    let file_id = stable_component_id("Fil", key);
    let guid = component_guid(app_id, root, key, scope);
    let mut attrs = vec![
        ("Id", comp_id.as_str()),
        ("Directory", dir_ref),
        ("Guid", guid.as_str()),
        ("Bitness", bitness_attr(arch)),
    ];
    if let Some(condition) = component_condition(condition, scope) {
        attrs.push(("Condition", condition));
    }
    xml.start(6, "Component", &attrs)?;
    write_user_profile_keypath(xml, root, app_id, key, scope);
    let mut file_attrs = vec![
        ("Id", file_id.as_str()),
        ("Source", source),
        ("Name", file_name),
    ];
    if !is_user_profile_component(root, scope) {
        file_attrs.push(("KeyPath", "yes"));
    }
    xml.empty(8, "File", &file_attrs);
    xml.end(6, "Component")?;
    Ok(())
}

fn component_resource_key(root: InstallRoot, dest: &Path) -> String {
    let normalized = dest.to_string_lossy().replace('\\', "/");
    format!("{}:{}", root.as_str(), normalized)
}

fn stable_component_id(prefix: &str, key: &str) -> String {
    format!("{prefix}_{:016x}", stable_hash(key))
}

fn is_user_profile_component(root: InstallRoot, scope: InstallScope) -> bool {
    root.is_user_scope() || scope == InstallScope::User
}

fn write_user_profile_keypath(
    xml: &mut WxsWriter,
    root: InstallRoot,
    app_id: &str,
    key: &str,
    scope: InstallScope,
) {
    if !is_user_profile_component(root, scope) {
        return;
    }
    let name = stable_component_id("Value", key);
    let key_path = format!("Software\\Breadbox\\UserInstall\\{app_id}");
    xml.empty(
        8,
        "RegistryValue",
        &[
            ("Root", "HKCU"),
            ("Key", &key_path),
            ("Name", &name),
            ("Value", "1"),
            ("Type", "integer"),
            ("KeyPath", "yes"),
        ],
    );
}

fn component_guid(app_id: &str, root: InstallRoot, key: &str, scope: InstallScope) -> String {
    if is_user_profile_component(root, scope) {
        stable_guid(app_id, key)
    } else {
        "*".to_string()
    }
}

fn stable_guid(seed: &str, value: &str) -> String {
    let a = stable_hash(&format!("{seed}:{value}:a"));
    let b = stable_hash(&format!("{seed}:{value}:b"));
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn user_profile_cleanup_xml(
    arch: Arch,
    app_id: &str,
    files: &[windows_install::ResolvedInstallFile],
    features: &BTreeMap<String, WindowsFeature>,
    scope: InstallScope,
) -> Result<BTreeMap<Option<String>, String>> {
    let mut dirs: BTreeSet<(Option<String>, InstallRoot, PathBuf)> = BTreeSet::new();
    for entry in files {
        if !is_user_profile_component(entry.root, scope) {
            continue;
        }
        let feature = canonical_feature(entry.feature.as_deref(), features).map(str::to_owned);
        let dest =
            windows_install::normalize_destination(&entry.common.destination, &entry.common.id)?;
        if scope == InstallScope::User && entry.root == InstallRoot::App {
            dirs.insert((feature.clone(), entry.root, PathBuf::new()));
        }
        let mut cur = PathBuf::new();
        if let Some(parent) = dest.parent() {
            for comp in parent.components() {
                if let Component::Normal(p) = comp {
                    cur.push(p);
                    dirs.insert((feature.clone(), entry.root, cur.clone()));
                }
            }
        }
    }
    let mut by_feature: BTreeMap<Option<String>, Vec<(InstallRoot, PathBuf)>> = BTreeMap::new();
    for (feature, root, path) in dirs {
        by_feature.entry(feature).or_default().push((root, path));
    }
    let condition = component_condition(InstallFileCondition::User, scope);

    let mut out = BTreeMap::new();
    for (feature, mut paths) in by_feature {
        paths.sort_by_key(|(_, path)| std::cmp::Reverse(path.components().count()));
        let group_id = match &feature {
            Some(feature_id) => feature_cleanup_group_id(feature_id),
            None => "RemoveUserFolders".to_string(),
        };
        let mut xml = WxsWriter::new();
        xml.start(4, "ComponentGroup", &[("Id", &group_id)])?;
        for (root, path) in paths {
            let dir_ref = dir_id(root, &path);
            let key = format!(
                "cleanup:{}:{}",
                feature.as_deref().unwrap_or("__main__"),
                component_resource_key(root, &path)
            );
            let comp_id = stable_component_id("RmfCmp", &key);
            let guid = component_guid(app_id, root, &key, scope);
            let rmf_id = stable_component_id("Rmf", &key);
            let mut attrs = vec![
                ("Id", comp_id.as_str()),
                ("Directory", dir_ref.as_str()),
                ("Guid", guid.as_str()),
                ("Bitness", bitness_attr(arch)),
            ];
            if let Some(condition) = condition {
                attrs.push(("Condition", condition));
            }
            xml.start(6, "Component", &attrs)?;
            write_user_profile_keypath(&mut xml, root, app_id, &key, scope);
            xml.empty(8, "RemoveFolder", &[("Id", &rmf_id), ("On", "uninstall")]);
            xml.end(6, "Component")?;
        }
        xml.end(4, "ComponentGroup")?;
        xml.raw("\n");
        out.insert(feature, xml.finish());
    }
    Ok(out)
}

fn collect_dir_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in
        fs::read_dir(dir).with_context(|| format!("cannot read directory: {}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            bail!(
                "install directory contains symlink which is not supported for wix: {}",
                path.display()
            );
        }
        if meta.is_dir() {
            collect_dir_files(&path, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}
fn environment_components_xml(
    arch: Arch,
    app_id: &str,
    entries: &[windows_environment::ResolvedEnvironmentEntry],
    features: &BTreeMap<String, WindowsFeature>,
    scope: InstallScope,
) -> Result<BTreeMap<Option<String>, String>> {
    let mut by_feature: BTreeMap<
        Option<String>,
        Vec<&windows_environment::ResolvedEnvironmentEntry>,
    > = BTreeMap::new();
    for entry in entries {
        let feature = canonical_feature(entry.feature.as_deref(), features).map(str::to_owned);
        by_feature.entry(feature).or_default().push(entry);
    }

    let mut out = BTreeMap::new();
    for (feature, items) in by_feature {
        let group_id = match &feature {
            Some(feature_id) => feature_environment_group_id(feature_id),
            None => "EnvironmentEntries".to_string(),
        };
        let mut xml = WxsWriter::new();
        xml.start(4, "ComponentGroup", &[("Id", &group_id)])?;
        for entry in items {
            let key = format!(
                "env:{}:{}:{}:{}:{}",
                entry.id,
                entry.scope.as_str(),
                feature.as_deref().unwrap_or("__main__"),
                entry.name.to_uppercase(),
                entry.value
            );
            let comp_id = stable_component_id("EnvCmp", &key);
            let env_id = stable_component_id("Env", &key);
            let value_id = stable_component_id("EnvVal", &key);
            let guid = match entry.scope {
                EnvironmentScope::User => stable_guid(app_id, &key),
                EnvironmentScope::Machine => "*".to_string(),
            };
            let (keypath_root, keypath_key, system) = match entry.scope {
                EnvironmentScope::User => (
                    "HKCU",
                    format!("Software\\Breadbox\\UserInstall\\{app_id}"),
                    "no",
                ),
                EnvironmentScope::Machine => (
                    if scope == InstallScope::Choose {
                        "HKMU"
                    } else {
                        "HKLM"
                    },
                    format!("Software\\Breadbox\\MachineInstall\\{app_id}"),
                    "yes",
                ),
            };
            let part = if entry.is_path() {
                entry.part.as_str()
            } else {
                "all"
            };
            let mut attrs = vec![
                ("Id", comp_id.as_str()),
                ("Directory", "APPLICATIONFOLDER"),
                ("Guid", guid.as_str()),
                ("Bitness", bitness_attr(arch)),
            ];
            if let Some(condition) = component_condition(entry.condition, scope) {
                attrs.push(("Condition", condition));
            }
            xml.start(6, "Component", &attrs)?;
            xml.empty(
                8,
                "RegistryValue",
                &[
                    ("Root", keypath_root),
                    ("Key", &keypath_key),
                    ("Name", &value_id),
                    ("Value", "1"),
                    ("Type", "integer"),
                    ("KeyPath", "yes"),
                ],
            );
            let env_value = windows_environment::wix_value(&entry.value);
            xml.empty(
                8,
                "Environment",
                &[
                    ("Id", &env_id),
                    ("Name", &entry.name),
                    ("Value", &env_value),
                    ("Part", part),
                    ("Action", "set"),
                    ("Permanent", "no"),
                    ("System", system),
                ],
            );
            xml.end(6, "Component")?;
        }
        xml.end(4, "ComponentGroup")?;
        xml.raw("\n");
        out.insert(feature, xml.finish());
    }
    Ok(out)
}

fn registry_components_xml(
    arch: Arch,
    registry: &[RegistryValue],
    features: &BTreeMap<String, WindowsFeature>,
) -> Result<String> {
    if registry.is_empty() {
        return Ok(String::new());
    }
    let mut groups: BTreeMap<String, Vec<(usize, &RegistryValue)>> = BTreeMap::new();
    for (index, entry) in registry.iter().enumerate() {
        let key = canonical_feature(entry.feature(), features)
            .unwrap_or("__main__")
            .to_string();
        groups.entry(key).or_default().push((index, entry));
    }

    let mut xml = WxsWriter::new();
    for (group, entries) in &groups {
        let group_id = if group == "__main__" {
            "RegistryEntries".to_string()
        } else {
            feature_registry_group_id(group)
        };

        xml.start(4, "ComponentGroup", &[("Id", &group_id)])?;
        for (index, entry) in entries {
            let comp_id = format!("Reg_{index}");
            let bitness = registry_bitness_attr(arch, entry.root)?;
            let mut attrs = vec![
                ("Id", comp_id.as_str()),
                ("Directory", "APPLICATIONFOLDER"),
                ("Guid", "*"),
                ("Bitness", bitness),
            ];
            if !registry_uninstall_removes(entry) {
                attrs.push(("Permanent", "yes"));
            }
            xml.start(6, "Component", &attrs)?;
            write_registry_value_xml(&mut xml, entry, true)?;
            xml.end(6, "Component")?;
        }
        xml.end(4, "ComponentGroup")?;
        xml.raw("\n");
    }
    Ok(xml.finish())
}

fn write_registry_value_xml(
    xml: &mut WxsWriter,
    entry: &RegistryValue,
    key_path: bool,
) -> Result<()> {
    validate_registry_flags("registry value", entry)?;
    let root = wix_root(entry.root);
    let key = entry.subkey.as_str();
    let (ty, value) = wix_registry_value(entry)?;
    let has_delete_key = entry
        .flags
        .iter()
        .any(|f| matches!(f, RegistryFlag::DeleteKey));
    let has_delete_value = entry
        .flags
        .iter()
        .any(|f| matches!(f, RegistryFlag::DeleteValue));
    let has_unins_delete_key = entry
        .flags
        .iter()
        .any(|f| matches!(f, RegistryFlag::UninsDeleteKey));

    if has_delete_key {
        xml.empty(
            8,
            "RemoveRegistryKey",
            &[("Root", root), ("Key", key), ("Action", "removeOnInstall")],
        );
    }
    if has_unins_delete_key {
        xml.empty(
            8,
            "RemoveRegistryKey",
            &[
                ("Root", root),
                ("Key", key),
                ("Action", "removeOnUninstall"),
            ],
        );
    }
    if has_delete_value {
        let mut attrs = vec![("Root", root), ("Key", key)];
        if let Some(name) = &entry.name {
            attrs.push(("Name", name));
        }
        xml.empty(8, "RemoveRegistryValue", &attrs);
    }

    let mut attrs = vec![("Root", root), ("Key", key)];
    if let Some(name) = &entry.name {
        attrs.push(("Name", name));
    }
    attrs.push(("Type", ty));
    attrs.push(("Value", &value));
    if key_path {
        attrs.push(("KeyPath", "yes"));
    }
    xml.empty(8, "RegistryValue", &attrs);
    Ok(())
}

fn wix_registry_value(entry: &RegistryValue) -> Result<(&'static str, String)> {
    Ok(match &entry.value {
        RegistryValueData::Text(text) => match entry.kind {
            RegistryValueKind::String => ("string", escape_msi_formatted(text)),
            RegistryValueKind::ExpandString => ("expandable", escape_msi_formatted(text)),
            RegistryValueKind::Dword => ("integer", parse_integer(text)?.to_string()),
            RegistryValueKind::Binary => ("binary", parse_binary_bytes(text)?.join("")),
            RegistryValueKind::Qword | RegistryValueKind::None => {
                bail!(
                    "registry value kind {:?} is not supported by wix",
                    entry.kind
                )
            }
        },
        RegistryValueData::InstalledPath(value) => {
            if matches!(
                entry.kind,
                RegistryValueKind::Qword | RegistryValueKind::None
            ) {
                bail!(
                    "registry value kind {:?} is not supported by wix",
                    entry.kind
                );
            }
            let rendered = installed_path_wix(value.base, &value.path, value.args.as_deref());
            let ty = match entry.kind {
                RegistryValueKind::ExpandString => "expandable",
                _ => "string",
            };
            (ty, rendered)
        }
    })
}

fn installed_path_wix(base: InstallBase, path: &str, args: Option<&str>) -> String {
    let base = match base {
        InstallBase::App => "[APPLICATIONFOLDER]",
        InstallBase::UserAppData => "[AppDataFolder]",
        InstallBase::CommonAppData => "[CommonAppDataFolder]",
    };
    let path = escape_msi_formatted(&path.replace('/', "\\"));
    match args.filter(|args| !args.is_empty()) {
        Some(args) => format!("\"{}{}\" {}", base, path, escape_msi_formatted(args)),
        None => format!("{}{}", base, path),
    }
}

fn escape_msi_formatted(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '[' => escaped.push_str("[\\[]"),
            ']' => escaped.push_str("[\\]]"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn stable_hash(value: &str) -> u64 {
    // simple deterministic hash
    let mut h: u64 = 1469598103934665603;
    for b in value.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(1099511628211);
    }
    h
}

fn marker_search_xml(marker_subkey: &str) -> Result<String> {
    let mut xml = WxsWriter::new();
    xml.start(4, "Property", &[("Id", "OTHER_INSTALL_FORMAT")])?;
    for (id, root) in [
        ("FindOtherFormatHklm", "HKLM"),
        ("FindOtherFormatHkcu", "HKCU"),
    ] {
        xml.empty(
            6,
            "RegistrySearch",
            &[
                ("Id", id),
                ("Root", root),
                ("Key", marker_subkey),
                ("Name", "InstallFormat"),
                ("Type", "raw"),
            ],
        );
    }
    xml.end(4, "Property")?;
    Ok(xml.finish())
}

fn runtime_checks_xml(arch: Arch, checks: &[RuntimeCheck]) -> Result<String> {
    let mut xml = WxsWriter::new();
    for (index, check) in checks.iter().enumerate() {
        let mut conditions = Vec::new();
        for (probe_index, probe) in check.probes.iter().enumerate() {
            let property = format!("BREADBOX_RT_{index}_{probe_index}");
            let bitness = registry_bitness_attr(arch, probe.root)?;
            conditions.push(match &probe.reject {
                Some(reject) => format!("({property} AND {property} <> \"{reject}\")"),
                None => property.clone(),
            });
            xml.start(4, "Property", &[("Id", &property)])?;
            xml.empty(
                6,
                "RegistrySearch",
                &[
                    ("Id", &format!("Search{property}")),
                    ("Root", wix_root(probe.root)),
                    ("Key", &probe.subkey),
                    ("Name", &probe.name),
                    ("Type", "raw"),
                    ("Bitness", bitness),
                ],
            );
            xml.end(4, "Property")?;
        }
        let condition = format!("Installed OR {}", conditions.join(" OR "));
        let message = escape_msi_formatted(&check.message);
        xml.empty(
            4,
            "Launch",
            &[("Condition", &condition), ("Message", &message)],
        );
    }
    Ok(xml.finish())
}

fn shortcuts_xml(
    app_name: &str,
    publisher: &str,
    exe_name: &str,
    start_menu_shortcut: bool,
    desktop_shortcut: bool,
) -> Result<String> {
    let mut xml = WxsWriter::new();
    let target = format!("[APPLICATIONFOLDER]bin\\{exe_name}");
    let key = format!("Software\\{publisher}\\{app_name}");
    if start_menu_shortcut {
        xml.start(
            4,
            "Component",
            &[
                ("Id", "ApplicationShortcuts"),
                ("Directory", "ApplicationProgramsFolder"),
                ("Guid", "*"),
            ],
        )?;
        xml.empty(
            6,
            "Shortcut",
            &[
                ("Id", "StartMenuShortcut"),
                ("Name", app_name),
                ("Target", &target),
                ("WorkingDirectory", "APPLICATIONFOLDER"),
                ("Icon", "AppIcon.ico"),
                ("IconIndex", "0"),
                ("Advertise", "no"),
            ],
        );
        xml.empty(
            6,
            "RemoveFolder",
            &[
                ("Id", "CleanStartMenu"),
                ("Directory", "ApplicationProgramsFolder"),
                ("On", "uninstall"),
            ],
        );
        xml.empty(
            6,
            "RegistryValue",
            &[
                ("Root", "HKCU"),
                ("Key", &key),
                ("Name", "StartMenuShortcut"),
                ("Type", "integer"),
                ("Value", "1"),
                ("KeyPath", "yes"),
            ],
        );
        xml.end(4, "Component")?;
        xml.raw("\n");
    }

    if desktop_shortcut {
        xml.start(
            4,
            "Component",
            &[
                ("Id", "DesktopShortcut"),
                ("Directory", "DesktopFolder"),
                ("Guid", "*"),
            ],
        )?;
        xml.empty(
            6,
            "Shortcut",
            &[
                ("Id", "DesktopShortcutLink"),
                ("Name", app_name),
                ("Target", &target),
                ("WorkingDirectory", "APPLICATIONFOLDER"),
                ("Icon", "AppIcon.ico"),
                ("IconIndex", "0"),
                ("Advertise", "no"),
            ],
        );
        xml.empty(
            6,
            "RegistryValue",
            &[
                ("Root", "HKCU"),
                ("Key", &key),
                ("Name", "DesktopShortcut"),
                ("Type", "integer"),
                ("Value", "1"),
                ("KeyPath", "yes"),
            ],
        );
        xml.end(4, "Component")?;
        xml.raw("\n");
    }
    Ok(xml.finish())
}

struct WxsWriter(Writer<Vec<u8>>);

impl WxsWriter {
    fn new() -> Self {
        Self(Writer::new(Vec::new()))
    }

    fn declaration(&mut self) -> Result<()> {
        self.0
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
        self.newline();
        Ok(())
    }

    fn start_multiline(&mut self, indent: usize, name: &str, attrs: &[(&str, &str)]) {
        self.indent(indent);
        self.raw(&format!("<{name}\n"));
        for (key, value) in attrs {
            self.indent(indent + 2);
            self.raw(&format!("{key}=\"{}\"\n", xml_escape(*value)));
        }
        self.indent(indent);
        self.raw(">\n");
    }

    fn start(&mut self, indent: usize, name: &str, attrs: &[(&str, &str)]) -> Result<()> {
        self.indent(indent);
        self.0.write_event(Event::Start(Self::tag(name, attrs)))?;
        self.newline();
        Ok(())
    }

    fn empty(&mut self, indent: usize, name: &str, attrs: &[(&str, &str)]) {
        self.indent(indent);
        let tag = Self::tag(name, attrs);
        let out = self.0.get_mut();
        out.push(b'<');
        out.extend_from_slice(tag.as_ref().as_bytes());
        out.extend_from_slice(b" />\n");
    }

    fn end(&mut self, indent: usize, name: &str) -> Result<()> {
        self.indent(indent);
        self.0.write_event(Event::End(BytesEnd::new(name)))?;
        self.newline();
        Ok(())
    }

    fn raw(&mut self, text: &str) {
        self.0.get_mut().extend_from_slice(text.as_bytes());
    }

    fn tag<'a>(name: &'a str, attrs: &[(&str, &str)]) -> BytesStart<'a> {
        let mut tag = BytesStart::new(name);
        for (key, value) in attrs {
            tag.push_attribute((*key, *value));
        }
        tag
    }

    fn indent(&mut self, spaces: usize) {
        const INDENT: &str = "                                ";
        self.raw(&INDENT[..spaces.min(INDENT.len())]);
    }

    fn newline(&mut self) {
        self.0.get_mut().push(b'\n');
    }

    fn finish(self) -> String {
        String::from_utf8(self.0.into_inner()).expect("quick-xml writes valid UTF-8")
    }
}

fn resolve_optional_file(
    value: Option<&str>,
    key: &str,
    root: &Path,
    required_ext: Option<&str>,
) -> Result<Option<PathBuf>> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let path = crate::project::resolve_path(root, value);
    if !path.is_file() {
        bail!("{key} does not exist: {}", path.display());
    }
    if fs::metadata(&path)
        .with_context(|| format!("{key} cannot be read: {}", path.display()))?
        .len()
        == 0
    {
        return Ok(None);
    }
    if let Some(ext) = required_ext {
        let actual = path.extension().and_then(|v| v.to_str()).unwrap_or("");
        if !actual.eq_ignore_ascii_case(ext) {
            bail!("{key} must be a .{ext} file");
        }
    }
    Ok(Some(path))
}

fn canonical_feature<'a>(
    feature: Option<&str>,
    features: &'a BTreeMap<String, WindowsFeature>,
) -> Option<&'a str> {
    feature.and_then(|feature| windows_feature::canonical_feature_id(features, feature))
}

fn feature_element_id(feature_id: &str) -> String {
    feature_prefixed_id("Feat", feature_id)
}

fn feature_file_group_id(feature_id: &str) -> String {
    feature_prefixed_id("Files", feature_id)
}

fn feature_registry_group_id(feature_id: &str) -> String {
    feature_prefixed_id("Reg", feature_id)
}

fn feature_cleanup_group_id(feature_id: &str) -> String {
    feature_prefixed_id("Cleanup", feature_id)
}

fn feature_environment_group_id(feature_id: &str) -> String {
    feature_prefixed_id("Env", feature_id)
}

fn feature_prefixed_id(prefix: &str, feature_id: &str) -> String {
    let hash = format!("{:016x}", stable_hash(feature_id));
    let budget = 38_usize.saturating_sub(prefix.len() + 2 + hash.len());
    let sanitized: String = sanitize_id(feature_id).chars().take(budget).collect();
    format!("{prefix}_{sanitized}_{hash}")
}

fn sanitize_id(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("Feature");
    }
    if out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if out.len() > 32 {
        out.truncate(32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::CommonResolvedInstallFile;
    use crate::windows::registry::RegistryProbe;

    fn entry(
        root: InstallRoot,
        condition: InstallFileCondition,
        destination: &str,
    ) -> windows_install::ResolvedInstallFile {
        windows_install::ResolvedInstallFile {
            common: CommonResolvedInstallFile {
                id: "x".to_owned(),
                source: PathBuf::from("source.psm1"),
                destination: PathBuf::from(destination),
                kind: InstallSourceKind::File,
                force: false,
                formats: None,
            },
            feature: None,
            root,
            condition,
        }
    }

    #[test]
    fn roots_emit_distinct_directories() {
        let files = vec![
            entry(InstallRoot::App, InstallFileCondition::Any, "bin/app.exe"),
            entry(
                InstallRoot::UserDocuments,
                InstallFileCondition::User,
                "PowerShell/Modules/app/app.psm1",
            ),
            entry(
                InstallRoot::CommonFiles,
                InstallFileCondition::Admin,
                "app.psm1",
            ),
            entry(
                InstallRoot::UserProfile,
                InstallFileCondition::User,
                ".config/app.conf",
            ),
            entry(
                InstallRoot::LocalAppData,
                InstallFileCondition::User,
                "App/cache.dat",
            ),
            entry(
                InstallRoot::AppData,
                InstallFileCondition::User,
                "App/settings.dat",
            ),
            entry(
                InstallRoot::ProgramFiles,
                InstallFileCondition::Admin,
                "tool.exe",
            ),
            entry(
                InstallRoot::ProgramData,
                InstallFileCondition::Admin,
                "App/state.dat",
            ),
        ];
        let tree = directory_tree(Arch::X86_64, "App", InstallScope::Choose, &files).unwrap();
        assert!(tree.contains("<StandardDirectory Id=\"ProgramFiles64Folder\">"));
        assert!(tree.contains("<StandardDirectory Id=\"PersonalFolder\">"));
        assert!(tree.contains("<StandardDirectory Id=\"CommonFiles6432Folder\">"));
        assert!(tree.contains("<Directory Id=\"BREADBOX_USERPROFILE\">"));
        assert!(tree.contains("<StandardDirectory Id=\"LocalAppDataFolder\">"));
        assert!(tree.contains("<StandardDirectory Id=\"AppDataFolder\">"));
        assert!(tree.contains("<StandardDirectory Id=\"ProgramFiles6432Folder\">"));
        assert!(tree.contains("<StandardDirectory Id=\"CommonAppDataFolder\">"));
        assert!(tree.contains("SetProperty Id=\"BREADBOX_USERPROFILE\""));

        let path = Path::new("PowerShell/Modules/app");
        assert_ne!(
            dir_id(InstallRoot::App, path),
            dir_id(InstallRoot::UserDocuments, path)
        );
        assert_eq!(
            dir_id(InstallRoot::CommonFiles, Path::new("")),
            "CommonFiles6432Folder"
        );
        let components = file_components_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &files,
            &BTreeMap::new(),
            InstallScope::Choose,
        )
        .unwrap();
        assert!(components.contains("Directory=\"CommonFiles6432Folder\""));
        assert!(components.contains("Directory=\"ProgramFiles6432Folder\""));
    }

    #[test]
    fn conditions_follow_condition_and_scope() {
        let files = vec![
            entry(
                InstallRoot::UserDocuments,
                InstallFileCondition::User,
                "PowerShell/Modules/app/app.psm1",
            ),
            entry(
                InstallRoot::CommonFiles,
                InstallFileCondition::Admin,
                "WindowsPowerShell/Modules/app/app.psm1",
            ),
        ];
        let xml = file_components_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &files,
            &BTreeMap::new(),
            InstallScope::Choose,
        )
        .unwrap();
        assert!(xml.contains("Condition=\"NOT ALLUSERS = &quot;1&quot;\""));
        assert!(xml.contains("Condition=\"ALLUSERS = &quot;1&quot;\""));
        assert_eq!(xml.matches("Condition=").count(), 2);
        assert!(
            !file_components_xml(
                Arch::X86_64,
                "00000000-0000-0000-0000-000000000000",
                &files,
                &BTreeMap::new(),
                InstallScope::User
            )
            .unwrap()
            .contains("Condition=")
        );

        let ui = choose_scope_ui_xml(Arch::X86_64, InstallScope::Choose, true);
        assert_eq!(
            ui.matches("Custom Action=\"BreadboxSetUserInstallPerUser\" Before=\"CostFinalize\"")
                .count(),
            2
        );
        assert_eq!(
            ui.matches("Custom Action=\"BreadboxClearInstallPerUser\" Before=\"CostFinalize\"")
                .count(),
            2
        );
        assert!(ui.contains("Property=\"MSIINSTALLPERUSER\" Value=\"1\""));
        assert_eq!(
            ui.matches("Control=\"Next\" Property=\"MSIINSTALLPERUSER\"")
                .count(),
            2
        );
    }

    #[test]
    fn feature_ids_stay_within_msi_limit() {
        let id = "powershell_completion_with_a_very_long_name";
        for generated in [
            feature_element_id(id),
            feature_file_group_id(id),
            feature_registry_group_id(id),
            feature_cleanup_group_id(id),
        ] {
            assert!(generated.len() <= 38, "{generated} exceeds 38 chars");
        }
        assert!(feature_element_id("powershell_completion").starts_with("Feat_powershell_"));
    }

    #[test]
    fn user_profile_components_have_stable_guids() {
        let user = entry(
            InstallRoot::UserDocuments,
            InstallFileCondition::User,
            "PowerShell/Modules/app/app.psm1",
        );
        let machine = entry(
            InstallRoot::ProgramFiles,
            InstallFileCondition::Admin,
            "app.exe",
        );

        let first = file_components_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            std::slice::from_ref(&user),
            &BTreeMap::new(),
            InstallScope::Choose,
        )
        .unwrap();
        let second = file_components_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &[machine, user],
            &BTreeMap::new(),
            InstallScope::Choose,
        )
        .unwrap();

        let guid = stable_guid(
            "00000000-0000-0000-0000-000000000000",
            &component_resource_key(
                InstallRoot::UserDocuments,
                Path::new("PowerShell/Modules/app/app.psm1"),
            ),
        );
        assert!(first.contains(&format!("Guid=\"{guid}\"")));
        assert!(second.contains(&format!("Guid=\"{guid}\"")));
        assert_eq!(first.matches("Guid=\"*\"").count(), 0);
        assert_eq!(second.matches("Guid=\"*\"").count(), 1);
        assert!(first.contains(
            "RegistryValue Root=\"HKCU\" Key=\"Software\\Breadbox\\UserInstall\\00000000-0000-0000-0000-000000000000\""
        ));
        assert_eq!(first.matches("KeyPath=\"yes\"").count(), 1);

        let cleanup = user_profile_cleanup_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &[entry(
                InstallRoot::UserDocuments,
                InstallFileCondition::User,
                "PowerShell/Modules/app/app.psm1",
            )],
            &BTreeMap::new(),
            InstallScope::Choose,
        )
        .unwrap();
        let main = cleanup.get(&None).unwrap();
        assert!(main.contains("<ComponentGroup Id=\"RemoveUserFolders\">"));
        assert!(main.contains("RegistryValue Root=\"HKCU\""));
        assert!(!main.contains("Guid=\"*\""));
    }

    #[test]
    fn cleanup_follows_feature_selection() {
        let mut featured = entry(
            InstallRoot::UserDocuments,
            InstallFileCondition::User,
            "PowerShell/Modules/app/app.psm1",
        );
        featured.feature = Some("powershell_completion".to_string());
        let unfeatured = entry(
            InstallRoot::UserProfile,
            InstallFileCondition::User,
            ".config/app.conf",
        );
        let feature = WindowsFeature::new("PowerShell completions", None, true);
        let features = BTreeMap::from([("powershell_completion".to_string(), feature)]);

        let cleanup = user_profile_cleanup_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &[featured, unfeatured],
            &features,
            InstallScope::Choose,
        )
        .unwrap();
        assert_eq!(cleanup.len(), 2);
        let main = cleanup.get(&None).unwrap();
        let optional = cleanup
            .get(&Some("powershell_completion".to_string()))
            .unwrap();
        assert!(main.contains("<ComponentGroup Id=\"RemoveUserFolders\">"));
        assert!(!main.contains("PowerShell/Modules"));
        assert!(optional.contains(&format!(
            "<ComponentGroup Id=\"{}\">",
            feature_cleanup_group_id("powershell_completion")
        )));
        assert!(optional.contains("Condition=\"NOT ALLUSERS = &quot;1&quot;\""));
    }

    #[test]
    fn environment_components_follow_scope_and_feature() {
        let app_id = "00000000-0000-0000-0000-000000000000";
        let feature = WindowsFeature::new("Add to PATH", None, false);
        let features = BTreeMap::from([("add_to_path".to_string(), feature)]);
        let entries = [
            windows_environment::ResolvedEnvironmentEntry {
                id: "path".to_string(),
                name: "PATH".to_string(),
                value: "{app}\\bin".to_string(),
                scope: EnvironmentScope::User,
                feature: Some("add_to_path".to_string()),
                condition: InstallFileCondition::User,
                part: windows_environment::EnvironmentPart::First,
            },
            windows_environment::ResolvedEnvironmentEntry {
                id: "path".to_string(),
                name: "PATH".to_string(),
                value: "{app}\\bin".to_string(),
                scope: EnvironmentScope::Machine,
                feature: Some("add_to_path".to_string()),
                condition: InstallFileCondition::Admin,
                part: windows_environment::EnvironmentPart::First,
            },
            windows_environment::ResolvedEnvironmentEntry {
                id: "home".to_string(),
                name: "APP_HOME".to_string(),
                value: "{app}".to_string(),
                scope: EnvironmentScope::User,
                feature: Some("add_to_path".to_string()),
                condition: InstallFileCondition::User,
                part: windows_environment::EnvironmentPart::Last,
            },
        ];

        let choose = environment_components_xml(
            Arch::X86_64,
            app_id,
            &entries,
            &features,
            InstallScope::Choose,
        )
        .unwrap();
        let group = choose.get(&Some("add_to_path".to_string())).unwrap();
        assert!(group.contains(&format!(
            "<ComponentGroup Id=\"{}\">",
            feature_environment_group_id("add_to_path")
        )));
        assert!(group.contains("RegistryValue Root=\"HKCU\""));
        assert!(group.contains("RegistryValue Root=\"HKMU\""));
        assert!(group.contains("Name=\"PATH\" Value=\"[APPLICATIONFOLDER]\\bin\" Part=\"first\""));
        assert!(group.contains("Name=\"APP_HOME\" Value=\"[APPLICATIONFOLDER]\" Part=\"all\""));
        assert!(group.contains("System=\"no\""));
        assert!(group.contains("System=\"yes\""));
        assert_eq!(group.matches("Action=\"set\" Permanent=\"no\"").count(), 3);
        assert!(group.contains("Condition=\"NOT ALLUSERS = &quot;1&quot;\""));
        assert!(group.contains("Condition=\"ALLUSERS = &quot;1&quot;\""));
        assert!(feature_environment_group_id("add_to_path").len() <= 38);

        let machine = environment_components_xml(
            Arch::X86_64,
            app_id,
            &entries[1..],
            &features,
            InstallScope::Machine,
        )
        .unwrap();
        assert!(
            machine
                .get(&Some("add_to_path".to_string()))
                .unwrap()
                .contains("RegistryValue Root=\"HKLM\"")
        );
    }

    #[test]
    fn fixed_user_scope_cleans_app_folder() {
        let files = [entry(
            InstallRoot::App,
            InstallFileCondition::Any,
            "bin/app.exe",
        )];
        let cleanup = user_profile_cleanup_xml(
            Arch::X86_64,
            "00000000-0000-0000-0000-000000000000",
            &files,
            &BTreeMap::new(),
            InstallScope::User,
        )
        .unwrap();
        let main = cleanup.get(&None).unwrap();
        assert!(main.contains("Directory=\"APPLICATIONFOLDER\""));
        assert!(main.contains("RegistryValue Root=\"HKCU\""));
        assert!(!main.contains("Guid=\"*\""));
    }

    #[test]
    fn wix_root_and_bitness_map_registry_roots() {
        assert_eq!(wix_root(RegistryRoot::Hklm32), "HKLM");
        assert_eq!(wix_root(RegistryRoot::Hka), "HKMU");
        assert_eq!(
            registry_bitness_attr(Arch::X86_64, RegistryRoot::Hklm32).unwrap(),
            "always32"
        );
        assert_eq!(
            registry_bitness_attr(Arch::X86_64, RegistryRoot::Hklm).unwrap(),
            "always64"
        );
        assert_eq!(
            registry_bitness_attr(Arch::X86, RegistryRoot::Hkcu).unwrap(),
            "always32"
        );
        assert!(registry_bitness_attr(Arch::X86, RegistryRoot::Hklm64).is_err());
    }

    #[test]
    fn runtime_checks_xml_renders_webview2_searches_and_launch_conditions() {
        use crate::windows::registry::RegistryProbe;

        const SUBKEY: &str =
            r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        let checks = [RuntimeCheck {
            message: "Microsoft Edge WebView2 Runtime is required. Please install it first, then run this installer again.".to_string(),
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
        let xml = runtime_checks_xml(Arch::X86_64, &checks).unwrap();
        for (index, (root, bitness)) in [
            ("HKLM", "always64"),
            ("HKLM", "always32"),
            ("HKCU", "always64"),
        ]
        .iter()
        .enumerate()
        {
            assert!(xml.contains(&format!(
                "<Property Id=\"BREADBOX_RT_0_{index}\">\n      <RegistrySearch Id=\"SearchBREADBOX_RT_0_{index}\" Root=\"{root}\" Key=\"{SUBKEY}\" Name=\"pv\" Type=\"raw\" Bitness=\"{bitness}\" />"
            )));
        }
        assert!(xml.contains(
            "Condition=\"Installed OR (BREADBOX_RT_0_0 AND BREADBOX_RT_0_0 &lt;&gt; &quot;0.0.0.0&quot;) OR (BREADBOX_RT_0_1 AND BREADBOX_RT_0_1 &lt;&gt; &quot;0.0.0.0&quot;) OR (BREADBOX_RT_0_2 AND BREADBOX_RT_0_2 &lt;&gt; &quot;0.0.0.0&quot;)\""
        ));
        assert!(
            xml.contains(
                "Message=\"Microsoft Edge WebView2 Runtime is required. Please install it first, then run this installer again.\""
            )
        );
        assert!(runtime_checks_xml(Arch::X86_64, &[]).unwrap().is_empty());

        let x86 = runtime_checks_xml(Arch::X86, &checks).unwrap();
        assert!(x86.contains("Bitness=\"always32\""));
        assert!(!x86.contains("Bitness=\"always64\""));

        let bad = [RuntimeCheck {
            message: "Example".to_string(),
            probes: vec![RegistryProbe {
                root: RegistryRoot::Hklm64,
                subkey: "Software\\Example".to_string(),
                name: "pv".to_string(),
                reject: None,
            }],
        }];
        assert!(runtime_checks_xml(Arch::X86, &bad).is_err());
        assert!(runtime_checks_xml(Arch::X86_64, &bad).is_ok());

        let formatted = [RuntimeCheck {
            message: "Install [ProductName] from https://example.com/%20download".to_string(),
            probes: vec![RegistryProbe {
                root: RegistryRoot::Hklm,
                subkey: "Software\\Example".to_string(),
                name: "Version".to_string(),
                reject: Some("0.0.0.0".to_string()),
            }],
        }];
        let xml = runtime_checks_xml(Arch::X86_64, &formatted).unwrap();
        assert!(xml.contains(
            "Message=\"Install [\\[]ProductName[\\]] from https://example.com/%20download\""
        ));
    }

    #[test]
    fn msi_formatted_preserves_literal_percent() {
        assert_eq!(
            escape_msi_formatted("https://example.com/%20download [PROP]"),
            "https://example.com/%20download [\\[]PROP[\\]]"
        );
    }

    #[test]
    fn wxs_writer_produces_well_formed_escaped_xml() {
        let special = "A & B <C> \"D\" 'E'";
        let mut xml = WxsWriter::new();
        xml.declaration().unwrap();
        xml.start(
            0,
            "Wix",
            &[("xmlns", "http://wixtoolset.org/schemas/v4/wxs")],
        )
        .unwrap();
        xml.start_multiline(2, "Package", &[("Name", special)]);
        xml.empty(
            4,
            "Property",
            &[("Id", "P"), ("Value", special), ("Return", "\r")],
        );
        xml.end(2, "Package").unwrap();
        xml.end(0, "Wix").unwrap();
        let output = xml.finish();
        for entity in ["&amp;", "&lt;", "&gt;", "&quot;", "&apos;", "&#13;"] {
            assert!(output.contains(entity), "missing {entity} in {output}");
        }

        let mut reader = quick_xml::Reader::from_str(&output);
        let mut values = Vec::new();
        loop {
            match reader.read_event().unwrap() {
                Event::Start(tag) | Event::Empty(tag) => {
                    for attr in tag.attributes() {
                        let attr = attr.unwrap();
                        if matches!(attr.key.as_ref(), "Name" | "Value") {
                            values.push(
                                attr.normalized_value(quick_xml::XmlVersion::Explicit1_0)
                                    .unwrap()
                                    .into_owned(),
                            );
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        assert_eq!(values, vec![special, special]);
    }

    #[test]
    fn generated_xml_fragments_are_well_formed() {
        let special = r#"A & <B> "C" 'D'"#;
        let marker = marker_search_xml(special).unwrap();
        let checks = runtime_checks_xml(
            Arch::X86_64,
            &[RuntimeCheck {
                message: format!("Need {special}"),
                probes: vec![RegistryProbe {
                    root: RegistryRoot::Hklm64,
                    subkey: special.into(),
                    name: special.into(),
                    reject: None,
                }],
            }],
        )
        .unwrap();
        let shortcuts = shortcuts_xml(special, special, "app.exe", true, true).unwrap();
        let registry = registry_components_xml(
            Arch::X86_64,
            &[RegistryValue {
                root: RegistryRoot::Hklm64,
                subkey: special.into(),
                name: Some(special.into()),
                value: RegistryValueData::Text(special.into()),
                kind: RegistryValueKind::default(),
                flags: vec![
                    RegistryFlag::DeleteKey,
                    RegistryFlag::DeleteValue,
                    RegistryFlag::UninsDeleteKey,
                ],
                feature: None,
            }],
            &BTreeMap::new(),
        )
        .unwrap();

        for fragment in [marker, checks, shortcuts, registry] {
            let doc = format!("<root>\n{fragment}</root>\n");
            let mut reader = quick_xml::Reader::from_str(&doc);
            let mut count = 0;
            loop {
                match reader.read_event().unwrap() {
                    Event::Eof => break,
                    Event::Start(_) | Event::Empty(_) => count += 1,
                    _ => {}
                }
            }
            assert!(count > 0);
        }
    }
}
