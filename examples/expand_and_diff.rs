//! Expand into a local scope and preview a PATH edit without touching the process.

use neotales_env::{EnvDiff, Environment, ExpandOptions, Platform, Result};

fn main() -> Result<()> {
    let mut scope = Environment::new(Platform::Unix);
    scope.insert("PATH", "/usr/bin")?;
    let bin = ExpandOptions::new().expand_in("${ROOT:=/opt/demo}/bin", &mut scope)?;
    let mut diff = EnvDiff::new();
    diff.path_prepend("PATH", bin)?;
    let updated = diff.apply(&scope)?;
    if let Some(path) = updated.path() {
        println!("{path}");
    }
    Ok(())
}
