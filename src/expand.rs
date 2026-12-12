use std::borrow::Cow;
use std::fmt;

use crate::error::check_value;
use crate::{
    EnvError, Environment, LimitKind, Platform, Result, SyntaxReason, name_continue, name_start,
    valid_name,
};

type Getter<'a> = Box<dyn FnMut(&str) -> Option<String> + 'a>;
type Setter<'a> = dyn FnMut(&str, &str) -> std::result::Result<(), String> + 'a;
type Runner<'a> = dyn FnMut(&[&str]) -> std::result::Result<String, String> + 'a;

const MAX_DEPTH: usize = 128;
const DEFAULTS: Settings = Settings {
    syntax: Syntax {
        windows: false,
        positional: false,
        commands: false,
        max_depth: 16,
    },
    max_input: 1024 * 1024,
    max_output: 1024 * 1024,
    max_commands: 32,
};

/// Options for expanding environment templates without implicit process access.
///
/// Names match `[A-Za-z_][A-Za-z0-9_]*`. Both `$NAME` and `${NAME}` return
/// the value literally, without expanding its contents. Missing values expand
/// to empty text. A non-ASCII character ends an unbraced name; non-ASCII
/// characters are not allowed in a braced name. For missing **or empty** values:
///
/// - `${NAME:-word}` and `${NAME:word}` expand and return `word`.
/// - `${NAME:=word}` expands `word` once and stores the result in the scope.
/// - `${NAME:?message}` returns [`EnvError::Required`] with the literal message.
///
/// Unselected operands do not look up values, assign, or call the command runner.
/// Nested `${...}` is checked for structural errors even in unselected operands
/// and literal `:?` messages. Otherwise, unbraced and percent references in
/// those operands are not checked, except during enabled command preflight.
/// `$$` is a literal dollar. A run of backslashes before `$` emits one backslash
/// per pair. An odd final backslash makes `$` literal. Inside brace operands the
/// same rule applies to `{` and `}`. Other backslashes outside commands are literal.
/// Without a runner, `$(...)` stays byte-for-byte literal, including references
/// inside it. Delimiter scanning still observes the nesting limit. An unclosed
/// opaque command at the top level stays literal through end of input; inside
/// a brace operand it is a syntax error.
pub struct ExpandOptions<'a> {
    settings: Settings,
    get: Option<Getter<'a>>,
    set: Option<Box<Setter<'a>>>,
    runner: Option<Box<Runner<'a>>>,
    environment: Option<&'a Environment>,
    unix_args: Option<Vec<String>>,
}

impl fmt::Debug for ExpandOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.settings;
        f.debug_struct("ExpandOptions")
            .field("windows_variables", &settings.syntax.windows)
            .field("max_depth", &settings.syntax.max_depth)
            .field("max_input_bytes", &settings.max_input)
            .field("max_output_bytes", &settings.max_output)
            .field("max_commands", &settings.max_commands)
            .finish_non_exhaustive()
    }
}

impl Default for ExpandOptions<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ExpandOptions<'a> {
    /// Creates pure options with no fallback bindings or callbacks.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            settings: DEFAULTS,
            get: None,
            set: None,
            runner: None,
            environment: None,
            unix_args: None,
        }
    }

    /// Installs a lookup for names absent from the scope, before the fallback
    /// environment. `None` continues to the fallback. `Some("")` does not.
    #[must_use]
    pub fn with_get(mut self, get: impl FnMut(&str) -> Option<String> + 'a) -> Self {
        self.get = Some(Box::new(get));
        self
    }

    /// Installs a callback that receives the expanded `:=` value before it is
    /// written to the scope. If it fails, the target is not written.
    /// Classify typed callback errors before converting them to text; the crate
    /// stores only the message and omits it from default error formatting.
    #[must_use]
    pub fn with_set(
        mut self,
        set: impl FnMut(&str, &str) -> std::result::Result<(), String> + 'a,
    ) -> Self {
        self.set = Some(Box::new(set));
        self
    }

    /// Uses an immutable fallback environment without copying it. Its platform
    /// also determines key comparison in a fresh per-call scope.
    #[must_use]
    pub const fn with_environment(mut self, environment: &'a Environment) -> Self {
        self.environment = Some(environment);
        self
    }

    /// Enables `%NAME%` references and `%%` for a literal percent. Off by default.
    #[must_use]
    pub const fn with_windows_variables(mut self, enabled: bool) -> Self {
        self.settings.syntax.windows = enabled;
        self
    }

    /// Supplies positional arguments indexed from zero. Argument zero is the
    /// first supplied value. Missing indices, including overflow, expand as
    /// unset. Positional arguments are available on every platform, support
    /// fallbacks, and cannot be assigned.
    #[must_use]
    pub fn with_unix_args(
        mut self,
        arguments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.unix_args = Some(arguments.into_iter().map(Into::into).collect());
        self.settings.syntax.positional = true;
        self
    }

    /// Enables `$(...)` and hands parsed arguments to a caller-owned runner.
    ///
    /// Unquoted ASCII whitespace separates arguments. Single quotes are literal.
    /// Double quotes allow expansion and backslash escapes for `"`, `\`, and `$`.
    /// Unquoted backslashes quote the next character. Expanded values are not
    /// split, and the runner's returned text is not trimmed or expanded.
    ///
    /// Before evaluating any command argument, the parser checks the syntax of
    /// the whole substitution, including nested commands and expandable
    /// operands, even if an operand is not selected. Literal `:?` messages
    /// retain the structural checks described on [`ExpandOptions`].
    ///
    /// The crate does not spawn a process. If you do so in the runner, authorize
    /// the program and arguments and enforce your own time and capture limits.
    /// This crate can check the size of the returned string only after the call.
    /// Classify typed runner errors before converting them to text; the crate
    /// stores only the message and omits it from default error formatting.
    #[must_use]
    pub fn with_command_runner(
        mut self,
        runner: impl FnMut(&[&str]) -> std::result::Result<String, String> + 'a,
    ) -> Self {
        self.runner = Some(Box::new(runner));
        self.settings.syntax.commands = true;
        self
    }

    /// Sets brace and command nesting depth. The default is 16. Values above
    /// 128 are capped to bound stack use. Zero allows only unbraced references.
    #[must_use]
    pub const fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.settings.syntax.max_depth = if max_depth > MAX_DEPTH {
            MAX_DEPTH
        } else {
            max_depth
        };
        self
    }

    /// Sets the per-call input limit in UTF-8 bytes. The default is 1 MiB.
    #[must_use]
    pub const fn with_max_input_bytes(mut self, max_input_bytes: usize) -> Self {
        self.settings.max_input = max_input_bytes;
        self
    }

    /// Sets the byte limit for output and in-progress command arguments, and
    /// separately for the sum of all assigned value bytes. The default is 1 MiB.
    #[must_use]
    pub const fn with_max_output_bytes(mut self, max_output_bytes: usize) -> Self {
        self.settings.max_output = max_output_bytes;
        self
    }

    /// Sets the number of permitted runner calls per expansion, including nested
    /// substitutions. The default is 32.
    #[must_use]
    pub const fn with_max_commands(mut self, max_commands: usize) -> Self {
        self.settings.max_commands = max_commands;
        self
    }

    /// Expands with a fresh assignment scope. Without a fallback environment,
    /// the scope uses case-sensitive keys on every host.
    ///
    /// # Errors
    ///
    /// The same errors as [`Self::expand_in`].
    pub fn expand(&mut self, value: &str) -> Result<String> {
        let platform = self
            .environment
            .map_or(Platform::Unix, Environment::platform);
        self.expand_in(value, &mut Environment::new(platform))
    }

    /// Expands with a caller-supplied scope. Named lookups check the current
    /// scope, then the getter, then the fallback environment. An empty hit
    /// masks later sources, but can select a brace operand. Each environment
    /// uses its own platform's key comparison, even if the two platforms differ.
    /// The getter receives the spelling in the template.
    ///
    /// Successful assignments remain in the scope even if a later part fails.
    /// Callback side effects are not rolled back.
    ///
    /// # Errors
    ///
    /// Returns [`EnvError::Syntax`] for malformed references, [`EnvError::Required`]
    /// for a selected `:?`, [`EnvError::NulValue`] for a NUL in an assignment,
    /// and [`EnvError::LimitExceeded`] when a budget is exhausted. Callback
    /// failures return [`EnvError::SetFailed`] or [`EnvError::CommandFailed`].
    pub fn expand_in(&mut self, value: &str, scope: &mut Environment) -> Result<String> {
        let Self {
            settings,
            get,
            set,
            runner,
            environment,
            unix_args,
        } = self;
        let lookup = |name: &str| {
            get.as_mut()
                .and_then(|get| get(name))
                .map(Cow::Owned)
                .or_else(|| environment.and_then(|env| env.get(name)).map(Cow::Borrowed))
        };
        Evaluation {
            settings: *settings,
            scope,
            lookup,
            set: set.as_deref_mut(),
            runner: runner.as_deref_mut(),
            args: unix_args.as_deref(),
            commands_left: settings.max_commands,
            assignment_bytes_left: settings.max_output,
        }
        .run(value)
    }
}

/// Expands with the given options and a fresh assignment scope.
///
/// # Errors
///
/// The same errors as [`ExpandOptions::expand`].
pub fn expand(value: &str, mut options: ExpandOptions<'_>) -> Result<String> {
    options.expand(value)
}

/// Expands using an explicit borrowed lookup and a fresh local assignment scope.
///
/// Uses the same grammar and limits as [`ExpandOptions::new`]. Neither the
/// lookup callback nor its returned values are cloned or boxed by this function.
///
/// # Errors
///
/// See [`ExpandOptions::expand_in`] for the syntax, assignment, and limit errors.
pub fn expand_with<'a>(
    value: &str,
    mut lookup: impl FnMut(&str) -> Option<&'a str>,
) -> Result<String> {
    Evaluation {
        settings: DEFAULTS,
        scope: &mut Environment::new(Platform::Unix),
        lookup: |name: &str| lookup(name).map(Cow::Borrowed),
        set: None,
        runner: None,
        args: None,
        commands_left: DEFAULTS.max_commands,
        assignment_bytes_left: DEFAULTS.max_output,
    }
    .run(value)
}

#[derive(Clone, Copy)]
struct Settings {
    syntax: Syntax,
    max_input: usize,
    max_output: usize,
    max_commands: usize,
}

struct Evaluation<'a, 'set, 'run, Lookup> {
    settings: Settings,
    scope: &'a mut Environment,
    lookup: Lookup,
    set: Option<&'a mut Setter<'set>>,
    runner: Option<&'a mut Runner<'run>>,
    args: Option<&'a [String]>,
    commands_left: usize,
    assignment_bytes_left: usize,
}

impl<'value, Lookup: FnMut(&str) -> Option<Cow<'value, str>>> Evaluation<'_, '_, '_, Lookup> {
    fn run(mut self, value: &str) -> Result<String> {
        check_limit(value.len(), self.settings.max_input, LimitKind::InputBytes)?;
        if !value
            .bytes()
            .any(|byte| marker(byte, self.settings.syntax.windows))
        {
            check_limit(
                value.len(),
                self.settings.max_output,
                LimitKind::OutputBytes,
            )?;
            return Ok(value.to_owned());
        }
        let mut output = Output::new(self.settings.max_output);
        self.text(value, &mut output, 0, false)?;
        Ok(output.text)
    }

    fn text(
        &mut self,
        mut input: &str,
        out: &mut Output,
        depth: usize,
        in_braces: bool,
    ) -> Result<()> {
        let grammar = self.settings.syntax;
        while let Some(marker_index) = input.bytes().position(|byte| marker(byte, grammar.windows))
        {
            out.push(&input[..marker_index])?;
            input = &input[marker_index..];
            if input.as_bytes()[0] == b'\\' {
                let (slashes, escaped) = backslashes(input, in_braces);
                let kept = if escaped { slashes / 2 } else { slashes };
                out.push(&input[..kept])?;
                input = &input[slashes..];
                if escaped && slashes % 2 != 0 {
                    out.push(&input[..1])?;
                    input = &input[1..];
                }
            } else {
                let (part, consumed) = match grammar.reference(input, depth, Scan::Structure) {
                    Err(EnvError::Syntax { .. })
                        if !in_braces && !grammar.commands && input.starts_with("$(") =>
                    {
                        // At top level an unterminated opaque command owns the rest of the input.
                        return out.push(input);
                    }
                    reference => reference?,
                };
                self.part(part, out, depth)?;
                input = &input[consumed..];
            }
        }
        out.push(input)
    }

    fn part(&mut self, part: Part<'_>, out: &mut Output, depth: usize) -> Result<()> {
        match part {
            Part::Text(text) => out.push(text),
            Part::Variable { name, op, operand } => self.variable(name, op, operand, out, depth),
            Part::Command(body) => self.command(body, out, depth + 1),
        }
    }

    fn variable(
        &mut self,
        name: &str,
        op: Operator,
        operand: &str,
        out: &mut Output,
        depth: usize,
    ) -> Result<()> {
        let value = if name.as_bytes()[0].is_ascii_digit() {
            name.parse::<usize>()
                .ok()
                .and_then(|index| self.args?.get(index))
                .map(|arg| Cow::Borrowed(arg.as_str()))
        } else {
            self.scope
                .get(name)
                .map(Cow::Borrowed)
                .or_else(|| (self.lookup)(name))
        };
        if matches!(op, Operator::Value) || value.as_ref().is_some_and(|value| !value.is_empty()) {
            return out.push(value.as_deref().unwrap_or_default());
        }
        match op {
            Operator::Value => unreachable!(),
            Operator::Default => self.text(operand, out, depth + 1, true),
            Operator::Required => Err(EnvError::Required {
                message: operand.to_owned(),
            }),
            Operator::Assign => {
                let start = out.text.len();
                self.text(operand, out, depth + 1, true)?;
                let assigned = &out.text[start..];
                check_value(assigned)?;
                self.assignment_bytes_left = self
                    .assignment_bytes_left
                    .checked_sub(assigned.len())
                    .ok_or(limit(LimitKind::OutputBytes))?;
                if let Some(set) = &mut self.set {
                    set(name, assigned).map_err(|message| EnvError::SetFailed {
                        key: name.to_owned(),
                        message,
                    })?;
                }
                self.scope
                    .insert_valid(name.to_owned(), assigned.to_owned());
                Ok(())
            }
        }
    }

    fn command(&mut self, body: &str, out: &mut Output, depth: usize) -> Result<()> {
        // Reserve this call before expanding its arguments, which can have commands of their own.
        self.commands_left = self
            .commands_left
            .checked_sub(1)
            .ok_or(limit(LimitKind::Commands))?;
        let mut lexer = CommandLexer::new(body, self.settings.syntax, depth, false);
        let mut words = Vec::new();
        let mut buffer = Output::new(out.remaining());
        let mut word_start = None;
        loop {
            match lexer.next()? {
                CommandToken::Part(part) => {
                    word_start.get_or_insert(buffer.text.len());
                    self.part(part, &mut buffer, depth)?;
                }
                boundary => {
                    if let Some(start) = word_start.take() {
                        words.push(start..buffer.text.len());
                    }
                    if matches!(boundary, CommandToken::End) {
                        break;
                    }
                }
            }
        }
        let args: Vec<_> = words.into_iter().map(|word| &buffer.text[word]).collect();
        let result = self
            .runner
            .as_mut()
            .expect("validated command requires a runner")(&args)
        .map_err(|message| EnvError::CommandFailed { message })?;
        drop(args);
        drop(buffer);
        out.push(&result)
    }
}

struct Output {
    text: String,
    limit: usize,
}

impl Output {
    const fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
        }
    }

    fn remaining(&self) -> usize {
        self.limit - self.text.len()
    }

    fn push(&mut self, text: &str) -> Result<()> {
        let length = self.text.len();
        check_limit(text.len(), self.remaining(), LimitKind::OutputBytes)?;
        let needed = length + text.len();
        let capacity = self.text.capacity();
        if needed > capacity {
            let target = needed.max(capacity.saturating_mul(2).min(self.limit));
            self.text.reserve_exact(target - length);
        }
        self.text.push_str(text);
        Ok(())
    }
}

fn check_limit(value: usize, max: usize, kind: LimitKind) -> Result<()> {
    if value > max {
        Err(limit(kind))
    } else {
        Ok(())
    }
}

const fn limit(kind: LimitKind) -> EnvError {
    EnvError::LimitExceeded { kind }
}

const fn syntax(reason: SyntaxReason) -> EnvError {
    EnvError::Syntax { reason }
}

const fn marker(byte: u8, windows: bool) -> bool {
    matches!(byte, b'$' | b'\\') || (windows && byte == b'%')
}

fn backslashes(input: &str, in_braces: bool) -> (usize, bool) {
    let slashes = input.bytes().take_while(|&byte| byte == b'\\').count();
    let next = input.as_bytes().get(slashes);
    (
        slashes,
        next == Some(&b'$') || (in_braces && matches!(next, Some(b'{' | b'}'))),
    )
}

#[derive(Clone, Copy)]
struct Syntax {
    windows: bool,
    positional: bool,
    commands: bool,
    max_depth: usize,
}

#[derive(Clone, Copy)]
enum Part<'a> {
    Text(&'a str),
    Variable {
        name: &'a str,
        op: Operator,
        operand: &'a str,
    },
    Command(&'a str),
}

#[derive(Clone, Copy)]
enum Operator {
    Value,
    Default,
    Assign,
    Required,
}

#[derive(Clone, Copy, PartialEq)]
enum Scan {
    // Find operand boundaries and validate nested braced references.
    Structure,
    // Also validate ordinary references, even in operands not evaluated later.
    Preflight,
    // Find boundaries only, without interpreting the command as a template.
    Opaque,
}

impl Syntax {
    fn reference(self, input: &str, depth: usize, scan: Scan) -> Result<(Part<'_>, usize)> {
        if let Some(tail) = input.strip_prefix('%') {
            let end = tail
                .find('%')
                .ok_or_else(|| syntax(SyntaxReason::MissingClosingPercent))?;
            if end == 0 {
                return Ok((Part::Text("%"), 2));
            }
            let name = &tail[..end];
            if !valid_name(name) {
                return Err(syntax(SyntaxReason::InvalidPercentName));
            }
            return Ok((
                Part::Variable {
                    name,
                    op: Operator::Value,
                    operand: "",
                },
                end + 2,
            ));
        }
        let tail = &input[1..];
        match tail.as_bytes().first() {
            Some(b'$') => Ok((Part::Text("$"), 2)),
            Some(b'{') => self.braced(&tail[1..], depth + 1, scan),
            Some(b'(') => self.read_command(input, depth + 1),
            Some(byte) if name_continue(*byte) => {
                let name = self.name(tail)?;
                Ok((
                    Part::Variable {
                        name,
                        op: Operator::Value,
                        operand: "",
                    },
                    name.len() + 1,
                ))
            }
            _ => Ok((Part::Text("$"), 1)),
        }
    }

    fn name(self, input: &str) -> Result<&str> {
        let end = input
            .bytes()
            .take_while(|&byte| name_continue(byte))
            .count();
        let name = &input[..end];
        if let Some(&first) = name.as_bytes().first()
            && (name_start(first)
                || (self.positional && name.bytes().all(|byte| byte.is_ascii_digit())))
        {
            return Ok(name);
        }
        Err(syntax(SyntaxReason::InvalidVariableName))
    }

    fn braced(self, input: &str, depth: usize, scan: Scan) -> Result<(Part<'_>, usize)> {
        check_limit(depth, self.max_depth, LimitKind::Depth)?;
        let name = self.name(input)?;
        let rest = &input[name.len()..];
        let (op, offset) = match rest.as_bytes() {
            [b'}', ..] => {
                return Ok((
                    Part::Variable {
                        name,
                        op: Operator::Value,
                        operand: "",
                    },
                    name.len() + 3,
                ));
            }
            [b':', b'-', ..] => (Operator::Default, 2),
            [b':', b'=', ..] => (Operator::Assign, 2),
            [b':', b'?', ..] => (Operator::Required, 2),
            [b':', ..] => (Operator::Default, 1),
            [] => return Err(syntax(SyntaxReason::MissingClosingBrace)),
            _ => return Err(syntax(SyntaxReason::ExpectedBraceOperatorOrClose)),
        };
        if matches!(op, Operator::Assign) && name.as_bytes()[0].is_ascii_digit() {
            return Err(syntax(SyntaxReason::PositionalAssignment));
        }
        let body = &rest[offset..];
        let operand_scan = if matches!(op, Operator::Required) {
            Scan::Structure
        } else {
            scan
        };
        let end = self.operand_end(body, depth, operand_scan)?;
        Ok((
            Part::Variable {
                name,
                op,
                operand: &body[..end],
            },
            3 + name.len() + offset + end,
        ))
    }

    fn operand_end(self, body: &str, depth: usize, scan: Scan) -> Result<usize> {
        let mut cursor = 0;
        let mut braces = 0;
        let bytes = body.as_bytes();
        while let Some(&byte) = bytes.get(cursor) {
            match byte {
                b'\\' => {
                    let (slashes, escaped) = backslashes(&body[cursor..], true);
                    cursor += slashes + usize::from(escaped && slashes % 2 != 0);
                }
                b'{' => {
                    braces += 1;
                    check_limit(depth + braces, self.max_depth, LimitKind::Depth)?;
                    cursor += 1;
                }
                b'}' if braces == 0 => return Ok(cursor),
                b'}' => {
                    braces -= 1;
                    cursor += 1;
                }
                b'$' if scan == Scan::Opaque => {
                    cursor += self.opaque_reference(&body[cursor..], depth + braces)?;
                }
                b'$' if scan == Scan::Preflight
                    || matches!(bytes.get(cursor + 1), Some(b'$' | b'{' | b'(')) =>
                {
                    let (_, consumed) = self.reference(&body[cursor..], depth + braces, scan)?;
                    cursor += consumed;
                }
                b'%' if scan == Scan::Preflight && self.windows => {
                    let (_, consumed) = self.reference(&body[cursor..], depth + braces, scan)?;
                    cursor += consumed;
                }
                _ => cursor += 1,
            }
        }
        Err(syntax(SyntaxReason::MissingClosingBrace))
    }

    fn opaque_reference(self, input: &str, depth: usize) -> Result<usize> {
        match input.as_bytes().get(1) {
            Some(b'$') => Ok(2),
            Some(b'{') => {
                check_limit(depth + 1, self.max_depth, LimitKind::Depth)?;
                Ok(3 + self.operand_end(&input[2..], depth + 1, Scan::Opaque)?)
            }
            Some(b'(') => self
                .read_command(input, depth + 1)
                .map(|(_, consumed)| consumed),
            _ => Ok(1),
        }
    }

    fn read_command(self, input: &str, depth: usize) -> Result<(Part<'_>, usize)> {
        check_limit(depth, self.max_depth, LimitKind::Depth)?;
        let mut lexer = CommandLexer::new(&input[2..], self, depth, true);
        let mut has_word = false;
        loop {
            match lexer.next()? {
                CommandToken::End => {
                    let consumed = lexer.cursor + 2;
                    let part = if self.commands {
                        if !has_word {
                            return Err(syntax(SyntaxReason::EmptyCommand));
                        }
                        Part::Command(&input[2..consumed])
                    } else {
                        Part::Text(&input[..consumed])
                    };
                    return Ok((part, consumed));
                }
                CommandToken::Part(_) => has_word = true,
                CommandToken::Separator => {}
            }
        }
    }
}

enum CommandToken<'a> {
    Part(Part<'a>),
    Separator,
    End,
}

#[derive(Clone, Copy)]
enum Quote {
    None,
    Single,
    Double,
}

// Both delimiter discovery and argument evaluation consume these same tokens.
// Delimiter discovery validates the whole command before evaluating any of it.
struct CommandLexer<'a> {
    body: &'a str,
    syntax: Syntax,
    depth: usize,
    preflight: bool,
    cursor: usize,
    quote: Quote,
    parens: usize,
}

impl<'a> CommandLexer<'a> {
    const fn new(body: &'a str, syntax: Syntax, depth: usize, preflight: bool) -> Self {
        Self {
            body,
            syntax,
            depth,
            preflight,
            cursor: 0,
            quote: Quote::None,
            parens: 0,
        }
    }

    fn next(&mut self) -> Result<CommandToken<'a>> {
        use CommandToken::{End, Separator};
        let tail = &self.body[self.cursor..];
        let Some(&byte) = tail.as_bytes().first() else {
            return Err(syntax(match self.quote {
                Quote::None => SyntaxReason::MissingClosingCommand,
                _ => SyntaxReason::UnmatchedCommandQuote,
            }));
        };
        let token = match (self.quote, byte) {
            (Quote::Single, b'\'') | (Quote::Double, b'"') => self.quote(Quote::None),
            (Quote::None, b'\'') => self.quote(Quote::Single),
            (Quote::None, b'"') => self.quote(Quote::Double),
            (Quote::None, b'\\') => {
                self.cursor += 1;
                let escape = self.body[self.cursor..]
                    .chars()
                    .next()
                    .ok_or_else(|| syntax(SyntaxReason::DanglingCommandEscape))?;
                self.literal(escape.len_utf8())
            }
            (Quote::Double, b'\\')
                if matches!(tail.as_bytes().get(1), Some(b'\\' | b'"' | b'$')) =>
            {
                self.cursor += 1;
                self.literal(1)
            }
            (Quote::None, b')') => {
                if self.parens == 0 {
                    self.cursor += 1;
                    End
                } else {
                    self.parens -= 1;
                    self.literal(1)
                }
            }
            (Quote::None, b'(') => {
                self.parens += 1;
                check_limit(
                    self.depth + self.parens,
                    self.syntax.max_depth,
                    LimitKind::Depth,
                )?;
                self.literal(1)
            }
            (Quote::None, b) if b.is_ascii_whitespace() => {
                self.cursor += 1;
                Separator
            }
            (Quote::None | Quote::Double, b'$' | b'%') if self.reference_marker(byte) => {
                let depth = self.depth + self.parens;
                if self.syntax.commands {
                    let scan = if self.preflight {
                        Scan::Preflight
                    } else {
                        Scan::Structure
                    };
                    let (part, consumed) = self.syntax.reference(tail, depth, scan)?;
                    self.cursor += consumed;
                    CommandToken::Part(part)
                } else {
                    self.literal(self.syntax.opaque_reference(tail, depth)?)
                }
            }
            _ => {
                // All delimiters are ASCII. Scanning a span this way cannot cut a UTF-8 character.
                let len = tail
                    .bytes()
                    .skip(1)
                    .position(|b| self.delimiter(b))
                    .map_or(tail.len(), |end| end + 1);
                self.literal(len)
            }
        };
        Ok(token)
    }

    fn delimiter(&self, byte: u8) -> bool {
        let expansion = self.reference_marker(byte);
        match self.quote {
            Quote::None => {
                matches!(byte, b'\'' | b'"' | b'\\' | b'(' | b')')
                    || byte.is_ascii_whitespace()
                    || expansion
            }
            Quote::Single => byte == b'\'',
            Quote::Double => matches!(byte, b'"' | b'\\') || expansion,
        }
    }

    const fn reference_marker(&self, byte: u8) -> bool {
        byte == b'$' || (byte == b'%' && self.syntax.commands && self.syntax.windows)
    }
    fn quote(&mut self, quote: Quote) -> CommandToken<'a> {
        self.quote = quote;
        self.cursor += 1;
        CommandToken::Part(Part::Text(""))
    }

    fn literal(&mut self, len: usize) -> CommandToken<'a> {
        let start = self.cursor;
        self.cursor += len;
        CommandToken::Part(Part::Text(&self.body[start..self.cursor]))
    }
}
