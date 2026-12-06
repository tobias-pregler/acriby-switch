#![allow(non_upper_case_globals)]
//! A stand-in for the Riot Client and a Riot game, for the end-to-end tests only. Never shipped.
//!
//! What it does depends on the name it is copied to:
//!   RiotClientServices.exe  records its arguments, starts "Riot Client.exe" beside it and waits
//!                           for it.
//!   Riot Client.exe         shows a sign-in window whose UI Automation tree matches the real
//!                           client's (ids `username`, `password`, `remember-me`, and a button of
//!                           class `icon-button`), and records what was submitted.
//!   steam.exe               records its arguments; `-shutdown` then exits, anything else stays
//!                           running as a window, like Steam in the tray.
//!   anything else           a game: a window that records it was asked to close, then closes.
//!
//! It writes to the folder in FAKERIOT_RECORD. FAKERIOT_MODE `plain` shows an unmasked password
//! box; `slow` waits five seconds before showing the form.

#![windows_subsystem = "windows"]

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use windows::core::{implement, w, Error, IUnknownImpl, Result, BOOL, BSTR, HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn record(file: &str, line: &str) {
    let Some(dir) = std::env::var_os("FAKERIOT_RECORD") else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(PathBuf::from(dir).join(file)) {
        let _ = writeln!(f, "{line}");
    }
}

fn exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_default()
}

fn main() {
    let name = exe_name();
    if name.eq_ignore_ascii_case("RiotClientServices.exe") {
        let args: Vec<String> = std::env::args().skip(1).collect();
        record("services.txt", &args.join(" "));
        let ui = std::env::current_exe().unwrap().with_file_name("Riot Client.exe");
        if let Ok(mut child) = std::process::Command::new(ui).spawn() {
            let _ = child.wait();
        }
        return;
    }
    if name.eq_ignore_ascii_case("steam.exe") {
        let args: Vec<String> = std::env::args().skip(1).collect();
        record("steam.txt", &args.join(" "));
        if args.iter().any(|a| a == "-shutdown") {
            return;
        }
    }
    let client = name.eq_ignore_ascii_case("Riot Client.exe");
    if client && std::env::var("FAKERIOT_MODE").as_deref() == Ok("slow") {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    window(client);
}

// ---- The sign-in form's state ---------------------------------------------------------------

#[derive(Default)]
struct Form {
    username: String,
    password: String,
    remember: bool,
    masked: bool,
}

type Shared = Arc<Mutex<Form>>;

const ROOT: i32 = 0;
const USER: i32 = 1;
const PASS: i32 = 2;
const REMEMBER: i32 = 3;
const SUBMIT: i32 = 4;
const LAST: i32 = SUBMIT;

thread_local! {
    static PROVIDER: std::cell::RefCell<Option<IRawElementProviderSimple>> = const { std::cell::RefCell::new(None) };
}

fn window(client: bool) {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_),
            hInstance: inst,
            lpszClassName: w!("FakeRiot"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let title = if client { w!("Riot Client") } else { w!("Fake game") };
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("FakeRiot"),
            title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            300,
            None,
            None,
            Some(inst),
            None,
        ) else {
            return;
        };
        if client {
            let masked = std::env::var("FAKERIOT_MODE").as_deref() != Ok("plain");
            let form = Arc::new(Mutex::new(Form { remember: true, masked, ..Default::default() }));
            let root: IRawElementProviderSimple = Element { id: ROOT, hwnd, form }.into();
            PROVIDER.with(|p| *p.borrow_mut() = Some(root));
            record("client.txt", "shown");
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_GETOBJECT if lparam.0 as i32 == UiaRootObjectId => match PROVIDER.with(|p| p.borrow().clone()) {
                Some(root) => UiaReturnRawElementProvider(hwnd, wparam, lparam, &root),
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            },
            WM_CLOSE => {
                record("closed.txt", &exe_name());
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// ---- UI Automation --------------------------------------------------------------------------

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IValueProvider,
    IToggleProvider,
    IInvokeProvider
)]
struct Element {
    id: i32,
    hwnd: HWND,
    form: Shared,
}

impl Element {
    fn other(&self, id: i32) -> Result<IRawElementProviderFragment> {
        Ok(Element { id, hwnd: self.hwnd, form: self.form.clone() }.into())
    }
    fn submit_enabled(&self) -> bool {
        let f = self.form.lock().unwrap();
        !f.username.is_empty() && !f.password.is_empty()
    }
}

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<windows::core::IUnknown> {
        let me: IRawElementProviderSimple = self.to_interface();
        let supported = match self.id {
            USER | PASS => pattern == UIA_ValuePatternId,
            REMEMBER => pattern == UIA_TogglePatternId,
            SUBMIT => pattern == UIA_InvokePatternId,
            _ => false,
        };
        if supported {
            windows::core::Interface::cast(&me)
        } else {
            Err(Error::empty())
        }
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let v = match (self.id, property) {
            (USER, UIA_AutomationIdPropertyId) => VARIANT::from("username"),
            (PASS, UIA_AutomationIdPropertyId) => VARIANT::from("password"),
            (REMEMBER, UIA_AutomationIdPropertyId) => VARIANT::from("remember-me"),
            (USER | PASS, UIA_ControlTypePropertyId) => VARIANT::from(UIA_EditControlTypeId.0),
            (REMEMBER, UIA_ControlTypePropertyId) => VARIANT::from(UIA_CheckBoxControlTypeId.0),
            (SUBMIT, UIA_ControlTypePropertyId) => VARIANT::from(UIA_ButtonControlTypeId.0),
            (SUBMIT, UIA_ClassNamePropertyId) => VARIANT::from("mobile-button icon-button"),
            (PASS, UIA_IsPasswordPropertyId) => VARIANT::from(self.form.lock().unwrap().masked),
            (SUBMIT, UIA_IsEnabledPropertyId) => VARIANT::from(self.submit_enabled()),
            (ROOT, _) => VARIANT::default(),
            (_, UIA_IsEnabledPropertyId) => VARIANT::from(true),
            _ => VARIANT::default(),
        };
        Ok(v)
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.id == ROOT {
            unsafe { UiaHostProviderFromHwnd(self.hwnd) }
        } else {
            Err(Error::empty())
        }
    }
}

impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let to = match (self.id, direction) {
            (ROOT, NavigateDirection_FirstChild) => USER,
            (ROOT, NavigateDirection_LastChild) => LAST,
            (ROOT, _) => return Err(Error::empty()),
            (_, NavigateDirection_Parent) => ROOT,
            (id, NavigateDirection_NextSibling) if id < LAST => id + 1,
            (id, NavigateDirection_PreviousSibling) if id > USER => id - 1,
            _ => return Err(Error::empty()),
        };
        self.other(to)
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        if self.id == ROOT {
            return Ok(std::ptr::null_mut());
        }
        unsafe {
            let sa = SafeArrayCreateVector(VT_I4, 0, 2);
            for (i, v) in [UiaAppendRuntimeId as i32, self.id].iter().enumerate() {
                SafeArrayPutElement(sa, &(i as i32), v as *const i32 as *const _)?;
            }
            Ok(sa)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut r);
        }
        let top = r.top as f64 + 40.0 * self.id as f64;
        Ok(UiaRect { left: r.left as f64 + 20.0, top, width: 200.0, height: 30.0 })
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        let root: IRawElementProviderFragment = self.other(ROOT)?;
        windows::core::Interface::cast(&root)
    }
}

impl IRawElementProviderFragmentRoot_Impl for Element_Impl {
    fn ElementProviderFromPoint(&self, _x: f64, _y: f64) -> Result<IRawElementProviderFragment> {
        Err(Error::empty())
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        Err(Error::empty())
    }
}

impl IValueProvider_Impl for Element_Impl {
    fn SetValue(&self, value: &PCWSTR) -> Result<()> {
        let text = unsafe { value.to_string() }.unwrap_or_default();
        let mut f = self.form.lock().unwrap();
        match self.id {
            USER => f.username = text,
            PASS => f.password = text,
            _ => return Err(E_FAIL.into()),
        }
        Ok(())
    }
    fn Value(&self) -> Result<BSTR> {
        let f = self.form.lock().unwrap();
        Ok(match self.id {
            USER => BSTR::from(f.username.as_str()),
            PASS => BSTR::from(f.password.as_str()),
            _ => BSTR::new(),
        })
    }
    fn IsReadOnly(&self) -> Result<BOOL> {
        Ok(false.into())
    }
}

impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        let mut f = self.form.lock().unwrap();
        f.remember = !f.remember;
        Ok(())
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(if self.form.lock().unwrap().remember { ToggleState_On } else { ToggleState_Off })
    }
}

impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        if !self.submit_enabled() {
            return Err(HRESULT(UIA_E_ELEMENTNOTENABLED as i32).into());
        }
        let f = self.form.lock().unwrap();
        record("signin.txt", &format!("submitted|{}|{}|remember={}", f.username, f.password, f.remember));
        Ok(())
    }
}
