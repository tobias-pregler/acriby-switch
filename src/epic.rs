//! Epic Games Launcher: saving its remembered sign-in for an account, and putting one back.
//!
//! The launcher keeps a "Remember me" sign-in in its `GameUserSettings.ini` files and names the
//! signed-in account in HKCU\Software\Epic Games\Unreal Engine\Identifiers\AccountId. Saving an
//! account copies those files, encrypted for the signed-in Windows user (DPAPI), to
//! `%LOCALAPPDATA%\AcribySwitch\Epic\<account id>`. Switching closes the launcher, first refreshes
//! the copy of the account that was signed in (the launcher renews its sign-in now and then, and an
//! old copy would stop working), then puts the chosen account's files back and starts the launcher.
//!
//! No password is ever stored or typed.

use std::path::PathBuf;
use std::time::Duration;

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::creds::wipe;
use crate::procs::{self, Running};
use crate::{json, prefs, profile, riot};

/// The launcher's processes.
pub const LAUNCHER_EXES: &[&str] = &["EpicGamesLauncher.exe", "EpicWebHelper.exe"];
/// Files that hold the launcher's remembered sign-in, relative to its data folder. Not every
/// launcher version writes both; whichever exist are saved.
pub const LOGIN_FILES: &[&str] =
    &[r"Saved\Config\Windows\GameUserSettings.ini", r"Saved\Config\WindowsEditor\GameUserSettings.ini"];
/// How long the launcher gets to close by itself before it is ended.
pub const CLOSE_GRACE: Duration = Duration::from_secs(5);

/// An id safe to use as a folder name: 1 to 64 ASCII letters, digits and `-`.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The id of the account the launcher last signed in to, if it says.
pub fn current_account_id() -> Option<String> {
    prefs::get_string_at(&profile::epic_identifiers_key(), "AccountId").filter(|id| valid_id(id))
}

/// A `key=value` in `[section]` of an ini file.
pub fn ini_value<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.eq_ignore_ascii_case(section);
        } else if inside {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim());
                }
            }
        }
    }
    None
}

/// The ini holds a remembered sign-in.
pub fn has_remembered_sign_in(text: &str) -> bool {
    ini_value(text, "RememberMe", "Data").is_some_and(|d| !d.is_empty())
}

fn login_files() -> Vec<PathBuf> {
    let Some(base) = profile::epic_appdata() else { return Vec::new() };
    LOGIN_FILES.iter().map(|f| base.join(f)).collect()
}

/// The launcher has a remembered sign-in now.
pub fn signed_in() -> bool {
    login_files().iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| has_remembered_sign_in(&t)))
}

fn snapshot_dir(id: &str) -> Option<PathBuf> {
    valid_id(id).then_some(())?;
    profile::data_dir().map(|d| d.join("Epic").join(id))
}

/// A saved copy exists for this account.
pub fn has_snapshot(id: &str) -> bool {
    snapshot_dir(id).is_some_and(|d| (0..LOGIN_FILES.len()).any(|i| d.join(format!("{i}.bin")).is_file()))
}

/// Encrypts `data` for the signed-in Windows user.
fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, w!("Acriby Switch Epic sign-in"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|e| format!("Windows couldn't encrypt the Epic sign-in ({}).", e.code()))?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// Decrypts what `protect` wrote.
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|_| "The saved Epic sign-in couldn't be read. Save this account again.".to_string())?;
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = buf.to_vec();
        wipe(buf);
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// Saves the launcher's current sign-in files as account `id`'s copy, replacing any older copy.
pub fn capture(id: &str) -> Result<(), String> {
    let dir = snapshot_dir(id).ok_or("There's nowhere to keep the Epic sign-in.")?;
    let mut saved = Vec::new();
    for (i, f) in login_files().iter().enumerate() {
        if let Ok(mut bytes) = std::fs::read(f) {
            saved.push((i, protect(&bytes)?));
            wipe(&mut bytes);
        }
    }
    if saved.is_empty() {
        return Err("The Epic Games Launcher has no saved sign-in to copy.".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't save the Epic sign-in ({e})."))?;
    for i in 0..LOGIN_FILES.len() {
        let _ = std::fs::remove_file(dir.join(format!("{i}.bin")));
    }
    for (i, data) in saved {
        std::fs::write(dir.join(format!("{i}.bin")), data).map_err(|e| format!("Couldn't save the Epic sign-in ({e})."))?;
    }
    Ok(())
}

/// Puts account `id`'s saved files back in the launcher's folder and names it in the registry.
/// Run only while the launcher is closed.
pub fn restore(id: &str) -> Result<(), String> {
    let dir = snapshot_dir(id).ok_or("There's no saved Epic sign-in for this account.")?;
    let files = login_files();
    let mut any = false;
    for (i, target) in files.iter().enumerate() {
        let Ok(data) = std::fs::read(dir.join(format!("{i}.bin"))) else { continue };
        let mut plain = unprotect(&data)?;
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let r = std::fs::write(target, &plain);
        wipe(&mut plain);
        r.map_err(|e| format!("Couldn't put the Epic sign-in back ({e})."))?;
        any = true;
    }
    if !any {
        return Err("There's no saved Epic sign-in for this account. Save it again.".into());
    }
    // Ids the app made up itself (when the launcher named none) aren't Epic's.
    if !id.starts_with("local-") {
        prefs::set_string_at(&profile::epic_identifiers_key(), "AccountId", id);
    }
    Ok(())
}

/// Removes account `id`'s saved copy.
pub fn forget(id: &str) {
    if let Some(dir) = snapshot_dir(id) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// An id for an account whose sign-in is being saved: the launcher's own, or one made up when the
/// launcher names none.
pub fn new_account_id() -> String {
    current_account_id().unwrap_or_else(|| {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        format!("local-{}", t.as_millis())
    })
}

/// Installed Epic games and their folders, from the launcher's install records.
pub fn installed_games() -> Vec<riot::Game> {
    let Some(dir) = profile::epic_manifests() else { return Vec::new() };
    let Ok(items) = std::fs::read_dir(dir) else { return Vec::new() };
    let protected = riot::protected_dirs();
    let mut games: Vec<riot::Game> = Vec::new();
    for item in items.flatten() {
        if !item.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".item") {
            continue;
        }
        let Some(doc) = std::fs::read_to_string(item.path()).ok().and_then(|t| json::parse(&t)) else { continue };
        let Some(loc) = doc.get("InstallLocation").and_then(json::Value::str) else { continue };
        let dir = PathBuf::from(loc.replace('/', "\\").trim_end_matches('\\'));
        let name = doc.get("DisplayName").and_then(json::Value::str).unwrap_or("an Epic game").to_string();
        if riot::is_game_folder(&dir, &protected) && !games.iter().any(|g| g.dir == dir) {
            games.push(riot::Game { name, dir });
        }
    }
    games
}

/// Epic games running now: processes inside an installed game's folder.
pub fn running_games() -> Vec<Running> {
    let games = installed_games();
    if games.is_empty() {
        return Vec::new();
    }
    let found = procs::scan(|_| true)
        .into_iter()
        .filter_map(|p| games.iter().find(|g| p.inside(&g.dir)).map(|g| (g.name.clone(), p)));
    procs::group(found)
}

/// The launcher's processes. A test profile never sees the real launcher.
fn launcher_processes() -> Vec<procs::Process> {
    if profile::name().is_some() {
        return Vec::new();
    }
    procs::scan(|n| LAUNCHER_EXES.iter().any(|x| x.eq_ignore_ascii_case(n)))
}

/// Closes the launcher. True when it is gone.
pub fn close_launcher() -> bool {
    procs::close(&launcher_processes(), CLOSE_GRACE)
}

/// Starts the launcher through its link handler, as Epic's own shortcuts do.
pub fn start_launcher() -> Result<(), String> {
    if profile::name().is_some() {
        return Ok(());
    }
    let r = unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from("com.epicgames.launcher://store"), None, None, SW_SHOWNORMAL)
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err("Couldn't start the Epic Games Launcher. Is it installed?".into())
    }
}

/// With games closed: closes the launcher, refreshes the outgoing account's copy (when it is one
/// of `saved`), puts `id`'s sign-in back and starts the launcher.
pub fn switch(id: &str, saved: &[String]) -> Result<(), String> {
    if !has_snapshot(id) {
        return Err("There's no saved Epic sign-in for this account. Edit it and save it again.".into());
    }
    if !close_launcher() {
        return Err("The Epic Games Launcher didn't close, so the account wasn't switched.".into());
    }
    if let Some(current) = current_account_id() {
        if current != id && saved.contains(&current) && signed_in() {
            // A failure here only means the outgoing account's copy is older; carry on.
            let _ = capture(&current);
        }
    }
    restore(id)?;
    start_launcher()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_remembered_sign_in_from_the_ini() {
        let ini = "[Offline]\nData=abc\n\n[RememberMe]\nEnable=True\nData=eyJ0b2tlbiI6IjEyMyJ9\n";
        assert_eq!(ini_value(ini, "rememberme", "data"), Some("eyJ0b2tlbiI6IjEyMyJ9"));
        assert!(has_remembered_sign_in(ini));
        assert!(!has_remembered_sign_in("[RememberMe]\nEnable=False\nData=\n"));
        assert!(!has_remembered_sign_in("[Other]\nData=x\n"));
    }

    #[test]
    fn ids_are_safe_folder_names() {
        assert!(valid_id("0123456789abcdef0123456789abcdef"));
        assert!(valid_id("local-1733500000000"));
        assert!(!valid_id(""));
        assert!(!valid_id(r"..\..\Windows"));
        assert!(!valid_id("a/b"));
    }

    #[test]
    fn encryption_round_trips_for_this_user() {
        let secret = b"[RememberMe]\nData=sample\n";
        let sealed = protect(secret).unwrap();
        assert_ne!(&sealed[..], &secret[..]);
        assert_eq!(unprotect(&sealed).unwrap(), secret);
    }
}
