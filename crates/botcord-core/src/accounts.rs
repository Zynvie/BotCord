//! Saved bot accounts. Tokens live in the system keyring; only the account's
//! id and display info are written to `accounts.toml`.

use std::{fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::{APP_ID, config_dir, presence::BotPresence};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAccount {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
    /// The status and activity last set for it.
    #[serde(default)]
    pub presence: BotPresence,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    /// The account to log in with on startup.
    pub current: Option<u64>,
    #[serde(default)]
    pub saved: Vec<SavedAccount>,
}

#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("could not read or write accounts.toml: {0}")]
    Io(#[from] io::Error),
    #[error("accounts.toml is not valid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("could not write accounts.toml: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("the system keyring is not available: {0}")]
    Keyring(#[from] keyring::Error),
}

impl Accounts {
    pub fn load() -> Result<Self, AccountsError> {
        match config_dir() {
            Some(dir) => Self::load_from(&dir.join("accounts.toml")),
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self) -> Result<(), AccountsError> {
        match config_dir() {
            Some(dir) => self.save_to(&dir.join("accounts.toml")),
            None => Ok(()),
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, AccountsError> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), AccountsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Adds or updates an account and makes it the current one. A known
    /// account keeps the presence set for it.
    pub fn set_current(&mut self, account: SavedAccount) {
        self.current = Some(account.id);
        match self.saved.iter_mut().find(|saved| saved.id == account.id) {
            Some(saved) => {
                let presence = std::mem::take(&mut saved.presence);
                *saved = SavedAccount { presence, ..account };
            }
            None => self.saved.push(account),
        }
    }

    /// The presence saved for an account, or the default.
    pub fn presence(&self, id: u64) -> BotPresence {
        self.saved.iter().find(|saved| saved.id == id).map(|saved| saved.presence.clone()).unwrap_or_default()
    }

    pub fn set_presence(&mut self, id: u64, presence: BotPresence) {
        if let Some(saved) = self.saved.iter_mut().find(|saved| saved.id == id) {
            saved.presence = presence;
        }
    }

    /// Brings a saved bot's name, picture and verified mark up to date.
    /// Gives whether anything changed.
    pub fn refresh(&mut self, id: u64, name: &str, avatar: Option<&str>, verified: bool) -> bool {
        let Some(saved) = self.saved.iter_mut().find(|saved| saved.id == id) else { return false };
        if saved.name == name && saved.avatar.as_deref() == avatar && saved.verified == verified {
            return false;
        }
        saved.name = name.to_owned();
        saved.avatar = avatar.map(str::to_owned);
        saved.verified = verified;
        true
    }

    /// Forgets an account entirely; it no longer shows in the switcher.
    pub fn remove(&mut self, id: u64) {
        self.saved.retain(|saved| saved.id != id);
        if self.current == Some(id) {
            self.current = None;
        }
    }
}

fn token_entry(account_id: u64) -> Result<keyring::Entry, AccountsError> {
    Ok(keyring::Entry::new(APP_ID, &account_id.to_string())?)
}

pub fn load_token(account_id: u64) -> Result<String, AccountsError> {
    Ok(token_entry(account_id)?.get_password()?)
}

pub fn save_token(account_id: u64, token: &str) -> Result<(), AccountsError> {
    Ok(token_entry(account_id)?.set_password(token)?)
}

pub fn delete_token(account_id: u64) -> Result<(), AccountsError> {
    match token_entry(account_id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_empty() {
        let path = std::env::temp_dir().join("botcord-test-missing/accounts.toml");
        assert_eq!(Accounts::load_from(&path).unwrap(), Accounts::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("botcord-test-{}", std::process::id()));
        let path = dir.join("accounts.toml");

        let mut accounts = Accounts::default();
        accounts.set_current(SavedAccount { id: 1, name: "One".into(), avatar: None, verified: false, presence: BotPresence::default() });
        accounts.set_current(SavedAccount { id: 2, name: "Two".into(), avatar: Some("abc".into()), verified: false, presence: BotPresence::default() });
        accounts.set_current(SavedAccount { id: 1, name: "One renamed".into(), avatar: None, verified: false, presence: BotPresence::default() });
        accounts.save_to(&path).unwrap();

        let loaded = Accounts::load_from(&path).unwrap();
        assert_eq!(loaded.current, Some(1));
        assert_eq!(loaded.saved.len(), 2);
        assert_eq!(loaded.saved[0].name, "One renamed");
        fs::remove_dir_all(dir).unwrap();
    }
}
