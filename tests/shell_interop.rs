//! Real-shell tests that inspect the exported environment of a disposable child.

use neotales_env::{EnvDiff, Environment, Platform, Shell, process};
use std::path::PathBuf;
use std::process::Command;

const SHELLS: [(&str, Shell, &[&str]); 7] = [
    ("sh", Shell::Sh, &["-c"]),
    ("bash", Shell::Bash, &["--noprofile", "--norc", "-c"]),
    ("dash", Shell::Sh, &["-c"]),
    ("zsh", Shell::Zsh, &["-f", "-c"]),
    ("fish", Shell::Fish, &["--no-config", "-c"]),
    (
        "pwsh",
        Shell::PowerShell,
        &["-NoProfile", "-NonInteractive", "-Command"],
    ),
    ("nu", Shell::Nushell, &["--no-config-file", "-c"]),
];
const PROBE: &str = "NEOTALES_INTEROP_CHILD";
const VALUE: &str = "fragment ’‘‚‛' \" \\\\ $(literal) `literal` \n\r\t\u{1f} end\\";
const ENTRY: &str = "entry ’‘‚‛' \" \\\\ $(literal) `literal`\n\\";
const KEYS: [&str; 9] = [
    "NEOTALES_VALUE",
    "NEOTALES_EMPTY",
    "NEOTALES_REMOVE",
    "NEOTALES_ABSENT",
    "LD_LIBRARY_PATH",
    "TOOL_DIRS",
    "EMPTY_DIRS",
    "MISSING_DIRS",
    "PATH",
];

fn locate(name: &str) -> Option<PathBuf> {
    // Prefer the actual system sh and Bash rather than substituting a different
    // interpreter via PATH on Unix.
    let absolute = match name {
        "sh" => "/usr/bin/sh",
        "bash" => "/usr/bin/bash",
        _ => "",
    };
    if cfg!(unix) && PathBuf::from(absolute).is_file() {
        return Some(PathBuf::from(absolute));
    }
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| {
            if cfg!(windows) {
                dir.join(format!("{name}.exe"))
            } else {
                dir.join(name)
            }
        })
        .find(|candidate| candidate.is_file())
}

fn isolated(executable: &PathBuf, flags: &[&str]) -> Command {
    let mut command = Command::new(executable);
    command
        .env_clear()
        .args(flags)
        .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("LC_ALL", "C.UTF-8");
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        command.env("SystemRoot", root);
    }
    command
}

#[test]
fn exported_child() {
    if process::get_var(PROBE).as_deref() != Some("1") {
        return;
    }
    for key in KEYS {
        if let Some(value) = process::get_var(key) {
            println!("NEOTALES_DUMP {key} = {}", hex(&value));
        }
    }
}

fn hex(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn assert_exported(
    name: &str,
    shell: Shell,
    mut command: Command,
    diff: &EnvDiff,
    expected: &Environment,
) {
    let call = match shell {
        Shell::PowerShell => "& $env:NEOTALES_PROBE_EXE --exact exported_child --nocapture",
        Shell::Nushell => {
            "run-external $env.NEOTALES_PROBE_EXE '--exact' exported_child '--nocapture'"
        }
        _ => "\"$NEOTALES_PROBE_EXE\" --exact exported_child --nocapture",
    };
    let output = command
        .arg(format!("{}\n{call}", diff.render(shell).unwrap()))
        .env(PROBE, "1")
        .env("NEOTALES_PROBE_EXE", std::env::current_exe().unwrap())
        .output()
        .unwrap_or_else(|error| panic!("{name} could not start: {error}"));
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    for key in KEYS {
        let prefix = format!("NEOTALES_DUMP {key} = ");
        let actual = stdout.lines().find_map(|line| line.strip_prefix(&prefix));
        assert_eq!(
            actual,
            expected.get(key).map(hex).as_deref(),
            "{name}, {key}"
        );
    }
}

fn round_trip(name: &str, shell: Shell, executable: &PathBuf, flags: &[&str]) {
    let platform = if matches!(shell, Shell::PowerShell | Shell::Nushell) {
        Platform::host()
    } else {
        Platform::Unix
    };
    let separator = platform.path_separator();
    let path = platform.path_key();
    let mut diff = EnvDiff::new();
    diff.set("NEOTALES_VALUE", VALUE)
        .unwrap()
        .set("NEOTALES_EMPTY", "")
        .unwrap()
        .set("NEOTALES_REMOVE", "removed")
        .unwrap()
        .unset("NEOTALES_REMOVE")
        .unwrap()
        .unset("NEOTALES_ABSENT")
        .unwrap()
        .set("LD_LIBRARY_PATH", format!("base{separator}"))
        .unwrap()
        .path_prepend("LD_LIBRARY_PATH", ENTRY)
        .unwrap()
        .path_append("LD_LIBRARY_PATH", "last")
        .unwrap()
        .set("TOOL_DIRS", format!("old{separator}other"))
        .unwrap()
        .path_append("TOOL_DIRS", ENTRY)
        .unwrap()
        .set("EMPTY_DIRS", "")
        .unwrap()
        .path_append("EMPTY_DIRS", "from-empty")
        .unwrap()
        .path_prepend("MISSING_DIRS", "from-unset")
        .unwrap()
        .unset(path)
        .unwrap()
        .path_prepend(path, "first")
        .unwrap()
        .path_append(path, "last")
        .unwrap();
    let environment = Environment::new(platform);
    assert_exported(
        name,
        shell,
        isolated(executable, flags),
        &diff,
        &diff.apply(&environment).unwrap(),
    );
    if shell == Shell::Nushell {
        let mut string_path = EnvDiff::new();
        string_path
            .set(path, format!("old{separator}other"))
            .unwrap()
            .path_prepend(path, "new")
            .unwrap();
        assert_exported(
            name,
            shell,
            isolated(executable, flags),
            &string_path,
            &string_path.apply(&environment).unwrap(),
        );
    }
}

#[cfg(unix)]
fn cwd_lookup(name: &str, shell: Shell, executable: &PathBuf, flags: &[&str]) {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FixtureDir(PathBuf);
    impl Drop for FixtureDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    if !matches!(shell, Shell::Sh | Shell::Bash | Shell::Zsh) {
        return;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("neotales-env-{}-{nonce}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let directory = FixtureDir(path);
    let file = directory.0.join("neotales_lookup_fixture");
    fs::write(&file, b"# Lookup fixture. Never executed.\n").unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();

    let mut diff = EnvDiff::new();
    diff.unset("PATH")
        .unwrap()
        .path_prepend("PATH", "directory-with-no-programs")
        .unwrap();
    let script = format!(
        "PATH=.; command -v neotales_lookup_fixture >/dev/null || exit 2\n{}\n\
         [ \"$PATH\" = 'directory-with-no-programs' ] || exit 3\n\
         if command -v neotales_lookup_fixture >/dev/null; then exit 4; fi",
        diff.render(shell).unwrap()
    );
    let status = isolated(executable, flags)
        .current_dir(&directory.0)
        .arg(script)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "{name} PATH lookup fixture failed: {status}"
    );
}

#[test]
fn round_trip_installed_shells() {
    let selection = std::env::var("NEOTALES_REQUIRE_SHELLS").unwrap_or_default();
    let required: Vec<_> = selection
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    for name in &required {
        assert!(
            SHELLS
                .iter()
                .any(|(id, _, _)| id.eq_ignore_ascii_case(name)),
            "unrecognized NEOTALES_REQUIRE_SHELLS entry"
        );
    }
    for (name, shell, flags) in SHELLS {
        // POSIX lanes use Unix PATH semantics. Git-for-Windows shells can
        // translate PATH and argv when launching the native test executable.
        let eligible = cfg!(unix) || matches!(shell, Shell::PowerShell | Shell::Nushell);
        let Some(executable) = eligible.then(|| locate(name)).flatten() else {
            assert!(
                !required.iter().any(|id| name.eq_ignore_ascii_case(id)),
                "required shell {name} unavailable for this host"
            );
            eprintln!("Skipping {name}: no supported executable found");
            continue;
        };
        eprintln!("Testing {name}");
        round_trip(name, shell, &executable, flags);
        #[cfg(unix)]
        cwd_lookup(name, shell, &executable, flags);
    }
}
