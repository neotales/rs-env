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

let bin = expand_with("$ROOT/bin", |name| (name == "ROOT").then_some("/opt/demo"))?;
assert_eq!(bin, "/opt/demo/bin");
# Ok::<(), neotales_env::EnvError>(())
```

**Keep assignments in a scope.** Use `ExpandOptions::expand_in` when assignments should
survive across calls. Plain `expand` uses a fresh scope every time. Neither reads the
process by default, and `$(...)` stays literal unless you supply a command runner.

```rust
use neotales_env::{Environment, ExpandOptions, Platform};

let mut scope = Environment::new(Platform::Unix);
let mut options = ExpandOptions::new();
assert_eq!(options.expand_in("${ROOT:=/opt/demo}/bin", &mut scope)?, "/opt/demo/bin");
assert_eq!(scope.get("ROOT"), Some("/opt/demo"));
# Ok::<(), neotales_env::EnvError>(())
```

**Preview edits and render a script.** `EnvDiff` applies to the target platform
of the supplied `Environment`. It can also render scripts for `sh`, Bash, Zsh,
Fish, PowerShell 7.5 or later, and Nushell.

```rust
use neotales_env::{EnvDiff, Environment, Platform, Shell};

let mut base = Environment::new(Platform::Unix);
base.insert("PATH", "/usr/bin")?;
let mut changes = EnvDiff::new();
changes.path_prepend("PATH", "/opt/demo/bin")?;
assert_eq!(changes.apply(&base)?.path(), Some("/opt/demo/bin:/usr/bin"));
assert_eq!(changes.render(Shell::Sh)?, "export PATH='/opt/demo/bin'\"${PATH:+:${PATH}}\"");
assert!(changes.render(Shell::Fish)?.contains("set -gx --path PATH"));
# Ok::<(), neotales_env::EnvError>(())
```

Authorize keys and PATH entries before sourcing a script. For a child process,
prefer setting bindings directly with `Command::env` and `Command::env_remove`.
Use [`process`] only when you want to read the running process. Its strict
snapshot preserves empty values and rejects non-Unicode data.

## Licence

[MIT](https://github.com/neotales/rs-env/blob/dev/LICENSE.md)
