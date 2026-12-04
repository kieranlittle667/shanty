//! Passwords and API keys, held by the operating system: Windows Credential Manager, the macOS
//! Keychain, or the Secret Service on Linux. They are never written to Shanty's own files.

use keyring::{Entry, Error};
use shanty_api::Zeroizing;

const SERVICE: &str = "Shanty";

fn entry(server_id: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, server_id).map_err(|e| describe(&e))
}

fn describe(error: &Error) -> String {
    // The error's own text can quote what was stored, so only its kind is reported.
    match error {
        Error::NoStorageAccess(_) => "the system keychain is locked or unavailable".into(),
        Error::TooLong(..) => "it is too long for the system keychain".into(),
        Error::NoEntry => "nothing is saved".into(),
        _ => "the system keychain reported an error".into(),
    }
}

pub fn store(server_id: &str, secret: &str) -> Result<(), String> {
    entry(server_id)?.set_password(secret).map_err(|e| describe(&e))
}

/// `None` when nothing is saved for this server.
pub fn load(server_id: &str) -> Result<Option<Zeroizing<String>>, String> {
    match entry(server_id)?.get_password() {
        Ok(secret) => Ok(Some(Zeroizing::new(secret))),
        Err(Error::NoEntry) => Ok(None),
        Err(error) => Err(describe(&error)),
    }
}

pub fn forget(server_id: &str) -> Result<(), String> {
    match entry(server_id)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(error) => Err(describe(&error)),
    }
}
