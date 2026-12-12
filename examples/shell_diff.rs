//! Render the same synthetic activation diff for several shells.

use neotales_env::{EnvDiff, Result, Shell};

fn main() -> Result<()> {
    // This previews edits against the receiving shell's current bindings. Render
    // PowerShell and Nushell PATH edits on the receiver's OS family so entry
    // validation uses the same separator. Use EnvDiff::apply with an explicit
    // base when that base, rather than the shell's current PATH, should win.
    let mut diff = EnvDiff::new();
    diff.set("DEMO_MODE", "preview")?
        .path_prepend("PATH", "demo/bin")?;
    for shell in [Shell::Sh, Shell::Fish, Shell::PowerShell, Shell::Nushell] {
        println!("{shell:?}:\n{}", diff.render(shell)?);
    }
    Ok(())
}
