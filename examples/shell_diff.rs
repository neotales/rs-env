//! Render the same synthetic activation diff for several shells.

use neotales_env::{EnvDiff, ParseShellError, Platform, Result, Shell};

fn main() -> Result<()> {
    // This previews edits against the receiving shell's current bindings. Render
    // PowerShell and Nushell PATH edits on the receiver's OS family so entry
    // validation uses the same separator. Use EnvDiff::apply with an explicit
    // base when that base, rather than the shell's current PATH, should win.
    let mut diff = EnvDiff::new();
    diff.set("DEMO_MODE", "preview")?
        .path_prepend("PATH", "demo/bin")?;
    let first: Shell = "sh".parse().expect("known shell name");
    assert_eq!(first, Shell::Sh);
    // Unknown names fail with the redacted `ParseShellError`, which does not
    // echo the rejected input.
    assert_eq!("tcsh".parse::<Shell>(), Err(ParseShellError));
    for shell in [Shell::Sh, Shell::Fish, Shell::PowerShell, Shell::Nushell] {
        let script = if matches!(shell, Shell::PowerShell | Shell::Nushell) {
            diff.render_for(shell, Platform::host())?
        } else {
            diff.render(shell)?
        };
        println!("{}:\n{script}", shell.as_str());
    }
    Ok(())
}
