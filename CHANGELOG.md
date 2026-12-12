# Changelog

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
