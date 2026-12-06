//! One account switch. Riot: close any running Riot game and the Riot Client, start the client
//! (told to open a game after sign-in when one is chosen), fill in the sign-in form and press sign
//! in. Steam and Epic: close the launcher's running games and the launcher, point it at the chosen
//! account's remembered sign-in and start it again. Runs on a worker thread with COM initialized.

use std::process::Command;
use std::time::Duration;

use crate::creds::Store;
use crate::platform::Platform;
use crate::procs::{self, Process};
pub use crate::procs::Running;
use crate::signin::{Automation, WaitError};
use crate::{epic, profile, riot, steam};

/// How long the client gets to show its sign-in screen (it may update itself first).
pub const SIGNIN_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a game gets to close normally before it is ended.
pub const GAME_GRACE: Duration = Duration::from_secs(8);

/// Riot games running now: processes inside an installed game's folder, plus known game
/// executables wherever they run. Never includes the Riot Client or Vanguard. One pass over one
/// process snapshot. A test profile only sees games in its own records, never the user's.
fn running_riot_games() -> Vec<Running> {
    let games = riot::installed_games();
    let anywhere = profile::name().is_none();
    let found = procs::scan(|_| true).into_iter().filter_map(|p| {
        let name = match games.iter().find(|g| p.inside(&g.dir)) {
            Some(g) => g.name.clone(),
            None => riot::KNOWN_GAME_EXES.iter().find(|(exe, _)| anywhere && p.is(&[exe]))?.1.to_string(),
        };
        Some((name, p))
    });
    procs::group(found)
}

/// The launcher's games running now, which switching its account closes.
pub fn running_games(platform: Platform) -> Vec<Running> {
    match platform {
        Platform::Riot => running_riot_games(),
        Platform::Steam => steam::running_games(),
        Platform::Epic => epic::running_games(),
    }
}

/// "VALORANT", "VALORANT and League of Legends", "A, B and C".
pub fn names(games: &[Running]) -> String {
    let n: Vec<&str> = games.iter().map(|g| g.name.as_str()).collect();
    match n.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Closes the launcher's running games, or says which didn't close.
fn close_games(platform: Platform) -> Result<(), String> {
    let games = running_games(platform);
    let names_of_games = names(&games);
    let game_procs: Vec<Process> = games.into_iter().flat_map(|g| g.procs).collect();
    if procs::close(&game_procs, GAME_GRACE) {
        Ok(())
    } else {
        Err(format!("{names_of_games} didn't close, so the account wasn't switched."))
    }
}

/// Switches `platform` to the saved account `nickname`. `launch` is a Riot game's id
/// (`valorant.live`) for the Riot Client to open once the account is signed in, or None.
pub fn run(platform: Platform, nickname: &str, launch: Option<&str>) -> Result<(), String> {
    let store = Store::for_platform(platform);
    let gone = || "This account is no longer saved.".to_string();
    match platform {
        Platform::Riot => run_riot(&store, nickname, launch),
        Platform::Steam => {
            let account = store.username(nickname).ok_or_else(gone)?;
            let install = steam::locate()?;
            close_games(platform)?;
            if !steam::close(&install) {
                return Err("Steam didn't close, so the account wasn't switched.".into());
            }
            steam::sign_in(&install, &account)
        }
        Platform::Epic => {
            let id = store.username(nickname).ok_or_else(gone)?;
            let saved: Vec<String> = store.list().into_iter().map(|a| a.username).collect();
            close_games(platform)?;
            epic::switch(&id, &saved)
        }
    }
}

fn run_riot(store: &Store, nickname: &str, launch: Option<&str>) -> Result<(), String> {
    let gone = || "This account is no longer saved.".to_string();
    let username = store.username(nickname).ok_or_else(gone)?;
    let exe = riot::client_path().ok_or("Couldn't find the Riot Client. Is it installed?")?;
    let dir = riot::client_dir(&exe).ok_or("Couldn't find the Riot Client's folder.")?;

    close_games(Platform::Riot)?;
    // The client keeps no unsaved work, and closing its window only hides it in the tray.
    if !procs::close(&procs::find(riot::CLIENT_EXES, &dir), Duration::ZERO) {
        return Err("The Riot Client didn't close, so the account wasn't switched.".into());
    }
    let mut client = Command::new(&exe);
    client.current_dir(&dir);
    if let Some(args) = launch.and_then(riot::launch_args) {
        client.args(args);
    }
    client.spawn().map_err(|e| format!("Couldn't start the Riot Client ({e})."))?;

    let ui = Automation::new()?;
    let windows = || procs::windows_of(&procs::find(riot::CLIENT_UI_EXES, &dir));
    let form = ui.wait_for_form(windows, SIGNIN_TIMEOUT).map_err(|e| match e {
        WaitError::Timeout { window: true } => {
            "The Riot Client didn't show its sign-in screen. If it signed straight in, \
            sign out in the client and untick \"Stay signed in\", then switch again."
                .to_string()
        }
        WaitError::Timeout { window: false } => "The Riot Client didn't open within 2 minutes.".to_string(),
    })?;
    let form = ui.settled(form).ok_or("The Riot sign-in screen closed before it could be filled in.")?;

    // Never act while a game runs, even if something started one in the meantime.
    let started = running_riot_games();
    if !started.is_empty() {
        return Err(format!("{} is running, so nothing was filled in.", names(&started)));
    }
    let password = store.password(nickname).ok_or_else(gone)?;
    ui.fill_and_submit(&form, &username, &password)
}
