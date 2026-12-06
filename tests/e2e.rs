//! End-to-end tests: the real app (debug build) driven the way a person or a screen reader would,
//! against a stand-in Riot Client.
//!
//! Each test runs the app on its own hidden desktop, so nothing appears on screen or takes focus,
//! under its own test profile: its own Credential Manager prefix, registry key, startup entry and
//! Riot records, so the user's accounts, settings and games are never seen or touched. A fake
//! taskbar on that desktop receives the tray icon. The panel is read and pressed through the
//! accessibility interface (MSAA) it gives screen readers; mouse and keys are posted to it.

#[path = "support/desktop.rs"]
mod desktop;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use acriby_switch::creds::{Secret, Store};
use acriby_switch::update::{self, Version};
use desktop::{Child, Desktop};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleChildren, AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::Controls::STATE_SYSTEM_UNAVAILABLE;
use windows::Win32::UI::WindowsAndMessaging::*;

const APP: &str = env!("CARGO_BIN_EXE_acriby-switch");
const FAKE: &str = env!("CARGO_BIN_EXE_fakeriot");
const WM_QUIT_APP: u32 = WM_APP + 7;
const STATE_SELECTED: i32 = 0x2;
const STATE_CHECKED: i32 = 0x10;

fn wait(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if f() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

// ---- A fake taskbar --------------------------------------------------------------------------

/// What WM_COPYDATA carries.
#[repr(C)]
struct CopyData {
    kind: usize,
    len: u32,
    data: *const u8,
}

/// Tray messages (NIM_ADD = 0, NIM_MODIFY = 1, NIM_DELETE = 2, NIM_SETVERSION = 4) each fake
/// taskbar received, by its window.
fn tray_log() -> &'static Mutex<HashMap<isize, Vec<u32>>> {
    static LOG: OnceLock<Mutex<HashMap<isize, Vec<u32>>>> = OnceLock::new();
    LOG.get_or_init(Default::default)
}

extern "system" fn tray_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_COPYDATA {
            let cds = &*(lparam.0 as *const CopyData);
            // Shell_NotifyIcon sends { signature 0x34753423, message, NOTIFYICONDATA }.
            if cds.kind == 1 && cds.len >= 8 {
                let words = std::slice::from_raw_parts(cds.data as *const u32, 2);
                if words[0] == 0x34753423 {
                    tray_log().lock().unwrap().entry(hwnd.0 as isize).or_default().push(words[1]);
                }
                return LRESULT(1);
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

struct FakeTray {
    hwnd: isize,
}

impl FakeTray {
    /// A window of the taskbar's class on `desktop`, pumping its messages on its own thread.
    fn start(desktop: &Arc<Desktop>) -> FakeTray {
        let (tx, rx) = std::sync::mpsc::channel();
        let desktop = desktop.clone();
        std::thread::spawn(move || unsafe {
            desktop.enter();
            let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_proc),
                hInstance: inst,
                lpszClassName: w!("Shell_TrayWnd"),
                ..Default::default()
            };
            RegisterClassW(&wc); // already registered by another test is fine
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("Shell_TrayWnd"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(inst),
                None,
            )
            .expect("fake taskbar");
            tx.send(hwnd.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        FakeTray { hwnd: rx.recv().unwrap() }
    }

    fn messages(&self) -> Vec<u32> {
        tray_log().lock().unwrap().get(&self.hwnd).cloned().unwrap_or_default()
    }
}

impl Drop for FakeTray {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

// ---- The harness -----------------------------------------------------------------------------

struct Harness {
    name: String,
    desktop: Arc<Desktop>,
    root: PathBuf,
    tray: FakeTray,
    env: Vec<(String, String)>,
    app: Option<Child>,
    /// Copies of the app this test did not start itself (an updated or installed copy).
    strays: Vec<u32>,
}

fn copy(from: &str, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::copy(from, to).unwrap();
}

/// A JSON string literal.
fn js(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Harness {
    fn new(tag: &str) -> Harness {
        let name = format!("e2e-{}-{tag}", std::process::id());
        let desktop = Arc::new(Desktop::new(tag));
        desktop.enter();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&name);
        let _ = std::fs::remove_dir_all(&root);
        // A Riot Client and one installed game, as Riot's records describe them.
        let client = root.join(r"Riot Games\Riot Client");
        copy(FAKE, &client.join("RiotClientServices.exe"));
        copy(FAKE, &client.join("Riot Client.exe"));
        let riot = root.join("riotdata");
        std::fs::create_dir_all(&riot).unwrap();
        let services = client.join("RiotClientServices.exe").display().to_string().replace('\\', "/");
        std::fs::write(riot.join("RiotClientInstalls.json"), format!("{{\"rc_default\": {}}}", js(&services))).unwrap();
        let game = root.join(r"Riot Games\VALORANT\live");
        copy(FAKE, &game.join("FakeGame.exe"));
        let meta = riot.join(r"Metadata\valorant.live");
        std::fs::create_dir_all(&meta).unwrap();
        let yaml = format!(
            "product_install_full_path: {}\nshortcut_name: \"VALORANT.lnk\"\n",
            js(&game.display().to_string().replace('\\', "/"))
        );
        std::fs::write(meta.join("valorant.live.product_settings.yaml"), yaml).unwrap();
        std::fs::create_dir_all(root.join("record")).unwrap();
        let env = vec![
            ("ACRIBY_PROFILE".to_string(), name.clone()),
            ("ACRIBY_RIOT_DATA".to_string(), riot.display().to_string()),
            ("FAKERIOT_RECORD".to_string(), root.join("record").display().to_string()),
        ];
        let tray = FakeTray::start(&desktop);
        Harness { name, desktop, root, tray, env, app: None, strays: Vec::new() }
    }

    fn set_env(&mut self, key: &str, value: &str) {
        self.env.retain(|(k, _)| k != key);
        self.env.push((key.into(), value.into()));
    }

    fn store(&self) -> Store {
        Store::with_prefix(&format!("AcribySwitchTest-{}:", self.name))
    }

    /// Another launcher's accounts ("Steam", "Epic").
    fn store_for(&self, tag: &str) -> Store {
        Store::with_prefix(&format!("AcribySwitchTest-{}-{tag}:", self.name))
    }

    fn add_account(&self, nickname: &str, username: &str, password: &str) {
        self.store().save(nickname, username, &Secret::new(password.encode_utf16().collect())).unwrap();
    }

    fn reg_key(&self) -> String {
        format!(r"Software\AcribySwitchTest\{}", self.name)
    }

    fn set_dword(&self, name: &str, v: u32) {
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.reg_key()),
                &HSTRING::from(name),
                REG_DWORD.0,
                Some(&v as *const u32 as *const _),
                4,
            );
        }
    }

    fn set_string(&self, name: &str, v: &str) {
        let wide: Vec<u16> = v.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.reg_key()),
                &HSTRING::from(name),
                REG_SZ.0,
                Some(wide.as_ptr() as *const _),
                (wide.len() * 2) as u32,
            );
        }
    }

    fn get(&self, path: &str, name: &str) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let mut kind = REG_VALUE_TYPE(0);
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                &HSTRING::from(name),
                RRF_RT_REG_SZ | RRF_RT_REG_DWORD,
                Some(&mut kind),
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut len),
            )
            .ok()
            .ok()?;
        }
        Some(if kind == REG_DWORD {
            (buf[0] as u32 | (buf[1] as u32) << 16).to_string()
        } else {
            String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)])
        })
    }

    fn setting(&self, name: &str) -> Option<String> {
        self.get(&self.reg_key(), name)
    }

    fn record(&self, file: &str) -> String {
        std::fs::read_to_string(self.root.join("record").join(file)).unwrap_or_default()
    }

    fn spawn(&self, exe: &Path, args: &[&str]) -> Child {
        let env: Vec<(&str, &str)> = self.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.desktop.spawn(exe, args, &env).unwrap()
    }

    /// Starts the app again, which opens the running copy's panel.
    fn reopen(&self) {
        let second = self.spawn(Path::new(APP), &[]);
        assert!(second.wait(Duration::from_secs(10)));
        assert!(wait(10, || self.panel_open()), "the panel didn't open again");
    }

    /// Starts the app (with `--open`, the panel shows at once).
    fn launch(&mut self, args: &[&str]) {
        let child = self.spawn(Path::new(APP), args);
        let pid = child.pid;
        self.app = Some(child);
        assert!(wait(20, || self.window(pid, "AcribySwitchPanel").is_some()), "the app didn't start");
        if args.contains(&"--open") || args.contains(&"--settings") {
            assert!(
                wait(10, || self.panel_open()),
                "the panel didn't open: visible={} view={:?}",
                unsafe { IsWindowVisible(self.panel()) }.as_bool(),
                self.debug_acc()
            );
        }
    }

    fn debug_acc(&self) -> String {
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        unsafe {
            let r = AccessibleObjectFromWindow(self.panel(), OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut p);
            if let Err(e) = r {
                return format!("aofw {e:?}");
            }
            let a = IAccessible::from_raw(p);
            format!("name {:?}", a.get_accName(&VARIANT::from(0)))
        }
    }

    fn pid(&self) -> u32 {
        self.app.as_ref().expect("app running").pid
    }

    /// One of the app's windows, by class, shown or not.
    fn window(&self, pid: u32, class: &str) -> Option<HWND> {
        let class = HSTRING::from(class);
        let mut after = None;
        unsafe {
            while let Ok(h) = FindWindowExW(None, after, &class, PCWSTR::null()) {
                let mut owner = 0u32;
                GetWindowThreadProcessId(h, Some(&mut owner));
                if owner == pid {
                    return Some(h);
                }
                after = Some(h);
            }
        }
        None
    }

    fn panel(&self) -> HWND {
        self.window(self.pid(), "AcribySwitchPanel").expect("panel window")
    }

    fn panel_open(&self) -> bool {
        self.window(self.pid(), "AcribySwitchPanel").is_some_and(|h| unsafe { IsWindowVisible(h) }.as_bool())
            && self.view().is_some()
    }

    fn accessible(&self) -> Option<IAccessible> {
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        unsafe {
            AccessibleObjectFromWindow(self.panel(), OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut p).ok()?;
            Some(IAccessible::from_raw(p))
        }
    }

    /// The panel's name for its view ("Acriby Switch", "Settings", "Edit account", ...).
    fn view(&self) -> Option<String> {
        unsafe { self.accessible()?.get_accName(&VARIANT::from(0)).ok().map(|b| b.to_string()) }
    }

    /// What the panel says about its state: an error, a question, a switch in progress.
    fn status(&self) -> String {
        unsafe {
            self.accessible()
                .and_then(|a| a.get_accDescription(&VARIANT::from(0)).ok())
                .map(|b| b.to_string())
                .unwrap_or_default()
        }
    }

    /// Every control: (id, name, value, state).
    fn controls(&self) -> Vec<(i32, String, String, i32)> {
        let Some(acc) = self.accessible() else { return Vec::new() };
        unsafe {
            let n = acc.accChildCount().unwrap_or(0);
            let mut kids = vec![VARIANT::default(); n as usize];
            let mut got = 0;
            if AccessibleChildren(&acc, 0, &mut kids, &mut got).is_err() {
                return Vec::new();
            }
            kids.iter()
                .take(got as usize)
                .filter_map(|v| i32::try_from(v).ok())
                .map(|id| {
                    let c = VARIANT::from(id);
                    let name = acc.get_accName(&c).map(|b| b.to_string()).unwrap_or_default();
                    let value = acc.get_accValue(&c).map(|b| b.to_string()).unwrap_or_default();
                    let state = acc.get_accState(&c).ok().and_then(|s| i32::try_from(&s).ok()).unwrap_or(0);
                    (id, name, value, state)
                })
                .collect()
        }
    }

    fn control(&self, name: &str) -> Option<(i32, String, String, i32)> {
        self.controls().into_iter().find(|c| c.1 == name)
    }

    fn has(&self, name: &str) -> bool {
        self.control(name).is_some()
    }

    /// Presses a control the way a screen reader does.
    fn press(&self, name: &str) {
        let id = self.control(name).unwrap_or_else(|| panic!("no control {name:?} in {:?}", self.names())).0;
        unsafe { self.accessible().unwrap().accDoDefaultAction(&VARIANT::from(id)) }.unwrap();
    }

    fn names(&self) -> Vec<String> {
        self.controls().into_iter().map(|c| c.1).collect()
    }

    /// The centre of a control, in the panel's client pixels.
    fn centre(&self, name: &str) -> (i32, i32) {
        let id = self.control(name).unwrap().0;
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        unsafe {
            self.accessible().unwrap().accLocation(&mut x, &mut y, &mut w, &mut h, &VARIANT::from(id)).unwrap();
            let mut r = RECT::default();
            GetWindowRect(self.panel(), &mut r).unwrap();
            (x - r.left + w / 2, y - r.top + h / 2)
        }
    }

    fn mouse(&self, msg: u32, (x, y): (i32, i32), buttons: usize) {
        let l = LPARAM(((y as u16 as isize) << 16) | x as u16 as isize);
        unsafe { PostMessageW(Some(self.panel()), msg, WPARAM(buttons), l).unwrap() };
    }

    fn key(&self, vk: u16) {
        unsafe { PostMessageW(Some(self.panel()), WM_KEYDOWN, WPARAM(vk as usize), LPARAM(1)).unwrap() };
    }

    /// The form's text box `i` (nickname, username, password).
    fn field(&self, i: i32) -> HWND {
        unsafe { GetDlgItem(Some(self.panel()), 100 + i) }.expect("text box")
    }

    fn type_into(&self, i: i32, text: &str) {
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        unsafe { SendMessageW(self.field(i), WM_SETTEXT, None, Some(LPARAM(wide.as_ptr() as isize))) };
    }

    fn text_of(&self, i: i32) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe {
            SendMessageW(self.field(i), WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize)))
        };
        String::from_utf16_lossy(&buf[..n.0 as usize])
    }

    /// The name a screen reader gives text box `i`.
    fn field_name(&self, i: i32) -> String {
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        unsafe {
            AccessibleObjectFromWindow(self.field(i), OBJID_CLIENT.0 as u32, &IAccessible::IID, &mut p).unwrap();
            IAccessible::from_raw(p).get_accName(&VARIANT::from(0)).map(|b| b.to_string()).unwrap_or_default()
        }
    }

    /// A copy of the app running from `exe` that this test didn't start (found by its window).
    fn copy_running_from(&mut self, exe: &Path) -> Option<u32> {
        let title = HSTRING::from(format!(r"Local\AcribySwitchTest-{}", self.name));
        let h = unsafe { FindWindowW(w!("AcribySwitchTray"), &title) }.ok()?;
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        let image = acriby_switch::procs::scan(|_| true).into_iter().find(|p| p.pid == pid)?.image.clone()?;
        if !self.strays.contains(&pid) {
            self.strays.push(pid);
        }
        image.as_os_str().eq_ignore_ascii_case(exe.as_os_str()).then_some(pid)
    }

    /// Asks a copy to quit as Quit does, and waits for it.
    fn quit_copy(&self, pid: u32) -> bool {
        let title = HSTRING::from(format!(r"Local\AcribySwitchTest-{}", self.name));
        unsafe {
            if let Ok(h) = FindWindowW(w!("AcribySwitchTray"), &title) {
                let _ = PostMessageW(Some(h), WM_QUIT_APP, WPARAM(0), LPARAM(0));
            }
            let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
            let done = WaitForSingleObject(p, 10_000) == WAIT_OBJECT_0;
            let _ = CloseHandle(p);
            done
        }
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if let Some(app) = self.app.take() {
            app.kill();
        }
        for pid in &self.strays {
            unsafe {
                if let Ok(p) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, *pid) {
                    let _ = windows::Win32::System::Threading::TerminateProcess(p, 1);
                    WaitForSingleObject(p, 5000);
                    let _ = CloseHandle(p);
                }
            }
        }
        // Whatever the app started on the desktop (the stand-in client, a game) goes too.
        for p in acriby_switch::procs::scan(|_| true) {
            if p.inside(&self.root) {
                acriby_switch::procs::close(&[p], Duration::ZERO);
            }
        }
        for store in [self.store(), self.store_for("Steam"), self.store_for("Epic")] {
            for a in store.list() {
                let _ = store.delete(&a.nickname);
            }
        }
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(self.reg_key()));
            // The parent goes once no other test is using it (deleting a key with subkeys fails).
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, w!(r"Software\AcribySwitchTest"));
        }
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

// ---- The account list ------------------------------------------------------------------------

#[test]
fn lists_saved_accounts_and_the_launch_choices() {
    let mut h = Harness::new("list");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.add_account("Smurf", "sample-alt", "made-up-2");
    h.set_string("LastAccount", "Smurf");
    h.set_string("LaunchAfterSignIn", "league_of_legends.live");
    h.launch(&["--open"]);

    assert_eq!(h.view().as_deref(), Some("Acriby Switch"));
    let main = h.control("Sign in to Daily").expect("Daily listed");
    let smurf = h.control("Sign in to Smurf").expect("Smurf listed");
    assert_eq!((main.2.as_str(), smurf.2.as_str()), ("", "Last used"));
    assert!(h.has("Edit Daily") && h.has("Add account") && h.has("Settings"));

    let launch: Vec<(String, bool)> = h
        .controls()
        .into_iter()
        .filter(|c| c.1.starts_with("Launch after sign-in: "))
        .map(|c| (c.1, c.3 & STATE_SELECTED != 0))
        .collect();
    let want = ["None", "VALORANT", "League of Legends", "Teamfight Tactics"];
    assert_eq!(launch.len(), want.len());
    for ((name, on), w) in launch.iter().zip(want) {
        assert_eq!(name, &format!("Launch after sign-in: {w}"));
        assert_eq!(*on, w == "League of Legends", "{name}");
    }

    // Every view's controls are listed once each, under ids of their own.
    for view in ["Settings", "Add account"] {
        let mut ids: Vec<i32> = h.controls().iter().map(|c| c.0).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert!(n > 3 && ids.len() == n, "duplicate ids before opening {view}");
        if view == "Add account" {
            h.press("Back from Settings");
            assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));
        }
        h.press(view);
        assert!(wait(5, || h.view().as_deref() == Some(view)));
    }

    // Choosing a game is saved.
    h.press("Back from Add account");
    assert!(wait(5, || h.has("Launch after sign-in: VALORANT")));
    h.press("Launch after sign-in: VALORANT");
    assert!(wait(5, || h.setting("LaunchAfterSignIn").as_deref() == Some("valorant.live")));
}

#[test]
fn an_empty_list_shows_only_the_actions() {
    let mut h = Harness::new("empty");
    h.launch(&["--open"]);
    let names = h.names();
    assert!(!names.iter().any(|n| n.starts_with("Sign in to")), "{names:?}");
    assert!(h.has("Add account") && h.has("Settings"));
}

// ---- Adding, editing and removing ------------------------------------------------------------

#[test]
fn adds_edits_renames_and_removes_an_account() {
    let mut h = Harness::new("form");
    h.add_account("Smurf", "sample-alt", "made-up-2");
    h.launch(&["--open"]);

    // Adding: every box is checked, and a nickname can't be used twice.
    h.press("Add account");
    assert!(wait(5, || h.view().as_deref() == Some("Add account")));
    assert_eq!(h.field_name(2), "Password");
    h.press("Save");
    assert!(wait(5, || h.status().contains("nickname")), "status: {:?}", h.status());
    h.type_into(0, "smurf");
    h.type_into(1, "sample-daily");
    h.type_into(2, "Pässwörd ✓ &<>\"' x");
    h.press("Save");
    assert!(wait(5, || h.status().contains("already")), "status: {:?}", h.status());
    h.type_into(0, "Daily");
    h.press("Save");
    assert!(wait(5, || h.has("Sign in to Daily")), "{:?}", h.names());
    let store = h.store();
    assert_eq!(store.username("Daily").as_deref(), Some("sample-daily"));
    let saved = store.password("Daily").unwrap();
    assert_eq!(String::from_utf16(saved.as_wide()).unwrap(), "Pässwörd ✓ &<>\"' x");
    drop(saved);

    // Editing: the box is for a new password; left empty, the saved one stays. A rename that only
    // changes the case leaves one account under the new name.
    h.press("Edit Daily");
    assert!(wait(5, || h.view().as_deref() == Some("Edit account")));
    assert_eq!(h.field_name(2), "New password");
    assert_eq!((h.text_of(0).as_str(), h.text_of(1).as_str()), ("Daily", "sample-daily"));
    h.type_into(0, "DAILY");
    h.press("Save");
    assert!(wait(5, || h.has("Sign in to DAILY")), "{:?}", h.names());
    let names: Vec<String> = store.list().into_iter().map(|a| a.nickname).collect();
    assert_eq!(names, ["DAILY", "Smurf"]);
    let kept = store.password("DAILY").unwrap();
    assert_eq!(String::from_utf16(kept.as_wide()).unwrap(), "Pässwörd ✓ &<>\"' x");
    drop(kept);

    // Removing asks for a second press.
    h.press("Edit DAILY");
    assert!(wait(5, || h.has("Remove \u{201C}DAILY\u{201D}")));
    h.press("Remove \u{201C}DAILY\u{201D}");
    assert!(wait(5, || h.has("Click again to remove \u{201C}DAILY\u{201D}")));
    assert!(store.username("DAILY").is_some(), "the first press only asks");
    h.press("Click again to remove \u{201C}DAILY\u{201D}");
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch") && !h.has("Sign in to DAILY")));
    assert!(store.username("DAILY").is_none());

    // Text typed in the form survives the flyout closing, and the password can't be read by
    // another program.
    h.press("Add account");
    assert!(wait(5, || h.view().as_deref() == Some("Add account")));
    h.type_into(0, "Draft");
    h.type_into(2, "made-up-3");
    assert_eq!(h.text_of(2), "", "another program read the password box");
    h.key(0x1B); // Escape in the panel itself goes back
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));
    assert_eq!(h.text_of(0), "", "going back discards the form");
}

// ---- Switching -------------------------------------------------------------------------------

#[test]
fn switching_signs_in_with_the_saved_account() {
    let mut h = Harness::new("switch");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.set_string("LaunchAfterSignIn", "valorant.live");
    h.launch(&["--open"]);
    h.press("Sign in to Daily");
    assert!(wait(5, || !h.panel_open()), "the flyout closes while signing in");
    assert!(wait(60, || !h.record("signin.txt").is_empty()), "nothing was submitted");
    assert_eq!(h.record("signin.txt").trim(), "submitted|sample-daily|made-up-1|remember=false");
    assert_eq!(h.record("services.txt").trim(), "--launch-product=valorant --launch-patchline=live");
    assert!(wait(10, || h.setting("LastAccount").as_deref() == Some("Daily")));
}

#[test]
fn messages_from_other_programs_carry_nothing_the_app_trusts() {
    let mut h = Harness::new("forged");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.launch(&["--open"]);
    // The messages worker threads use to report back, with made-up payloads.
    unsafe {
        let main = h.window(h.pid(), "AcribySwitchTray").unwrap();
        for msg in [WM_APP + 2, WM_APP + 8] {
            PostMessageW(Some(main), msg, WPARAM(0), LPARAM(0x10)).unwrap();
        }
    }
    std::thread::sleep(Duration::from_millis(500));
    assert!(!h.app.as_ref().unwrap().wait(Duration::ZERO), "the app ended");
    // A real switch still reports back.
    h.press("Sign in to Daily");
    assert!(wait(60, || !h.record("signin.txt").is_empty()), "nothing was submitted");
    assert!(wait(10, || h.setting("LastAccount").as_deref() == Some("Daily")));
}

#[test]
fn switching_closes_a_running_game_without_asking() {
    let mut h = Harness::new("close");
    h.add_account("Daily", "sample-daily", "made-up-1");
    let game = h.spawn(&h.root.join(r"Riot Games\VALORANT\live\FakeGame.exe"), &[]);
    assert!(wait(10, || !h.desktop.windows_of(game.pid).is_empty()));
    h.launch(&["--open"]);
    h.press("Sign in to Daily");
    assert!(wait(30, || game.wait(Duration::ZERO)), "the game is still running");
    assert_eq!(h.record("closed.txt").trim(), "FakeGame.exe", "the game was asked to close first");
    assert!(wait(60, || !h.record("signin.txt").is_empty()));
}

#[test]
fn asks_before_closing_a_game_when_set_to() {
    let mut h = Harness::new("ask");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.set_dword("AskBeforeClosingGame", 1);
    let game = h.spawn(&h.root.join(r"Riot Games\VALORANT\live\FakeGame.exe"), &[]);
    assert!(wait(10, || !h.desktop.windows_of(game.pid).is_empty()));
    h.launch(&["--open"]);
    h.press("Sign in to Daily");
    assert!(wait(5, || h.view().as_deref() == Some("Close the game and switch")));
    assert_eq!(h.status(), "Signing in to \u{201C}Daily\u{201D} closes it first.");
    assert!(!game.wait(Duration::ZERO), "nothing closes before the answer");
    h.press("Cancel");
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));
    h.press("Sign in to Daily");
    assert!(wait(5, || h.has("Close and sign in")));
    h.press("Close and sign in");
    assert!(wait(30, || game.wait(Duration::ZERO)));
    assert!(wait(60, || !h.record("signin.txt").is_empty()));
}

#[test]
fn an_unmasked_password_box_is_never_filled() {
    let mut h = Harness::new("plain");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.set_env("FAKERIOT_MODE", "plain");
    h.launch(&["--open"]);
    h.press("Sign in to Daily");
    assert!(wait(30, || h.record("client.txt").contains("shown")), "the stand-in client didn't start");
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(h.record("signin.txt"), "", "a visible password box was filled");
}

#[test]
fn accounts_cannot_be_switched_to_while_signing_in() {
    let mut h = Harness::new("busy");
    h.add_account("Daily", "sample-daily", "made-up-1");
    h.add_account("Smurf", "sample-alt", "made-up-2");
    h.set_env("FAKERIOT_MODE", "slow");
    h.launch(&["--open"]);
    h.press("Sign in to Daily");
    assert!(wait(5, || !h.panel_open()));
    // Starting the app again opens the running copy's panel.
    let second = h.spawn(Path::new(APP), &[]);
    assert!(second.wait(Duration::from_secs(10)));
    assert!(wait(10, || h.panel_open()));
    let main = h.control("Sign in to Daily").unwrap();
    let smurf = h.control("Sign in to Smurf").unwrap();
    assert_eq!(main.2, "Signing in\u{2026}");
    assert!(main.3 & STATE_SYSTEM_UNAVAILABLE.0 as i32 != 0 && smurf.3 & STATE_SYSTEM_UNAVAILABLE.0 as i32 != 0);
    assert_eq!(h.control("Edit Smurf").unwrap().3 & STATE_SYSTEM_UNAVAILABLE.0 as i32, 0, "editing stays on");
    assert!(h.status().contains("Signing in to Daily"));
    assert!(wait(60, || !h.record("signin.txt").is_empty()));
}

// ---- Mouse, keys, settings and quitting ------------------------------------------------------

#[test]
fn a_click_counts_only_when_released_on_the_control_it_began_on() {
    let mut h = Harness::new("click");
    h.launch(&["--open"]);
    let (add, settings) = (h.centre("Add account"), h.centre("Settings"));
    h.mouse(WM_MOUSEMOVE, add, 0);
    h.mouse(WM_LBUTTONDOWN, add, 1);
    h.mouse(WM_MOUSEMOVE, settings, 1);
    h.mouse(WM_LBUTTONUP, settings, 0);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(h.view().as_deref(), Some("Acriby Switch"), "a press dragged off Add account did something");
    h.mouse(WM_LBUTTONDOWN, settings, 1);
    h.mouse(WM_LBUTTONUP, settings, 0);
    assert!(wait(5, || h.view().as_deref() == Some("Settings")));
}

#[test]
fn keys_move_focus_and_escape_goes_back() {
    let mut h = Harness::new("keys");
    h.launch(&["--open"]);
    let focused = || unsafe { h.accessible().and_then(|a| a.accFocus().ok()).and_then(|v| i32::try_from(&v).ok()) };
    h.key(0x09); // Tab
    assert!(wait(5, || focused().is_some_and(|f| f != 0)));
    let first = focused();
    h.key(0x09);
    assert!(wait(5, || focused() != first));
    h.press("Settings");
    assert!(wait(5, || h.view().as_deref() == Some("Settings")));
    h.key(0x1B); // Escape
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));
    h.key(0x1B);
    assert!(wait(5, || !h.panel_open()), "Escape on the list closes the flyout");
}

#[test]
fn settings_are_saved() {
    let mut h = Harness::new("settings");
    h.launch(&["--settings"]);
    for name in ["Show usernames", "Ask before closing a game", "Start with Windows"] {
        let before = h.control(name).unwrap().3 & STATE_CHECKED != 0;
        h.press(name);
        assert!(wait(5, || (h.control(name).unwrap().3 & STATE_CHECKED != 0) != before), "{name}");
    }
    assert_eq!(h.setting("ShowUsernames").as_deref(), Some("0"));
    assert_eq!(h.setting("AskBeforeClosingGame").as_deref(), Some("1"));
    let run = h.get(&format!(r"{}\Run", h.reg_key()), "Acriby Switch");
    assert_eq!(run, Some(format!("\"{}\"", Path::new(APP).display())), "start with Windows points at this copy");
    h.press("Theme: Dark");
    h.press("Accent: Violet");
    assert!(wait(5, || h.setting("Appearance").as_deref() == Some("dark")));
    assert!(wait(5, || h.setting("Accent").as_deref() == Some("violet")));
}

#[test]
fn quit_removes_the_tray_icon_and_ends_the_app() {
    let mut h = Harness::new("quit");
    h.launch(&["--add"]);
    assert!(wait(10, || h.tray.messages().first() == Some(&0)), "tray: {:?}", h.tray.messages());
    // Closing the window the usual ways doesn't quit.
    unsafe {
        let main = h.window(h.pid(), "AcribySwitchTray").unwrap();
        PostMessageW(Some(main), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(!h.app.as_ref().unwrap().wait(Duration::ZERO));
    h.type_into(2, "made-up-4");
    h.press("Back from Add account");
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));
    h.press("Settings");
    assert!(wait(5, || h.has("Quit Acriby Switch")));
    h.press("Quit Acriby Switch");
    let app = h.app.as_ref().unwrap();
    assert!(app.wait(Duration::from_secs(10)), "the app didn't end");
    assert_eq!(app.exit_code(), Some(0));
    assert_eq!(h.tray.messages().last(), Some(&2), "the tray icon was left behind: {:?}", h.tray.messages());
}

// ---- Installing and updating ------------------------------------------------------------------

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// A throwaway release key: (public key as the app takes it, a signer).
struct Key(BCRYPT_KEY_HANDLE);

impl Key {
    fn new() -> Key {
        unsafe {
            let mut alg = BCRYPT_ALG_HANDLE::default();
            BCryptOpenAlgorithmProvider(
                &mut alg,
                BCRYPT_ECDSA_P256_ALGORITHM,
                None,
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
            .ok()
            .unwrap();
            let mut key = BCRYPT_KEY_HANDLE::default();
            BCryptGenerateKeyPair(alg, &mut key, 256, 0).ok().unwrap();
            BCryptFinalizeKeyPair(key, 0).ok().unwrap();
            Key(key)
        }
    }

    fn public(&self) -> String {
        let mut blob = vec![0u8; 256];
        let mut len = 0u32;
        unsafe { BCryptExportKey(self.0, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut len, 0).ok().unwrap() };
        base64(&blob[..len as usize])
    }

    fn sign(&self, data: &[u8]) -> String {
        let hash = update::sha256(data).unwrap();
        let mut sig = vec![0u8; 64];
        let mut len = 0u32;
        unsafe { BCryptSignHash(self.0, None, &hash, Some(&mut sig), &mut len, BCRYPT_FLAGS(0)).ok().unwrap() };
        base64(&sig[..len as usize])
    }
}

/// This build with its version resource changed to `v`, standing in for a newer release.
fn build_as(v: Version) -> Vec<u8> {
    let mut exe = std::fs::read(APP).unwrap();
    let at = exe.windows(4).position(|w| w == [0xBD, 0x04, 0xEF, 0xFE]).expect("VS_FIXEDFILEINFO");
    let ms = ((v.0 as u32) << 16 | v.1 as u32).to_le_bytes();
    let ls = ((v.2 as u32) << 16).to_le_bytes();
    exe[at + 8..at + 12].copy_from_slice(&ms);
    exe[at + 12..at + 16].copy_from_slice(&ls);
    exe
}

/// A release feed in `dir`, as GitHub would describe it, signed by `key`. `minimum`: the version
/// its signed list says every older copy must update from (release.ps1 -Mandatory sets it to `v`).
fn publish(dir: &Path, v: Version, exe: &[u8], key: &Key, minimum: Option<Version>) {
    std::fs::create_dir_all(dir).unwrap();
    let name = update::exe_name(v);
    let hash = update::hex(&update::sha256(exe).unwrap());
    let mut sums = format!("{hash} *{name}\n");
    if let Some(m) = minimum {
        sums += &format!("{}{m}\n", update::MINIMUM_LINE);
    }
    let sig = key.sign(sums.as_bytes()) + "\n";
    std::fs::write(dir.join(&name), exe).unwrap();
    std::fs::write(dir.join("SHA256SUMS.txt"), &sums).unwrap();
    std::fs::write(dir.join("SHA256SUMS.txt.sig"), &sig).unwrap();
    let base = format!("https://github.com/{}/releases/download/v{v}/", update::REPOSITORY);
    let asset = |n: &str, size: usize, digest: Option<&str>| {
        let d = digest.map(|d| format!(", \"digest\": \"sha256:{d}\"")).unwrap_or_default();
        format!(
            "{{\"name\": {}, \"state\": \"uploaded\", \"size\": {size}, \"browser_download_url\": {}{d}}}",
            js(n),
            js(&format!("{base}{n}"))
        )
    };
    let json = format!(
        "{{\"tag_name\": \"v{v}\", \"draft\": false, \"prerelease\": false, \"html_url\": \"https://github.com/{}/releases/tag/v{v}\", \"assets\": [{}, {}, {}]}}",
        update::REPOSITORY,
        asset(&name, exe.len(), Some(&hash)),
        asset("SHA256SUMS.txt", sums.len(), None),
        asset("SHA256SUMS.txt.sig", sig.len(), None),
    );
    std::fs::write(dir.join("latest.json"), json).unwrap();
}

fn next(v: Version) -> Version {
    Version(v.0, v.1 + 1, 0)
}

/// Installs this build into the test's install folder and points the app at a feed.
fn installed(h: &mut Harness, key: &Key) -> PathBuf {
    let dir = h.root.join("install");
    let exe = dir.join("acriby-switch.exe");
    copy(APP, &exe);
    h.set_env("ACRIBY_INSTALL_DIR", &dir.display().to_string());
    h.set_env("ACRIBY_UPDATE_FEED", &h.root.join("feed").display().to_string());
    h.set_env("ACRIBY_UPDATE_KEY", &key.public());
    exe
}

/// The copy running from `exe` other than `pid`, once there is one.
fn restarted(h: &mut Harness, exe: &Path, pid: u32) -> Option<u32> {
    let mut found = None;
    wait(20, || {
        found = h.copy_running_from(exe).filter(|p| *p != pid);
        found.is_some()
    });
    found
}

#[test]
fn installs_a_mandatory_release_in_the_background_soon_after_it_is_published() {
    let mut h = Harness::new("update");
    let key = Key::new();
    let exe = installed(&mut h, &key);
    let child = h.spawn(&exe, &[]);
    let pid = child.pid;
    h.app = Some(child);
    assert!(wait(20, || h.window(pid, "AcribySwitchPanel").is_some()));
    // Nothing released yet; then a mandatory release appears while the app runs, with nobody
    // touching it.
    std::thread::sleep(Duration::from_secs(2));
    let new = next(Version::current());
    let build = build_as(new);
    publish(&h.root.join("feed"), new, &build, &key, Some(new));
    assert!(h.app.as_ref().unwrap().wait(Duration::from_secs(30)), "the old copy didn't make way");
    let restarted = restarted(&mut h, &exe, pid).expect("the updated copy didn't start");
    assert_eq!(update::file_version(&exe), Some(new));
    assert_eq!(std::fs::read(&exe).unwrap(), build);
    let panel = h.window(restarted, "AcribySwitchPanel").expect("the updated copy's panel");
    assert!(!unsafe { IsWindowVisible(panel) }.as_bool(), "a background update opened the panel");
    assert!(wait(10, || !exe.with_extension("exe.old").exists()), "the replaced copy was left behind");
    assert!(h.quit_copy(restarted));
}

#[test]
fn waits_until_the_panel_is_closed_to_restart_into_an_update() {
    let mut h = Harness::new("updatewait");
    let key = Key::new();
    let exe = installed(&mut h, &key);
    let new = next(Version::current());
    publish(&h.root.join("feed"), new, &build_as(new), &key, Some(new));
    let child = h.spawn(&exe, &["--open"]);
    let pid = child.pid;
    h.app = Some(child);
    assert!(wait(20, || h.panel_open()));
    // The new version is put in place, but the copy in use keeps running.
    assert!(wait(20, || update::file_version(&exe) == Some(new)), "the update wasn't installed");
    std::thread::sleep(Duration::from_secs(3));
    assert!(!h.app.as_ref().unwrap().wait(Duration::ZERO), "it restarted while the panel was open");
    h.key(0x1B); // Escape closes the panel
    assert!(h.app.as_ref().unwrap().wait(Duration::from_secs(20)), "it didn't restart once the panel closed");
    let restarted = restarted(&mut h, &exe, pid).expect("the updated copy didn't start");
    assert!(h.quit_copy(restarted));
}

#[test]
fn a_release_that_isnt_mandatory_is_installed_only_when_asked() {
    let mut h = Harness::new("optional");
    let key = Key::new();
    let exe = installed(&mut h, &key);
    // The newest mandatory version is the one already running, as when release.ps1 carries the
    // previous minimum over to a release made without -Mandatory.
    let new = next(Version::current());
    publish(&h.root.join("feed"), new, &build_as(new), &key, Some(Version::current()));
    let before = std::fs::read(&exe).unwrap();
    let child = h.spawn(&exe, &["--settings"]);
    let pid = child.pid;
    h.app = Some(child);
    assert!(wait(20, || h.panel_open()));
    std::thread::sleep(Duration::from_secs(4));
    assert_eq!(std::fs::read(&exe).unwrap(), before, "a release that isn't mandatory installed itself");
    assert!(!h.app.as_ref().unwrap().wait(Duration::ZERO), "the app restarted");
    // Clicking the version installs it.
    let check = format!("Version {}. Check for updates", Version::current());
    assert!(wait(10, || h.has(&check)), "{:?}", h.names());
    h.press(&check);
    assert!(h.app.as_ref().unwrap().wait(Duration::from_secs(30)), "asking didn't install it");
    let restarted = restarted(&mut h, &exe, pid).expect("the updated copy didn't start");
    assert_eq!(update::file_version(&exe), Some(new));
    assert!(h.quit_copy(restarted));
}

#[test]
fn refuses_an_update_signed_by_another_key() {
    let mut h = Harness::new("badsig");
    let key = Key::new();
    let exe = installed(&mut h, &key);
    // Even one that says it is mandatory.
    let new = next(Version::current());
    publish(&h.root.join("feed"), new, &build_as(new), &Key::new(), Some(new));
    let before = std::fs::read(&exe).unwrap();
    let child = h.spawn(&exe, &["--settings"]);
    h.app = Some(child);
    assert!(wait(20, || h.panel_open()));
    // The background check refuses it quietly; asking shows why.
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(std::fs::read(&exe).unwrap(), before, "the installed copy changed");
    let check = format!("Version {}. Check for updates", Version::current());
    assert!(wait(10, || h.has(&check)), "{:?}", h.names());
    h.press(&check);
    assert!(wait(20, || h.status().contains("couldn't be verified")), "status: {:?}", h.status());
    assert!(!h.app.as_ref().unwrap().wait(Duration::ZERO), "the app quit");
    assert_eq!(std::fs::read(&exe).unwrap(), before, "the installed copy changed");
}

#[test]
fn says_when_it_is_up_to_date() {
    let mut h = Harness::new("current");
    let key = Key::new();
    let exe = installed(&mut h, &key);
    publish(&h.root.join("feed"), Version::current(), &std::fs::read(APP).unwrap(), &key, None);
    let child = h.spawn(&exe, &["--settings"]);
    h.app = Some(child);
    assert!(wait(20, || h.panel_open()));
    let check = format!("Version {}. Check for updates", Version::current());
    assert!(wait(10, || h.has(&check)), "{:?}", h.names());
    h.press(&check);
    let done = format!("Version {}, up to date. Check for updates", Version::current());
    assert!(wait(20, || h.has(&done)), "{:?}", h.names());
    assert!(!h.names().iter().any(|n| n.starts_with("Update to")));
}

#[test]
fn a_downloaded_copy_installs_itself() {
    let mut h = Harness::new("selfinstall");
    let download = h.root.join(r"Downloads\AcribySwitch-download.exe");
    copy(APP, &download);
    // Files in the download folder named like DLLs the app uses are never loaded.
    for dll in ["version.dll", "winhttp.dll", "dwrite.dll", "propsys.dll", "VCRUNTIME140.dll"] {
        std::fs::write(download.with_file_name(dll), b"not a DLL").unwrap();
    }
    let dir = h.root.join("install");
    h.set_env("ACRIBY_INSTALL_DIR", &dir.display().to_string());
    let first = h.spawn(&download, &[]);
    assert!(first.wait(Duration::from_secs(20)), "the downloaded copy kept running");
    assert_eq!(first.exit_code(), Some(0));
    let exe = dir.join("acriby-switch.exe");
    let mut pid = None;
    assert!(wait(20, || {
        pid = h.copy_running_from(&exe);
        pid.is_some()
    }));
    assert_eq!(std::fs::read(&exe).unwrap(), std::fs::read(APP).unwrap());
    assert!(h.quit_copy(pid.unwrap()));
}

#[test]
fn a_second_start_opens_the_running_copy() {
    let mut h = Harness::new("second");
    h.launch(&[]);
    assert!(!h.panel_open());
    let second = h.spawn(Path::new(APP), &[]);
    assert!(second.wait(Duration::from_secs(10)));
    assert_eq!(second.exit_code(), Some(0));
    assert!(wait(10, || h.panel_open()));
}

// ---- Steam -----------------------------------------------------------------------------------

const LOGIN_USERS: &str = "\"users\"\n{\n\t\"76561190000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"main_acc\"\n\t\t\"PersonaName\"\t\t\"Main\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t}\n\t\"76561190000000002\"\n\t{\n\t\t\"AccountName\"\t\t\"alt_acc\"\n\t\t\"PersonaName\"\t\t\"Alt\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n}\n";

#[test]
fn imports_steam_accounts_and_switches_steam_to_one() {
    let mut h = Harness::new("steam");
    // Steam, as its registry key and folder describe it, running, with a game from its library.
    let steam = h.root.join("Steam");
    copy(FAKE, &steam.join("steam.exe"));
    std::fs::create_dir_all(steam.join("config")).unwrap();
    std::fs::write(steam.join(r"config\loginusers.vdf"), LOGIN_USERS).unwrap();
    let game = steam.join(r"steamapps\common\Fake Game");
    copy(FAKE, &game.join("FakeGame.exe"));
    let key = format!(r"{}\Valve\Steam", h.reg_key());
    acriby_switch::prefs::set_string_at(&key, "SteamPath", &steam.display().to_string().replace('\\', "/"));
    let _steam_running = h.spawn(&steam.join("steam.exe"), &[]);
    let _game_running = h.spawn(&game.join("FakeGame.exe"), &[]);
    assert!(wait(10, || h.record("steam.txt").lines().count() == 1), "the stand-in Steam didn't start");

    h.launch(&["--open"]);
    assert!(wait(5, || h.has("Import 2 Steam accounts")), "{:?}", h.names());
    h.press("Import 2 Steam accounts");
    assert!(wait(5, || h.has("Sign in to Alt (Steam)") && h.has("Sign in to Main (Steam)")), "{:?}", h.names());
    assert!(!h.has("Import 2 Steam accounts"), "imported accounts are offered again");
    assert_eq!(h.store_for("Steam").username("Alt").as_deref(), Some("alt_acc"));

    h.press("Sign in to Alt (Steam)");
    assert!(wait(5, || !h.panel_open()), "the flyout closes while switching");
    // The game is closed, Steam is asked to shut down, then started again for the chosen account.
    assert!(wait(30, || h.record("steam.txt").lines().count() >= 3), "steam: {:?}", h.record("steam.txt"));
    assert_eq!(h.record("steam.txt").lines().collect::<Vec<_>>(), ["", "-shutdown", ""]);
    assert!(h.record("closed.txt").contains("FakeGame.exe"), "the game wasn't closed: {:?}", h.record("closed.txt"));
    assert_eq!(h.get(&key, "AutoLoginUser").as_deref(), Some("alt_acc"));
    assert_eq!(h.get(&key, "RememberPassword").as_deref(), Some("1"));
    let users = acriby_switch::steam::users_in(&std::fs::read_to_string(steam.join(r"config\loginusers.vdf")).unwrap());
    assert_eq!(users.len(), 2, "an account went missing from Steam's list");
    let vdf = std::fs::read_to_string(steam.join(r"config\loginusers.vdf")).unwrap();
    let doc = acriby_switch::steam::vdf::parse(&vdf).unwrap();
    let users = acriby_switch::steam::vdf::get(&doc, "users").unwrap();
    let most_recent = |id: &str| users.get(id).and_then(|u| u.get("MostRecent")).and_then(|v| v.str()).map(String::from);
    assert_eq!(most_recent("76561190000000001").as_deref(), Some("0"));
    assert_eq!(most_recent("76561190000000002").as_deref(), Some("1"));
    assert!(wait(10, || h.setting("LastSteamAccount").as_deref() == Some("Alt")));
    // Riot's last-used account is its own.
    assert_eq!(h.setting("LastAccount"), None);
}

// ---- Epic Games ------------------------------------------------------------------------------

#[test]
fn saves_epic_sign_ins_and_switches_between_them() {
    let mut h = Harness::new("epic");
    let launcher = h.root.join("EpicGamesLauncher");
    let data = h.root.join("data");
    h.set_env("ACRIBY_EPIC_DATA", &launcher.display().to_string());
    h.set_env("ACRIBY_DATA_DIR", &data.display().to_string());
    let ini = launcher.join(r"Saved\Config\Windows\GameUserSettings.ini");
    std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
    let ids = format!(r"{}\Epic Games\Unreal Engine\Identifiers", h.reg_key());
    let sign_in = |token: &str, id: &str| {
        std::fs::write(&ini, format!("[RememberMe]\nEnable=True\nData={token}\n")).unwrap();
        acriby_switch::prefs::set_string_at(&ids, "AccountId", id);
    };
    let add = |h: &Harness, nickname: &str| {
        h.press("Add account");
        assert!(wait(5, || h.has("Launcher: Epic Games")), "{:?}", h.names());
        h.press("Launcher: Epic Games");
        assert!(wait(5, || !h.has("Riot username")), "{:?}", h.names());
        h.type_into(0, nickname);
        h.press("Save");
        assert!(wait(5, || h.has(&format!("Sign in to {nickname} (Epic Games)"))), "{:?} {:?}", h.names(), h.status());
    };

    // Not signed in: nothing to save.
    std::fs::write(&ini, "[RememberMe]\nEnable=False\nData=\n").unwrap();
    h.launch(&["--open"]);
    h.press("Add account");
    assert!(wait(5, || h.has("Launcher: Epic Games")));
    h.press("Launcher: Epic Games");
    h.type_into(0, "Nobody");
    h.press("Save");
    assert!(wait(5, || h.status().contains("isn\u{2019}t signed in")), "status: {:?}", h.status());
    h.key(0x1B);
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));

    sign_in("token-one", "aaaa1111");
    add(&h, "One");
    sign_in("token-two", "bbbb2222");
    add(&h, "Two");
    // The same Epic account can't be saved twice.
    h.press("Add account");
    assert!(wait(5, || h.has("Launcher: Epic Games")));
    h.press("Launcher: Epic Games");
    h.type_into(0, "Two again");
    h.press("Save");
    assert!(wait(5, || h.status().contains("already saved")), "status: {:?}", h.status());
    h.key(0x1B);
    assert!(wait(5, || h.view().as_deref() == Some("Acriby Switch")));

    // Saved copies are encrypted.
    let copy = std::fs::read(data.join(r"Epic\aaaa1111\0.bin")).unwrap();
    assert!(!String::from_utf8_lossy(&copy).contains("token-one"), "the saved sign-in isn't encrypted");

    // The launcher renews Two's sign-in; switching to One keeps that renewal for Two.
    std::fs::write(&ini, "[RememberMe]\nEnable=True\nData=token-two-renewed\n").unwrap();
    h.press("Sign in to One (Epic Games)");
    assert!(wait(20, || std::fs::read_to_string(&ini).unwrap_or_default().contains("Data=token-one")));
    assert_eq!(h.get(&ids, "AccountId").as_deref(), Some("aaaa1111"));
    assert!(wait(10, || h.setting("LastEpicAccount").as_deref() == Some("One")));
    h.reopen();
    h.press("Sign in to Two (Epic Games)");
    assert!(wait(20, || std::fs::read_to_string(&ini).unwrap_or_default().contains("Data=token-two-renewed")));
    assert_eq!(h.get(&ids, "AccountId").as_deref(), Some("bbbb2222"));

    // Removing an account removes its saved sign-in too.
    h.reopen();
    h.press("Edit One (Epic Games)");
    assert!(wait(5, || h.has("Remove \u{201C}One\u{201D}")));
    h.press("Remove \u{201C}One\u{201D}");
    h.press("Click again to remove \u{201C}One\u{201D}");
    assert!(wait(5, || !h.has("Sign in to One (Epic Games)")));
    assert!(!data.join(r"Epic\aaaa1111").exists(), "the removed account's sign-in was kept");
}
