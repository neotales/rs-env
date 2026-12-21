//! Expand into a local scope and preview a PATH edit without touching the process.

use neotales_env::{EnvDiff, Environment, ExpandOptions, Platform, Result};
use std::borrow::Cow;

fn main() -> Result<()> {
    let mut scope = Environment::new(Platform::Unix);
    scope.insert("PATH", "/usr/bin")?;
    let mut options = ExpandOptions::new()
        .with_get_cow(|name| (name == "ROOT_FALLBACK").then_some(Cow::Borrowed("/opt/demo")));
    let bin = options.expand_in("${ROOT:=$ROOT_FALLBACK}/bin", &mut scope)?;
    let mut diff = EnvDiff::new();
    diff.path_prepend("PATH", bin)?;
    let updated = diff.apply(&scope)?;
    if let Some(path) = updated.path() {
        println!("{path}");
    }
    Ok(())
}
