#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod diff;
mod environment;
mod error;
mod expand;
mod path;
pub mod process;
mod shell;

pub use diff::{EnvChange, EnvDiff};
pub use environment::{Environment, EnvironmentIter};
pub use error::{
    EnvError, EnvErrorKind, InvalidKeyReason, InvalidPathEntryReason, LimitKind, NonUnicodeTarget,
    Result, SyntaxReason,
};
pub use expand::{ExpandOptions, MAX_DEPTH, expand, expand_with};
pub use path::{
    Platform, append_path_platform, has_path_platform, prepend_path_platform, split_path,
};
pub use shell::{ParseShellError, Shell};

fn name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn name_continue(byte: u8) -> bool {
    name_start(byte) || byte.is_ascii_digit()
}

fn valid_name(name: &str) -> bool {
    name.as_bytes().first().copied().is_some_and(name_start) && name.bytes().all(name_continue)
}
