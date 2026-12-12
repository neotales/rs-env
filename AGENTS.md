# neotales-env

This crate transforms environment text and caller-owned bindings. The `process`
module provides explicit read-only access. Do not add process writers, implicit
process lookups, built-in command execution, or external dependencies.

Keep target platform fixtures independent of the build host. Test process
reads and shell rendering in disposable children with synthetic environments.

## Verification

Use the pinned Rust 1.100.0 toolchain and install `wasm32-unknown-unknown` for it.
`NEOTALES_REQUIRE_SHELLS` accepts comma-separated executable names. Add `dash`,
`zsh`, `fish`, `pwsh`, and `nu` to exercise all renderers on Unix. CI pins
Nushell 0.117.0 and PowerShell 7.7.1; use PowerShell 7.5 or later for empty
value support. Unavailable optional shells report a skip; unavailable required
shells fail the test.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
NEOTALES_REQUIRE_SHELLS=sh,bash cargo test --locked --all-targets --all-features
cargo test --locked --doc --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --all-features --no-deps
cargo check --locked --target wasm32-unknown-unknown
cargo tree --locked
cargo deny --offline --locked check
cargo audit --no-fetch
cargo publish --dry-run --locked
```

See [Releasing](RELEASE.md) for tag and publishing rules, and
[Changelog](CHANGELOG.md) for migration notes.
