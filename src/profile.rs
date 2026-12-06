//! Where this copy of the app keeps its data. Release builds always use the real places. Debug
//! builds started with `ACRIBY_PROFILE=<name>` (letters, digits and `-`) use their own
//! credential prefix, registry key, startup entry and single-instance name, and may read Riot's
//! records, the update feed and the install folder from test folders. The end-to-end tests run
//! that way, so they never see or change the user's accounts and settings.

use std::path::PathBuf;
use std::sync::OnceLock;

fn env_name() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let name = std::env::var("ACRIBY_PROFILE").ok()?;
    let plain = (1..=40).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then_some(name)
}

/// The test profile's name, or None for the real app.
pub fn name() -> Option<&'static str> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(env_name).as_deref()
}

/// A test folder given in `var`, only under a test profile.
fn test_dir(var: &str) -> Option<PathBuf> {
    name()?;
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Every saved account is a generic credential named `<prefix><nickname>`.
pub fn credential_prefix() -> String {
    match name() {
        Some(n) => format!("AcribySwitchTest-{n}:"),
        None => "AcribySwitch:".into(),
    }
}

/// The settings key under HKCU.
pub fn registry_key() -> String {
    match name() {
        Some(n) => format!(r"Software\AcribySwitchTest\{n}"),
        None => r"Software\AcribySwitch".into(),
    }
}

/// The key and value of the "Start with Windows" entry under HKCU. A test profile keeps its own
/// inside its settings key, so Windows never starts a test copy.
pub fn run_entry() -> (String, String) {
    match name() {
        Some(_) => (format!(r"{}\Run", registry_key()), "Acriby Switch".into()),
        None => (r"Software\Microsoft\Windows\CurrentVersion\Run".into(), "Acriby Switch".into()),
    }
}

/// The single-instance mutex.
pub fn instance_name() -> String {
    match name() {
        Some(n) => format!(r"Local\AcribySwitchTest-{n}"),
        None => r"Local\AcribySwitchTray".into(),
    }
}

/// Riot's records: `%ProgramData%\Riot Games`, or a test folder.
pub fn riot_data() -> PathBuf {
    test_dir("ACRIBY_RIOT_DATA").unwrap_or_else(|| {
        std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
            .join("Riot Games")
    })
}

/// Where the app installs itself: `%LOCALAPPDATA%\Programs\AcribySwitch`. A test profile has
/// only its own test folder, or none.
pub fn install_dir() -> Option<PathBuf> {
    if name().is_some() {
        return test_dir("ACRIBY_INSTALL_DIR");
    }
    std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Programs").join("AcribySwitch"))
}

/// A folder holding `latest.json` and the release files, read instead of GitHub (tests only).
pub fn update_feed() -> Option<PathBuf> {
    test_dir("ACRIBY_UPDATE_FEED")
}

/// An extra release key to trust, as base64 (tests only).
pub fn update_test_key() -> Option<String> {
    name()?;
    std::env::var("ACRIBY_UPDATE_KEY").ok()
}

/// The credential prefix for one launcher's accounts: the app's own prefix for Riot (as it always
/// was), `<prefix minus ':'>-Steam:` and `-Epic:` for the others. Windows matches `<prefix>*`
/// when listing, so the three sets never overlap.
pub fn credential_prefix_for(platform: crate::platform::Platform) -> String {
    let base = credential_prefix();
    match platform.tag() {
        "" => base,
        tag => format!("{}-{tag}:", base.trim_end_matches(':')),
    }
}

/// Where the app keeps data that isn't a password: `%LOCALAPPDATA%\AcribySwitch`. A test profile
/// has only its own test folder, or none.
pub fn data_dir() -> Option<PathBuf> {
    if name().is_some() {
        return test_dir("ACRIBY_DATA_DIR");
    }
    std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("AcribySwitch"))
}

/// Steam's settings key under HKCU (it names Steam's folder and the account it signs in to). A
/// test profile uses a key inside its own.
pub fn steam_key() -> String {
    match name() {
        Some(_) => format!(r"{}\Valve\Steam", registry_key()),
        None => r"Software\Valve\Steam".into(),
    }
}

/// Where the Epic Games Launcher records the signed-in account's id, under HKCU.
pub fn epic_identifiers_key() -> String {
    match name() {
        Some(_) => format!(r"{}\Epic Games\Unreal Engine\Identifiers", registry_key()),
        None => r"Software\Epic Games\Unreal Engine\Identifiers".into(),
    }
}

/// The Epic Games Launcher's own data: `%LOCALAPPDATA%\EpicGamesLauncher`. A test profile has
/// only its own test folder, or none.
pub fn epic_appdata() -> Option<PathBuf> {
    if name().is_some() {
        return test_dir("ACRIBY_EPIC_DATA");
    }
    std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("EpicGamesLauncher"))
}

/// The launcher's install records, one `.item` file per installed game:
/// `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`. A test profile has only its own.
pub fn epic_manifests() -> Option<PathBuf> {
    if name().is_some() {
        return test_dir("ACRIBY_EPIC_MANIFESTS");
    }
    let data = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    Some(data.join(r"Epic\EpicGamesLauncher\Data\Manifests"))
}
