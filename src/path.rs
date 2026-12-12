use std::borrow::Cow;
use std::str::Split;

use crate::error::check_value;
use crate::{EnvError, Result};

/// Text comparison and PATH conventions for an environment target.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    /// Case-sensitive keys and colon-separated paths.
    Unix,
    /// ASCII case-insensitive keys and semicolon-separated paths.
    Windows,
}

impl Platform {
    /// Returns Windows rules for a Windows build and Unix rules otherwise.
    #[must_use]
    pub const fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }

    /// Returns the platform's PATH list separator.
    #[must_use]
    pub const fn path_separator(self) -> char {
        match self {
            Self::Unix => ':',
            Self::Windows => ';',
        }
    }

    /// Returns the conventional spelling of the platform's PATH key.
    #[must_use]
    pub const fn path_key(self) -> &'static str {
        match self {
            Self::Unix => "PATH",
            Self::Windows => "Path",
        }
    }

    /// Joins text fields literally, preserving empty fields. Does not validate or quote them.
    #[must_use]
    pub fn join_path(self, entries: impl IntoIterator<Item = impl AsRef<str>>) -> String {
        let mut entries = entries.into_iter();
        let Some(first) = entries.next() else {
            return String::new();
        };
        let first = first.as_ref();
        // A general single-pass iterator cannot tell us the remaining byte length.
        let estimated_field_size = first.len().min(64) + 1;
        let estimated_suffix = estimated_field_size.saturating_mul(entries.size_hint().0);
        let mut output = String::with_capacity(first.len().saturating_add(estimated_suffix));
        output.push_str(first);
        for entry in entries {
            output.push(self.path_separator());
            output.push_str(entry.as_ref());
        }
        output
    }

    /// Splits on the literal separator, including leading, trailing, and interior empty fields.
    ///
    /// The empty string yields one empty field. Quoted Windows path lists are not parsed.
    #[must_use]
    pub fn split_path(self, value: &str) -> Split<'_, char> {
        value.split(self.path_separator())
    }

    /// Tests for a nonempty entry. Does not normalize paths or consult the filesystem.
    ///
    /// Unix compares exact text. Windows ignores ASCII case.
    #[must_use]
    pub fn has_path(self, value: &str, entry: &str) -> bool {
        !entry.is_empty() && self.split_path(value).any(|part| self.text_eq(part, entry))
    }

    pub(crate) fn text_eq(self, left: &str, right: &str) -> bool {
        match self {
            Self::Unix => left == right,
            Self::Windows => left.eq_ignore_ascii_case(right),
        }
    }

    pub(crate) fn index_key(self, key: &str) -> Cow<'_, str> {
        if self == Self::Windows && key.bytes().any(|byte| byte.is_ascii_uppercase()) {
            Cow::Owned(key.to_ascii_lowercase())
        } else {
            Cow::Borrowed(key)
        }
    }
}

/// Splits a text PATH using [`Platform::split_path`].
#[must_use]
pub fn split_path(value: &str, platform: Platform) -> Split<'_, char> {
    platform.split_path(value)
}

/// Tests membership in a text PATH using [`Platform::has_path`].
#[must_use]
pub fn has_path_platform(value: &str, entry: &str, platform: Platform) -> bool {
    platform.has_path(value, entry)
}

/// Prepends nonempty fields in input order without deduplicating or validating them.
///
/// Missing or entirely empty `existing` contributes no fields. Any other existing
/// text is copied verbatim, including empty fields and separators.
#[must_use]
pub fn prepend_path_platform(
    existing: Option<&str>,
    entries: impl IntoIterator<Item = impl AsRef<str>>,
    platform: Platform,
) -> String {
    compose(existing, entries, platform, true)
}

/// Appends nonempty fields in input order. See [`prepend_path_platform`] for the text rules.
#[must_use]
pub fn append_path_platform(
    existing: Option<&str>,
    entries: impl IntoIterator<Item = impl AsRef<str>>,
    platform: Platform,
) -> String {
    compose(existing, entries, platform, false)
}

fn compose(
    existing: Option<&str>,
    entries: impl IntoIterator<Item = impl AsRef<str>>,
    platform: Platform,
    prepend: bool,
) -> String {
    let existing = existing.unwrap_or_default();
    let mut entries = entries.into_iter();
    let Some(first) = entries.find(|entry| !entry.as_ref().is_empty()) else {
        return existing.to_owned();
    };
    let first = first.as_ref();
    let mut output =
        String::with_capacity(existing.len() + first.len() + usize::from(!existing.is_empty()));
    let mut push = |text: &str| {
        if !text.is_empty() {
            if !output.is_empty() {
                output.push(platform.path_separator());
            }
            output.push_str(text);
        }
    };
    if !prepend {
        push(existing);
    }
    push(first);
    for entry in entries {
        push(entry.as_ref());
    }
    if prepend {
        push(existing);
    }
    output
}

pub(crate) fn check_entry(entry: &str, platform: Option<Platform>) -> Result<()> {
    check_value(entry)?;
    if entry.is_empty() || platform.is_some_and(|target| entry.contains(target.path_separator())) {
        return Err(EnvError::InvalidPathEntry);
    }
    Ok(())
}
