//! Read-only access to the process environment. For child-only changes, use
//! [`std::process::Command::env`] and [`std::process::Command::env_remove`].
//!
//! Duplicate keys: an OS environment block can contain the same key twice
//! (for example when a Unix block is crafted by hand, or when Windows names
//! differ only in ASCII case). [`get_var`], [`try_get_var`] and [`vars`]
//! keep the *first* occurrence, matching `std::env::var`'s first match,
//! rather than the last-wins replacement a plain [`Environment`] insertion
//! performs. [`vars_lossy`] keeps the first *representable* occurrence: it
//! skips non-Unicode and out-of-domain pairs without recording them, so when
//! a duplicate key's first OS entry is non-Unicode (or otherwise skipped)
//! and a later entry for the same key is valid Unicode, `vars_lossy`
//! yields the later value where [`get_var`] returns `None` (its first match
//! is non-Unicode) and [`vars`] fails. See [`vars_lossy`] for details.
//!
//! Windows pseudo-variables: the Windows environment block may also carry
//! drive-relative entries whose names begin with `=` — `=C:` records the
//! current directory for drive `C:`, and `=ExitCode` is maintained by
//! cmd.exe. These are not ordinary settable variables: a name containing
//! `=` is outside this crate's key domain, so [`get_var`] never returns
//! them, strict [`vars`] fails on them with
//! [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey), and
//! [`vars_lossy`] skips them. Use `std::env::vars_os` directly if native
//! fidelity for those pseudo-entries is required.

use crate::environment::valid_key;
use crate::error::{InvalidKeyReason, NonUnicodeTarget};
use crate::{EnvError, Environment, Platform, Result};

/// Reads a Unicode variable, including an empty value. Returns `None` for
/// invalid keys, missing bindings, or non-Unicode values.
///
/// Duplicate keys: the *first* OS occurrence wins, matching
/// `std::env::var`, and it is never skipped in favour of a later duplicate.
/// So when a key's first OS entry has a non-Unicode value and a later entry
/// for the same key is valid Unicode, this returns `None` even though
/// [`vars_lossy`] would yield the later value.
#[must_use]
pub fn get_var(key: &str) -> Option<String> {
    valid_key(key).then(|| std::env::var(key).ok()).flatten()
}

/// Reads a variable distinguishing the failure modes [`get_var`] folds
/// together: an invalid key and a non-Unicode value are errors, while a
/// missing binding is `Ok(None)` and a present (possibly empty) value is
/// `Ok(Some(_))`. Duplicate keys return the first occurrence, as
/// `std::env::var` does.
///
/// # Errors
///
/// Returns [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey) for
/// an empty key or one containing `=` or NUL, and
/// [`EnvErrorKind::NonUnicode`](crate::EnvErrorKind::NonUnicode) with
/// [`NonUnicodeTarget::Value`] when the first matching binding is not Unicode.
pub fn try_get_var(key: &str) -> Result<Option<String>> {
    if !valid_key(key) {
        return Err(EnvError::invalid_key(
            key.to_owned(),
            InvalidKeyReason::of(key),
        ));
    }
    match std::env::var(key) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(EnvError::non_unicode(NonUnicodeTarget::Value))
        }
    }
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
/// When the OS block repeats a key, the first occurrence wins, matching
/// [`get_var`]; later duplicates are ignored without being inspected.
///
/// # Errors
///
/// Returns [`EnvErrorKind::NonUnicode`](crate::EnvErrorKind::NonUnicode) for
/// a non-Unicode key or value, and
/// [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey) for any pair
/// rejected by [`Environment::insert`](crate::Environment::insert) — including
/// Windows `=`-prefixed drive-relative pseudo-variables such as `=C:`.
/// Use [`std::env::vars_os`] when you need native fidelity.
pub fn vars() -> Result<Environment> {
    let iter = std::env::vars_os();
    let mut snapshot = Environment::with_capacity(Platform::host(), iter.size_hint().0);
    for (key, value) in iter {
        let key = key
            .into_string()
            .map_err(|_| EnvError::non_unicode(NonUnicodeTarget::Key))?;
        if snapshot.has(&key) {
            continue;
        }
        let value = value
            .into_string()
            .map_err(|_| EnvError::non_unicode(NonUnicodeTarget::Value))?;
        snapshot.insert(key, value)?;
    }
    Ok(snapshot)
}

/// Captures representable Unicode bindings, including empty values.
/// Skips non-Unicode pairs and pairs outside [`Environment`]'s domain,
/// including Windows `=`-prefixed pseudo-variables. When the OS block
/// repeats a key, the first *representable* occurrence wins.
///
/// That differs from [`get_var`] (and strict [`vars`]) for a duplicate whose
/// first OS entry is not representable: if a key's first entry has a
/// non-Unicode key or value (or is outside the domain), this function skips
/// it without recording the key, so a later entry for the same key with
/// valid Unicode text *is* captured. [`get_var`] instead looks only at the
/// first match — a non-Unicode first value makes it return `None` — and
/// [`vars`] returns the non-Unicode error. With a valid first entry both
/// behave the same: the later duplicate is ignored.
#[must_use]
pub fn vars_lossy() -> Environment {
    let iter = std::env::vars_os();
    let mut snapshot = Environment::with_capacity(Platform::host(), iter.size_hint().0);
    for (key, value) in iter {
        if let Ok(key) = key.into_string()
            && !snapshot.has(&key)
            && let Ok(value) = value.into_string()
        {
            let _ = snapshot.insert(key, value);
        }
    }
    snapshot
}
