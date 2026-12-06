//! The launchers Acriby Switch signs in to. Each keeps its own saved accounts (a credential prefix
//! of its own) and remembers its own last-used account, since each launcher is signed in to one
//! account at a time independently of the others.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Platform {
    #[default]
    Riot,
    Steam,
    Epic,
}

impl Platform {
    /// In the order the panel lists them.
    pub const ALL: [Platform; 3] = [Platform::Riot, Platform::Steam, Platform::Epic];

    pub fn index(self) -> usize {
        match self {
            Platform::Riot => 0,
            Platform::Steam => 1,
            Platform::Epic => 2,
        }
    }

    pub fn from_index(i: usize) -> Option<Platform> {
        Self::ALL.get(i).copied()
    }

    /// The launcher's name, as headings and messages show it.
    pub fn name(self) -> &'static str {
        match self {
            Platform::Riot => "Riot",
            Platform::Steam => "Steam",
            Platform::Epic => "Epic Games",
        }
    }

    /// A short label for choices.
    pub fn short(self) -> &'static str {
        match self {
            Platform::Riot => "Riot",
            Platform::Steam => "Steam",
            Platform::Epic => "Epic",
        }
    }

    /// What follows the app's credential prefix for this launcher's accounts ("" for Riot, whose
    /// accounts use the prefix as it is).
    pub fn tag(self) -> &'static str {
        match self {
            Platform::Riot => "",
            Platform::Steam => "Steam",
            Platform::Epic => "Epic",
        }
    }

    /// The setting holding the nickname of the account last switched to.
    pub fn last_pref(self) -> &'static str {
        match self {
            Platform::Riot => crate::prefs::LAST_ACCOUNT,
            Platform::Steam => crate::prefs::LAST_STEAM_ACCOUNT,
            Platform::Epic => crate::prefs::LAST_EPIC_ACCOUNT,
        }
    }

    /// Whether accounts carry a password the app types in (Riot). Steam and Epic sign in from what
    /// the launcher itself remembers.
    pub fn needs_password(self) -> bool {
        self == Platform::Riot
    }

    /// The label of the form's second box, or None when this launcher's form doesn't have one.
    pub fn username_label(self) -> Option<&'static str> {
        match self {
            Platform::Riot => Some("Riot username"),
            Platform::Steam => Some("Steam account name"),
            Platform::Epic => None,
        }
    }
}
