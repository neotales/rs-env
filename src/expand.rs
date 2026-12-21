use std::borrow::Cow;
use std::fmt;

use crate::error::check_value;
use crate::{
    EnvError, EnvErrorKind, Environment, LimitKind, Platform, Result, SyntaxReason, name_continue,
    name_start, valid_name,
};

type Getter<'a> = Box<dyn FnMut(&str) -> Option<Cow<'a, str>> + 'a>;
type Setter<'a> = dyn FnMut(&str, &str) -> std::result::Result<(), String> + 'a;
type Runner<'a> = dyn FnMut(&[&str]) -> std::result::Result<String, String> + 'a;

/// The hard upper bound for brace and command nesting depth.
///
/// [`ExpandOptions::with_max_depth`] caps its argument at this value to bound
/// stack use. The default limit is 16.
pub const MAX_DEPTH: usize = 128;
const DEFAULT_MAX_COMMAND_ARGS: usize = 1024;
const DEFAULT_MAX_ASSIGNMENTS: usize = 1024;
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
    max_command_args: DEFAULT_MAX_COMMAND_ARGS,
    max_assignments: DEFAULT_MAX_ASSIGNMENTS,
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
/// - `${NAME:?message}` returns [`EnvErrorKind::Required`](crate::EnvErrorKind::Required) with the literal message.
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
    positional_args: Option<Box<[String]>>,
}

impl fmt::Debug for ExpandOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let settings = self.settings;
        f.debug_struct("ExpandOptions")
            .field("windows_variables", &settings.syntax.windows)
            .field("has_get", &self.get.is_some())
            .field("has_set", &self.set.is_some())
            .field("has_runner", &self.runner.is_some())
            .field("has_environment", &self.environment.is_some())
            .field(
                "positional_args_len",
                &self.positional_args.as_ref().map(|args| args.len()),
            )
            .field("max_depth", &settings.syntax.max_depth)
            .field("max_input_bytes", &settings.max_input)
            .field("max_output_bytes", &settings.max_output)
            .field("max_commands", &settings.max_commands)
            .field("max_command_args", &settings.max_command_args)
            .field("max_assignments", &settings.max_assignments)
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
            positional_args: None,
        }
    }

    /// Installs a lookup for names absent from the scope, before the fallback
    /// environment. `None` continues to the fallback. `Some("")` does not.
    #[must_use]
    pub fn with_get(mut self, mut get: impl FnMut(&str) -> Option<String> + 'a) -> Self {
        self.get = Some(Box::new(move |name: &str| get(name).map(Cow::Owned)));
        self
    }

    /// Installs a lookup returning borrowed or owned text, avoiding an
    /// allocation for values the callback can lend. Borrowed values must live
    /// as long as these options (`'a`).
    #[must_use]
    pub fn with_get_cow(mut self, get: impl FnMut(&str) -> Option<Cow<'a, str>> + 'a) -> Self {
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
    pub fn with_positional_args(
        mut self,
        arguments: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.positional_args = Some(
            arguments
                .into_iter()
                .map(Into::into)
                .collect::<Vec<String>>()
                .into_boxed_slice(),
        );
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
    /// separately for the sum of all assigned bytes. Each assignment charges
    /// its key length plus its value length against that assignment budget,
    /// so an assignment of an empty value under a long key cannot bypass the
    /// byte budget (the assignment count limit covers empty assignments
    /// outright). The default is 1 MiB.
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

    /// Sets the maximum number of arguments across all command runner calls
    /// in one expansion, counting empty arguments. The default is 1024.
    /// Without this count, thousands of empty arguments would consume no
    /// output bytes.
    #[must_use]
    pub const fn with_max_command_args(mut self, max_command_args: usize) -> Self {
        self.settings.max_command_args = max_command_args;
        self
    }

    /// Sets the maximum number of `:=` assignments performed in one
    /// expansion, counting assignments of empty values. The default is
    /// 1024. Each assignment also charges its key length plus its value
    /// length against the assignment byte budget derived from
    /// [`Self::with_max_output_bytes`].
    #[must_use]
    pub const fn with_max_assignments(mut self, max_assignments: usize) -> Self {
        self.settings.max_assignments = max_assignments;
        self
    }

    /// Returns the configured nesting depth limit.
    #[must_use]
    pub const fn max_depth(&self) -> usize {
        self.settings.syntax.max_depth
    }

    /// Returns the configured input byte limit.
    #[must_use]
    pub const fn max_input_bytes(&self) -> usize {
        self.settings.max_input
    }

    /// Returns the configured output byte limit.
    #[must_use]
    pub const fn max_output_bytes(&self) -> usize {
        self.settings.max_output
    }

    /// Returns the configured command runner call limit.
    #[must_use]
    pub const fn max_commands(&self) -> usize {
        self.settings.max_commands
    }

    /// Returns the configured total command argument limit.
    #[must_use]
    pub const fn max_command_args(&self) -> usize {
        self.settings.max_command_args
    }

    /// Returns the configured assignment count limit.
    #[must_use]
    pub const fn max_assignments(&self) -> usize {
        self.settings.max_assignments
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
    /// Returns [`EnvErrorKind::Syntax`](crate::EnvErrorKind::Syntax) for malformed references, [`EnvErrorKind::Required`](crate::EnvErrorKind::Required)
    /// for a selected `:?`, [`EnvErrorKind::NulValue`](crate::EnvErrorKind::NulValue) for a NUL in an assignment,
    /// and [`EnvErrorKind::LimitExceeded`](crate::EnvErrorKind::LimitExceeded) when a budget is exhausted. Callback
    /// failures return [`EnvErrorKind::SetFailed`](crate::EnvErrorKind::SetFailed) or [`EnvErrorKind::CommandFailed`](crate::EnvErrorKind::CommandFailed).
    pub fn expand_in(&mut self, value: &str, scope: &mut Environment) -> Result<String> {
        let Self {
            settings,
            get,
            set,
            runner,
            environment,
            positional_args,
        } = self;
        let lookup = |name: &str| {
            get.as_mut()
                .and_then(|get| get(name))
                .or_else(|| environment.and_then(|env| env.get(name)).map(Cow::Borrowed))
        };
        Evaluation {
            settings: *settings,
            scope,
            lookup,
            set: set.as_deref_mut(),
            runner: runner.as_deref_mut(),
            args: positional_args.as_deref(),
            commands_left: settings.max_commands,
            command_args_left: settings.max_command_args,
            assignments_left: settings.max_assignments,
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
        command_args_left: DEFAULTS.max_command_args,
        assignments_left: DEFAULTS.max_assignments,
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
    max_command_args: usize,
    max_assignments: usize,
}

struct Evaluation<'a, 'set, 'run, Lookup> {
    settings: Settings,
    scope: &'a mut Environment,
    lookup: Lookup,
    set: Option<&'a mut Setter<'set>>,
    runner: Option<&'a mut Runner<'run>>,
    args: Option<&'a [String]>,
    commands_left: usize,
    command_args_left: usize,
    assignments_left: usize,
    assignment_bytes_left: usize,
}

impl<'value, Lookup: FnMut(&str) -> Option<Cow<'value, str>>> Evaluation<'_, '_, '_, Lookup> {
    fn run(mut self, value: &str) -> Result<String> {
        check_limit(value.len(), self.settings.max_input, LimitKind::InputBytes)?;
        if value
            .bytes()
            .position(|byte| marker(byte, self.settings.syntax.windows))
            .is_none()
        {
            check_limit(
                value.len(),
                self.settings.max_output,
                LimitKind::OutputBytes,
            )?;
            return Ok(value.to_owned());
        }
        let mut output = Output::with_capacity(
            self.settings.max_output,
            value.len().min(self.settings.max_output),
        );
        self.text(value, &mut output, 0, false, 0)?;
        Ok(output.text)
    }

    fn text(
        &mut self,
        mut input: &str,
        out: &mut Output,
        depth: usize,
        in_braces: bool,
        base: usize,
    ) -> Result<()> {
        let grammar = self.settings.syntax;
        let initial_len = input.len();
        while let Some(marker_index) = input.bytes().position(|byte| marker(byte, grammar.windows))
        {
            out.push(&input[..marker_index])?;
            input = &input[marker_index..];
            let ref_base = base.saturating_add(initial_len - input.len());
            if input.as_bytes()[0] == b'\\' {
                // `text` only runs on operand slices whose closing `}` was
                // already confirmed by `operand_end`, so a trailing run here
                // is followed by that `}` in the source template and the
                // parity collapse applies (an even run collapses to half).
                let (slashes, escaped) = backslashes(input, in_braces, in_braces);
                let kept = if escaped { slashes / 2 } else { slashes };
                out.push(&input[..kept])?;
                input = &input[slashes..];
                if escaped && slashes % 2 != 0 && !input.is_empty() {
                    out.push(&input[..1])?;
                    input = &input[1..];
                }
            } else {
                let (part, consumed) =
                    match grammar.reference(input, depth, Scan::Structure, ref_base) {
                        Err(error)
                            if matches!(error.kind(), EnvErrorKind::Syntax { .. })
                                && !in_braces
                                && !grammar.commands
                                && input.starts_with("$(") =>
                        {
                            // At top level an unterminated opaque command owns the rest of the input.
                            return out.push(input);
                        }
                        reference => reference?,
                    };
                self.part(part, out, depth, ref_base)?;
                input = &input[consumed..];
            }
        }
        out.push(input)
    }

    fn part(&mut self, part: Part<'_>, out: &mut Output, depth: usize, base: usize) -> Result<()> {
        match part {
            Part::Text(text) => out.push(text),
            Part::Variable {
                name,
                op,
                operand,
                operand_offset,
            } => self.variable(
                name,
                op,
                operand,
                out,
                depth,
                base.saturating_add(operand_offset),
            ),
            Part::Command(body) => self.command(body, out, depth + 1, base.saturating_add(2)),
        }
    }

    fn variable(
        &mut self,
        name: &str,
        op: Operator,
        operand: &str,
        out: &mut Output,
        depth: usize,
        operand_base: usize,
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
            Operator::Default => self.text(operand, out, depth + 1, true, operand_base),
            Operator::Required => Err(EnvError::new(EnvErrorKind::Required {
                key: name.to_owned(),
                message: operand.to_owned(),
            })),
            Operator::Assign => {
                self.assignments_left = self
                    .assignments_left
                    .checked_sub(1)
                    .ok_or_else(|| limit(LimitKind::Assignments))?;
                let start = out.text.len();
                self.text(operand, out, depth + 1, true, operand_base)?;
                let assigned = &out.text[start..];
                check_value(assigned)?;
                // Charge the key plus the value, so even an empty assignment
                // of a long key cannot bypass the byte budget unchecked;
                // the count check above covers empty assignments outright.
                let charge = name.len().saturating_add(assigned.len());
                self.assignment_bytes_left = self
                    .assignment_bytes_left
                    .checked_sub(charge)
                    .ok_or_else(|| limit(LimitKind::Assignments))?;
                if let Some(set) = &mut self.set {
                    set(name, assigned).map_err(|message| {
                        EnvError::new(EnvErrorKind::SetFailed {
                            key: name.to_owned(),
                            message,
                        })
                    })?;
                }
                self.scope.insert_borrowed(name, assigned.to_owned());
                Ok(())
            }
        }
    }

    fn command(
        &mut self,
        body: &str,
        out: &mut Output,
        depth: usize,
        body_base: usize,
    ) -> Result<()> {
        // Reserve this call before expanding its arguments, which can have commands of their own.
        self.commands_left = self
            .commands_left
            .checked_sub(1)
            .ok_or_else(|| limit(LimitKind::Commands))?;
        // Lex the whole body into a token buffer before evaluating any part,
        // so a malformed later token cannot trigger nested runner calls
        // during this pass; the earlier preflight has already validated the
        // substitution, and nested subtrees are not re-preflighted here.
        let mut lexer = CommandLexer::new(body, self.settings.syntax, depth, false, body_base);
        let mut tokens: Vec<CommandToken<'_>> = Vec::new();
        // Charge every word, including empty ones, against the argument
        // budget as its first token is lexed, returning the limit error
        // immediately instead of buffering an unbounded token list first.
        // A word starts at its first `Part` token (quoted empty strings emit
        // one) and ends at a separator or the command end.
        let mut in_word = false;
        loop {
            let token = lexer.next()?;
            match &token {
                CommandToken::Part(..) => {
                    if !in_word {
                        in_word = true;
                        self.command_args_left = self
                            .command_args_left
                            .checked_sub(1)
                            .ok_or_else(|| limit(LimitKind::CommandArgs))?;
                    }
                }
                CommandToken::Separator | CommandToken::End => in_word = false,
            }
            let done = matches!(token, CommandToken::End);
            tokens.push(token);
            if done {
                break;
            }
        }
        let mut words = Vec::new();
        let mut buffer = Output::new(out.remaining());
        let mut word_start = None;
        for token in tokens {
            match token {
                CommandToken::Part(part, part_base) => {
                    word_start.get_or_insert(buffer.text.len());
                    self.part(part, &mut buffer, depth, part_base)?;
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
        .map_err(|message| EnvError::new(EnvErrorKind::CommandFailed { message }))?;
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

    fn with_capacity(limit: usize, capacity: usize) -> Self {
        Self {
            text: String::with_capacity(capacity.min(limit)),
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

fn limit(kind: LimitKind) -> EnvError {
    EnvError::limit(kind)
}

fn syntax(reason: SyntaxReason, offset: usize) -> EnvError {
    EnvError::new(EnvErrorKind::Syntax { reason, offset })
}

const fn marker(byte: u8, windows: bool) -> bool {
    matches!(byte, b'$' | b'\\') || (windows && byte == b'%')
}

/// Counts a leading run of backslashes and whether it escapes the following
/// character.
///
/// `braces` enables the `{`/`}` escape rule. `trailing` additionally treats
/// end-of-input as escaped: that is only valid when the caller already knows
/// a closing `}` follows this slice in the source template (as in
/// [`Evaluation::text`] on a confirmed operand, where it makes
/// `${DIR:-C:\Tools\\}` emit a single trailing backslash). Scanning for an
/// operand end must pass `trailing: false`: there, end-of-input means EOF
/// before any `}`, so an odd trailing run must not step past the slice end
/// and the scan must report `MissingClosingBrace` instead.
fn backslashes(input: &str, braces: bool, trailing: bool) -> (usize, bool) {
    let slashes = input.bytes().take_while(|&byte| byte == b'\\').count();
    let next = input.as_bytes().get(slashes);
    (
        slashes,
        next == Some(&b'$')
            || (braces && matches!(next, Some(b'{' | b'}')))
            || (trailing && next.is_none()),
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
        operand_offset: usize,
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
    fn reference(
        self,
        input: &str,
        depth: usize,
        scan: Scan,
        base: usize,
    ) -> Result<(Part<'_>, usize)> {
        if let Some(tail) = input.strip_prefix('%') {
            let end = tail
                .find('%')
                .ok_or_else(|| syntax(SyntaxReason::MissingClosingPercent, base))?;
            if end == 0 {
                return Ok((Part::Text("%"), 2));
            }
            let name = &tail[..end];
            if !valid_name(name) {
                return Err(syntax(SyntaxReason::InvalidPercentName, base));
            }
            return Ok((
                Part::Variable {
                    name,
                    op: Operator::Value,
                    operand: "",
                    operand_offset: 0,
                },
                end + 2,
            ));
        }
        let tail = &input[1..];
        match tail.as_bytes().first() {
            Some(b'$') => Ok((Part::Text("$"), 2)),
            Some(b'{') => self.braced(&tail[1..], depth + 1, scan, base.saturating_add(2)),
            Some(b'(') => self.read_command(input, depth + 1, base),
            Some(byte) if name_continue(*byte) => {
                let name = self.name(tail, base.saturating_add(1))?;
                Ok((
                    Part::Variable {
                        name,
                        op: Operator::Value,
                        operand: "",
                        operand_offset: 0,
                    },
                    name.len() + 1,
                ))
            }
            _ => Ok((Part::Text("$"), 1)),
        }
    }

    fn name(self, input: &str, base: usize) -> Result<&str> {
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
        Err(syntax(SyntaxReason::InvalidVariableName, base))
    }

    fn braced(
        self,
        input: &str,
        depth: usize,
        scan: Scan,
        base: usize,
    ) -> Result<(Part<'_>, usize)> {
        // `base` is the offset of the name (just after `${`).
        check_limit(depth, self.max_depth, LimitKind::Depth)?;
        let name = self.name(input, base)?;
        let rest = &input[name.len()..];
        let after_name = base.saturating_add(name.len());
        let (op, offset) = match rest.as_bytes() {
            [b'}', ..] => {
                return Ok((
                    Part::Variable {
                        name,
                        op: Operator::Value,
                        operand: "",
                        operand_offset: 0,
                    },
                    name.len() + 3,
                ));
            }
            [b':', b'-', ..] => (Operator::Default, 2),
            [b':', b'=', ..] => (Operator::Assign, 2),
            [b':', b'?', ..] => (Operator::Required, 2),
            [b':', ..] => (Operator::Default, 1),
            [] => return Err(syntax(SyntaxReason::MissingClosingBrace, after_name)),
            _ => {
                return Err(syntax(
                    SyntaxReason::ExpectedBraceOperatorOrClose,
                    after_name,
                ));
            }
        };
        if matches!(op, Operator::Assign) && name.as_bytes()[0].is_ascii_digit() {
            return Err(syntax(SyntaxReason::PositionalAssignment, base));
        }
        let body = &rest[offset..];
        let operand_scan = if matches!(op, Operator::Required) {
            Scan::Structure
        } else {
            scan
        };
        let body_base = after_name.saturating_add(offset);
        let end = self.operand_end(body, depth, operand_scan, body_base)?;
        Ok((
            Part::Variable {
                name,
                op,
                operand: &body[..end],
                // Offset of the operand from the `$` of this reference.
                operand_offset: 2usize.saturating_add(name.len()).saturating_add(offset),
            },
            3 + name.len() + offset + end,
        ))
    }

    fn operand_end(self, body: &str, depth: usize, scan: Scan, body_base: usize) -> Result<usize> {
        let mut cursor = 0usize;
        let mut braces = 0usize;
        let bytes = body.as_bytes();
        // Slice-scan to the next interesting byte instead of stepping one
        // byte at a time; all interesting bytes are ASCII, so landing on
        // one never splits a UTF-8 character.
        while let Some(relative) = bytes[cursor..]
            .iter()
            .position(|byte| matches!(byte, b'\\' | b'{' | b'}' | b'$' | b'%'))
        {
            cursor += relative;
            match bytes[cursor] {
                b'\\' => {
                    // No trailing-escape rule here: `next.is_none()` means
                    // EOF before a closing `}`, and stepping past the final
                    // byte (as the text-level rule would for an odd run)
                    // would panic. The scan falls through to
                    // `MissingClosingBrace` below.
                    let (slashes, escaped) = backslashes(&body[cursor..], true, false);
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
                    cursor += self.opaque_reference(
                        &body[cursor..],
                        depth + braces,
                        body_base.saturating_add(cursor),
                    )?;
                }
                b'$' if scan == Scan::Preflight
                    || matches!(bytes.get(cursor + 1), Some(b'$' | b'{' | b'(')) =>
                {
                    let (_, consumed) = self.reference(
                        &body[cursor..],
                        depth + braces,
                        scan,
                        body_base.saturating_add(cursor),
                    )?;
                    cursor += consumed;
                }
                b'%' if scan == Scan::Preflight && self.windows => {
                    let (_, consumed) = self.reference(
                        &body[cursor..],
                        depth + braces,
                        scan,
                        body_base.saturating_add(cursor),
                    )?;
                    cursor += consumed;
                }
                _ => cursor += 1,
            }
        }
        Err(syntax(
            SyntaxReason::MissingClosingBrace,
            body_base.saturating_add(body.len()),
        ))
    }

    fn opaque_reference(self, input: &str, depth: usize, base: usize) -> Result<usize> {
        match input.as_bytes().get(1) {
            Some(b'$') => Ok(2),
            Some(b'{') => {
                check_limit(depth + 1, self.max_depth, LimitKind::Depth)?;
                Ok(3 + self.operand_end(
                    &input[2..],
                    depth + 1,
                    Scan::Opaque,
                    base.saturating_add(2),
                )?)
            }
            Some(b'(') => self
                .read_command(input, depth + 1, base)
                .map(|(_, consumed)| consumed),
            _ => Ok(1),
        }
    }

    fn read_command(self, input: &str, depth: usize, base: usize) -> Result<(Part<'_>, usize)> {
        check_limit(depth, self.max_depth, LimitKind::Depth)?;
        let mut lexer = CommandLexer::new(&input[2..], self, depth, true, base.saturating_add(2));
        let mut has_word = false;
        loop {
            match lexer.next()? {
                CommandToken::End => {
                    let consumed = lexer.cursor + 2;
                    let part = if self.commands {
                        if !has_word {
                            return Err(syntax(SyntaxReason::EmptyCommand, base));
                        }
                        Part::Command(&input[2..consumed])
                    } else {
                        Part::Text(&input[..consumed])
                    };
                    return Ok((part, consumed));
                }
                CommandToken::Part(..) => has_word = true,
                CommandToken::Separator => {}
            }
        }
    }
}

enum CommandToken<'a> {
    Part(Part<'a>, usize),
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
    base: usize,
    cursor: usize,
    quote: Quote,
    parens: usize,
}

impl<'a> CommandLexer<'a> {
    const fn new(
        body: &'a str,
        syntax: Syntax,
        depth: usize,
        preflight: bool,
        base: usize,
    ) -> Self {
        Self {
            body,
            syntax,
            depth,
            preflight,
            base,
            cursor: 0,
            quote: Quote::None,
            parens: 0,
        }
    }

    fn next(&mut self) -> Result<CommandToken<'a>> {
        use CommandToken::{End, Separator};
        let tail = &self.body[self.cursor..];
        let token_base = self.base.saturating_add(self.cursor);
        let Some(&byte) = tail.as_bytes().first() else {
            return Err(syntax(
                match self.quote {
                    Quote::None => SyntaxReason::MissingClosingCommand,
                    _ => SyntaxReason::UnmatchedCommandQuote,
                },
                token_base,
            ));
        };
        let token = match (self.quote, byte) {
            (Quote::Single, b'\'') | (Quote::Double, b'"') => self.quote(Quote::None),
            (Quote::None, b'\'') => self.quote(Quote::Single),
            (Quote::None, b'"') => self.quote(Quote::Double),
            (Quote::None, b'\\') => {
                self.cursor += 1;
                let escape = self.body[self.cursor..].chars().next().ok_or_else(|| {
                    syntax(
                        SyntaxReason::DanglingCommandEscape,
                        self.base.saturating_add(self.cursor),
                    )
                })?;
                self.literal(escape.len_utf8(), token_base)
            }
            (Quote::Double, b'\\')
                if matches!(tail.as_bytes().get(1), Some(b'\\' | b'"' | b'$')) =>
            {
                self.cursor += 1;
                self.literal(1, token_base)
            }
            (Quote::None, b')') => {
                if self.parens == 0 {
                    self.cursor += 1;
                    End
                } else {
                    self.parens -= 1;
                    self.literal(1, token_base)
                }
            }
            (Quote::None, b'(') => {
                self.parens += 1;
                check_limit(
                    self.depth + self.parens,
                    self.syntax.max_depth,
                    LimitKind::Depth,
                )?;
                self.literal(1, token_base)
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
                    let (part, consumed) = self.syntax.reference(tail, depth, scan, token_base)?;
                    self.cursor += consumed;
                    CommandToken::Part(part, token_base)
                } else {
                    self.literal(
                        self.syntax.opaque_reference(tail, depth, token_base)?,
                        token_base,
                    )
                }
            }
            _ => {
                // All delimiters are ASCII. Scanning a span this way cannot cut a UTF-8 character.
                let len = tail
                    .bytes()
                    .skip(1)
                    .position(|b| self.delimiter(b))
                    .map_or(tail.len(), |end| end + 1);
                self.literal(len, token_base)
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
        let base = self.base.saturating_add(self.cursor);
        self.quote = quote;
        self.cursor += 1;
        CommandToken::Part(Part::Text(""), base)
    }

    fn literal(&mut self, len: usize, base: usize) -> CommandToken<'a> {
        let start = self.cursor;
        self.cursor += len;
        CommandToken::Part(Part::Text(&self.body[start..self.cursor]), base)
    }
}
