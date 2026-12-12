use std::fmt;

/// An error from a checked environment operation.
///
/// `Display` and `Debug` omit keys and messages. Read the fields explicitly only
/// when the destination can safely receive caller data.
#[non_exhaustive]
#[derive(Clone, Eq, PartialEq)]
pub enum EnvError {
    /// The key is not valid for the requested operation.
    InvalidKey {
        /// The rejected key.
        key: String,
    },
    /// A malformed template reference.
    Syntax {
        /// A static description of the syntax error when returned by the crate.
        message: String,
    },
    /// A `:?` reference had no nonempty value.
    Required {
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
    InvalidPathEntry,
    /// The process environment contains a key or value that is not Unicode.
    NonUnicode,
    /// Expansion reached a configured limit.
    LimitExceeded {
        /// The limit that was exceeded.
        kind: LimitKind,
    },
}

/// A resource limit applied to one expansion.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitKind {
    /// Maximum nesting of brace and command expressions.
    Depth,
    /// Maximum UTF-8 bytes in the input.
    InputBytes,
    /// Maximum UTF-8 bytes in the output or expansion scratch data.
    OutputBytes,
    /// Maximum number of command runner calls.
    Commands,
}

impl fmt::Debug for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey { .. } => "InvalidKey",
            Self::Syntax { .. } => "Syntax",
            Self::Required { .. } => "Required",
            Self::SetFailed { .. } => "SetFailed",
            Self::CommandFailed { .. } => "CommandFailed",
            Self::NulValue => "NulValue",
            Self::InvalidPathEntry => "InvalidPathEntry",
            Self::NonUnicode => "NonUnicode",
            Self::LimitExceeded { kind } => {
                return f.debug_struct("LimitExceeded").field("kind", kind).finish();
            }
        })
    }
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey { .. } => "invalid environment key",
            Self::Syntax { .. } => "invalid expansion syntax",
            Self::Required { .. } => "required environment value is missing or empty",
            Self::SetFailed { .. } => "environment assignment callback failed",
            Self::CommandFailed { .. } => "command runner failed",
            Self::NulValue => "environment value contains a NUL byte",
            Self::InvalidPathEntry => "PATH entry is empty or contains a list separator",
            Self::NonUnicode => "process environment contains non-Unicode data",
            Self::LimitExceeded { kind } => match kind {
                LimitKind::Depth => "expansion depth limit exceeded",
                LimitKind::InputBytes => "expansion input byte limit exceeded",
                LimitKind::OutputBytes => "expansion output byte limit exceeded",
                LimitKind::Commands => "expansion command limit exceeded",
            },
        })
    }
}

impl std::error::Error for EnvError {}

/// The crate's result type.
pub type Result<T> = std::result::Result<T, EnvError>;

pub(crate) fn check_value(value: &str) -> Result<()> {
    if value.contains('\0') {
        return Err(EnvError::NulValue);
    }
    Ok(())
}
