//! Render the same synthetic activation diff for several shells.

use neotales_env::{EnvDiff, Result, Shell};

fn main() -> Result<()> {
    let mut diff = EnvDiff::new();
    diff.set("DEMO_MODE", "preview")?
        .path_prepend("PATH", "demo/bin")?;
    for shell in [Shell::Sh, Shell::Fish, Shell::PowerShell, Shell::Nushell] {
        println!("{shell:?}:\n{}", diff.render(shell)?);
    }
    Ok(())
}
