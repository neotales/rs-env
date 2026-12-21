//! Public contracts for target environments, PATH composition, diff inversion, and redaction.

use neotales_env::{
    EnvDiff, EnvErrorKind, Environment, ExpandOptions, ParseShellError, Platform, Shell,
    append_path_platform, has_path_platform, prepend_path_platform, split_path,
};

/// Maps a result to its redacted structured kind for assertions.
fn kind<T>(result: neotales_env::Result<T>) -> std::result::Result<T, EnvErrorKind> {
    result.map_err(|error| error.kind().clone())
}

fn hasher_len<T: std::hash::Hash + Eq>(items: &[T]) -> usize {
    items.iter().collect::<std::collections::HashSet<_>>().len()
}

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
    assert!(matches!(
        kind(diff.apply(&unix)),
        Err(EnvErrorKind::InvalidPathEntry { .. })
    ));
    let mut unix_diff = EnvDiff::new();
    unix_diff.path_append("PATH", "part;one").unwrap();
    let updated = unix_diff.apply(&unix).unwrap();
    assert_eq!(updated.get("PATH"), Some("system:part;one"));
    assert_eq!(updated.get("Path"), Some("separate"));
    assert!(matches!(
        kind(unix_diff.apply(&windows)),
        Err(EnvErrorKind::InvalidPathEntry { .. })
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
        assert!(matches!(
            kind(env.prepend_path(entry)),
            Err(EnvErrorKind::InvalidPathEntry { .. })
        ));
    }
    assert_eq!(
        kind(env.append_path("one\0two")),
        Err(EnvErrorKind::NulValue)
    );
}

#[test]
fn invalid_values_never_enter_diffs_or_environments() {
    let mut env = Environment::new(Platform::Unix);
    assert!(matches!(
        kind(env.insert("", "")),
        Err(EnvErrorKind::InvalidKey { .. })
    ));
    assert!(matches!(
        kind(env.insert("a=b", "v")),
        Err(EnvErrorKind::InvalidKey { .. })
    ));
    assert!(matches!(
        kind(env.insert("a\0b", "v")),
        Err(EnvErrorKind::InvalidKey { .. })
    ));
    assert_eq!(kind(env.insert("OK", "v\0")), Err(EnvErrorKind::NulValue));
    assert!(env.is_empty());
    env.insert("MY-VAR", "valid native name").unwrap();

    let mut diff = EnvDiff::new();
    for key in ["", "with-hyphen", "é", "A=V", "0", "A\nB", "A\0B"] {
        assert!(matches!(
            kind(diff.set(key, "")),
            Err(EnvErrorKind::InvalidKey { .. })
        ));
    }
    assert_eq!(
        diff.set("OK", "v\0").unwrap_err().kind().clone(),
        EnvErrorKind::NulValue
    );
    assert_eq!(
        diff.path_prepend("OK", "").unwrap_err().kind().clone(),
        EnvErrorKind::InvalidPathEntry {
            reason: neotales_env::InvalidPathEntryReason::Empty
        }
    );
    assert_eq!(
        diff.path_append("OK", "v\0").unwrap_err().kind().clone(),
        EnvErrorKind::NulValue
    );
    assert_eq!(diff.changes(), []);
    diff.path_append("OK", "one:two").unwrap();
    for shell in [Shell::Sh, Shell::Bash, Shell::Zsh, Shell::Fish] {
        assert!(matches!(
            kind(diff.render(shell)),
            Err(EnvErrorKind::InvalidPathEntry { .. })
        ));
    }
    let mut diff = EnvDiff::new();
    diff.path_prepend("OK", "one;two").unwrap();
    if Platform::host() == Platform::Windows {
        assert_eq!(
            kind(diff.render(Shell::PowerShell)),
            Err(EnvErrorKind::InvalidPathEntry {
                reason: neotales_env::InvalidPathEntryReason::ContainsSeparator
            })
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
        .with_positional_args([SECRET])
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

#[test]
fn environment_collection_extras_and_remove_path() {
    use neotales_env::{InvalidPathEntryReason, Platform as P};
    assert!(std::mem::size_of::<Environment>() <= 40);

    let mut env =
        Environment::from_iter_platform(P::Windows, [("Path", "One;two;ONE;three"), ("Empty", "")])
            .unwrap();
    assert_eq!(
        env.get_key_value("PATH"),
        Some(("Path", "One;two;ONE;three"))
    );
    assert_eq!(env.get_key_value("missing"), None);

    // remove_path removes every case-insensitive match on Windows.
    assert!(env.remove_path("one").unwrap());
    assert_eq!(env.path(), Some("two;three"));
    assert!(!env.remove_path("absent").unwrap());
    assert!(env.remove_path("TWO").unwrap());
    assert!(env.remove_path("three").unwrap());
    // Removing the last field leaves a present, empty PATH binding.
    assert_eq!(env.path(), Some(""));
    assert!(env.has("path"));
    assert_eq!(
        kind(env.remove_path("")),
        Err(EnvErrorKind::InvalidPathEntry {
            reason: InvalidPathEntryReason::Empty
        })
    );
    assert_eq!(
        kind(env.remove_path("a;b")),
        Err(EnvErrorKind::InvalidPathEntry {
            reason: InvalidPathEntryReason::ContainsSeparator
        })
    );

    // Platform-level composition helpers.
    assert_eq!(P::Unix.prepend_path(Some("old"), ["new", ""]), "new:old");
    assert_eq!(P::Unix.append_path(Some("old"), ["new"]), "old:new");
    assert_eq!(P::Windows.remove_path("one;Two;ONE", "ONE"), "Two");
    assert_eq!(P::Unix.remove_path("a::b:", "b"), "a::");

    // try_extend keeps prior successes and stops at the first error.
    let mut growing = Environment::new(P::Unix);
    growing.try_extend([("A", "1"), ("B", "2")]).unwrap();
    assert!(matches!(
        kind(growing.try_extend([("C", "3"), ("bad=key", "x")])),
        Err(EnvErrorKind::InvalidKey { .. })
    ));
    assert_eq!(growing.get("C"), Some("3"));
    assert!(matches!(
        kind(Environment::from_iter_platform(P::Unix, [("bad=key", "x")])),
        Err(EnvErrorKind::InvalidKey { .. })
    ));

    env.clear();
    assert!(env.is_empty());
    assert_eq!(env.path(), None);
    env.reserve(100);
    for i in 0..100 {
        env.insert(format!("K{i}"), i.to_string()).unwrap();
    }
    assert_eq!(env.get("k57"), Some("57"));
    env.shrink_to_fit();
    assert_eq!(env.len(), 100);
    assert_eq!(env.get("K99"), Some("99"));

    // keys() is cloneable and fused; split_path() likewise.
    let mut env2 = Environment::new(P::Unix);
    env2.insert("PATH", "a:b:c").unwrap();
    env2.insert("X", "1").unwrap();
    let mut keys = env2.keys();
    let cloned_keys: Vec<_> = keys.clone().collect();
    assert_eq!(cloned_keys, ["PATH", "X"]);
    assert_eq!(keys.next(), Some("PATH"));
    assert_eq!(keys.next_back(), Some("X"));
    assert_eq!(keys.next(), None);
    assert_eq!(keys.next(), None);

    let mut parts = env2.split_path();
    let cloned_parts: Vec<_> = parts.clone().collect();
    assert_eq!(cloned_parts, ["a", "b", "c"]);
    let _debug = format!("{parts:?}");
    assert_eq!(parts.next(), Some("a"));
    assert_eq!(parts.next_back(), Some("c"));
    assert_eq!(parts.next(), Some("b"));
    assert_eq!(parts.next(), None);
    assert_eq!(parts.next(), None);
}

#[test]
fn large_windows_environment_stays_consistent_through_removals() {
    let mut env = Environment::new(Platform::Windows);
    for i in 0..200 {
        env.insert(format!("Key{i}"), format!("v{i}")).unwrap();
    }
    for i in (0..200).step_by(2) {
        assert_eq!(
            env.remove(&format!("KEY{i}")).as_deref(),
            Some(format!("v{i}").as_str())
        );
    }
    for i in (1..200).step_by(2) {
        assert_eq!(
            env.get(&format!("key{i}")).map(str::to_owned),
            Some(format!("v{i}"))
        );
    }
    env.insert("KEY1", "updated").unwrap();
    assert_eq!(env.get_key_value("key1"), Some(("Key1", "updated")));
    assert_eq!(env.len(), 100);
}

#[test]
fn envdiff_collection_operations_and_diff_constructor() {
    let mut a = EnvDiff::new();
    assert!(a.is_empty());
    assert_eq!(a.len(), 0);
    a.set("KEEP", "same")
        .unwrap()
        .set("CHANGE", "old")
        .unwrap()
        .unset("GONE")
        .unwrap();
    let mut b = EnvDiff::new();
    b.set("NEW", "fresh").unwrap();
    let mut combined = a.clone();
    combined.extend(&b);
    assert_eq!(combined.len(), 4);
    assert_eq!(b.len(), 1);
    let mut moved = EnvDiff::new();
    moved.append(&mut b);
    assert!(b.is_empty());
    assert_eq!(moved.len(), 1);

    let borrowed: Vec<_> = (&combined)
        .into_iter()
        .map(neotales_env::EnvChange::key)
        .collect();
    assert_eq!(borrowed, ["KEEP", "CHANGE", "GONE", "NEW"]);
    let owned_keys: Vec<String> = combined
        .clone()
        .into_iter()
        .map(|c| c.key().to_owned())
        .collect();
    assert_eq!(owned_keys, borrowed);

    combined.clear();
    assert!(combined.is_empty());

    // diff(before, after) round-trips through apply.
    let mut before = Environment::new(Platform::Unix);
    before.insert("KEEP", "same").unwrap();
    before.insert("CHANGE", "old").unwrap();
    before.insert("GONE", "bye").unwrap();
    let mut after = Environment::new(Platform::Unix);
    after.insert("KEEP", "same").unwrap();
    after.insert("CHANGE", "new").unwrap();
    after.insert("NEW", "fresh").unwrap();
    let diff = EnvDiff::diff(&before, &after).unwrap();
    assert_eq!(diff.apply(&before).unwrap(), after);
    assert_eq!(EnvDiff::diff(&before, &before).unwrap().len(), 0);

    // Windows spelling-only changes are unset + set.
    let mut win_before = Environment::new(Platform::Windows);
    win_before.insert("Path", "x").unwrap();
    let mut win_after = Environment::new(Platform::Windows);
    win_after.insert("PATH", "x").unwrap();
    let win_diff = EnvDiff::diff(&win_before, &win_after).unwrap();
    assert_eq!(win_diff.apply(&win_before).unwrap(), win_after);

    // Environment keys outside the diff grammar cannot be diffed.
    let mut odd = Environment::new(Platform::Unix);
    odd.insert("MY-VAR", "v").unwrap();
    assert!(matches!(
        kind(EnvDiff::diff(&odd, &Environment::new(Platform::Unix))),
        Err(EnvErrorKind::InvalidKey { .. })
    ));
}

#[test]
fn envdiff_apply_to_batches_path_runs_and_is_atomic_on_error() {
    let mut env = Environment::new(Platform::Unix);
    env.insert("PATH", "base").unwrap();
    let mut diff = EnvDiff::new();
    for i in 0..50 {
        diff.path_prepend("PATH", format!("p{i}")).unwrap();
    }
    for i in 0..10 {
        diff.path_append("PATH", format!("a{i}")).unwrap();
    }
    diff.apply_to(&mut env).unwrap();
    let mut expected: Vec<String> = (0..50).rev().map(|i| format!("p{i}")).collect();
    expected.push("base".to_owned());
    expected.extend((0..10).map(|i| format!("a{i}")));
    assert_eq!(env.path(), Some(expected.join(":").as_str()));

    // A separator error leaves the environment untouched.
    let snapshot = env.clone();
    let mut bad = EnvDiff::new();
    bad.set("OTHER", "x")
        .unwrap()
        .path_append("PATH", "bad:entry")
        .unwrap();
    assert!(matches!(
        kind(bad.apply_to(&mut env)),
        Err(EnvErrorKind::InvalidPathEntry { .. })
    ));
    assert_eq!(env, snapshot);
}

#[test]
fn render_for_validates_against_explicit_platform() {
    use neotales_env::InvalidPathEntryReason;
    let mut diff = EnvDiff::new();
    diff.path_append("PATH", "one;two").unwrap();
    assert!(matches!(
        kind(diff.render_for(Shell::PowerShell, Platform::Windows)),
        Err(EnvErrorKind::InvalidPathEntry {
            reason: InvalidPathEntryReason::ContainsSeparator
        })
    ));
    assert!(diff.render_for(Shell::PowerShell, Platform::Unix).is_ok());
    assert!(matches!(
        kind(diff.render_for(Shell::Nushell, Platform::Windows)),
        Err(EnvErrorKind::InvalidPathEntry { .. })
    ));
    assert!(diff.render_for(Shell::Nushell, Platform::Unix).is_ok());
    // POSIX shells always use ':' regardless of the explicit platform.
    assert!(diff.render_for(Shell::Sh, Platform::Windows).is_ok());
    let mut colon = EnvDiff::new();
    colon.path_append("PATH", "one:two").unwrap();
    assert!(matches!(
        kind(colon.render_for(Shell::Sh, Platform::Windows)),
        Err(EnvErrorKind::InvalidPathEntry { .. })
    ));
}

#[test]
fn nushell_escapes_controls_line_separators_and_bidi() {
    let value =
        "a\u{202e}b\u{85}c\u{2028}d\u{2029}e\u{1f}f\u{7f}g\u{2066}h\u{200e}i\u{61c}j\u{9f}k";
    let mut diff = EnvDiff::new();
    diff.set("VALUE", value).unwrap();
    let rendered = diff.render(Shell::Nushell).unwrap();
    for escape in [
        r"\u{202e}",
        r"\u{85}",
        r"\u{2028}",
        r"\u{2029}",
        r"\u{1f}",
        r"\u{7f}",
        r"\u{2066}",
        r"\u{200e}",
        r"\u{61c}",
        r"\u{9f}",
    ] {
        assert!(rendered.contains(escape), "{escape} in {rendered}");
    }
    for raw in [
        '\u{202e}', '\u{85}', '\u{2028}', '\u{2029}', '\u{2066}', '\u{200e}', '\u{61c}',
    ] {
        assert!(
            !rendered.contains(raw),
            "raw {raw:?} leaked into {rendered}"
        );
    }
}

#[test]
fn shell_traits_and_hash_impls() {
    use std::collections::HashSet;
    use std::str::FromStr;
    for shell in [
        Shell::Sh,
        Shell::Bash,
        Shell::Zsh,
        Shell::Fish,
        Shell::PowerShell,
        Shell::Nushell,
    ] {
        assert_eq!(shell.to_string(), shell.as_str());
        assert_eq!(Shell::from_str(shell.as_str()), Ok(shell));
        assert_eq!(shell.as_str().parse::<Shell>(), Ok(shell));
    }
    assert_eq!(
        Shell::from_str("tcsh"),
        Err(ParseShellError),
        "unknown names are a redacted ParseShellError, not ()"
    );
    assert_eq!(ParseShellError.to_string(), "unknown shell name");
    assert!(!ParseShellError.to_string().contains("tcsh"));
    let mut shells = HashSet::new();
    shells.insert(Shell::Sh);
    shells.insert(Shell::Sh);
    assert_eq!(shells.len(), 1);

    let mut platforms = HashSet::new();
    platforms.insert(Platform::Unix);
    platforms.insert(Platform::Windows);
    assert_eq!(platforms.len(), 2);

    // Hash is implemented for the diagnostic enums and diff/environment.
    assert_eq!(
        hasher_len(&[
            neotales_env::LimitKind::Assignments,
            neotales_env::LimitKind::Assignments
        ]),
        1
    );
    assert_eq!(
        hasher_len(&[neotales_env::SyntaxReason::MissingClosingBrace]),
        1
    );
    assert_eq!(hasher_len(&[neotales_env::InvalidKeyReason::Empty]), 1);
    assert_eq!(
        hasher_len(&[neotales_env::InvalidPathEntryReason::Empty]),
        1
    );
    assert_eq!(hasher_len(&[neotales_env::NonUnicodeTarget::Key]), 1);
    assert_eq!(
        hasher_len(&[
            neotales_env::EnvErrorKind::NulValue,
            neotales_env::EnvErrorKind::NulValue
        ]),
        1
    );
    let mut envs = HashSet::new();
    let mut env = Environment::new(Platform::Unix);
    env.insert("A", "1").unwrap();
    envs.insert(env);
    assert_eq!(envs.len(), 1);
    let mut diffs = HashSet::new();
    let mut d = EnvDiff::new();
    d.set("A", "1").unwrap();
    diffs.insert(d);
    assert_eq!(diffs.len(), 1);
}
