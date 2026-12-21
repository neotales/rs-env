# neotales-env

Expand environment templates and build PATH and shell edits without changing the parent process.

[![Neotales](https://github.com/neotales/brand/raw/main/assets/logo.png)](https://github.com/neotales/rs-env)

[![crates.io](https://img.shields.io/crates/v/neotales-env.svg)](https://crates.io/crates/neotales-env) [![docs.rs](https://docs.rs/neotales-env/badge.svg)](https://docs.rs/neotales-env) [![CI](https://github.com/neotales/rs-env/actions/workflows/ci.yml/badge.svg)](https://github.com/neotales/rs-env/actions/workflows/ci.yml)

By [x0craft](https://github.com/x0craft).

## Install

```sh
cargo add neotales-env
```

## What you can do 🧰

**Expand from an explicit lookup.** `expand_with` borrows values from your lookup. A missing
name expands to an empty string unless the template supplies a default.

```rust
use neotales_env::expand_with;

fn main() -> neotales_env::Result<()> {
    let bin = expand_with("$ROOT/bin", |name| (name == "ROOT").then_some("/opt/demo"))?;
    assert_eq!(bin, "/opt/demo/bin");
    Ok(())
}
```

**Keep assignments in a scope.** Use `ExpandOptions::expand_in` when assignments should
survive across calls. Plain `expand` uses a fresh scope every time. Neither reads the
process by default, and `$(...)` stays literal unless you supply a command runner.

```rust
use neotales_env::{Environment, ExpandOptions, Platform};

fn main() -> neotales_env::Result<()> {
    let mut scope = Environment::new(Platform::Unix);
    let mut options = ExpandOptions::new();
    assert_eq!(
        options.expand_in("${ROOT:=/opt/demo}/bin", &mut scope)?,
        "/opt/demo/bin"
    );
    assert_eq!(scope.get("ROOT"), Some("/opt/demo"));
    Ok(())
}
```

**Preview edits and render a script.** `EnvDiff` applies to the target platform
of the supplied `Environment`. It can also render scripts for `sh`, Bash, Zsh,
Fish, PowerShell 7.5 or later, and Nushell.

Authorize the keys and directories before sourcing a script. For a child
process, prefer applying the diff to an explicit base and passing the result
with `Command::env_clear().envs(...)`.

```rust
use neotales_env::{EnvDiff, Environment, Platform, Shell};

fn main() -> neotales_env::Result<()> {
    let mut base = Environment::new(Platform::Unix);
    base.insert("PATH", "/usr/bin")?;
    let mut changes = EnvDiff::new();
    changes.path_prepend("PATH", "/opt/demo/bin")?;
    assert_eq!(changes.apply(&base)?.path(), Some("/opt/demo/bin:/usr/bin"));
    assert_eq!(
        changes.render(Shell::Sh)?,
        "export PATH='/opt/demo/bin'\"${PATH:+:${PATH}}\""
    );
    assert!(changes.render(Shell::Fish)?.contains("set -gx --path PATH"));
    Ok(())
}
```

Use the [`process` module](https://docs.rs/neotales-env/latest/neotales_env/process/index.html)
only when you want to read the running process. `process::vars()` preserves
empty values and rejects unrepresentable bindings, including non-Unicode data.
`process::has_var` can detect a non-Unicode binding that `process::get_var` cannot read.
`process::try_get_var` distinguishes an invalid key or a non-Unicode value
(an error) from a missing binding (`Ok(None)`). When the operating-system
block repeats a key, these readers keep the first occurrence, like
`std::env::var`. On Windows, `=`-prefixed drive-relative pseudo-variables
such as `=C:` and `=ExitCode` are outside the key domain: strict `vars()`
rejects them and `vars_lossy()` skips them.

To validate PATH entries against a target other than the host, use
`render_for` with an explicit `Platform`.

## Security notes 🔒

Expansion is bounded in depth, input and output bytes, command calls,
command arguments (including empty ones), and assignments (including empty
ones, charged by key and value length). Error `Display` and `Debug` output
redacts caller keys, values, messages, and callback text; structured detail
is available through `EnvError::kind()` for destinations authorised to
receive it. Nushell rendering escapes control characters, Unicode line
separators, and bidi controls. Fish rendering sets global exported
variables, so a function-local variable of the same name shadows the edit
inside that function.

Values are ordinary heap strings. With `#![forbid(unsafe_code)]` and zero
external dependencies this crate cannot zeroize memory on drop, so do not
route secrets through templates, scripts, or error messages that outlive
their scope when residual memory matters.

## Licence

[MIT](https://github.com/neotales/rs-env/blob/dev/LICENSE.md)
