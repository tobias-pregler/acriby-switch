//! The add/edit account form: three native text boxes laid over the drawn fields, and saving or
//! removing the account. The password is read straight into a `Secret` and never kept in a
//! `String`. Steam accounts use two of the boxes and Epic accounts one (see `panel::field_count`);
//! neither keeps a password.

use acriby_switch::accounts;
use acriby_switch::creds::{wipe, Secret, Store};
use acriby_switch::platform::Platform;
use acriby_switch::{epic, prefs, steam};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Accessibility::{CLSID_AccPropServices, IAccPropServices, Name_Property_GUID, PROPID_ACC_NAME};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::flyout;
use crate::panel::{field_name, Act, Form, View, FIELD_NAMES};
use crate::{App, Fx};

const EM_GETSEL: u32 = 0x00B0;
const EM_SETSEL: u32 = 0x00B1;
const EM_REPLACESEL: u32 = 0x00C2;
const EM_LIMITTEXT: u32 = 0x00C5;
const EM_SETMARGINS: u32 = 0x00D3;
const EM_SETPASSWORDCHAR: u32 = 0x00CC;
pub const EN_SETFOCUS: u32 = 0x0100;
/// Control IDs of the text boxes are FIELD_ID + index.
pub const FIELD_ID: usize = 100;
const PASSWORD: usize = 2;

/// Gives each box the name screen readers say: the drawn labels aren't linked to them.
fn name_field(field: HWND, name: &str) {
    let Ok(names) =
        (unsafe { CoCreateInstance::<_, IAccPropServices>(&CLSID_AccPropServices, None, CLSCTX_INPROC_SERVER) })
    else {
        return;
    };
    let name = HSTRING::from(name);
    // Once for MSAA clients and once for UI Automation ones (Narrator).
    for prop in [PROPID_ACC_NAME, Name_Property_GUID] {
        unsafe {
            let _ = names.SetHwndPropStr(field, OBJID_CLIENT.0 as u32, CHILDID_SELF, prop, &name);
        }
    }
}

/// Creates the boxes, hidden. Runs before the app state exists, so it calls Windows directly.
pub fn create_fields(panel: HWND, inst: HINSTANCE) -> [HWND; 3] {
    let mut out = [HWND::default(); 3];
    for (i, f) in out.iter_mut().enumerate() {
        let mut style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        if i == PASSWORD {
            style |= WINDOW_STYLE(ES_PASSWORD as u32);
        }
        unsafe {
            *f = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR::null(),
                style,
                0,
                0,
                10,
                10,
                Some(panel),
                Some(HMENU((FIELD_ID + i) as *mut _)),
                Some(inst),
                None,
            )
            .unwrap_or_default();
            let max = [accounts::MAX_NICKNAME, accounts::MAX_USERNAME, accounts::MAX_PASSWORD][i];
            SendMessageW(*f, EM_LIMITTEXT, Some(WPARAM(max)), None);
            SendMessageW(*f, EM_SETMARGINS, Some(WPARAM(3)), Some(LPARAM(0)));
            if i == PASSWORD {
                // A small bullet rather than the default large circle.
                SendMessageW(*f, EM_SETPASSWORDCHAR, Some(WPARAM(0x2022)), None);
            }
        }
        name_field(*f, FIELD_NAMES[i]);
    }
    out
}

pub fn field_index(app: &App, h: HWND) -> Option<usize> {
    app.fields.iter().position(|f| *f == h)
}

/// Puts the text boxes over their drawn fields (or hides them outside the form).
pub fn place_fields(app: &mut App) {
    // Hidden while the form slides in: native boxes can't move with it, so the panel draws their
    // text until it arrives (paint places them then).
    let show = app.ui.form().is_some() && flyout::visible(app) && !app.ui.page_moving(flyout::qpc());
    app.ui.fields_shown = show;
    let scale = flyout::panel_scale(app.panel);
    let px = (13.0 * scale).round() as i32;
    if app.field_font.is_none_or(|(_, p)| p != px) {
        let font = app.gfx.gdi_font(px);
        for f in app.fields {
            app.fx(Fx::Send(f, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1)));
        }
        if let Some((old, _)) = app.field_font.replace((font, px)) {
            app.fx(Fx::DeleteFont(old));
        }
    }
    for i in 0..app.fields.len() {
        let f = app.fields[i];
        match app.ui.area(Act::Field(i)).filter(|_| show) {
            Some(a) => {
                let h = (px as f32 * 1.4).ceil() as i32;
                let left = ((a.left + 12.0) * scale).round() as i32;
                let right = ((a.right - 12.0) * scale).round() as i32;
                let mid = (((a.top + a.bottom) / 2.0 - app.ui.scroll) * scale).round() as i32;
                let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                app.fx(Fx::Place { hwnd: f, topmost: false, x: left, y: mid - h / 2, w: right - left, h, flags });
            }
            None => app.fx(Fx::Show(f, SW_HIDE)),
        }
    }
}

/// Frees a font the boxes no longer use (after they have been given the new one).
pub fn delete_font(font: windows::Win32::Graphics::Gdi::HFONT) {
    unsafe {
        let _ = DeleteObject(font.into());
    }
}

fn text_of(h: HWND) -> Vec<u16> {
    unsafe {
        let n = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(h, &mut buf) as usize;
        buf.truncate(got);
        buf
    }
}

/// Empties the boxes. The password box is first overwritten with filler of the same length, so
/// the control's own buffer no longer holds the password when it is freed.
pub fn clear_fields(app: &mut App) {
    let pw = app.fields[PASSWORD];
    let n = unsafe { GetWindowTextLengthW(pw) } as usize;
    if n > 0 {
        app.fx(Fx::Text(pw, "x".repeat(n)));
    }
    for f in app.fields {
        app.fx(Fx::Text(f, String::new()));
    }
}

/// Opens the form for a new account of `platform` (the launcher can still be changed there), or
/// to edit `platform`'s account `editing`.
pub fn open(app: &mut App, platform: Platform, editing: Option<String>) {
    let username = editing
        .as_deref()
        .and_then(|n| app.ui.accounts.iter().find(|a| a.platform == platform && a.nickname == n))
        .map(|a| a.username.clone())
        .unwrap_or_default();
    let nickname = editing.clone().unwrap_or_default();
    app.fx(Fx::Text(app.fields[0], nickname.clone()));
    app.fx(Fx::Text(app.fields[1], username.clone()));
    app.fx(Fx::Text(app.fields[PASSWORD], String::new()));
    name_field(app.fields[1], field_name(1, editing.is_some(), platform));
    name_field(app.fields[PASSWORD], field_name(PASSWORD, editing.is_some(), platform));
    app.ui.field_text = [nickname, username];
    app.ui.view = View::Form(Form { platform, editing, ..Default::default() });
    app.ui.error = None;
    app.ui.scroll = 0.0;
    app.ui.focus = Some(Act::Field(0));
    flyout::refresh(app);
    sync_focus(app);
}

/// Leaves the form for the account list, discarding what was typed. Keyboard focus goes back to
/// the button that opened the form, or the first control if that account has gone.
pub fn close(app: &mut App) {
    clear_fields(app);
    let form = app.ui.form().map(|f| (f.platform, f.editing.clone()));
    app.ui.view = View::Main;
    flyout::load(app);
    let opener = match form {
        Some((platform, Some(name))) => {
            app.ui.accounts.iter().position(|a| a.platform == platform && a.nickname == name).map(Act::Edit)
        }
        _ => Some(Act::Add),
    };
    app.ui.focus = opener.filter(|_| app.ui.keyboard);
    flyout::refresh(app);
    sync_focus(app);
}

fn show_error(app: &mut App, e: String) {
    if let Some(f) = app.ui.form_mut() {
        f.error = Some(e);
        f.remove_armed = false;
    }
    flyout::refresh(app);
}

fn invalid(i: accounts::Invalid) -> String {
    i.message().to_string()
}

pub fn save(app: &mut App) {
    let Some((platform, old)) = app.ui.form().map(|f| (f.platform, f.editing.clone())) else { return };
    let store = Store::for_platform(platform);
    let nickname = String::from_utf16_lossy(&text_of(app.fields[0])).trim().to_string();
    let username = String::from_utf16_lossy(&text_of(app.fields[1])).trim().to_string();
    let existing: Vec<String> =
        app.ui.accounts.iter().filter(|a| a.platform == platform).map(|a| a.nickname.clone()).collect();
    let result = match platform {
        Platform::Riot => {
            let mut pw = text_of(app.fields[PASSWORD]);
            let password =
                if pw.is_empty() && old.is_some() { None } else { Some(Secret::new(std::mem::take(&mut pw))) };
            wipe(&mut pw);
            let len = password.as_ref().map(|p| p.len());
            accounts::validate(&nickname, &username, len, &existing, old.as_deref(), true).map_err(invalid).and_then(
                |()| match (&old, &password) {
                    (None, Some(p)) => store.save(&nickname, &username, p),
                    (None, None) => Err(invalid(accounts::Invalid::PasswordEmpty)),
                    (Some(o), p) => store.update(o, &nickname, &username, p.as_ref()),
                },
            )
        }
        Platform::Steam => {
            let none = Secret::new(Vec::new());
            accounts::validate(&nickname, &username, None, &existing, old.as_deref(), false)
                .map_err(invalid)
                .and_then(|()| match &old {
                    None => store.save(&nickname, &username, &none),
                    Some(o) => store.update(o, &nickname, &username, Some(&none)),
                })
        }
        Platform::Epic => save_epic(&store, &nickname, &existing, old.as_deref()),
    };
    match result {
        Ok(()) => {
            if old.is_some() && old == prefs::get_string(platform.last_pref()) {
                prefs::set_string(platform.last_pref(), &nickname);
            }
            close(app);
        }
        Err(e) => show_error(app, e),
    }
}

/// Adding: copies the launcher's current sign-in for a new account. Editing: renames, and takes a
/// fresh copy when the launcher is signed in as this account.
fn save_epic(store: &Store, nickname: &str, existing: &[String], old: Option<&str>) -> Result<(), String> {
    let none = Secret::new(Vec::new());
    match old {
        None => {
            accounts::validate(nickname, "-", None, existing, None, false).map_err(invalid)?;
            if !epic::signed_in() {
                return Err("The Epic Games Launcher isn\u{2019}t signed in. Sign in there with \u{201C}Remember me\u{201D} \
                    ticked, then save."
                    .into());
            }
            let id = epic::new_account_id();
            if let Some(other) = store.list().into_iter().find(|a| a.username == id) {
                return Err(format!("This Epic account is already saved as \u{201C}{}\u{201D}.", other.nickname));
            }
            epic::capture(&id)?;
            store.save(nickname, &id, &none).inspect_err(|_| epic::forget(&id))
        }
        Some(o) => {
            let id = store.username(o).ok_or("This account is no longer saved.")?;
            accounts::validate(nickname, &id, None, existing, Some(o), false).map_err(invalid)?;
            if epic::current_account_id().as_deref() == Some(id.as_str()) && epic::signed_in() {
                epic::capture(&id)?;
            }
            store.update(o, nickname, &id, Some(&none))
        }
    }
}

/// Switches the form to another launcher (adding only). What was typed stays in the boxes.
pub fn set_platform(app: &mut App, platform: Platform) {
    let Some(f) = app.ui.form_mut() else { return };
    if f.editing.is_some() || f.platform == platform {
        return;
    }
    f.platform = platform;
    f.error = None;
    name_field(app.fields[1], field_name(1, false, platform));
    flyout::refresh(app);
    place_fields(app);
}

/// Accounts Steam remembers on this PC that aren't saved here yet.
pub fn steam_to_import(saved: &[crate::panel::Account]) -> Vec<steam::User> {
    steam::users()
        .into_iter()
        .filter(|u| {
            !saved.iter().any(|a| a.platform == Platform::Steam && a.username.eq_ignore_ascii_case(&u.account))
        })
        .collect()
}

/// Saves every account Steam remembers that isn't saved yet, named by its Steam display name (or
/// its account name, when that name is taken or empty).
pub fn import_steam(app: &mut App) {
    let store = Store::for_platform(Platform::Steam);
    let mut taken: Vec<String> =
        app.ui.accounts.iter().filter(|a| a.platform == Platform::Steam).map(|a| a.nickname.clone()).collect();
    let none = Secret::new(Vec::new());
    let mut error = None;
    for u in steam_to_import(&app.ui.accounts) {
        let clean = |s: &str| s.chars().filter(|c| !c.is_control()).take(accounts::MAX_NICKNAME).collect::<String>();
        let candidates = [clean(u.persona.trim()), clean(&u.account), clean(&format!("{} ({})", u.persona.trim(), u.account))];
        let Some(nick) = candidates.into_iter().map(|n| n.trim().to_string()).find(|n| {
            accounts::validate(n, &u.account, None, &taken, None, false).is_ok()
        }) else {
            continue;
        };
        match store.save(&nick, &u.account, &none) {
            Ok(()) => taken.push(nick),
            Err(e) => error = Some(e),
        }
    }
    flyout::load(app);
    app.ui.error = error;
    flyout::refresh(app);
}

/// Removes the account being edited on the second press; the first only asks.
pub fn remove(app: &mut App) {
    let Some(f) = app.ui.form_mut() else { return };
    let Some(name) = f.editing.clone() else { return };
    let platform = f.platform;
    if !f.remove_armed {
        f.remove_armed = true;
        flyout::refresh(app);
        return;
    }
    let store = Store::for_platform(platform);
    // An Epic account's saved sign-in goes with it.
    let epic_id = (platform == Platform::Epic).then(|| store.username(&name)).flatten();
    match store.delete(&name) {
        Ok(()) => {
            if let Some(id) = epic_id {
                epic::forget(&id);
            }
            if prefs::get_string(platform.last_pref()).as_deref() == Some(name.as_str()) {
                prefs::set_string(platform.last_pref(), "");
            }
            close(app);
        }
        Err(e) => show_error(app, e),
    }
}

/// Gives keyboard focus to the focused text box, or to the panel for its drawn controls.
pub fn sync_focus(app: &mut App) {
    let target = app.ui.focused_field().map_or(app.panel, |i| app.fields[i]);
    app.fx(Fx::Focus(target));
    flyout::redraw(app.panel);
}

/// Tab, Enter and Escape inside a text box. True when handled (the box doesn't see the key).
pub fn key(app: &mut App, i: usize, key: u16, shift: bool) -> bool {
    match key {
        k if k == VK_TAB.0 => {
            app.ui.focus = Some(Act::Field(i));
            app.ui.move_focus(shift);
            sync_focus(app);
        }
        k if k == VK_RETURN.0 => save(app),
        k if k == VK_ESCAPE.0 => close(app),
        _ => return false,
    }
    true
}

/// Ctrl+A: selects everything, as other Windows text boxes do.
pub fn select_all(app: &mut App, i: usize) {
    app.fx(Fx::Send(app.fields[i], EM_SETSEL, WPARAM(0), LPARAM(-1)));
}

/// Ctrl+Backspace: deletes the word before the caret, as in modern text boxes. A classic EDIT
/// would insert an invisible character instead. In the password box it clears everything before
/// the caret, since the word boundaries can't be seen.
pub fn delete_word(app: &mut App, i: usize) {
    let h = app.fields[i];
    let mut text = text_of(h);
    let (mut start, mut end) = (0u32, 0u32);
    unsafe {
        SendMessageW(
            h,
            EM_GETSEL,
            Some(WPARAM(&mut start as *mut u32 as usize)),
            Some(LPARAM(&mut end as *mut u32 as isize)),
        );
    }
    if start == end {
        let caret = (end as usize).min(text.len());
        start = if i == PASSWORD { 0 } else { word_start(&text[..caret]) as u32 };
    }
    wipe(&mut text);
    app.fx(Fx::Send(h, EM_SETSEL, WPARAM(start as usize), LPARAM(end as isize)));
    app.fx(Fx::Send(h, EM_REPLACESEL, WPARAM(1), LPARAM(w!("").as_ptr() as isize)));
}

/// Where the word ending at the end of `before` starts: trailing spaces, then the word itself.
fn word_start(before: &[u16]) -> usize {
    let space = |c: &u16| char::from_u32(*c as u32).is_some_and(char::is_whitespace);
    let mut i = before.len();
    while i > 0 && space(&before[i - 1]) {
        i -= 1;
    }
    while i > 0 && !space(&before[i - 1]) {
        i -= 1;
    }
    i
}
