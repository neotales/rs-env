//! Shell-specific rendering for environment diffs.
//!
//! Rendered scripts contain the actual values being set and are not safe to
//! log. Values pass through ordinary heap strings; under
//! `#![forbid(unsafe_code)]` with zero external dependencies this crate
//! cannot zeroize memory on drop, so rendered scripts and the strings they
//! were built from may leave residual copies in freed memory.
//!
//! Fish rendering uses global exported variables (`set -gx`, and
//! `set -eg` for a global unset). It therefore does not modify a
//! function-local variable of the same name: inside a function that declares
//! a local with that name, the local continues to shadow the global until
//! the function returns, whereas a top-level script sees the global value.
//!
//! Nushell double-quoted rendering escapes every C0/C1 control character,
//! the Unicode line separators U+2028/U+2029 (and NEL U+0085, a C1 control),
//! and bidi controls (U+202A..=U+202E, U+2066..=U+2069, U+200E, U+200F and
//! U+061C) as `\u{...}`, so a value cannot smuggle invisible reordering or
//! line breaks into a rendered script.

use crate::error::InvalidPathEntryReason;
use crate::{EnvChange, EnvError, Platform, Result};
use std::collections::HashMap;
use std::fmt::Write;

/// A shell dialect supported by the script renderer.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Shell {
    /// POSIX `sh`.
    Sh,
    /// GNU Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish. An inherited empty `PATH` and empty fields in a nonempty `PATH`
    /// are normalized to `.`. Rendered edits set global exported variables;
    /// see the module documentation for how that interacts with
    /// function-local variables. See [`crate::EnvDiff::render`] for exact
    /// bindings.
    Fish,
    /// PowerShell 7.5 or later. PATH edits use the receiving OS separator.
    PowerShell,
    /// Nushell. PATH edits use the receiving OS separator. Environment lookup
    /// is case-insensitive even on Unix.
    Nushell,
}

impl Shell {
    /// Parses `sh`, `bash`, `zsh`, `fish`, `powershell` (`pwsh`), or `nushell`
    /// (`nu`), ignoring ASCII case. Returns `None` for unknown names.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        [
            ("sh", Self::Sh),
            ("bash", Self::Bash),
            ("zsh", Self::Zsh),
            ("fish", Self::Fish),
            ("powershell", Self::PowerShell),
            ("pwsh", Self::PowerShell),
            ("nu", Self::Nushell),
            ("nushell", Self::Nushell),
        ]
        .into_iter()
        .find_map(|(name, shell)| value.eq_ignore_ascii_case(name).then_some(shell))
    }

    /// Returns the canonical lowercase name of this shell.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::PowerShell => "powershell",
            Self::Nushell => "nushell",
        }
    }
}

impl std::fmt::Display for Shell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The error returned when parsing an unknown shell name with
/// [`std::str::FromStr`] for [`Shell`].
///
/// The rejected input is not stored or echoed, matching this crate's
/// redaction of caller-provided text in diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ParseShellError;

impl std::fmt::Display for ParseShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unknown shell name")
    }
}

impl std::error::Error for ParseShellError {}

impl std::str::FromStr for Shell {
    type Err = ParseShellError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(value).ok_or(ParseShellError)
    }
}

/// Renders changes as a script for `shell` on the host platform family.
pub(crate) fn render(changes: &[EnvChange], shell: Shell) -> Result<String> {
    render_for(changes, shell, Platform::host())
}

/// Renders changes as a script for `shell`, validating PATH entries against
/// the explicit target `platform` separator for PowerShell and Nushell.
/// POSIX shells and Fish always use `:`.
pub(crate) fn render_for(
    changes: &[EnvChange],
    shell: Shell,
    platform: Platform,
) -> Result<String> {
    let separator = match shell {
        Shell::Sh | Shell::Bash | Shell::Zsh | Shell::Fish => ':',
        Shell::PowerShell | Shell::Nushell => platform.path_separator(),
    };
    let mut capacity = changes.len().saturating_sub(1);
    let mut nu_keys = HashMap::with_capacity(if shell == Shell::Nushell {
        changes.len()
    } else {
        0
    });
    for change in changes {
        let key = change.key();
        if shell == Shell::Nushell
            && let Some(original) = nu_keys.insert(Platform::Windows.index_key(key), key)
            && original != key
        {
            return Err(EnvError::nushell_collision(
                original.to_owned(),
                key.to_owned(),
            ));
        }
        let key = key.len();
        let extra = match change {
            EnvChange::Set { value, .. } => key
                .saturating_add(quoted_len(value, shell))
                .saturating_add(12),
            EnvChange::Unset { .. } => key.saturating_mul(2).saturating_add(77),
            EnvChange::PathPrepend { value, .. } | EnvChange::PathAppend { value, .. } => {
                if value.contains(separator) {
                    return Err(EnvError::invalid_path_entry(
                        InvalidPathEntryReason::ContainsSeparator,
                    ));
                }
                // Nushell PATH rendering mentions the key six times.
                key.saturating_mul(6)
                    .saturating_add(quoted_len(value, shell).saturating_mul(2))
                    .saturating_add(175)
            }
        };
        capacity = capacity.saturating_add(extra);
    }
    let mut out = String::with_capacity(capacity);
    for (index, change) in changes.iter().enumerate() {
        if index != 0 {
            out.push('\n');
        }
        match shell {
            Shell::Sh | Shell::Bash | Shell::Zsh => render_posix(&mut out, change),
            Shell::Fish => render_fish(&mut out, change),
            Shell::PowerShell => render_powershell(&mut out, change),
            Shell::Nushell => render_nu(&mut out, change),
        }
    }
    Ok(out)
}

fn powershell_quote(ch: char) -> bool {
    matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}')
}

/// Characters Nushell double-quoting must escape beyond `\"` and `\\`:
/// all C0/C1 controls (`char::is_control`, which includes NEL U+0085), the
/// Unicode line/paragraph separators, and bidi override/isolate/mark
/// controls that could visually reorder a rendered script.
fn nu_needs_unicode_escape(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{2028}' | '\u{2029}')
        || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
}

fn nu_escaped_len(ch: char) -> usize {
    // Emitted length when `ch` is rendered inside Nushell double quotes.
    match ch {
        '\\' | '"' | '\n' | '\r' | '\t' => 2,
        c if nu_needs_unicode_escape(c) => {
            let code = c as u32;
            let mut digits = 1usize;
            let mut rest = code >> 4;
            while rest > 0 {
                digits = digits.saturating_add(1);
                rest >>= 4;
            }
            // `\u{` + hex digits + `}`
            3usize.saturating_add(digits).saturating_add(1)
        }
        c => c.len_utf8(),
    }
}

fn quoted_len(value: &str, shell: Shell) -> usize {
    let extra = match shell {
        Shell::Sh | Shell::Bash | Shell::Zsh => value
            .bytes()
            .filter(|&b| b == b'\'')
            .count()
            .saturating_mul(4),
        Shell::Fish => value
            .bytes()
            .filter(|&b| matches!(b, b'\\' | b'\''))
            .count(),
        Shell::PowerShell => value
            .chars()
            .filter(|&ch| powershell_quote(ch))
            .fold(0usize, |acc, ch| acc.saturating_add(ch.len_utf8())),
        Shell::Nushell => value.chars().fold(0usize, |acc, ch| {
            acc.saturating_add(nu_escaped_len(ch))
                .saturating_sub(ch.len_utf8())
        }),
    };
    2usize.saturating_add(value.len()).saturating_add(extra)
}

fn quote(out: &mut String, value: &str, shell: Shell) {
    // Each arm copies unescaped spans with a single `push_str` rather than
    // pushing character by character.
    match shell {
        Shell::Sh | Shell::Bash | Shell::Zsh => {
            out.push('\'');
            let mut start = 0usize;
            for (index, ch) in value.char_indices() {
                if ch == '\'' {
                    out.push_str(&value[start..index]);
                    out.push_str("'\"'\"'");
                    start = index + ch.len_utf8();
                }
            }
            out.push_str(&value[start..]);
            out.push('\'');
        }
        Shell::Fish => {
            out.push('\'');
            let mut start = 0usize;
            for (index, ch) in value.char_indices() {
                if ch == '\\' || ch == '\'' {
                    out.push_str(&value[start..index]);
                    out.push('\\');
                    out.push(ch);
                    start = index + ch.len_utf8();
                }
            }
            out.push_str(&value[start..]);
            out.push('\'');
        }
        Shell::PowerShell => {
            out.push('\'');
            let mut start = 0usize;
            for (index, ch) in value.char_indices() {
                if powershell_quote(ch) {
                    let end = index + ch.len_utf8();
                    out.push_str(&value[start..end]);
                    out.push(ch);
                    start = end;
                }
            }
            out.push_str(&value[start..]);
            out.push('\'');
        }
        Shell::Nushell => {
            out.push('"');
            let mut start = 0usize;
            for (index, ch) in value.char_indices() {
                let escaped: Option<&str> = match ch {
                    '\\' => Some("\\\\"),
                    '"' => Some("\\\""),
                    '\n' => Some("\\n"),
                    '\r' => Some("\\r"),
                    '\t' => Some("\\t"),
                    _ => None,
                };
                let unicode = escaped.is_none() && nu_needs_unicode_escape(ch);
                if escaped.is_some() || unicode {
                    out.push_str(&value[start..index]);
                    if let Some(text) = escaped {
                        out.push_str(text);
                    } else {
                        let _ = write!(out, "\\u{{{:x}}}", ch as u32);
                    }
                    start = index + ch.len_utf8();
                }
            }
            out.push_str(&value[start..]);
            out.push('"');
        }
    }
}

fn render_posix(o: &mut String, c: &EnvChange) {
    match c {
        EnvChange::Set { key, value } => {
            o.push_str("export ");
            o.push_str(key);
            o.push('=');
            quote(o, value, Shell::Sh);
        }
        EnvChange::Unset { key } => {
            o.push_str("unset -v ");
            o.push_str(key);
        }
        EnvChange::PathPrepend { key, value } => {
            o.push_str("export ");
            o.push_str(key);
            o.push('=');
            quote(o, value, Shell::Sh);
            let _ = write!(o, "\"${{{key}:+:${{{key}}}}}\"");
        }
        EnvChange::PathAppend { key, value } => {
            o.push_str("export ");
            o.push_str(key);
            let _ = write!(o, "=\"${{{key}:+${{{key}}}:}}\"");
            quote(o, value, Shell::Sh);
        }
    }
}
fn render_fish(o: &mut String, c: &EnvChange) {
    match c {
        EnvChange::Set { key, value } => {
            let _ = write!(o, "set -gx {key}");
            if key != "PATH" || !value.is_empty() {
                o.push(' ');
                quote(o, value, Shell::Fish);
            }
        }
        EnvChange::Unset { key } => {
            let _ = write!(o, "if set -qg {key}; set -eg {key}; end");
        }
        EnvChange::PathPrepend { key, value } => {
            let _ = write!(
                o,
                "if set -q {key}; and test -n \"${key}\"; set -gx --path {key} "
            );
            quote(o, value, Shell::Fish);
            let _ = write!(o, " ${key}; else; set -gx --path {key} ");
            quote(o, value, Shell::Fish);
            o.push_str("; end");
        }
        EnvChange::PathAppend { key, value } => {
            let _ = write!(
                o,
                "if set -q {key}; and test -n \"${key}\"; set -gx --path {key} ${key} "
            );
            quote(o, value, Shell::Fish);
            let _ = write!(o, "; else; set -gx --path {key} ");
            quote(o, value, Shell::Fish);
            o.push_str("; end");
        }
    }
}
fn render_powershell(o: &mut String, c: &EnvChange) {
    match c {
        EnvChange::Set { key, value } => {
            let _ = write!(o, "$env:{key} = ");
            quote(o, value, Shell::PowerShell);
        }
        EnvChange::Unset { key } => {
            let _ = write!(
                o,
                "if (Test-Path -LiteralPath 'Env:{key}') {{ Remove-Item -LiteralPath 'Env:{key}' }}"
            );
        }
        EnvChange::PathPrepend { key, value } | EnvChange::PathAppend { key, value } => {
            let pre = matches!(c, EnvChange::PathPrepend { .. });
            let _ = write!(
                o,
                "if ([string]::IsNullOrEmpty($env:{key})) {{ $env:{key} = "
            );
            quote(o, value, Shell::PowerShell);
            let _ = write!(o, " }} else {{ $env:{key} = ");
            if pre {
                quote(o, value, Shell::PowerShell);
            } else {
                let _ = write!(o, "$env:{key}");
            }
            let _ = write!(o, " + [IO.Path]::PathSeparator + ");
            if pre {
                let _ = write!(o, "$env:{key}");
            } else {
                quote(o, value, Shell::PowerShell);
            }
            o.push_str(" }");
        }
    }
}
fn render_nu(o: &mut String, c: &EnvChange) {
    match c {
        EnvChange::Set { key, value } => {
            let _ = write!(o, "$env.{key} = ");
            quote(o, value, Shell::Nushell);
        }
        EnvChange::Unset { key } => {
            let _ = write!(o, "hide-env --ignore-errors {key}");
        }
        EnvChange::PathPrepend { key, value } | EnvChange::PathAppend { key, value } => {
            render_nu_path(o, key, value, matches!(c, EnvChange::PathPrepend { .. }));
        }
    }
}

fn render_nu_path(out: &mut String, key: &str, value: &str, prepend: bool) {
    let _ = write!(out, "$env.{key} = if ($env.{key}? | is-empty)");
    if key.eq_ignore_ascii_case("PATH") {
        let _ = write!(out, " or ($env.{key} == [\"\"]) {{ ");
        nu_list_entry(out, value);
        let _ = write!(out, " }} else {{ ");
        if prepend {
            nu_list_entry(out, value);
            out.push_str(" ++ ");
        }
        let _ = write!(
            out,
            "(if (($env.{key} | describe) =~ '^list') {{ $env.{key} }} else {{ ($env.{key} | split row (char esep)) }})"
        );
        if !prepend {
            out.push_str(" ++ ");
            nu_list_entry(out, value);
        }
    } else {
        out.push_str(" { ");
        quote(out, value, Shell::Nushell);
        out.push_str(" } else { ");
        if prepend {
            quote(out, value, Shell::Nushell);
            let _ = write!(out, " + (char esep) + $env.{key}");
        } else {
            let _ = write!(out, "$env.{key} + (char esep) + ");
            quote(out, value, Shell::Nushell);
        }
    }
    out.push_str(" }");
}

fn nu_list_entry(out: &mut String, value: &str) {
    out.push('[');
    quote(out, value, Shell::Nushell);
    out.push(']');
}
