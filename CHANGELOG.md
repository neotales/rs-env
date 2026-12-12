# Changelog

## 0.1.0

- Removed parent-process writers. `process` exposes only explicit reads. `vars()`
  returns a checked Unicode snapshot, and `vars_lossy()` skips pairs it cannot
  represent. Both preserve empty values.
- Replaced `IndexMap` with `Environment` and removed all dependencies. Set a
  target platform when constructing an environment. Windows looks up keys
  without ASCII case and preserves their original spelling.
- Expansion defaults to an empty local scope. `:=` stores the expanded value
  once. To keep assignments across calls, supply a scope to `expand_in`.
  References use portable ASCII names, `%%` quotes a percent in Windows mode,
  and positional arguments support fallbacks but cannot be assigned.
- Removed built-in command execution. `$(...)` is literal unless the caller
  installs a runner. Expansion limits cover depth, input and output UTF-8 bytes,
  and the number of runner calls.
- `EnvDiff::apply` and `render` are now fallible. Path edits reject empty
  entries and ambiguous separators. `reverse` restores affected bindings and
  their original spelling, but not the positions of removed keys.
- Kept `:word` as a default shorthand. A complete POSIX parameter dialect and
  `EnvDiff::diff(before, after)` are deferred to 0.2.0.

### Consumer migration

- **rs-config:** Keep dotenv parsing, quote handling, and reload staging in
  config. Reuse a scope for sequential assignments. Check templates that rely
  on Unicode names or storing a raw `:=` operand before adopting the new grammar.
- **rs-exec:** Keep the runner's command policy and subprocess handling.
  Supply positional arguments and a runner-owned scope. Apply final bindings
  to the child, not the parent.
- **rs-docker:** Replace the Bake and Compose backing maps with `Environment`.
  Use `iter`, `len`, and `is_empty` instead of an `as_map` view, and preserve
  each format's interpolation rules. Add wildcard arms to exhaustive enum matches.
- **vaeljs and vaelflow:** Keep per-runtime or per-job scopes and configure
  child environments explicitly. Keep command authorization in the native
  adapter. On Wasm, preserve the explicit unsupported-command error when a
  caller requests execution instead of silently returning literal template text.

Change Cargo requirements explicitly. An alpha requirement does not select `0.1.0`.
