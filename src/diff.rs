use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};

use crate::error::{InvalidKeyReason, check_value};
use crate::path::check_entry;
use crate::{EnvError, Environment, Platform, Result, Shell, shell, valid_name};

/// A sequence of checked environment edits. Debug output hides keys and values.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct EnvDiff {
    changes: Vec<EnvChange>,
}

/// A recorded environment edit.
#[non_exhaustive]
#[derive(Clone, Eq, PartialEq, Hash)]
pub enum EnvChange {
    /// Set a variable to an exact value.
    Set {
        /// The variable name.
        key: String,
        /// The new value.
        value: String,
    },
    /// Remove a variable.
    Unset {
        /// The variable name.
        key: String,
    },
    /// Add one entry at the front of a PATH-style variable.
    PathPrepend {
        /// The variable name.
        key: String,
        /// The entry to add.
        value: String,
    },
    /// Add one entry at the end of a PATH-style variable.
    PathAppend {
        /// The variable name.
        key: String,
        /// The entry to add.
        value: String,
    },
}

impl EnvChange {
    /// Returns the spelling recorded in this edit.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Set { key, .. }
            | Self::Unset { key }
            | Self::PathPrepend { key, .. }
            | Self::PathAppend { key, .. } => key,
        }
    }
}

impl fmt::Debug for EnvChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Set { .. } => "Set { .. }",
            Self::Unset { .. } => "Unset { .. }",
            Self::PathPrepend { .. } => "PathPrepend { .. }",
            Self::PathAppend { .. } => "PathAppend { .. }",
        })
    }
}

impl fmt::Debug for EnvDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnvDiff")
            .field("len", &self.changes.len())
            .finish()
    }
}

impl Hash for EnvDiff {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.changes.hash(state);
    }
}

impl EnvDiff {
    /// Creates an empty diff.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            changes: Vec::new(),
        }
    }

    /// Computes the edits that turn `before` into `after`: updates for
    /// changed values, unsets for removed keys, and sets for new keys. A key
    /// whose spelling changed (possible under Windows comparison) is unset
    /// and re-set so the result carries the new spelling.
    ///
    /// Applying the result to `before` restores `after`'s bindings and key
    /// spellings, but not the positions of keys whose order changed.
    ///
    /// Only keys that produce an edit are validated against the
    /// `[A-Za-z_][A-Za-z0-9_]*` grammar a diff requires (which
    /// [`Environment`] permits more broadly): a removed key is unset, an
    /// added key is set, a changed value is set, and a spelling-changed key
    /// is unset and re-set. A key present with the same spelling and value
    /// in both environments produces no edit and is left untouched, so it is
    /// *not* validated and cannot make this call fail.
    ///
    /// The two environments need not share a [`Platform`]. Pairing is
    /// defined by `after`'s key comparison: each `before` entry is matched
    /// against `after` under `after`'s rules (so a match may be found under
    /// a different spelling, handled above), unmatched `before` entries are
    /// unset, and `after` entries not matched that way are set. The result
    /// is then applied under the target environment's own platform rules
    /// (see [`Self::apply`]), so an exact round-trip to `after`'s bindings
    /// is only guaranteed when both environments use the same platform.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey)
    /// if a key that produces an edit (see above) is outside the
    /// `[A-Za-z_][A-Za-z0-9_]*` grammar required of a diff.
    pub fn diff(before: &Environment, after: &Environment) -> Result<Self> {
        let mut result = Self::new();
        // Spellings in `after` already accounted for by a `before` entry, so
        // the second pass adds exactly the entries no `before` entry matched
        // under `after`'s comparison. (Consulting `before` here instead
        // would use the wrong platform's comparison when they differ.)
        let mut matched: HashSet<&str> = HashSet::new();
        for (before_key, before_value) in before {
            match after.get_key_value(before_key) {
                None => {
                    result.unset(before_key)?;
                }
                Some((after_key, after_value)) => {
                    matched.insert(after_key);
                    if after_key != before_key {
                        result.unset(before_key)?;
                        result.set(after_key, after_value)?;
                    } else if after_value != before_value {
                        result.set(before_key, after_value)?;
                    }
                }
            }
        }
        for (after_key, after_value) in after {
            if !matched.contains(after_key) {
                result.set(after_key, after_value)?;
            }
        }
        Ok(result)
    }

    /// Records a set to an exact value, including an empty value.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey)
    /// unless the name matches `[A-Za-z_][A-Za-z0-9_]*`,
    /// or [`EnvErrorKind::NulValue`](crate::EnvErrorKind::NulValue) if the value contains NUL. Records nothing on error.
    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) -> Result<&mut Self> {
        let key = checked_key(key.into())?;
        let value = value.into();
        check_value(&value)?;
        self.changes.push(EnvChange::Set { key, value });
        Ok(self)
    }

    /// Records an unset. Removing an absent binding is a no-op in [`Self::apply`].
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidKey`](crate::EnvErrorKind::InvalidKey) for a name that [`Self::set`] would reject.
    pub fn unset(&mut self, key: impl Into<String>) -> Result<&mut Self> {
        self.changes.push(EnvChange::Unset {
            key: checked_key(key.into())?,
        });
        Ok(self)
    }

    /// Records a prepend of one entry. Unlike [`Environment::prepend_path`],
    /// this does not deduplicate at the edge.
    ///
    /// # Errors
    ///
    /// Rejects invalid names and NUL as in [`Self::set`]. Returns
    /// [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// for an empty entry. Separator validation
    /// takes place in [`Self::apply`] and [`Self::render`], where the target is known.
    pub fn path_prepend(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<&mut Self> {
        self.edit_path(key.into(), value.into(), true)
    }

    /// Records an append of one entry. Unlike [`Environment::append_path`],
    /// this does not deduplicate at the edge.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::path_prepend`].
    pub fn path_append(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<&mut Self> {
        self.edit_path(key.into(), value.into(), false)
    }

    fn edit_path(&mut self, key: String, value: String, prepend: bool) -> Result<&mut Self> {
        let key = checked_key(key)?;
        check_entry(&value, None)?;
        self.changes.push(if prepend {
            EnvChange::PathPrepend { key, value }
        } else {
            EnvChange::PathAppend { key, value }
        });
        Ok(self)
    }

    /// Borrows the edits in the order they were recorded.
    #[must_use]
    pub fn changes(&self) -> &[EnvChange] {
        &self.changes
    }

    /// Iterates over the recorded edits in order.
    pub fn iter(&self) -> std::slice::Iter<'_, EnvChange> {
        self.changes.iter()
    }

    /// Returns the number of recorded edits.
    #[must_use]
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// Reports whether no edits are recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Discards all recorded edits.
    pub fn clear(&mut self) {
        self.changes.clear();
    }

    /// Appends clones of `other`'s edits to this diff.
    pub fn extend(&mut self, other: &EnvDiff) {
        self.changes.extend(other.changes.iter().cloned());
    }

    /// Moves `other`'s edits onto the end of this diff, leaving `other` empty.
    pub fn append(&mut self, other: &mut EnvDiff) {
        self.changes.append(&mut other.changes);
    }

    /// Returns each affected key once, with its first spelling and position
    /// under the target's key comparison rules.
    #[must_use]
    pub fn affected_keys(&self, platform: Platform) -> Vec<&str> {
        if self.changes.len() <= 16 {
            let mut result: Vec<&str> = Vec::new();
            for key in self.changes.iter().map(EnvChange::key) {
                if !result.iter().any(|seen| platform.text_eq(seen, key)) {
                    result.push(key);
                }
            }
            result
        } else {
            let mut seen: HashSet<Cow<'_, str>> = HashSet::with_capacity(self.changes.len());
            self.changes
                .iter()
                .map(EnvChange::key)
                .filter(|key| seen.insert(platform.index_key(key)))
                .collect()
        }
    }

    /// Returns a new environment with all edits applied under its platform's rules.
    /// The input is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// if a single PATH edit contains the environment's separator.
    pub fn apply(&self, environment: &Environment) -> Result<Environment> {
        let mut result = environment.clone();
        self.apply_to(&mut result)?;
        Ok(result)
    }

    /// Applies all edits in place under the environment's platform rules.
    /// Consecutive PATH edits for one key are batched and composed once
    /// rather than rebuilding the value (and cloning the key) per edit, so a
    /// long run of prepends/appends is linear rather than quadratic.
    ///
    /// All PATH entries are validated before any edit is made, so on error
    /// the environment is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// if a single PATH edit contains the environment's separator.
    pub fn apply_to(&self, environment: &mut Environment) -> Result<()> {
        let platform = environment.platform();
        for change in &self.changes {
            if let EnvChange::PathPrepend { value, .. } | EnvChange::PathAppend { value, .. } =
                change
            {
                check_entry(value, Some(platform))?;
            }
        }
        let mut index = 0usize;
        while index < self.changes.len() {
            match &self.changes[index] {
                EnvChange::Set { key, value } => {
                    environment.insert_borrowed(key, value.clone());
                    index += 1;
                }
                EnvChange::Unset { key } => {
                    environment.remove(key);
                    index += 1;
                }
                EnvChange::PathPrepend { key, .. } | EnvChange::PathAppend { key, .. } => {
                    // Borrowed from `self.changes`, which outlives the run;
                    // no clone needed to compare and look up the run key.
                    let run_key: &str = key;
                    let mut prepends: Vec<&str> = Vec::new();
                    let mut appends: Vec<&str> = Vec::new();
                    while index < self.changes.len() {
                        match &self.changes[index] {
                            EnvChange::PathPrepend { key, value }
                                if platform.text_eq(key, run_key) =>
                            {
                                prepends.push(value);
                                index += 1;
                            }
                            EnvChange::PathAppend { key, value }
                                if platform.text_eq(key, run_key) =>
                            {
                                appends.push(value);
                                index += 1;
                            }
                            _ => break,
                        }
                    }
                    let existing = environment.get(run_key);
                    let composed = compose_run(existing, &prepends, &appends, platform);
                    environment.insert_borrowed(run_key, composed);
                }
            }
        }
        Ok(())
    }

    /// Builds an inverse by snapshotting only affected bindings.
    ///
    /// Apply it to the result of applying this diff to `environment`, with no
    /// intervening edits. It restores missing and empty bindings and original
    /// key spelling. It does not restore the original positions of removed keys.
    #[must_use]
    pub fn reverse(&self, environment: &Environment) -> Self {
        let platform = environment.platform();
        // One pass over the changes collects affected keys (in first-seen
        // order) and, on Windows, keys that were unset somewhere, using a
        // single map sized to the diff.
        let mut affected: Vec<&str> = Vec::new();
        let mut seen: HashSet<Cow<'_, str>> = HashSet::with_capacity(self.changes.len());
        let mut removed: HashSet<Cow<'_, str>> = HashSet::new();
        for change in &self.changes {
            let key = change.key();
            if seen.insert(platform.index_key(key)) {
                affected.push(key);
            }
            if platform == Platform::Windows && matches!(change, EnvChange::Unset { .. }) {
                removed.insert(platform.index_key(key));
            }
        }
        let mut changes = Vec::with_capacity(affected.len());
        for key in affected {
            if let Some((original, value)) = environment.binding(key) {
                if !removed.is_empty() && removed.contains(platform.index_key(key).as_ref()) {
                    // An alias inserted after an unset can have a different spelling.
                    // Plain insertion would retain that spelling.
                    changes.push(EnvChange::Unset {
                        key: original.to_owned(),
                    });
                }
                changes.push(EnvChange::Set {
                    key: original.to_owned(),
                    value: value.to_owned(),
                });
            } else {
                changes.push(EnvChange::Unset {
                    key: key.to_owned(),
                });
            }
        }
        Self { changes }
    }

    /// Renders shell statements in order, validating PATH entries against
    /// the host platform family. See [`Self::render_for`] for the explicit
    /// cross-platform form.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::render_for`].
    pub fn render(&self, shell: Shell) -> Result<String> {
        shell::render(&self.changes, shell)
    }

    /// Renders shell statements in order, validating PATH entries against
    /// the explicit target `platform` separator for PowerShell and Nushell,
    /// rather than the host's. POSIX shells and Fish always reject `:`.
    /// Quoted values can span physical lines.
    ///
    /// The receiving shell must use ordinary writable environment variables and
    /// its default quoting rules. Authorize keys and PATH entries before sourcing
    /// a script. Scripts contain the actual values and are not safe to log.
    /// For PowerShell and Nushell, render PATH edits on the same OS family as
    /// the receiving shell via `platform`. A whole-list [`Self::set`] is not
    /// restricted this way.
    ///
    /// Fish normalizes an inherited empty `PATH=""` and the empty fields of a
    /// nonempty list (such as `set -gx PATH ':old::'`) to `.`. A diff setting
    /// `PATH` to `""` exports an empty list instead. Fish edits are global
    /// (`set -gx` / `set -eg`); a function-local variable of the same name
    /// shadows them inside that function. Nushell looks up names
    /// case-insensitively even on Unix, including inherited names.
    /// PowerShell can prefix its executable directory to `PATH` at startup;
    /// rendered edits use the binding visible to the script.
    ///
    /// For security-sensitive callers or when exact native bindings matter,
    /// prefer applying the diff to an explicit base with [`Self::apply`] and
    /// passing its bindings to a child with `Command::env_clear().envs(...)`.
    ///
    /// # Errors
    ///
    /// Returns [`EnvErrorKind::InvalidPathEntry`](crate::EnvErrorKind::InvalidPathEntry)
    /// for entries containing a separator rejected by the target [`Shell`].
    /// POSIX shells and Fish reject `:`. Nushell and PowerShell reject only
    /// the `platform` separator. Returns
    /// [`EnvErrorKind::NushellKeyCollision`](crate::EnvErrorKind::NushellKeyCollision)
    /// if a Nushell diff contains distinct
    /// spellings of the same ASCII case-insensitive key.
    pub fn render_for(&self, shell: Shell, platform: Platform) -> Result<String> {
        shell::render_for(&self.changes, shell, platform)
    }
}

impl IntoIterator for EnvDiff {
    type Item = EnvChange;
    type IntoIter = std::vec::IntoIter<EnvChange>;

    fn into_iter(self) -> Self::IntoIter {
        self.changes.into_iter()
    }
}

impl<'a> IntoIterator for &'a EnvDiff {
    type Item = &'a EnvChange;
    type IntoIter = std::slice::Iter<'a, EnvChange>;

    fn into_iter(self) -> Self::IntoIter {
        self.changes.iter()
    }
}

fn compose_run(
    existing: Option<&str>,
    prepends: &[&str],
    appends: &[&str],
    platform: Platform,
) -> String {
    // Sequential application prepends each entry in turn, so the last
    // prepend ends up first; appends stay in order. Batching composes the
    // run in one join instead of rebuilding the string per edit.
    let mut parts: Vec<&str> = Vec::with_capacity(
        prepends.len() + appends.len() + usize::from(existing.is_some_and(|v| !v.is_empty())),
    );
    parts.extend(prepends.iter().rev().copied());
    if let Some(value) = existing.filter(|value| !value.is_empty()) {
        parts.push(value);
    }
    parts.extend(appends.iter().copied());
    platform.join_path(parts)
}

fn checked_key(key: String) -> Result<String> {
    if !valid_name(&key) {
        let reason = InvalidKeyReason::of(&key);
        return Err(EnvError::invalid_key(key, reason));
    }
    Ok(key)
}
