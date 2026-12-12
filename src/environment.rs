use std::collections::HashMap;
use std::{fmt, slice};

use crate::error::check_value;
use crate::path::check_entry;
use crate::{EnvError, Platform, Result, append_path_platform, prepend_path_platform};

const LINEAR_LIMIT: usize = 32;

/// A platform-aware, insertion-ordered text environment.
///
/// Updating a key keeps its original spelling and position. Removal preserves
/// the order of surviving entries. Windows keys compare without ASCII case.
/// Equality compares the platform and the ordered pairs byte-for-byte,
/// including key spelling even on Windows. The lookup index does not affect equality.
#[derive(Clone)]
pub struct Environment {
    platform: Platform,
    entries: Vec<(String, String)>,
    index: Option<HashMap<String, usize>>,
}

impl Environment {
    /// Creates an empty environment with explicit platform rules.
    #[must_use]
    pub const fn new(platform: Platform) -> Self {
        Self {
            platform,
            entries: Vec::new(),
            index: None,
        }
    }

    /// Creates an empty environment with room for at least `capacity` bindings.
    #[must_use]
    pub fn with_capacity(platform: Platform, capacity: usize) -> Self {
        Self {
            platform,
            entries: Vec::with_capacity(capacity),
            index: None,
        }
    }

    /// Returns the rules used for keys and PATH values.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Returns a value, preserving the distinction between missing and empty.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.binding(key).map(|(_, value)| value)
    }

    /// Reports whether `key` exists, including an empty value.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    /// Inserts or replaces a binding and returns the previous value, if any.
    ///
    /// # Errors
    ///
    /// Returns [`EnvError::InvalidKey`] for an empty key or a key containing
    /// `=` or NUL, and [`EnvError::NulValue`] for a value containing NUL.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Option<String>> {
        let key = key.into();
        if !valid_key(&key) {
            return Err(EnvError::InvalidKey { key });
        }
        let value = value.into();
        check_value(&value)?;
        Ok(self.insert_valid(key, value))
    }

    pub(crate) fn insert_valid(&mut self, key: String, value: String) -> Option<String> {
        if let Some(position) = self.position(&key) {
            return Some(std::mem::replace(&mut self.entries[position].1, value));
        }
        if let Some(index) = &mut self.index {
            index.insert(
                self.platform.index_key(&key).into_owned(),
                self.entries.len(),
            );
        }
        self.entries.push((key, value));
        if self.entries.len() == LINEAR_LIMIT + 1 {
            self.index = Some(
                self.entries
                    .iter()
                    .enumerate()
                    .map(|(position, (key, _))| {
                        (self.platform.index_key(key).into_owned(), position)
                    })
                    .collect(),
            );
        }
        None
    }

    /// Removes a binding and returns its value. Other bindings retain their order.
    pub fn remove(&mut self, key: &str) -> Option<String> {
        let position = self.position(key)?;
        let (stored, value) = self.entries.remove(position);
        if self.entries.len() <= LINEAR_LIMIT {
            self.index = None;
        } else if let Some(index) = &mut self.index {
            index.remove(self.platform.index_key(&stored).as_ref());
            for slot in index.values_mut() {
                if *slot > position {
                    *slot -= 1;
                }
            }
        }
        Some(value)
    }

    /// Returns the number of bindings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Reports whether there are no bindings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Borrows the pairs in insertion order.
    #[must_use]
    pub fn iter(&self) -> Iter<'_> {
        Iter(self.entries.iter())
    }

    /// Borrows the original key spellings in insertion order.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &str> + ExactSizeIterator + '_ {
        self.iter().map(|(key, _)| key)
    }

    /// Returns this platform's PATH value, if present.
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        self.get(self.platform.path_key())
    }

    /// Splits PATH on the target separator. Missing and entirely empty PATH yield no entries.
    pub fn split_path(&self) -> impl DoubleEndedIterator<Item = &str> + '_ {
        self.path()
            .filter(|value| !value.is_empty())
            .into_iter()
            .flat_map(|value| self.platform.split_path(value))
    }

    /// Tests for a nonempty entry in the target PATH.
    #[must_use]
    pub fn has_path(&self, entry: &str) -> bool {
        self.path()
            .is_some_and(|value| self.platform.has_path(value, entry))
    }

    /// Prepends one PATH entry. Returns `false` if it already matches the first entry.
    ///
    /// # Errors
    ///
    /// Returns [`EnvError::NulValue`] for NUL and [`EnvError::InvalidPathEntry`]
    /// for an empty entry or one containing the target separator.
    pub fn prepend_path(&mut self, entry: &str) -> Result<bool> {
        self.edit_path(entry, true)
    }

    /// Appends one PATH entry. Returns `false` if it already matches the last entry.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::prepend_path`].
    pub fn append_path(&mut self, entry: &str) -> Result<bool> {
        self.edit_path(entry, false)
    }

    fn edit_path(&mut self, entry: &str, prepend: bool) -> Result<bool> {
        let platform = self.platform;
        check_entry(entry, Some(platform))?;
        let mut entries = self.split_path();
        let edge = if prepend {
            entries.next()
        } else {
            entries.next_back()
        };
        if edge.is_some_and(|edge| platform.text_eq(edge, entry)) {
            return Ok(false);
        }
        drop(entries);
        let value = if prepend {
            prepend_path_platform(self.path(), [entry], platform)
        } else {
            append_path_platform(self.path(), [entry], platform)
        };
        self.insert_valid(platform.path_key().to_owned(), value);
        Ok(true)
    }

    fn position(&self, key: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            index.get(self.platform.index_key(key).as_ref()).copied()
        } else {
            self.entries
                .iter()
                .position(|(stored, _)| self.platform.text_eq(stored, key))
        }
    }

    pub(crate) fn binding(&self, key: &str) -> Option<(&str, &str)> {
        let (key, value) = &self.entries[self.position(key)?];
        Some((key, value))
    }
}

pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty() && !key.contains(['=', '\0'])
}

impl PartialEq for Environment {
    fn eq(&self, other: &Self) -> bool {
        self.platform == other.platform && self.entries == other.entries
    }
}

impl Eq for Environment {}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Environment")
            .field("platform", &self.platform)
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

/// A borrowed iterator over an [`Environment`]'s ordered bindings.
#[derive(Clone)]
pub struct Iter<'a>(slice::Iter<'a, (String, String)>);

impl fmt::Debug for Iter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Iter")
            .field("remaining", &self.len())
            .finish()
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for Iter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0
            .next_back()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }
}

impl ExactSizeIterator for Iter<'_> {}
impl std::iter::FusedIterator for Iter<'_> {}

impl<'a> IntoIterator for &'a Environment {
    type Item = (&'a str, &'a str);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for Environment {
    type Item = (String, String);
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unit test for the internal promotion threshold and index synchronization,
    // which cannot be observed through the public collection API.
    #[test]
    fn index_tracks_order_across_promotion_and_demotion() {
        let mut env = Environment::with_capacity(Platform::Windows, 100);
        for i in 0..LINEAR_LIMIT {
            env.insert(format!("Key{i}"), i.to_string()).unwrap();
        }
        assert!(env.index.is_none());
        env.insert("After", "first value").unwrap();
        env.insert("Later", "later value").unwrap();
        assert!(env.index.is_some());
        assert_eq!(
            env.insert("AFTER", "updated").unwrap().as_deref(),
            Some("first value")
        );
        assert_eq!(env.get("aFtEr"), Some("updated"));
        assert_eq!(env.remove("KEY1").as_deref(), Some("1"));
        assert!(env.index.is_some());
        assert_eq!(env.get("LATER"), Some("later value"));
        assert_eq!(env.remove("after").as_deref(), Some("updated"));
        assert!(env.index.is_none());
        assert_eq!(env.keys().next_back(), Some("Later"));
        env.insert("AFTER", "reinserted").unwrap();
        assert!(env.index.is_some());
        assert_eq!(env.iter().next_back(), Some(("AFTER", "reinserted")));
    }
}
