# Acriby Switch

**Switch between your Riot, Steam and Epic Games accounts in one click.**

Save your accounts once, then pick one from the taskbar. Acriby Switch closes the game and the launcher, then signs
the launcher back in as the account you picked, so you don't have to type a username and password again. For Riot,
it can also start VALORANT, League of Legends or Teamfight Tactics for you once you're in.

<p>
  <img src="docs/flyout.png" width="320" alt="The Acriby Switch panel: saved accounts grouped under Riot, Steam and Epic Games with the last used one in each marked, Add account, Import Steam accounts, Settings, and a choice of Riot game to open: None, VAL, LOL or TFT">
  <img src="docs/settings.png" width="320" alt="Acriby Switch settings: theme, accent colour, Show usernames, Ask before closing a game, Start with Windows, the version number and Quit">
</p>

## Download

You need Windows 10 or 11 and at least one of: the Riot Client, Steam, the Epic Games Launcher.

1. Download the `.exe` from the [latest release](https://github.com/tobias-pregler/acriby-switch/releases/latest).
2. Open it. If Windows shows **Windows protected your PC**, click **More info**, then **Run anyway**. Windows shows
   this for apps from small developers that haven't paid for a code-signing certificate.
3. That's it. Acriby Switch installs itself, starts, and adds its icon to the taskbar, next to the clock. You can
   delete the file you downloaded.

## How to use it

Click the Acriby Switch icon on the taskbar to open it. If you can't see the icon, click the small arrow next to
the clock.

- **Add an account:** click **Add account**, pick the launcher (**Riot**, **Steam** or **Epic**) and give the account
  a nickname you'll recognise (like "Main" or "Smurf"). Then:
  - **Riot:** enter its Riot username and password.
  - **Steam:** enter the name you sign in to Steam with. No password is saved: Steam remembers it. If Steam doesn't
    remember the account yet, it asks for the password the first time you switch to it; tick **Remember me** and you
    won't be asked again.
  - **Epic Games:** first sign in to the Epic Games Launcher as that account with **Remember me** ticked, then save.
    Acriby Switch keeps a copy of that sign-in. Repeat for each Epic account.
- **Import Steam accounts:** if Steam already remembers accounts you haven't saved, **Import Steam accounts** adds them
  all at once, named after their Steam profile names.
- **Switch:** click an account. The green dot shows the account you used last on each launcher.
- **Open a Riot game straight away:** under **Riot opens**, pick **VAL**, **LOL** or **TFT** before you click a Riot
  account. Pick **None** to stop at the Riot Client.
- **Change or remove an account:** click the pencil next to it.
- **Settings:** choose a light or dark look and a colour, hide usernames (handy when streaming), and choose whether
  it starts with Windows.

Good to know:

- Switching closes the launcher and any of its games that are running, without asking. Turn on **Ask before closing a
  game** in Settings if you'd rather be asked first.
- **Riot:** if Riot asks for anything after your password, such as a captcha or a verification code, you complete it
  yourself. **Stay signed in** is always left unticked, so the next person to open the Riot Client isn't signed in as
  you.
- **Epic Games:** the launcher renews its sign-in from time to time. Acriby Switch saves the renewed sign-in each time
  you switch away from an account, so keep switching through Acriby Switch rather than signing out in the launcher.
  If an Epic account ever asks you to sign in again, sign in, then open it with the pencil and click **Save**.

## Updates

Acriby Switch never moves you to a new version on its own, except for an important update, which installs in the
background. To get the newest version any time, open **Settings** and click the version number.

## Privacy

Your Riot passwords are kept by Windows on your PC, and Acriby Switch only ever enters them into the Riot Client.
Steam and Epic passwords are never seen or saved: Steam keeps its own remembered sign-ins, and the copies of Epic
sign-ins are encrypted by Windows so only your Windows account on this PC can read them. Acriby Switch doesn't collect
anything about you.

## Uninstall

1. Open Acriby Switch, go to **Settings**, turn off **Start with Windows**, then click **Quit**.
2. Press **Win + R**, paste `%LOCALAPPDATA%\Programs\AcribySwitch`, press Enter, and delete the folder that opens.
3. To remove your saved accounts too: open **Credential Manager** from the Start menu, choose **Windows
   Credentials**, and remove the entries starting with `AcribySwitch`. Then delete `%LOCALAPPDATA%\AcribySwitch`,
   which holds the saved Epic sign-ins.

## Questions and problems

Something not working? [Report it here](https://github.com/tobias-pregler/acriby-switch/issues). If you've found a
security problem, please follow [SECURITY.md](SECURITY.md) instead of posting it publicly.

Developers: see [building from source](docs/building.md).

## Licence

Acriby Switch is free and open source under the [MIT licence](LICENSE). It started from
[AccountSwitcher](https://github.com/ahizechi/AccountSwitcher) by ahizechi. It uses the
[Geist](https://vercel.com/font) font under the [SIL Open Font License](assets/Geist-OFL.txt).

Acriby Switch isn't made or endorsed by Riot Games, Valve or Epic Games. Riot Games, VALORANT, League of Legends and
Teamfight Tactics are trademarks of Riot Games, Inc. Steam is a trademark of Valve Corporation. Epic Games is a
trademark of Epic Games, Inc.
