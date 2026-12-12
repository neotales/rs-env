//! Shell-specific rendering for environment diffs.

use crate::{EnvChange, EnvError, Platform, Result};
use std::collections::HashMap;
use std::fmt::Write;

/// A shell dialect supported by the script renderer.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shell {
    /// POSIX `sh`.
    Sh,
    /// GNU Bash.
    Bash,
    /// Zsh.
    Zsh,
    /// Fish. An inherited empty `PATH` and empty fields in a nonempty `PATH`
    /// are normalized to `.`. See [`crate::EnvDiff::render`] for exact bindings.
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
}

/// Renders changes as a script for `shell`.
pub(crate) fn render(changes: &[EnvChange], shell: Shell) -> Result<String> {
    let separator = match shell {
        Shell::Sh | Shell::Bash | Shell::Zsh | Shell::Fish => ':',
        Shell::PowerShell | Shell::Nushell => Platform::host().path_separator(),
    };
    let mut capacity = changes.len().saturating_sub(1);
    let mut nu_keys = HashMap::new();
    for change in changes {
        let key = change.key();
        if shell == Shell::Nushell
            && nu_keys
                .insert(Platform::Windows.index_key(key), key)
                .is_some_and(|original| original != key)
        {
            return Err(EnvError::NushellKeyCollision);
        }
        let key = key.len();
        capacity += match change {
            EnvChange::Set { value, .. } => key + quoted_len(value, shell) + 12,
            EnvChange::Unset { .. } => 2 * key + 77,
            EnvChange::PathPrepend { value, .. } | EnvChange::PathAppend { value, .. } => {
                if value.contains(separator) {
                    return Err(EnvError::InvalidPathEntry);
                }
                5 * key + 2 * quoted_len(value, shell) + 175
            }
        };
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

fn quoted_len(value: &str, shell: Shell) -> usize {
    2 + value.len()
        + match shell {
            Shell::Sh | Shell::Bash | Shell::Zsh => {
                4 * value.bytes().filter(|&b| b == b'\'').count()
            }
            Shell::Fish => value
                .bytes()
                .filter(|&b| matches!(b, b'\\' | b'\''))
                .count(),
            Shell::PowerShell => value
                .chars()
                .filter(|&ch| powershell_quote(ch))
                .map(char::len_utf8)
                .sum(),
            Shell::Nushell => value
                .bytes()
                .map(|b| match b {
                    b'\\' | b'"' | b'\n' | b'\r' | b'\t' => 1,
                    0..=15 => 4,
                    16..=31 | 127 => 5,
                    _ => 0,
                })
                .sum(),
        }
}

fn quote(out: &mut String, value: &str, shell: Shell) {
    match shell {
        Shell::Sh | Shell::Bash | Shell::Zsh => {
            out.push('\'');
            for ch in value.chars() {
                if ch == '\'' {
                    out.push_str("'\"'\"'");
                } else {
                    out.push(ch);
                }
            }
            out.push('\'');
        }
        Shell::Fish => {
            out.push('\'');
            for ch in value.chars() {
                if ch == '\\' || ch == '\'' {
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push('\'');
        }
        Shell::PowerShell => {
            out.push('\'');
            for ch in value.chars() {
                out.push(ch);
                if powershell_quote(ch) {
                    out.push(ch);
                }
            }
            out.push('\'');
        }
        Shell::Nushell => {
            out.push('"');
            for ch in value.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c.is_ascii_control() => {
                        let _ = write!(out, "\\u{{{:x}}}", c as u32);
                    }
                    c => out.push(c),
                }
            }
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
