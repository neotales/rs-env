//! Real-shell tests that inspect the exported environment of a disposable child.

use neotales_env::{EnvDiff, EnvErrorKind, Environment, Platform, Shell, process};
use std::path::PathBuf;
use std::process::{Command, Output};

const SHELLS: [(&str, Shell, &[&str]); 7] = [
    ("sh", Shell::Sh, &["-c"]),
    ("bash", Shell::Bash, &["--noprofile", "--norc", "-c"]),
    ("dash", Shell::Sh, &["-c"]),
    ("zsh", Shell::Zsh, &["--no-globalrcs", "-f", "-c"]),
    ("fish", Shell::Fish, &["--no-config", "-c"]),
    (
        "pwsh",
        Shell::PowerShell,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-OutputFormat",
            "Text",
            "-EncodedCommand",
        ],
    ),
    ("nu", Shell::Nushell, &["--no-config-file", "-c"]),
];
const PROBE: &str = "NEOTALES_INTEROP_CHILD";
const VALUE: &str = "fragment ’‘‚‛' \" \\\\ $(literal) `literal` \n\r|\r\n\t\u{1f} 🦀 end\\";
const ENTRY: &str = "entry ’‘‚‛' \" \\\\ $(literal) `literal`\n\r\\";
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
    if cfg!(windows) {
        // Pwsh initializes a missing PATHEXT to .CPL on Windows. Include .EXE
        // so it runs the probe directly instead of shell-opening it as a document.
        command.env("PATHEXT", ".EXE");
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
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
    println!("NEOTALES_DUMP_COMPLETE");
}

fn hex(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        write!(encoded, "{byte:02x}").unwrap();
    }
    encoded
}

fn encoded_powershell(script: &str) -> String {
    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut encoded = String::with_capacity(utf16le.len().div_ceil(3) * 4);
    for chunk in utf16le.chunks(3) {
        let mut bytes = [0; 4];
        bytes[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(bytes);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            encoded.push(if index <= chunk.len() {
                char::from(BASE64[((bits >> shift) & 63) as usize])
            } else {
                '='
            });
        }
    }
    encoded
}

fn diagnostics(output: &Output) -> String {
    let message = format!(
        "{}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // A shell can echo the absolute test executable path in a launch error.
    if let Ok(probe) = std::env::current_exe() {
        message.replace(probe.to_string_lossy().as_ref(), "$NEOTALES_PROBE_EXE")
    } else {
        message
    }
}

fn script_output(name: &str, shell: Shell, mut command: Command, script: &str) -> Output {
    if shell == Shell::PowerShell {
        // Keep quotes and literal line endings out of Windows command-line parsing.
        command.arg(encoded_powershell(&format!(
            "$ErrorActionPreference = 'Stop'\n{script}"
        )));
    } else {
        command.arg(script);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{name} could not start: {error}"));
    assert!(output.status.success(), "{name}: {}", diagnostics(&output));
    output
}

fn assert_exported(
    name: &str,
    shell: Shell,
    mut command: Command,
    script: &str,
    expected: &Environment,
) {
    let call = match shell {
        Shell::PowerShell => {
            "& $env:NEOTALES_PROBE_EXE --exact exported_child --nocapture\nexit $LASTEXITCODE"
        }
        Shell::Nushell => {
            "run-external $env.NEOTALES_PROBE_EXE '--exact' exported_child '--nocapture'"
        }
        _ => "\"$NEOTALES_PROBE_EXE\" --exact exported_child --nocapture",
    };
    command
        .env(PROBE, "1")
        .env("NEOTALES_PROBE_EXE", std::env::current_exe().unwrap());
    let output = script_output(name, shell, command, &format!("{script}\n{call}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line == "NEOTALES_DUMP_COMPLETE"),
        "{name}: export probe did not complete: {}",
        diagnostics(&output)
    );
    for key in KEYS {
        let prefix = format!("NEOTALES_DUMP {key} = ");
        let actual = stdout.lines().find_map(|line| line.strip_prefix(&prefix));
        assert_eq!(
            actual,
            expected.get(key).map(hex).as_deref(),
            "{name}, {key}: {}",
            diagnostics(&output)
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
    let final_dir = if shell == Shell::PowerShell && platform == Platform::Unix {
        "one;two"
    } else {
        "last"
    };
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
        .path_append("LD_LIBRARY_PATH", final_dir)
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
        &diff.render(shell).unwrap(),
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
            &string_path.render(shell).unwrap(),
            &string_path.apply(&environment).unwrap(),
        );
    }
}

fn path_edges(name: &str, shell: Shell, executable: &PathBuf, flags: &[&str]) {
    let platform = Platform::host();
    let key = platform.path_key();
    let separator = platform.path_separator();
    let old = format!("{separator}old{separator}{separator}");
    let fish_old = ".:old:.:.";
    for (initial, set, visible) in [
        (None, Some(""), Some("")),
        (
            Some(""),
            None,
            Some(if shell == Shell::Fish { "." } else { "" }),
        ),
        (
            Some(&old[..]),
            None,
            Some(if shell == Shell::Fish { fish_old } else { &old }),
        ),
        (
            None,
            Some(&old[..]),
            Some(if shell == Shell::Fish { fish_old } else { &old }),
        ),
        (Some("."), None, Some(".")),
        (None, None, None),
    ] {
        for edit in ["none", "prepend", "append"] {
            let mut command = isolated(executable, flags);
            let mut diff = EnvDiff::new();
            let mut prelude = "";
            if let Some(initial) = initial {
                command.env(key, initial);
                prelude = match shell {
                    // The system zshenv runs even with --no-globalrcs and -f.
                    Shell::Zsh => "export PATH=\"$NEOTALES_FIXTURE_PATH\"\n",
                    // pwsh can prefix its own directory before the script starts.
                    Shell::PowerShell => "$env:PATH = $env:NEOTALES_FIXTURE_PATH\n",
                    _ => "",
                };
                if !prelude.is_empty() {
                    command.env("NEOTALES_FIXTURE_PATH", initial);
                }
            } else if let Some(set) = set {
                diff.set(key, set).unwrap();
            } else {
                // Some interpreters supply a default when PATH is not inherited.
                diff.unset(key).unwrap();
            }
            let mut expected = Environment::new(platform);
            if let Some(visible) = visible {
                expected.insert(key, visible).unwrap();
            }
            let mut edge = EnvDiff::new();
            match edit {
                "prepend" => {
                    diff.path_prepend(key, "first").unwrap();
                    edge.path_prepend(key, "first").unwrap();
                }
                "append" => {
                    diff.path_append(key, "last").unwrap();
                    edge.path_append(key, "last").unwrap();
                }
                _ => {}
            }
            assert_exported(
                &format!("{name} PATH inherited={initial:?} set={set:?} edit={edit}"),
                shell,
                command,
                &format!("{prelude}{}", diff.render(shell).unwrap()),
                &edge.apply(&expected).unwrap(),
            );
        }
    }
}

fn powershell_inherited_empty_path(executable: &PathBuf, flags: &[&str]) {
    let platform = Platform::host();
    let key = platform.path_key();
    let child = || {
        let mut command = isolated(executable, flags);
        command.env(key, "");
        command
    };
    // Observe the actual startup value; the executable prefix differs between
    // standalone installations and .NET global tools. Write UTF-8 bytes without
    // the host's output encoding or a trailing line ending.
    let output = script_output(
        "pwsh startup PATH",
        Shell::PowerShell,
        child(),
        "$bytes = [Text.Encoding]::UTF8.GetBytes([string]$env:PATH)\n\
         [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)",
    );
    let startup = String::from_utf8(output.stdout).unwrap();
    let mut expected_base = Environment::new(platform);
    expected_base.insert(key, startup).unwrap();
    for prepend in [true, false] {
        let mut diff = EnvDiff::new();
        if prepend {
            diff.path_prepend(key, "first").unwrap();
        } else {
            diff.path_append(key, "last").unwrap();
        }
        assert_exported(
            "pwsh inherited empty PATH with startup effects",
            Shell::PowerShell,
            child(),
            &diff.render(Shell::PowerShell).unwrap(),
            &diff.apply(&expected_base).unwrap(),
        );
    }
}

#[test]
fn nushell_rejects_case_aliases_across_edit_kinds() {
    let mut diff = EnvDiff::new();
    diff.set("REVIEW_CASE", "one").unwrap();
    diff.path_append("REVIEW_CASE", "two").unwrap();
    assert!(diff.render(Shell::Nushell).is_ok());
    diff.unset("review_case").unwrap();
    assert!(diff.render(Shell::Sh).is_ok());
    let error = diff.render(Shell::Nushell).unwrap_err();
    assert_eq!(
        error.kind(),
        &EnvErrorKind::NushellKeyCollision {
            first: "REVIEW_CASE".to_owned(),
            second: "review_case".to_owned(),
        }
    );
    assert_eq!(
        error.to_string(),
        "Nushell cannot render distinct environment keys that differ only in ASCII case"
    );
    assert!(!format!("{error:?} {error}").contains("REVIEW_CASE"));
}

#[cfg(unix)]
#[test]
fn posix_unset_preserves_same_named_function() {
    let mut diff = EnvDiff::new();
    diff.unset("neotales_unset_fixture").unwrap();
    for (name, shell, flags) in SHELLS {
        if !matches!(shell, Shell::Sh | Shell::Bash | Shell::Zsh) {
            continue;
        }
        let Some(executable) = locate(name) else {
            // The round-trip test enforces NEOTALES_REQUIRE_SHELLS.
            continue;
        };
        let script = format!(
            "neotales_unset_fixture() {{ :; }}\n{}\ncommand -v neotales_unset_fixture >/dev/null",
            diff.render(shell).unwrap()
        );
        let status = isolated(&executable, flags).arg(script).status().unwrap();
        assert!(status.success(), "{name} removed a function: {status}");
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
        path_edges(name, shell, &executable, flags);
        if shell == Shell::PowerShell {
            powershell_inherited_empty_path(&executable, flags);
        }
        #[cfg(unix)]
        cwd_lookup(name, shell, &executable, flags);
    }
}
