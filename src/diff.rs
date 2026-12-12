use std::collections::HashSet;
use std::fmt;

use crate::error::check_value;
use crate::path::check_entry;
use crate::{
    EnvError, Environment, Platform, Result, Shell, append_path_platform, prepend_path_platform,
    shell, valid_name,
};

/// A sequence of checked environment edits. Debug output hides keys and values.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct EnvDiff {
    changes: Vec<EnvChange>,
}

/// A recorded environment edit.
#[non_exhaustive]
#[derive(Clone, Eq, PartialEq)]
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

impl EnvDiff {
    /// Creates an empty diff.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            changes: Vec::new(),
        }
    }

    /// Records a set to an exact value, including an empty value.
    ///
    /// # Errors
    ///
    /// Returns [`EnvError::InvalidKey`] unless the name matches `[A-Za-z_][A-Za-z0-9_]*`,
    /// or [`EnvError::NulValue`] if the value contains NUL. Records nothing on error.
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
    /// Returns [`EnvError::InvalidKey`] for a name that [`Self::set`] would reject.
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
    /// [`EnvError::InvalidPathEntry`] for an empty entry. Separator validation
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

    /// Returns each affected key once, with its first spelling and position
    /// under the target's key comparison rules.
    #[must_use]
    pub fn affected_keys(&self, platform: Platform) -> Vec<&str> {
        let mut seen = HashSet::new();
        self.changes
            .iter()
            .map(EnvChange::key)
            .filter(|key| seen.insert(platform.index_key(key)))
            .collect()
    }

    /// Returns a new environment with all edits applied under its platform's rules.
    /// The input is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`EnvError::InvalidPathEntry`] if a single PATH edit contains
    /// the environment's separator.
    pub fn apply(&self, environment: &Environment) -> Result<Environment> {
        let platform = environment.platform();
        for change in &self.changes {
            if let EnvChange::PathPrepend { value, .. } | EnvChange::PathAppend { value, .. } =
                change
            {
                check_entry(value, Some(platform))?;
            }
        }

        let mut result = environment.clone();
        for change in &self.changes {
            match change {
                EnvChange::Set { key, value } => {
                    result.insert_valid(key.clone(), value.clone());
                }
                EnvChange::Unset { key } => {
                    result.remove(key);
                }
                EnvChange::PathPrepend { key, value } | EnvChange::PathAppend { key, value } => {
                    let prior = result.get(key);
                    let composed = if matches!(change, EnvChange::PathPrepend { .. }) {
                        prepend_path_platform(prior, [value], platform)
                    } else {
                        append_path_platform(prior, [value], platform)
                    };
                    result.insert_valid(key.clone(), composed);
                }
            }
        }
        Ok(result)
    }

    /// Builds an inverse by snapshotting only affected bindings.
    ///
    /// Apply it to the result of applying this diff to `environment`, with no
    /// intervening edits. It restores missing and empty bindings and original
    /// key spelling. It does not restore the original positions of removed keys.
    #[must_use]
    pub fn reverse(&self, environment: &Environment) -> Self {
        let platform = environment.platform();
        let affected = self.affected_keys(platform);
        let removed: HashSet<_> = if platform == Platform::Windows {
            self.changes
                .iter()
                .filter_map(|change| match change {
                    EnvChange::Unset { key } => Some(platform.index_key(key)),
                    _ => None,
                })
                .collect()
        } else {
            HashSet::new()
        };
        let mut changes = Vec::with_capacity(affected.len());
        for key in affected {
            if let Some((original, value)) = environment.binding(key) {
                if removed.contains(platform.index_key(key).as_ref()) {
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

    /// Renders shell statements in order. Quoted values can span physical lines.
    ///
    /// The receiving shell must use ordinary writable environment variables and
    /// its default quoting rules. Authorize keys and PATH entries before sourcing
    /// a script. Scripts contain the actual values and are not safe to log.
    /// For PowerShell and Nushell, render PATH edits on the same OS family as
    /// the receiving shell. A whole-list [`Self::set`] is not restricted this way.
    ///
    /// Fish normalizes an inherited empty `PATH=""` and the empty fields of a
    /// nonempty list (such as `set -gx PATH ':old::'`) to `.`. A diff setting
    /// `PATH` to `""` exports an empty list instead. Nushell looks up names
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
    /// Returns [`EnvError::InvalidPathEntry`] for entries containing a separator
    /// rejected by the target [`Shell`]. POSIX shells and Fish reject `:`.
    /// Nushell and PowerShell reject only the host separator. Returns
    /// [`EnvError::NushellKeyCollision`] if a Nushell diff contains distinct
    /// spellings of the same ASCII case-insensitive key.
    pub fn render(&self, shell: Shell) -> Result<String> {
        shell::render(&self.changes, shell)
    }
}

fn checked_key(key: String) -> Result<String> {
    if !valid_name(&key) {
        return Err(EnvError::InvalidKey { key });
    }
    Ok(key)
}
