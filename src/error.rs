use std::fmt;
use std::hash::Hash;

/// An error from a checked environment operation.
///
/// The payload is boxed, so `EnvError` itself is pointer-sized. `Display` and
/// `Debug` omit caller-provided keys, values, messages, and callback text.
/// Inspect the structured payload explicitly only at destinations authorised
/// to receive caller data, using [`EnvError::kind`].
///
/// Values are held in ordinary heap `String`s. Under `#![forbid(unsafe_code)]`
/// with zero external dependencies this crate cannot reliably zeroize memory
/// after use; do not pass secrets through keys, messages, or values if their
/// residual in freed memory matters.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct EnvError(Box<EnvErrorInner>);

#[derive(Clone, Eq, PartialEq, Hash)]
struct EnvErrorInner {
    kind: EnvErrorKind,
}

/// The structured kind of an [`EnvError`].
///
/// Carried caller strings (keys, messages, colliding key spellings) are
/// available through this enum for destinations authorised to receive them,
/// but they are redacted from `Display` and `Debug` for both `EnvError` and
/// `EnvErrorKind` unless a caller prints a field explicitly. This enum is
/// `#[non_exhaustive]`; add a wildcard arm when matching.
#[non_exhaustive]
#[derive(Clone, Eq, PartialEq, Hash)]
pub enum EnvErrorKind {
    /// The key is not valid for the requested operation.
    InvalidKey {
        /// The rejected key.
        key: String,
        /// Why the key was rejected.
        reason: InvalidKeyReason,
    },
    /// A malformed template reference.
    Syntax {
        /// The crate-defined reason, containing no template data.
        reason: SyntaxReason,
        /// Byte offset of the malformed reference within the template being
        /// expanded, where it can be determined.
        offset: usize,
    },
    /// A `:?` reference had no nonempty value.
    Required {
        /// The variable name.
        key: String,
        /// The literal operand after `:?`.
        message: String,
    },
    /// The assignment callback returned an error.
    SetFailed {
        /// The name passed to the callback.
        key: String,
        /// The callback's error.
        message: String,
    },
    /// The command runner returned an error.
    CommandFailed {
        /// The callback's error.
        message: String,
    },
    /// A value contains a NUL byte.
    NulValue,
    /// A single PATH entry is empty or contains a target list separator.
    InvalidPathEntry {
        /// Why the entry was rejected.
        reason: InvalidPathEntryReason,
    },
    /// A Nushell script cannot address two keys that differ only in ASCII case.
    NushellKeyCollision {
        /// The first colliding key spelling recorded in the diff.
        first: String,
        /// The later, conflicting key spelling.
        second: String,
    },
    /// The process environment contains a key or value that is not Unicode.
    NonUnicode {
        /// Which side of the pair was not Unicode.
        target: NonUnicodeTarget,
    },
    /// Expansion reached a configured limit.
    LimitExceeded {
        /// The limit that was exceeded.
        kind: LimitKind,
    },
}

/// Why a key was rejected. These reasons contain no caller data.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum InvalidKeyReason {
    /// The key is empty.
    Empty,
    /// The key contains `=`.
    ContainsEquals,
    /// The key contains a NUL byte.
    ContainsNul,
    /// The key contains a character outside the operation's grammar.
    InvalidCharacter,
}

impl InvalidKeyReason {
    pub(crate) fn of(key: &str) -> Self {
        if key.is_empty() {
            Self::Empty
        } else if key.contains('\0') {
            Self::ContainsNul
        } else if key.contains('=') {
            Self::ContainsEquals
        } else {
            Self::InvalidCharacter
        }
    }
}

impl fmt::Display for InvalidKeyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "empty environment key",
            Self::ContainsEquals => "environment key contains '='",
            Self::ContainsNul => "environment key contains a NUL byte",
            Self::InvalidCharacter => "environment key contains an invalid character",
        })
    }
}

/// Why a single PATH entry was rejected. These reasons contain no caller data.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum InvalidPathEntryReason {
    /// The entry is empty.
    Empty,
    /// The entry contains the target list separator.
    ContainsSeparator,
}

impl fmt::Display for InvalidPathEntryReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "PATH entry is empty",
            Self::ContainsSeparator => "PATH entry contains a list separator",
        })
    }
}

/// Which part of a process environment pair was not Unicode.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum NonUnicodeTarget {
    /// The variable name.
    Key,
    /// The variable value.
    Value,
}

impl fmt::Display for NonUnicodeTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Key => "non-Unicode key",
            Self::Value => "non-Unicode value",
        })
    }
}

/// Why a template reference is malformed. These reasons contain no caller data.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SyntaxReason {
    /// A percent reference has no closing `%`.
    MissingClosingPercent,
    /// A percent reference contains a name outside the portable name grammar.
    InvalidPercentName,
    /// A variable name is invalid or absent.
    InvalidVariableName,
    /// A braced name was not followed by an operator or `}`.
    ExpectedBraceOperatorOrClose,
    /// An assignment targets a positional argument.
    PositionalAssignment,
    /// A brace operand has no closing `}`.
    MissingClosingBrace,
    /// A command substitution contains no words.
    EmptyCommand,
    /// A command substitution has no closing `)`.
    MissingClosingCommand,
    /// A quoted command word has no closing quote.
    UnmatchedCommandQuote,
    /// An unquoted command escape has no following character.
    DanglingCommandEscape,
}

impl fmt::Display for SyntaxReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingClosingPercent => "missing closing percent sign",
            Self::InvalidPercentName => "invalid percent reference name",
            Self::InvalidVariableName => "invalid or missing variable name",
            Self::ExpectedBraceOperatorOrClose => "expected a brace operator or closing brace",
            Self::PositionalAssignment => "cannot assign to a positional argument",
            Self::MissingClosingBrace => "missing closing brace",
            Self::EmptyCommand => "empty command substitution",
            Self::MissingClosingCommand => "missing closing command parenthesis",
            Self::UnmatchedCommandQuote => "unmatched command quote",
            Self::DanglingCommandEscape => "dangling command escape",
        })
    }
}

/// A resource limit applied to one expansion.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LimitKind {
    /// Maximum nesting of brace and command expressions.
    Depth,
    /// Maximum UTF-8 bytes in the input.
    InputBytes,
    /// Maximum UTF-8 bytes in the output or expansion scratch data.
    OutputBytes,
    /// Maximum number of command runner calls.
    Commands,
    /// Maximum number of arguments across all command runner calls.
    CommandArgs,
    /// Maximum number of assignments performed during one expansion.
    Assignments,
}

impl fmt::Display for LimitKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Depth => "expansion depth limit exceeded",
            Self::InputBytes => "expansion input byte limit exceeded",
            Self::OutputBytes => "expansion output byte limit exceeded",
            Self::Commands => "expansion command limit exceeded",
            Self::CommandArgs => "expansion command argument limit exceeded",
            Self::Assignments => "expansion assignment limit exceeded",
        })
    }
}

impl EnvError {
    /// Creates an error from its structured kind.
    #[must_use]
    pub fn new(kind: EnvErrorKind) -> Self {
        Self(Box::new(EnvErrorInner { kind }))
    }

    /// Returns the structured kind. Caller strings in the kind are redacted
    /// from `Display` and `Debug`; read them here only at destinations
    /// authorised to receive caller data.
    #[must_use]
    pub fn kind(&self) -> &EnvErrorKind {
        &self.0.kind
    }

    pub(crate) fn invalid_key(key: String, reason: InvalidKeyReason) -> Self {
        Self::new(EnvErrorKind::InvalidKey { key, reason })
    }

    pub(crate) fn invalid_path_entry(reason: InvalidPathEntryReason) -> Self {
        Self::new(EnvErrorKind::InvalidPathEntry { reason })
    }

    pub(crate) fn nushell_collision(first: String, second: String) -> Self {
        Self::new(EnvErrorKind::NushellKeyCollision { first, second })
    }

    pub(crate) fn non_unicode(target: NonUnicodeTarget) -> Self {
        Self::new(EnvErrorKind::NonUnicode { target })
    }

    pub(crate) fn limit(kind: LimitKind) -> Self {
        Self(Box::new(EnvErrorInner {
            kind: EnvErrorKind::LimitExceeded { kind },
        }))
    }

    pub(crate) fn nul_value() -> Self {
        Self::new(EnvErrorKind::NulValue)
    }
}

impl From<EnvErrorKind> for EnvError {
    fn from(kind: EnvErrorKind) -> Self {
        Self::new(kind)
    }
}

impl fmt::Debug for EnvErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey { reason, .. } => f
                .debug_struct("InvalidKey")
                .field("reason", reason)
                .finish_non_exhaustive(),
            Self::Syntax { reason, offset } => f
                .debug_struct("Syntax")
                .field("reason", reason)
                .field("offset", offset)
                .finish(),
            Self::Required { .. } => f.debug_struct("Required").finish_non_exhaustive(),
            Self::SetFailed { .. } => f.debug_struct("SetFailed").finish_non_exhaustive(),
            Self::CommandFailed { .. } => f.debug_struct("CommandFailed").finish_non_exhaustive(),
            Self::NulValue => f.write_str("NulValue"),
            Self::InvalidPathEntry { reason } => f
                .debug_struct("InvalidPathEntry")
                .field("reason", reason)
                .finish(),
            Self::NushellKeyCollision { .. } => f
                .debug_struct("NushellKeyCollision")
                .finish_non_exhaustive(),
            Self::NonUnicode { target } => f
                .debug_struct("NonUnicode")
                .field("target", target)
                .finish(),
            Self::LimitExceeded { kind } => {
                f.debug_struct("LimitExceeded").field("kind", kind).finish()
            }
        }
    }
}

impl fmt::Debug for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.0.kind)
    }
}

impl fmt::Display for EnvErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey { reason, .. } => write!(f, "invalid environment key: {reason}"),
            Self::Syntax { reason, .. } => {
                write!(f, "invalid expansion syntax: {reason}")
            }
            Self::Required { .. } => f.write_str("required environment value is missing or empty"),
            Self::SetFailed { .. } => f.write_str("environment assignment callback failed"),
            Self::CommandFailed { .. } => f.write_str("command runner failed"),
            Self::NulValue => f.write_str("environment value contains a NUL byte"),
            Self::InvalidPathEntry { reason } => write!(f, "{reason}"),
            Self::NushellKeyCollision { .. } => f.write_str(
                "Nushell cannot render distinct environment keys that differ only in ASCII case",
            ),
            Self::NonUnicode { target } => {
                write!(f, "process environment contains a {target}")
            }
            Self::LimitExceeded { kind } => write!(f, "{kind}"),
        }
    }
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.kind)
    }
}

impl std::error::Error for EnvErrorKind {}

// No `source()` override: `EnvError`'s `Display` already delegates to its
// kind, so returning the kind as the source would print the exact same
// message twice in an error chain. The default `None` is correct; callers
// who need the structured kind use [`EnvError::kind`].
impl std::error::Error for EnvError {}

/// The crate's result type.
pub type Result<T> = std::result::Result<T, EnvError>;

pub(crate) fn check_value(value: &str) -> Result<()> {
    if value.contains('\0') {
        return Err(EnvError::nul_value());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_is_pointer_sized() {
        assert_eq!(
            std::mem::size_of::<EnvError>(),
            std::mem::size_of::<usize>()
        );
        assert_eq!(
            std::mem::size_of::<Result<()>>(),
            std::mem::size_of::<usize>()
        );
        #[cfg(target_pointer_width = "64")]
        {
            assert_eq!(std::mem::size_of::<EnvError>(), 8);
            assert_eq!(std::mem::size_of::<Result<()>>(), 8);
        }
    }

    #[test]
    fn debug_redacts_caller_strings_but_keeps_safe_metadata() {
        let err = EnvError::new(EnvErrorKind::Syntax {
            reason: SyntaxReason::MissingClosingBrace,
            offset: 7,
        });
        let rendered = format!("{err:?}");
        assert!(rendered.contains("Syntax"));
        assert!(rendered.contains("MissingClosingBrace"));
        assert!(rendered.contains('7'));
        assert!(matches!(
            err.kind(),
            EnvErrorKind::Syntax {
                reason: SyntaxReason::MissingClosingBrace,
                offset: 7
            }
        ));
        let err = EnvError::invalid_key("SECRET_KEY".to_owned(), InvalidKeyReason::ContainsEquals);
        let rendered = format!("{err:?} {err} {:?}", err.kind());
        assert!(!rendered.contains("SECRET_KEY"), "{rendered}");
        assert!(rendered.contains("ContainsEquals"));
        let err = EnvError::nushell_collision("FirstSecret".into(), "secondsecret".into());
        assert!(!format!("{err:?} {err}").contains("FirstSecret"));
        assert!(!format!("{err:?} {err}").contains("secondsecret"));
    }
}
