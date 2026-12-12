use std::fmt;

/// An error from a checked environment operation.
///
/// `Display` and `Debug` omit caller-provided keys and messages. Read those
/// fields explicitly only when the destination can safely receive caller data.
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
        /// The crate-defined reason, containing no template data.
        reason: SyntaxReason,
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
    /// A Nushell script cannot address two keys that differ only in ASCII case.
    NushellKeyCollision,
    /// The process environment contains a key or value that is not Unicode.
    NonUnicode,
    /// Expansion reached a configured limit.
    LimitExceeded {
        /// The limit that was exceeded.
        kind: LimitKind,
    },
}

/// Why a template reference is malformed. These reasons contain no caller data.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

impl SyntaxReason {
    const fn description(self) -> &'static str {
        match self {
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
        }
    }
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
            Self::NushellKeyCollision => "NushellKeyCollision",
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
            Self::Syntax { reason } => {
                return write!(f, "invalid expansion syntax: {}", reason.description());
            }
            Self::Required { .. } => "required environment value is missing or empty",
            Self::SetFailed { .. } => "environment assignment callback failed",
            Self::CommandFailed { .. } => "command runner failed",
            Self::NulValue => "environment value contains a NUL byte",
            Self::InvalidPathEntry => "PATH entry is empty or contains a list separator",
            Self::NushellKeyCollision => {
                "Nushell cannot render distinct environment keys that differ only in ASCII case"
            }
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
