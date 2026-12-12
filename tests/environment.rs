//! Public contracts for target environments, PATH composition, diff inversion, and redaction.

use neotales_env::{
    EnvDiff, EnvError, Environment, ExpandOptions, Platform, Shell, append_path_platform,
    has_path_platform, prepend_path_platform, split_path,
};

#[test]
fn ordered_iteration_and_equality_include_exact_spelling() {
    let mut env = Environment::new(Platform::Windows);
    env.insert("Path", "old").unwrap();
    env.insert("APP.name", "").unwrap();
    assert_eq!(env.insert("PATH", "new").unwrap().as_deref(), Some("old"));
    assert_eq!(env.get("app.name"), Some(""));
    assert!(env.has("app.NAME"));
    assert_eq!(
        (&env).into_iter().collect::<Vec<_>>(),
        [("Path", "new"), ("APP.name", "")]
    );
    assert_eq!(env, env.clone());
    let mut different = env.clone();
    different.remove("app.name");
    different.insert("app.name", "").unwrap();
    assert_ne!(env, different);
    assert_eq!(env.remove("paTH").as_deref(), Some("new"));
    env.insert("PATH", "new").unwrap();
    assert_eq!(env.keys().collect::<Vec<_>>(), ["APP.name", "PATH"]);
    assert_eq!(
        env.into_iter().collect::<Vec<_>>(),
        [
            ("APP.name".into(), String::new()),
            ("PATH".into(), "new".into())
        ]
    );
}

#[test]
fn windows_rules_and_unix_rules_do_not_depend_on_the_host() {
    let mut diff = EnvDiff::new();
    diff.path_append("PATH", r"C:\Tools").unwrap();
    let mut windows = Environment::new(Platform::Windows);
    windows.insert("Path", r"c:\windows").unwrap();
    windows.insert("É", "upper only").unwrap();
    let updated = diff.apply(&windows).unwrap();
    assert_eq!(
        updated.iter().next(),
        Some(("Path", r"c:\windows;C:\Tools"))
    );
    assert!(updated.has_path(r"c:\TOOLS"));
    assert!(!updated.has("é"));
    assert_eq!(diff.reverse(&windows).apply(&updated).unwrap(), windows);

    let mut unix = Environment::new(Platform::Unix);
    unix.insert("Path", "separate").unwrap();
    unix.insert("PATH", "system").unwrap();
    assert_eq!(unix.path(), Some("system"));
    assert!(matches!(diff.apply(&unix), Err(EnvError::InvalidPathEntry)));
    let mut unix_diff = EnvDiff::new();
    unix_diff.path_append("PATH", "part;one").unwrap();
    let updated = unix_diff.apply(&unix).unwrap();
    assert_eq!(updated.get("PATH"), Some("system:part;one"));
    assert_eq!(updated.get("Path"), Some("separate"));
    assert!(matches!(
        unix_diff.apply(&windows),
        Err(EnvError::InvalidPathEntry)
    ));
}

#[test]
fn reverse_restores_absence_empty_and_original_spelling_not_removed_slots() {
    let mut base = Environment::new(Platform::Windows);
    base.insert("Path", "").unwrap();
    base.insert("OTHER", "unchanged").unwrap();
    let mut diff = EnvDiff::new();
    diff.set("PATH", "intermediate")
        .unwrap()
        .unset("pAtH")
        .unwrap()
        .path_prepend("PATH", "final")
        .unwrap()
        .unset("New")
        .unwrap()
        .set("NEW", "new")
        .unwrap();
    assert_eq!(diff.affected_keys(Platform::Windows), ["PATH", "New"]);
    assert_eq!(
        diff.affected_keys(Platform::Unix),
        ["PATH", "pAtH", "New", "NEW"]
    );
    let changed = diff.apply(&base).unwrap();
    assert_eq!(
        changed.iter().collect::<Vec<_>>(),
        [("OTHER", "unchanged"), ("PATH", "final"), ("NEW", "new"),]
    );
    let undo = diff.reverse(&base);
    assert_eq!(undo.changes().len(), 3);
    let restored = undo.apply(&changed).unwrap();
    assert_eq!(
        restored.iter().collect::<Vec<_>>(),
        [("OTHER", "unchanged"), ("Path", "")]
    );
    assert_ne!(restored, base);
    assert_eq!(EnvDiff::new().reverse(&base).changes(), []);
}

#[test]
fn checked_path_edits_and_unchecked_text_composition() {
    assert_eq!(Platform::Unix.join_path(["", "one", ""]), ":one:");
    assert_eq!(
        Platform::Windows.join_path(vec!["one".to_owned(), "two".to_owned()]),
        "one;two"
    );
    assert_eq!(
        split_path(":one::", Platform::Unix).collect::<Vec<_>>(),
        ["", "one", "", ""]
    );
    assert_eq!(
        prepend_path_platform(Some(""), ["", "new", ""], Platform::Unix),
        "new"
    );
    assert_eq!(
        prepend_path_platform(Some(";old"), ["", "new"], Platform::Windows),
        "new;;old"
    );
    let additions = [String::new(), "new".to_owned()];
    assert_eq!(
        append_path_platform(Some("old:"), &additions, Platform::Unix),
        "old::new"
    );
    assert_eq!(append_path_platform(None, [""], Platform::Unix), "");
    assert!(has_path_platform("One;Two", "one", Platform::Windows));
    assert!(!has_path_platform("One:Two", "one", Platform::Unix));
    assert!(!has_path_platform(":One:", "", Platform::Unix));

    let mut env = Environment::new(Platform::Windows);
    assert_eq!(env.split_path().next(), None);
    env.insert("PATH", "").unwrap();
    assert_eq!(env.split_path().next(), None);
    assert!(env.prepend_path("One").unwrap());
    assert!(!env.prepend_path("ONE").unwrap());
    assert!(env.append_path("two").unwrap());
    assert!(!env.append_path("Two").unwrap());
    assert!(env.append_path("One").unwrap());
    assert_eq!(env.split_path().collect::<Vec<_>>(), ["One", "two", "One"]);
    assert_eq!(env.keys().next(), Some("PATH"));
    for entry in ["", "one;two"] {
        assert_eq!(env.prepend_path(entry), Err(EnvError::InvalidPathEntry));
    }
    assert_eq!(env.append_path("one\0two"), Err(EnvError::NulValue));
}

#[test]
fn invalid_values_never_enter_diffs_or_environments() {
    let mut env = Environment::new(Platform::Unix);
    assert!(matches!(
        env.insert("", ""),
        Err(EnvError::InvalidKey { .. })
    ));
    assert!(matches!(
        env.insert("a=b", "v"),
        Err(EnvError::InvalidKey { .. })
    ));
    assert!(matches!(
        env.insert("a\0b", "v"),
        Err(EnvError::InvalidKey { .. })
    ));
    assert_eq!(env.insert("OK", "v\0"), Err(EnvError::NulValue));
    assert!(env.is_empty());
    env.insert("MY-VAR", "valid native name").unwrap();

    let mut diff = EnvDiff::new();
    for key in ["", "with-hyphen", "é", "A=V", "0", "A\nB", "A\0B"] {
        assert!(matches!(
            diff.set(key, ""),
            Err(EnvError::InvalidKey { .. })
        ));
    }
    assert_eq!(diff.set("OK", "v\0").unwrap_err(), EnvError::NulValue);
    assert_eq!(
        diff.path_prepend("OK", "").unwrap_err(),
        EnvError::InvalidPathEntry
    );
    assert_eq!(
        diff.path_append("OK", "v\0").unwrap_err(),
        EnvError::NulValue
    );
    assert_eq!(diff.changes(), []);
    diff.path_append("OK", "one:two").unwrap();
    for shell in [Shell::Sh, Shell::Bash, Shell::Zsh, Shell::Fish] {
        assert_eq!(diff.render(shell), Err(EnvError::InvalidPathEntry));
    }
    let mut diff = EnvDiff::new();
    diff.path_prepend("OK", "one;two").unwrap();
    if Platform::host() == Platform::Windows {
        assert_eq!(
            diff.render(Shell::PowerShell),
            Err(EnvError::InvalidPathEntry)
        );
    } else {
        assert!(diff.render(Shell::PowerShell).is_ok());
    }
}

#[test]
fn shell_names_parse_without_guessing_paths() {
    for (name, shell) in [
        ("SH", Shell::Sh),
        ("BaSH", Shell::Bash),
        ("ZsH", Shell::Zsh),
        ("FiSh", Shell::Fish),
        ("PowerShell", Shell::PowerShell),
        ("PwSh", Shell::PowerShell),
        ("nU", Shell::Nushell),
        ("NuShell", Shell::Nushell),
    ] {
        assert_eq!(Shell::parse(name), Some(shell));
    }
    assert_eq!(Shell::parse("bash.exe"), None);
    assert_eq!(Shell::parse(" sh"), None);
}

#[test]
fn diagnostics_do_not_echo_sensitive_fields() {
    const SECRET: &str = "AUDIT_SECRET";
    let mut env = Environment::new(Platform::Unix);
    env.insert("NAME", SECRET).unwrap();
    let mut diff = EnvDiff::new();
    diff.set("NAME", SECRET).unwrap();
    let undo = diff.reverse(&env);
    let mut options = ExpandOptions::new()
        .with_unix_args([SECRET])
        .with_set(|_, _| Err(SECRET.to_owned()))
        .with_command_runner(|_| Err(SECRET.to_owned()));
    let errors = [
        env.insert("AUDIT_SECRET=wrong", "").unwrap_err(),
        options.expand("${NAME:-AUDIT_SECRET").unwrap_err(),
        options.expand("${NAME:?AUDIT_SECRET}").unwrap_err(),
        options.expand("${NAME:=test}").unwrap_err(),
        options.expand("$(a)").unwrap_err(),
    ];
    assert_eq!(
        errors[1].to_string(),
        "invalid expansion syntax: missing closing brace"
    );
    for error in errors {
        assert!(!format!("{error:?} {error}").contains(SECRET));
    }
    for debug in [
        format!("{env:?}"),
        format!("{:?}", env.iter()),
        format!("{diff:?}"),
        format!("{:?}", diff.changes()),
        format!("{:?}", undo.changes()),
        format!("{options:?}"),
    ] {
        assert!(!debug.contains(SECRET));
    }
}
