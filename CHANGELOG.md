# Changelog

## 0.2.0

### Breaking changes

| Old API | Replacement |
| --- | --- |
| `EnvError::Syntax { reason }`, `EnvError::InvalidKey { key }`, and the other enum variants | `EnvError` is now a boxed struct (`size_of::<EnvError>() == 8` on 64-bit). Match on `error.kind()` from the `#[non_exhaustive]` `EnvErrorKind` enum, or build one with `EnvError::new(kind)` / `From<EnvErrorKind>`. `std::error::Error::source()` returns `None`: `Display` already delegates to the kind, so reporting the kind as the source would print the same message twice. |
| `ExpandOptions::with_unix_args(...)` | `ExpandOptions::with_positional_args(...)` |
| Root re-export `Iter` | `EnvironmentIter` |

- `Syntax` errors now carry an `offset`. Assignment byte-budget failures
  now report `LimitKind::Assignments` instead of `LimitKind::OutputBytes`.
  `InvalidKey` and `InvalidPathEntry` `Display` text now includes the
  specific reason (`InvalidKeyReason`, `InvalidPathEntryReason`); both stay
  redacted. `NonUnicode` `Display` now names its structured target
  (`non-Unicode key` / `non-Unicode value`, via `NonUnicodeTarget`) instead
  of the former generic "process environment contains non-Unicode data".
  `Required` also carries the variable `key`, and
  `NushellKeyCollision` carries `first`/`second` spellings, in the structured
  kind only — never in `Display`/`Debug`.

### Security

- New expansion limits `max_command_args` (default 1024) and
  `max_assignments` (default 1024), with `LimitKind::CommandArgs` and
  `LimitKind::Assignments` and getters for every limit. Empty command
  arguments and empty assignments can no longer bypass the output budget:
  every command word is counted, and every assignment counts once plus its
  key length charged against the assignment byte budget.
- `MAX_DEPTH` (128) is public; `ExpandOptions::Debug` prints only
  non-sensitive flags (`has_get`, `has_set`, `has_runner`, `has_environment`,
  `positional_args_len`) and the configured limits.
- A trailing `\\` before a closing brace now follows the documented parity
  rule: `${DIR:-C:\Tools\\}` expands to `C:\Tools\`.
- Nushell quoting escapes all C0/C1 controls (`char::is_control`, including
  NEL U+0085), U+2028/U+2029, and bidi controls U+202A..=U+202E,
  U+2066..=U+2069, U+200E, U+200F, and U+061C.
- `process::vars()`/`vars_lossy()` keep the first of any duplicate OS keys,
  matching `get_var`/`std::env::var`; Windows `=C:`/`=ExitCode`
  drive-relative pseudo-variables are documented (rejected by strict
  `vars()`, skipped by `vars_lossy()`). New `process::try_get_var`
  distinguishes invalid-key and non-Unicode errors from a missing binding.
- Fish global (`set -gx`) versus function-local shadowing, and the lack of
  memory zeroization, are documented.

### Performance and memory

- `Environment` replaces its `HashMap<String, usize>` index with a safe
  open-addressed index storing only `usize` positions (`size_of::<Environment>() <= 40`),
  pre-allocated by `with_capacity`, promoted above 32 entries and demoted at
  16. Keys are hashed with `std`'s randomly keyed SipHash (`RandomState`
  stored on the boxed index, so a cloned `Environment` keeps identical slot
  hashes without rehashing) rather than a deterministic FNV-1a, closing a
  HashDoS-style collision avenue; tombstone churn rehashes at the same
  capacity instead of growing without bound. Existing-entry updates no
  longer clone keys (`insert_borrowed`).
- `EnvDiff::apply`/`apply_to` batch consecutive PATH edits per key instead
  of rebuilding (and key-cloning) per edit, removing quadratic copying on
  long prepend/append runs; `apply_to` validates all entries before mutating.
  `EnvDiff::reverse` is single-pass; `affected_keys` uses a linear check for
  diffs of at most 16 changes.
- Expansion scans operands with slice-based searches, lexes command bodies
  into a token buffer before evaluating them, and pre-sizes output.
  `process::vars()` pre-sizes from `size_hint()`. PATH composition in
  `path.rs` uses a capped pre-allocation estimate (the entries `size_hint`
  capped at 1024 and the first field length capped at 64), whereas shell
  rendering in `shell.rs` uses saturating capacity arithmetic throughout,
  sized from quoted lengths with no such cap (including the Nushell
  six-key-mention estimate).
- `EnvError` is pointer-sized via a boxed payload.

### Added / changed

- `ExpandOptions::with_get_cow`, getters for all limits, and
  `with_max_command_args` / `with_max_assignments`.
- `EnvDiff::diff(before, after)`, `apply_to`, `render_for(shell, platform)`
  for explicit cross-platform PATH validation (`render` keeps host
  behaviour), plus `extend`, `append`, `iter`, `len`, `is_empty`, `clear`, and
  owned/borrowed `IntoIterator`.
- `Environment::get_key_value`, `clear`, `reserve`, `shrink_to_fit`,
  `from_iter_platform`, `try_extend`, and `remove_path`; `keys()` and
  `split_path()` iterators are now `Clone`/`FusedIterator`
  (`split_path()` also `Debug`). `Platform::prepend_path`, `append_path`,
  and `remove_path`.
- `Shell::{FromStr, Display, as_str}` with a new redacted `ParseShellError`
  as the `FromStr` error type (instead of `()`); `Hash` on `Platform`, `Shell`, the
  diagnostic enums, `EnvChange`, `EnvDiff`, `Environment`, `EnvError`, and
  `EnvErrorKind`; `Display` on `SyntaxReason`, `LimitKind`,
  `InvalidKeyReason`, `InvalidPathEntryReason`, and `NonUnicodeTarget`.

## 0.1.0

Change Cargo requirements explicitly. An alpha requirement does not select `0.1.0`.

### API migration from `0.0.0-alpha.2`

| Old API | Replacement |
| --- | --- |
| Root `get_var`, `has_var`, `has_path` | `process::get_var`, `process::has_var`, `process::has_path` for explicit process reads. |
| Root `vars()` returning an `IndexMap` without empty values | `process::vars()` returns `Result<Environment>`; use `process::vars_lossy()` to skip out-of-domain pairs, including non-Unicode pairs, without replacement text. Both preserve empty values. |
| `set_var`, `unset_var`, `set_path`, `prepend_path`, `append_path` | Removed. Edit a caller-owned `Environment` or `EnvDiff` and pass the resulting bindings to a child. There is no parent-process writer. |
| `with_command_substitution(true)` | `with_command_runner` passes parsed arguments to an explicit caller callback. The crate no longer executes commands. |
| `diff.affected_keys()` | `diff.affected_keys(platform)` deduplicates using the target's key comparison. |
| Infallible `diff.apply(&map)` and `diff.render(shell)` | Pass an `Environment` to `apply`; both methods now return `Result`. Single PATH edits reject the target separator; Nushell rendering also rejects in-diff case collisions. |

### Behaviour changes

- `Environment` replaces `IndexMap` with no external dependencies. Windows
  keys and PATH membership use ASCII case-insensitive comparison; Unix uses
  exact text. Equality includes order and original spelling. `reverse`
  restores affected bindings and spelling, not the positions of removed keys.
- Expansion has no implicit process lookup. `:=` stores the expanded operand
  once, including within `expand_with`; use `expand_in` for assignments that
  persist across calls. Names use portable ASCII, `%%` is literal in Windows
  variable mode, and positional references support fallbacks but not assignment.
  `:word` remains a default shorthand.
- Backslashes before `$` and before brace delimiters inside operands use
  parity: pairs emit one backslash, and an odd final backslash escapes the
  delimiter. With no runner, balanced `$(...)` is opaque, including nested
  references. Expansion limits cover depth, input and output UTF-8 bytes,
  and runner calls.
- `EnvError` formatting redacts names, required messages, and callback
  failures in `Display` and `Debug`. Syntax `Display` includes only the
  crate-defined reason (`EnvError::Syntax { reason }`). Inspect caller data
  explicitly only at destinations authorised to receive it. Add wildcard
  arms to matches on non-exhaustive enums.
- Shell edits use the bindings visible after interpreter startup. Fish can
  normalize inherited empty PATH fields to `.`, PowerShell can prefix its
  executable directory to `PATH`, and Nushell can conflate differently cased
  inherited keys. Use `apply` and explicit child bindings for native fidelity.
- A complete POSIX parameter dialect and `EnvDiff::diff(before, after)` are
  deferred to 0.2.0.

### Consumer migration

- **rs-config:** Replace the root `get_var` with `neotales_env::process::get_var`
  and retain the fixed-map override. Delegated `:=` now stores expanded
  text, while the dotenv parser's own nested `:=` still stores raw text.
  Update both paths and their contract tests together: either keep the old
  dotenv dialect in an adapter or adopt expanded assignment deliberately.
  Keep quote handling, per-load scope, staging, and prefix filtering.
- **neotales-exec-script (rs-exec):** Keep `.vrun` subshell parsing,
  execution policy, and trailing-newline trimming instead of replacing it
  with `with_command_runner`. Keep `with_get`, `with_set`, and
  `with_unix_args` with `vrun` at index zero, including when the caller
  supplies no arguments. Test expanded `:=`, empty arguments, and
  within-call assignment caching against the runner's map. Retain explicit
  clearing and filling of the child environment.
- **rs-docker:** If replacing the Bake and Compose backing maps with
  `Environment`, choose where to reject invalid keys and values. Its
  `insert` returns `Result<Option<String>>`, unlike the backing maps
  (`Option<String>`), Bake's `VariableValues::insert` (`()`), and Compose's
  `InterpolationValues::insert` (`Option<String>`). Both crates expose
  `PlatformEnvironment`; decide on the public API before swapping the
  stores. Update `as_map()` callers to `iter`, `len`, and `is_empty`;
  document that equality includes order and original spelling. Add a
  `Platform` wildcard if keeping local comparison helpers, and keep the two
  format-specific parsers.
- **VaelJS:** Decide how the native API (including V8) replaces observable
  host process and PATH writes: move to a store and child environments or
  design a separate host-only boundary. A scoped store is not a drop-in
  host writer. Adapt snapshots to `process::vars()` or `vars_lossy()`,
  retaining the old nonempty-only filtering only if the JS API requires it.
  Map typed errors and add wildcard arms for `EnvError` and `Platform`.
  Keep VaelJS's grammar and bounded executor, and retain Lite/Wasm's
  `VAEL_UNSUPPORTED_PLATFORM` response.
- **Vaelflow:** Keep the resolver's per-value `expand_with`, pure PATH
  helpers, explicit ambient-input setting, precedence, and redacted
  diagnostics. Keep child bindings at the executor boundary. Test `:=`
  visibility within a template (the alpha setter was a no-op), disabled
  command opacity, Unicode and escape changes, and the new size limits.
