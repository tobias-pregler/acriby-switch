//! Steam: where it is installed, the accounts it remembers, and telling it which one to sign in
//! to next.
//!
//! No password is stored or typed. Steam keeps its own "Remember me" sign-in for every account
//! that ticked it, listed in `config\loginusers.vdf`. Switching closes Steam, names the account in
//! `AutoLoginUser` (HKCU\Software\Valve\Steam), marks it most recent and allowed to sign in
//! automatically in loginusers.vdf, and starts Steam again. An account Steam doesn't remember
//! opens Steam's sign-in screen with that account name filled in.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::procs::{self, Running};
use crate::{prefs, profile};

/// Steam's own processes, found inside its folder. `steamservice.exe` runs as a Windows service
/// and is left alone.
pub const CLIENT_EXES: &[&str] =
    &["steam.exe", "steamwebhelper.exe", "steamerrorreporter.exe", "gameoverlayui.exe", "gameoverlayui64.exe"];
/// How long Steam gets to shut down by itself before it is ended.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(15);

/// Steam's folder, from `SteamPath` (Steam writes it with forward slashes).
pub fn steam_dir() -> Option<PathBuf> {
    let p = prefs::get_string_at(&profile::steam_key(), "SteamPath")?;
    let p = PathBuf::from(p.replace('/', "\\"));
    p.is_dir().then_some(p)
}

/// `steam.exe`, from `SteamExe` or else in Steam's folder.
pub fn steam_exe(dir: &Path) -> Option<PathBuf> {
    prefs::get_string_at(&profile::steam_key(), "SteamExe")
        .map(|p| PathBuf::from(p.replace('/', "\\")))
        .filter(|p| p.is_file())
        .or_else(|| Some(dir.join("steam.exe")).filter(|p| p.is_file()))
}

fn login_users_path(dir: &Path) -> PathBuf {
    dir.join(r"config\loginusers.vdf")
}

/// An account Steam has signed in to on this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// The SteamID64.
    pub id: String,
    /// The name used to sign in.
    pub account: String,
    /// The public display name.
    pub persona: String,
    /// Steam remembers its sign-in ("Remember me" was ticked), so switching needs no password.
    pub remembered: bool,
}

/// The accounts in loginusers.vdf, in the order Steam lists them. Empty when Steam isn't installed
/// or the file can't be read.
pub fn users() -> Vec<User> {
    let Some(dir) = steam_dir() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(login_users_path(&dir)) else { return Vec::new() };
    users_in(&text)
}

pub fn users_in(text: &str) -> Vec<User> {
    let Some(doc) = vdf::parse(text) else { return Vec::new() };
    let Some(vdf::Vdf::Map(users)) = vdf::get(&doc, "users") else { return Vec::new() };
    users
        .iter()
        .filter_map(|(id, v)| {
            let account = v.get("AccountName")?.str()?.to_string();
            (!account.is_empty()).then(|| User {
                id: id.clone(),
                persona: v.get("PersonaName").and_then(vdf::Vdf::str).unwrap_or("").to_string(),
                remembered: v.get("RememberPassword").and_then(vdf::Vdf::str) == Some("1"),
                account,
            })
        })
        .collect()
}

/// loginusers.vdf with `account` marked as the one to sign in to: MostRecent on it alone, and
/// AllowAutoLogin on it. Returns the new text and whether Steam remembers that account, or None
/// when the text can't be read as VDF (then it must be left as it is).
pub fn select_in(text: &str, account: &str) -> Option<(String, bool)> {
    let mut doc = vdf::parse(text)?;
    let mut remembered = false;
    if let Some(vdf::Vdf::Map(users)) = vdf::get_mut(&mut doc, "users") {
        for (_, user) in users.iter_mut() {
            let ours = user.get("AccountName").and_then(vdf::Vdf::str).is_some_and(|a| a.eq_ignore_ascii_case(account));
            if ours {
                remembered = user.get("RememberPassword").and_then(vdf::Vdf::str) == Some("1");
                user.set("AllowAutoLogin", "1");
            }
            if user.get("MostRecent").is_some() || ours {
                user.set("MostRecent", if ours { "1" } else { "0" });
            }
        }
    }
    Some((vdf::write(&doc), remembered))
}

/// Every library's `steamapps\common`, where installed games live: Steam's own folder and those
/// in `steamapps\libraryfolders.vdf`.
pub fn library_common_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![dir.join(r"steamapps\common")];
    let text = std::fs::read_to_string(dir.join(r"steamapps\libraryfolders.vdf")).unwrap_or_default();
    if let Some(doc) = vdf::parse(&text) {
        let folders = vdf::get(&doc, "libraryfolders").or_else(|| vdf::get(&doc, "LibraryFolders"));
        if let Some(vdf::Vdf::Map(entries)) = folders {
            for (_, v) in entries {
                // Current format: a block with "path"; older: the path itself.
                let path = match v {
                    vdf::Vdf::Map(_) => v.get("path").and_then(vdf::Vdf::str),
                    vdf::Vdf::Str(s) if s.contains(':') => Some(s.as_str()),
                    vdf::Vdf::Str(_) => None,
                };
                if let Some(p) = path {
                    let common = PathBuf::from(p.replace('/', "\\")).join(r"steamapps\common");
                    let lower = |p: &Path| p.to_string_lossy().to_lowercase();
                    if !out.iter().any(|o| lower(o) == lower(&common)) {
                        out.push(common);
                    }
                }
            }
        }
    }
    out
}

/// Steam games running now: processes inside a library's `steamapps\common`, named by their game's
/// folder. Never includes Steam itself.
pub fn running_games() -> Vec<Running> {
    let Some(dir) = steam_dir() else { return Vec::new() };
    let commons = library_common_dirs(&dir);
    let found = procs::scan(|_| true).into_iter().filter_map(|p| {
        let image = p.image.clone()?;
        let name = commons.iter().filter(|c| p.inside(c)).find_map(|c| procs::folder_below(c, &image))?;
        Some((name, p))
    });
    procs::group(found)
}

/// Where Steam is: its folder and `steam.exe`.
pub struct Install {
    pub dir: PathBuf,
    pub exe: PathBuf,
}

pub fn locate() -> Result<Install, String> {
    let dir = steam_dir().ok_or("Couldn't find Steam. Is it installed?")?;
    let exe = steam_exe(&dir).ok_or("Couldn't find steam.exe in Steam's folder.")?;
    Ok(Install { dir, exe })
}

/// Closes Steam: asks it to shut down (it signs out of its servers cleanly that way), then ends
/// whatever is still running after a while. True when it is gone.
pub fn close(steam: &Install) -> bool {
    let running = procs::find(CLIENT_EXES, &steam.dir);
    if running.is_empty() {
        return true;
    }
    if running.iter().any(|p| p.is(&["steam.exe"])) {
        let _ = Command::new(&steam.exe).arg("-shutdown").current_dir(&steam.dir).spawn();
    }
    procs::close(&running, SHUTDOWN_GRACE)
}

/// With Steam closed: makes `account` the one Steam signs in to, then starts Steam.
pub fn sign_in(steam: &Install, account: &str) -> Result<(), String> {
    let key = profile::steam_key();
    prefs::set_string_at(&key, "AutoLoginUser", account);
    prefs::set_dword_at(&key, "RememberPassword", 1);
    let path = login_users_path(&steam.dir);
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Some((new, _)) = select_in(&text, account) {
            if new != text {
                let tmp = path.with_extension("vdf.acriby-tmp");
                std::fs::write(&tmp, new)
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .map_err(|e| format!("Couldn't update Steam's account list ({e})."))?;
            }
        }
    }
    Command::new(&steam.exe)
        .current_dir(&steam.dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't start Steam ({e})."))
}

/// Steam's KeyValues text format: quoted (or bare) keys, each followed by a quoted value or a
/// `{ ... }` block. Enough of it for loginusers.vdf and libraryfolders.vdf.
pub mod vdf {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum Vdf {
        Str(String),
        Map(Vec<(String, Vdf)>),
    }

    impl Vdf {
        /// A child by key, ignoring case as Steam does.
        pub fn get(&self, key: &str) -> Option<&Vdf> {
            match self {
                Vdf::Map(m) => get(m, key),
                Vdf::Str(_) => None,
            }
        }
        pub fn str(&self) -> Option<&str> {
            match self {
                Vdf::Str(s) => Some(s),
                Vdf::Map(_) => None,
            }
        }
        /// Sets a child's value, adding it at the end when it is missing.
        pub fn set(&mut self, key: &str, value: &str) {
            if let Vdf::Map(m) = self {
                match m.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                    Some((_, v)) => *v = Vdf::Str(value.to_string()),
                    None => m.push((key.to_string(), Vdf::Str(value.to_string()))),
                }
            }
        }
    }

    pub fn get<'a>(m: &'a [(String, Vdf)], key: &str) -> Option<&'a Vdf> {
        m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }

    pub fn get_mut<'a>(m: &'a mut [(String, Vdf)], key: &str) -> Option<&'a mut Vdf> {
        m.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
    }

    /// The document's top-level entries, or None for anything malformed, nested deeper than 16 or
    /// larger than 4 MiB.
    pub fn parse(text: &str) -> Option<Vec<(String, Vdf)>> {
        if text.len() > 4 * 1024 * 1024 {
            return None;
        }
        let mut p = Parser { s: text.trim_start_matches('\u{FEFF}').chars().collect(), pos: 0 };
        let out = p.entries(0)?;
        p.space();
        (p.pos == p.s.len()).then_some(out)
    }

    struct Parser {
        s: Vec<char>,
        pos: usize,
    }

    enum Token {
        Text(String),
        Open,
        Close,
    }

    impl Parser {
        fn space(&mut self) {
            loop {
                while self.s.get(self.pos).is_some_and(|c| c.is_whitespace()) {
                    self.pos += 1;
                }
                if self.s.get(self.pos) == Some(&'/') && self.s.get(self.pos + 1) == Some(&'/') {
                    while self.s.get(self.pos).is_some_and(|c| *c != '\n') {
                        self.pos += 1;
                    }
                    continue;
                }
                break;
            }
        }

        fn token(&mut self) -> Option<Option<Token>> {
            self.space();
            let Some(&c) = self.s.get(self.pos) else { return Some(None) };
            self.pos += 1;
            Some(Some(match c {
                '{' => Token::Open,
                '}' => Token::Close,
                '"' => {
                    let mut out = String::new();
                    loop {
                        let c = *self.s.get(self.pos)?;
                        self.pos += 1;
                        match c {
                            '"' => break,
                            '\\' => {
                                let e = *self.s.get(self.pos)?;
                                self.pos += 1;
                                out.push(match e {
                                    'n' => '\n',
                                    't' => '\t',
                                    other => other,
                                });
                            }
                            c => out.push(c),
                        }
                    }
                    Token::Text(out)
                }
                c => {
                    let mut out = String::from(c);
                    while let Some(&c) = self.s.get(self.pos) {
                        if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                            break;
                        }
                        out.push(c);
                        self.pos += 1;
                    }
                    Token::Text(out)
                }
            }))
        }

        /// Entries until the end of the text (depth 0) or a closing brace (deeper).
        fn entries(&mut self, depth: u32) -> Option<Vec<(String, Vdf)>> {
            if depth > 16 {
                return None;
            }
            let mut out = Vec::new();
            loop {
                let key = match self.token()? {
                    None if depth == 0 => return Some(out),
                    Some(Token::Close) if depth > 0 => return Some(out),
                    Some(Token::Text(k)) => k,
                    _ => return None,
                };
                let value = match self.token()?? {
                    Token::Text(v) => Vdf::Str(v),
                    Token::Open => Vdf::Map(self.entries(depth + 1)?),
                    Token::Close => return None,
                };
                // A platform condition such as [$WIN32] may follow a value; it applies on Windows.
                let mark = self.pos;
                self.space();
                if self.s.get(self.pos) == Some(&'[') {
                    while self.s.get(self.pos).is_some_and(|c| *c != ']') {
                        self.pos += 1;
                    }
                    self.pos += 1;
                } else {
                    self.pos = mark;
                }
                out.push((key, value));
            }
        }
    }

    fn quote(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('"');
    }

    /// Writes entries the way Steam does: tabs for indents, two tabs between key and value.
    pub fn write(entries: &[(String, Vdf)]) -> String {
        fn block(entries: &[(String, Vdf)], depth: usize, out: &mut String) {
            for (k, v) in entries {
                out.push_str(&"\t".repeat(depth));
                quote(k, out);
                match v {
                    Vdf::Str(s) => {
                        out.push_str("\t\t");
                        quote(s, out);
                        out.push('\n');
                    }
                    Vdf::Map(m) => {
                        out.push('\n');
                        out.push_str(&"\t".repeat(depth));
                        out.push_str("{\n");
                        block(m, depth + 1, out);
                        out.push_str(&"\t".repeat(depth));
                        out.push_str("}\n");
                    }
                }
            }
        }
        let mut out = String::new();
        block(entries, 0, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGIN_USERS: &str = "\"users\"\n{\n\t\"76561190000000001\"\n\t{\n\t\t\"AccountName\"\t\t\"main_acc\"\n\t\t\"PersonaName\"\t\t\"Main \\\"Q\\\"\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"1700000000\"\n\t}\n\t\"76561190000000002\"\n\t{\n\t\t\"AccountName\"\t\t\"Alt_Acc\"\n\t\t\"PersonaName\"\t\t\"Alt\"\n\t\t\"RememberPassword\"\t\t\"1\"\n\t\t\"MostRecent\"\t\t\"0\"\n\t}\n\t\"76561190000000003\"\n\t{\n\t\t\"AccountName\"\t\t\"forgotten\"\n\t\t\"PersonaName\"\t\t\"Old\"\n\t\t\"RememberPassword\"\t\t\"0\"\n\t}\n}\n";

    #[test]
    fn reads_the_accounts_steam_remembers() {
        let users = users_in(LOGIN_USERS);
        assert_eq!(users.len(), 3);
        assert_eq!(users[0].account, "main_acc");
        assert_eq!(users[0].persona, "Main \"Q\"");
        assert!(users[1].remembered);
        assert!(!users[2].remembered);
    }

    #[test]
    fn selecting_an_account_moves_most_recent_and_allows_auto_login() {
        let (text, remembered) = select_in(LOGIN_USERS, "alt_acc").unwrap();
        assert!(remembered);
        let doc = vdf::parse(&text).unwrap();
        let users = vdf::get(&doc, "users").unwrap();
        let main = users.get("76561190000000001").unwrap();
        let alt = users.get("76561190000000002").unwrap();
        assert_eq!(main.get("MostRecent").unwrap().str(), Some("0"));
        assert_eq!(alt.get("MostRecent").unwrap().str(), Some("1"));
        assert_eq!(alt.get("AllowAutoLogin").unwrap().str(), Some("1"));
        // Everything else is kept as it was.
        assert_eq!(main.get("Timestamp").unwrap().str(), Some("1700000000"));
        assert_eq!(users_in(&text)[0].persona, "Main \"Q\"");
        let (_, remembered) = select_in(LOGIN_USERS, "forgotten").unwrap();
        assert!(!remembered);
    }

    #[test]
    fn writing_what_was_read_gives_the_same_document() {
        let doc = vdf::parse(LOGIN_USERS).unwrap();
        assert_eq!(vdf::write(&doc), LOGIN_USERS);
    }

    #[test]
    fn malformed_text_is_refused_rather_than_rewritten() {
        assert!(select_in("\"users\"\n{\n\t\"1\"\n\t{\n", "x").is_none());
        assert!(vdf::parse("\"a\" }").is_none());
    }

    #[test]
    fn library_folders_in_both_formats() {
        let doc = vdf::parse(
            "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"730\"\t\t\"123\"\n\t\t}\n\t}\n\t\"contentstatsid\"\t\t\"-1\"\n\t\"1\"\t\t\"E:\\\\Games\\\\Steam\"\n}\n",
        )
        .unwrap();
        let folders = vdf::get(&doc, "libraryfolders").unwrap();
        assert_eq!(folders.get("0").unwrap().get("path").unwrap().str(), Some(r"D:\SteamLibrary"));
        assert_eq!(folders.get("1").unwrap().str(), Some(r"E:\Games\Steam"));
    }

    #[test]
    fn conditions_and_comments_are_skipped() {
        let doc = vdf::parse("// a comment\n\"a\" { \"b\" \"1\" [$WIN32] \"c\" \"2\" }").unwrap();
        assert_eq!(vdf::get(&doc, "a").unwrap().get("c").unwrap().str(), Some("2"));
    }

    #[test]
    fn the_game_folder_below_a_library() {
        let common = Path::new(r"D:\SteamLibrary\steamapps\common");
        let image = Path::new(r"d:\steamlibrary\steamapps\common\Some Game\bin\game.exe");
        assert_eq!(procs::folder_below(common, image).as_deref(), Some("Some Game"));
        assert_eq!(procs::folder_below(common, Path::new(r"D:\SteamLibrary\steamapps\common\x.exe")), None);
    }
}
