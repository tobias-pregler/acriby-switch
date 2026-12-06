//! Acriby Switch: signs Riot, Steam and the Epic Games Launcher in to a saved account, chosen in a
//! tray flyout.
//!
//! Everything here wraps Windows (Credential Manager, processes, UI Automation, registry,
//! WinHTTP) or reads Riot's records; the end-to-end tests in `tests/` drive it through the app.

pub mod accounts;
pub mod creds;
pub mod install;
pub mod json;
pub mod prefs;
pub mod procs;
pub mod platform;
pub mod profile;
pub mod riot;
pub mod signin;
pub mod steam;
pub mod epic;
pub mod switch;
pub mod update;
