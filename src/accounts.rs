//! Account nicknames, their Credential Manager target names, and input validation.

pub const MAX_NICKNAME: usize = 40;
/// Credential Manager allows 513 characters; Riot usernames are far shorter.
pub const MAX_USERNAME: usize = 256;
/// Credential Manager allows 2,560 bytes of secret (1,280 UTF-16 units).
pub const MAX_PASSWORD: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    NicknameEmpty,
    NicknameTooLong,
    NicknameTaken,
    UsernameEmpty,
    UsernameTooLong,
    PasswordEmpty,
    PasswordTooLong,
    ControlCharacter,
}

impl Invalid {
    pub fn message(self) -> &'static str {
        match self {
            Invalid::NicknameEmpty => "Enter a nickname for this account.",
            Invalid::NicknameTooLong => "Keep the nickname to 40 characters or fewer.",
            Invalid::NicknameTaken => "Another saved account already uses this nickname.",
            Invalid::UsernameEmpty => "Enter the account name.",
            Invalid::UsernameTooLong => "That username is too long.",
            Invalid::PasswordEmpty => "Enter the password.",
            Invalid::PasswordTooLong => "That password is too long.",
            Invalid::ControlCharacter => "Nicknames and usernames can't contain tabs or line breaks.",
        }
    }
}

pub fn target_for(prefix: &str, nickname: &str) -> String {
    format!("{prefix}{nickname}")
}

/// The nickname in a target name, or None for a credential that is not ours.
pub fn nickname_from_target<'a>(prefix: &str, target: &'a str) -> Option<&'a str> {
    target.strip_prefix(prefix).filter(|n| !n.is_empty())
}

/// Checks the add/edit form. Nickname and username are compared after trimming (the caller
/// stores the trimmed values); the password is never trimmed. `password_len` is None when
/// editing and the password field was left blank (keep the saved one). With `password_required`
/// false (Steam and Epic accounts) the password isn't checked at all. `editing` is the
/// nickname being edited, which may keep its own name.
pub fn validate(
    nickname: &str,
    username: &str,
    password_len: Option<usize>,
    existing: &[String],
    editing: Option<&str>,
    password_required: bool,
) -> Result<(), Invalid> {
    let nickname = nickname.trim();
    let username = username.trim();
    if nickname.is_empty() {
        return Err(Invalid::NicknameEmpty);
    }
    if nickname.chars().count() > MAX_NICKNAME {
        return Err(Invalid::NicknameTooLong);
    }
    if nickname.chars().chain(username.chars()).any(char::is_control) {
        return Err(Invalid::ControlCharacter);
    }
    // Two nicknames that differ only in case would look like the same account in the panel.
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let renamed_onto_other = existing.iter().any(|e| same(e, nickname) && !editing.is_some_and(|ed| same(ed, e)));
    if renamed_onto_other {
        return Err(Invalid::NicknameTaken);
    }
    if username.is_empty() {
        return Err(Invalid::UsernameEmpty);
    }
    if username.chars().count() > MAX_USERNAME {
        return Err(Invalid::UsernameTooLong);
    }
    if !password_required {
        return Ok(());
    }
    match password_len {
        Some(0) => Err(Invalid::PasswordEmpty),
        Some(n) if n > MAX_PASSWORD => Err(Invalid::PasswordTooLong),
        None if editing.is_none() => Err(Invalid::PasswordEmpty),
        _ => Ok(()),
    }
}
