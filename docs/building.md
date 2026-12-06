# Building from source

You need [Rust](https://rustup.rs) (stable, MSVC) and Visual Studio Build Tools with **Desktop development with C++**.
In PowerShell, from the project folder:

```powershell
. .\scripts\env.ps1
cargo build --release
```

`target\release\acriby-switch.exe` installs itself to `%LOCALAPPDATA%\Programs\AcribySwitch` when run. Start it
with `--portable` to run it where it is instead (a portable copy doesn't update itself).

## Tests

```powershell
cargo test
```

The tests run the app on hidden desktops against a stand-in Riot Client, Steam folder and Epic launcher folder, with
throwaway accounts, settings and update feeds, so they never touch your own and nothing appears on screen. They never
contact Riot, Valve or Epic, and never start or close the real launchers.

## How it works

- Riot accounts are Windows Credential Manager generic credentials named `AcribySwitch:<nickname>` (username and
  password); Steam and Epic accounts are `AcribySwitch-Steam:<nickname>` (the Steam account name) and
  `AcribySwitch-Epic:<nickname>` (the Epic account id), with no password. Settings live under
  `HKEY_CURRENT_USER\Software\AcribySwitch`.
- The Riot Client's location comes from Riot's install records in `%ProgramData%\Riot Games`. Sign-in uses Windows UI
  Automation (the interface screen readers use); no keystrokes are sent.
- Steam: its folder comes from `HKCU\Software\Valve\Steam\SteamPath`. Switching runs `steam.exe -shutdown` (ending
  Steam after 15 seconds if it is still running), sets `AutoLoginUser` and `RememberPassword` in that key, marks the
  account `MostRecent` and `AllowAutoLogin` in `config\loginusers.vdf`, and starts Steam.
- Epic Games: the remembered sign-in lives in `%LOCALAPPDATA%\EpicGamesLauncher\Saved\Config\Windows\GameUserSettings.ini`
  (and `WindowsEditor\GameUserSettings.ini` where present), and the account id in
  `HKCU\Software\Epic Games\Unreal Engine\Identifiers\AccountId`. Saving an account copies those files,
  DPAPI-encrypted, to `%LOCALAPPDATA%\AcribySwitch\Epic\<account id>`. Switching closes the launcher, re-saves the
  outgoing account's files, restores the chosen ones and starts the launcher through its `com.epicgames.launcher://`
  link.
- Updates come from this repository's latest GitHub release. Every 10 minutes the app reads where
  `github.com/<repo>/releases/latest` redirects (this doesn't count against the GitHub API's limit); only when that
  tag is newer does it ask the API for the release. `SHA256SUMS.txt` must carry a valid ECDSA P-256 signature from a
  key built into the app. The app installs the release by itself only when that signed list names a minimum version
  above the one running (`release.ps1 -Mandatory` sets it, and later releases keep it); clicking the version in
  Settings installs any newer release. The download must match its SHA-256 in the list and GitHub's digest. The new
  file is swapped in at once and the app restarts into it when its panel is closed and it isn't signing in.

## Releases

Releases are built, signed and published from the maintainer's PC with `scripts\release.ps1`.

Before the first Acriby Switch release, make a release key of your own with `scripts\new-release-key.ps1` and put its
public key in `RELEASE_KEYS` in `src/update.rs`, replacing the key carried over from AccountSwitcher, so only releases
you sign are installed.
