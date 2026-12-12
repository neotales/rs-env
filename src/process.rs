//! Read-only access to the process environment. For child-only changes, use
//! [`std::process::Command::env`] and [`std::process::Command::env_remove`].

use crate::environment::valid_key;
use crate::{EnvError, Environment, Platform, Result};

/// Reads a Unicode variable, including an empty value. Returns `None` for
/// invalid keys, missing bindings, or non-Unicode values.
#[must_use]
pub fn get_var(key: &str) -> Option<String> {
    valid_key(key).then(|| std::env::var(key).ok()).flatten()
}

/// Tests for a binding, including empty or non-Unicode values.
/// An invalid key never matches.
#[must_use]
pub fn has_var(key: &str) -> bool {
    valid_key(key) && std::env::var_os(key).is_some()
}

/// Tests for a nonempty entry in the process PATH using host rules.
/// An absent or non-Unicode PATH never matches.
#[must_use]
pub fn has_path(entry: &str) -> bool {
    let platform = Platform::host();
    get_var(platform.path_key()).is_some_and(|value| platform.has_path(&value, entry))
}

/// Captures the process environment as Unicode text, including empty values.
///
/// # Errors
///
/// Returns [`EnvError::NonUnicode`] for a non-Unicode key or value.
/// Any pair rejected by [`Environment::insert`] also fails the snapshot.
/// Use [`std::env::vars_os`] when you need native fidelity.
pub fn vars() -> Result<Environment> {
    let mut snapshot = Environment::new(Platform::host());
    for (key, value) in std::env::vars_os() {
        let key = key.into_string().map_err(|_| EnvError::NonUnicode)?;
        let value = value.into_string().map_err(|_| EnvError::NonUnicode)?;
        snapshot.insert(key, value)?;
    }
    Ok(snapshot)
}

/// Captures representable Unicode bindings, including empty values.
/// Skips non-Unicode pairs and pairs outside [`Environment`]'s domain.
#[must_use]
pub fn vars_lossy() -> Environment {
    let mut snapshot = Environment::new(Platform::host());
    for (key, value) in std::env::vars_os() {
        if let (Ok(key), Ok(value)) = (key.into_string(), value.into_string()) {
            let _ = snapshot.insert(key, value);
        }
    }
    snapshot
}
