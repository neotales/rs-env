//! Public API regressions for template syntax, scopes, budgets, and callbacks.

use neotales_env::{
    EnvErrorKind, Environment, ExpandOptions, LimitKind, Platform, expand, expand_with,
};

/// Maps an expansion result to its redacted structured kind for assertions.
fn kind<T>(result: neotales_env::Result<T>) -> std::result::Result<T, EnvErrorKind> {
    result.map_err(|error| error.kind().clone())
}
use std::cell::Cell;

#[test]
fn pure_defaults_and_explicit_scopes() {
    let mut options = ExpandOptions::new();
    assert_eq!(options.expand("${A:=x}/$A").unwrap(), "x/x");
    assert_eq!(options.expand("$A").unwrap(), "");
    assert_eq!(expand("$A", options).unwrap(), "");
    assert_eq!(expand_with("${A:=x}/$A", |_| None).unwrap(), "x/x");

    let mut base = Environment::new(Platform::Windows);
    base.insert("Path", "one").unwrap();
    base.insert("B", "base").unwrap();
    let mut scope = Environment::new(Platform::Windows);
    scope.insert("B", "").unwrap();
    let mut options = ExpandOptions::new()
        .with_environment(&base)
        .with_get(|key| (key == "C" || key == "B").then(|| "callback".to_owned()));
    assert_eq!(
        options.expand_in("${B:=$PATH}:$b:$C", &mut scope).unwrap(),
        "one:one:callback"
    );
    assert_eq!(base.get("B"), Some("base"));
    assert_eq!(scope.get("b"), Some("one"));
    assert_eq!(
        options.expand("${EMPTY:=local}/$empty").unwrap(),
        "local/local"
    );

    let mut unix_scope = Environment::new(Platform::Unix);
    unix_scope.insert("path", "scope").unwrap();
    let mut options = ExpandOptions::new()
        .with_environment(&base)
        .with_get(|name| (name == "Path").then(String::new));
    assert_eq!(
        options
            .expand_in("$path/$PATH/${Path:-empty getter}", &mut unix_scope)
            .unwrap(),
        "scope/one/empty getter"
    );
}

#[test]
fn mixed_operators_and_lazy_operands() {
    let lookup = |name: &str| (name == "KEEP").then_some("$NOT_A_TEMPLATE");
    for (template, expected) in [
        ("${A:=${B:-x}}/$A", "x/x"),
        ("${A:b:-c}", "b:-c"),
        ("${A:-b:=c}", "b:=c"),
        ("${A:-${B:={x}}}/$B", "{x}/{x}"),
        ("${KEEP:-${A:=should-not-assign}}/$A", "$NOT_A_TEMPLATE/"),
        ("é$KEEP€", "é$NOT_A_TEMPLATE€"),
        ("${A:+literal}", "+literal"),
    ] {
        assert_eq!(expand_with(template, lookup).unwrap(), expected);
    }
    assert!(matches!(
        kind(expand_with("${A:?${B:-c}}", lookup)),
        Err(EnvErrorKind::Required { message, .. }) if message == "${B:-c}"
    ));
    for template in [
        "${:foo}",
        "${:-foo}",
        "${MY-VAR}",
        "${café}",
        "${é}",
        "${A",
        "${A:-a",
    ] {
        assert!(
            matches!(
                kind(expand_with(template, lookup)),
                Err(EnvErrorKind::Syntax { .. })
            ),
            "{template}"
        );
    }
}

#[test]
fn assign_expands_once_before_set_and_keeps_prior_successes() {
    let reads = Cell::new(0);
    let mut writes = Vec::new();
    let mut scope = Environment::new(Platform::Unix);
    {
        let mut options = ExpandOptions::new()
            .with_get(|key| {
                reads.set(reads.get() + usize::from(key == "A"));
                (key == "HOME").then(|| "/demo".to_owned())
            })
            .with_set(|key, value| {
                writes.push((key.to_owned(), value.to_owned()));
                Ok(())
            });
        assert_eq!(
            options.expand_in("${A:=$HOME/bin}/$A", &mut scope).unwrap(),
            "/demo/bin//demo/bin"
        );
        assert!(matches!(
            kind(options.expand_in("${B:=ok}${C:=${MISSING:?stop}}", &mut scope)),
            Err(EnvErrorKind::Required { .. })
        ));
        assert_eq!(options.expand_in("$B", &mut scope).unwrap(), "ok");
        assert_eq!(
            kind(options.expand_in("${N:=bad\0value}", &mut scope)),
            Err(EnvErrorKind::NulValue)
        );
    }
    assert_eq!(reads.get(), 1);
    assert_eq!(
        writes,
        [("A".into(), "/demo/bin".into()), ("B".into(), "ok".into())]
    );
    assert_eq!(scope.get("C"), None);
    assert_eq!(scope.get("N"), None);
    let mut refusing = ExpandOptions::new().with_set(|_, _| Err("private".to_owned()));
    assert!(matches!(
        kind(refusing.expand_in("${NO:=x}", &mut scope)),
        Err(EnvErrorKind::SetFailed { .. })
    ));
    assert_eq!(scope.get("NO"), None);
}

#[test]
fn dollars_backslashes_braces_and_percent_syntax() {
    let lookup = |name: &str| (name == "NAME").then_some("ok");
    for (input, output) in [
        (
            r"\$NAME \\$NAME \\\$NAME \\\\$NAME $$NAME",
            r"$NAME \ok \$NAME \\ok $NAME",
        ),
        (r"\$ \\$", r"$ \$"),
        (r"C:\Tools\demo", r"C:\Tools\demo"),
        (r"${A:-a\{b\}c}", "a{b}c"),
        (r"${A:-a\\{b\\}c}", r"a\{b\}c"),
        (r"${A:-\${NAME}}", "${NAME}"),
        (
            r"one $(noop '$NAME' ${NAME}) $NAME",
            r"one $(noop '$NAME' ${NAME}) ok",
        ),
        ("$(unclosed '$NAME", "$(unclosed '$NAME"),
        ("%NAME%", "%NAME%"),
    ] {
        assert_eq!(expand_with(input, lookup).unwrap(), output);
    }

    let mut windows = ExpandOptions::new()
        .with_windows_variables(true)
        .with_get(|name| lookup(name).map(str::to_owned));
    assert_eq!(
        windows.expand("${A:-%NAME%}/%%/%NAME%%NAME%").unwrap(),
        "ok/%/okok"
    );
    for input in ["%", "%NAME", "%A B%", "%0%", "%NÖ%"] {
        assert!(
            matches!(
                kind(windows.expand(input)),
                Err(EnvErrorKind::Syntax { .. })
            ),
            "{input}"
        );
    }
}

#[test]
fn positional_arguments_use_the_same_fallback_rules() {
    let mut options = ExpandOptions::new().with_positional_args([
        "program", "", "two", "3", "4", "5", "6", "7", "8", "9", "ten",
    ]);
    assert_eq!(
        options
            .expand("$0/$1/${10}/${1:-empty}/${3:unused}/${99:fallback}")
            .unwrap(),
        "program//ten/empty/3/fallback"
    );
    assert_eq!(
        options
            .expand("${999999999999999999999999999999:-overflow}")
            .unwrap(),
        "overflow"
    );
    assert!(
        matches!(kind(options.expand("${1:?missing}")), Err(EnvErrorKind::Required { message, .. }) if message == "missing")
    );
    for input in ["${1:=bad}", "${+0}", "${1a}", "$1a", "${١}"] {
        assert!(
            matches!(
                kind(options.expand(input)),
                Err(EnvErrorKind::Syntax { .. })
            ),
            "{input}"
        );
    }
    assert!(matches!(
        kind(ExpandOptions::new().expand("${0}")),
        Err(EnvErrorKind::Syntax { .. })
    ));
}

#[test]
fn command_runner_receives_lexed_words_without_resplitting() {
    let mut recorded = Vec::new();
    let output = {
        let mut options = ExpandOptions::new()
            .with_get(|name| (name == "A").then(|| "one two".to_owned()))
            .with_command_runner(|argv| {
                recorded.push(argv.iter().map(|&word| word.to_owned()).collect::<Vec<_>>());
                Ok(if argv[0] == "inner" {
                    "((v))"
                } else {
                    " \n result \t"
                }
                .to_owned())
            });
        options
            .expand(r#"$(outer 'a)b $A' "b(a $A \" \\" escaped\) paired(x) "" "$(inner)" \é)"#)
            .unwrap()
    };
    assert_eq!(output, " \n result \t");
    assert_eq!(
        recorded,
        [
            vec!["inner"],
            vec![
                "outer",
                "a)b $A",
                "b(a one two \" \\",
                "escaped)",
                "paired(x)",
                "",
                "((v))",
                "é"
            ],
        ]
    );
}

#[test]
fn disabled_commands_keep_nested_delimiters_opaque() {
    let reads = Cell::new(0);
    let writes = Cell::new(0);
    let mut options = ExpandOptions::new()
        .with_windows_variables(true)
        .with_get(|_| {
            reads.set(reads.get() + 1);
            Some("expanded".to_owned())
        })
        .with_set(|_, _| {
            writes.set(writes.get() + 1);
            Ok(())
        });
    let braced = "$(echo ${A:-x)$DEMO}) / $DEMO";
    // Resolve the final reference from scope so the full output is byte-exact
    // and any getter call necessarily came from inside the opaque command.
    let mut scope = Environment::new(Platform::Unix);
    scope.insert("DEMO", "$DEMO").unwrap();
    assert_eq!(options.expand_in(braced, &mut scope).unwrap(), braced);
    for input in [
        "$(echo ${A:-x)$DEMO})",
        r#"$(outer "$(inner "a)b $DEMO")")"#,
        r#"$(outer \) '$DEMO' "$(inner \" \) %bad name%)" ${A:=${B:-x)$DEMO}})"#,
        "$(echo ${not a template reference})",
    ] {
        assert_eq!(options.expand(input).unwrap(), input);
    }
    assert_eq!(reads.get(), 0);
    assert_eq!(writes.get(), 0);
    assert_eq!(scope.len(), 1);

    assert_eq!(
        options.expand(braced).unwrap(),
        "$(echo ${A:-x)$DEMO}) / expanded"
    );
    assert_eq!(reads.get(), 1);
}

#[test]
fn operand_structure_is_eager_but_ordinary_references_are_lazy() {
    let reads = Cell::new(0);
    let mut options = ExpandOptions::new()
        .with_windows_variables(true)
        .with_get(|name| {
            reads.set(reads.get() + 1);
            (name == "PRESENT").then(|| "present".to_owned())
        });
    for input in [
        "${A:-$(unfinished}",
        "${PRESENT:-$(unfinished}",
        "${PRESENT:-${:malformed}}",
        "${PRESENT:?${:malformed}}",
    ] {
        assert!(matches!(
            kind(options.expand(input)),
            Err(EnvErrorKind::Syntax { .. })
        ));
    }
    assert_eq!(reads.get(), 0);
    let error = options.expand("${A:-$(unfinished}").unwrap_err();
    assert_eq!(
        error.to_string(),
        "invalid expansion syntax: missing closing command parenthesis"
    );
    assert_eq!(
        options.expand("${PRESENT:-$0 %bad name%}").unwrap(),
        "present"
    );
    assert!(matches!(
        kind(options.expand("${A:?literal $0 %bad name%}")),
        Err(EnvErrorKind::Required { message, .. }) if message == "literal $0 %bad name%"
    ));
}

#[test]
fn malformed_command_never_calls_runner() {
    let calls = Cell::new(0);
    let mut options = ExpandOptions::new()
        .with_windows_variables(true)
        .with_command_runner(|_| {
            calls.set(calls.get() + 1);
            Ok("ran".to_owned())
        });
    for input in [
        "$(echo 'unclosed)",
        "$(echo \"unclosed)",
        "$(echo dangling\\",
        "$(echo escaped\\)",
        "$(echo $(inner) 'unclosed)",
        "$(   )",
        "$(echo %bad name%)",
        "$(echo $(inner) ${A:-%bad name%})",
        r#"$(echo "$(inner)" "${PRESENT:-${A:=%open}}")"#,
        "$(echo $(inner) ${A:-$0})",
        "$(echo $(inner) ${A:-${:malformed}})",
    ] {
        assert!(
            matches!(
                kind(options.expand(input)),
                Err(EnvErrorKind::Syntax { .. })
            ),
            "{input}"
        );
        assert_eq!(calls.get(), 0, "{input}");
    }
}

#[test]
fn preflight_checks_unselected_operands_without_evaluating_them() {
    let mut scope = Environment::new(Platform::Unix);
    scope.insert("PRESENT", "present").unwrap();
    let calls = Cell::new(0);
    let mut options = ExpandOptions::new()
        .with_windows_variables(true)
        .with_get(|_| panic!("preflight looked up an operand"))
        .with_set(|_, _| panic!("preflight assigned an operand"))
        .with_command_runner(|argv| {
            calls.set(calls.get() + 1);
            assert_eq!(argv, ["outer", "present"]);
            Ok("ran".to_owned())
        });
    assert!(matches!(
        kind(options.expand_in("$(outer ${PRESENT:-%bad name%})", &mut scope)),
        Err(EnvErrorKind::Syntax { .. })
    ));
    assert_eq!(calls.get(), 0);
    assert_eq!(
        options
            .expand_in("$(outer ${PRESENT:-${A:=$(inner %VALID%)}})", &mut scope)
            .unwrap(),
        "ran"
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(scope.len(), 1);
}

#[test]
fn budgets_cover_literals_utf8_lookups_and_nested_work() {
    let error = |kind| Err(EnvErrorKind::LimitExceeded { kind });
    let mut depth = ExpandOptions::new().with_max_depth(2);
    assert_eq!(depth.expand("${A:-${B:-ok}}").unwrap(), "ok");
    assert_eq!(
        kind(depth.expand("${A:-${B:-${C:-too deep}}}")),
        error(LimitKind::Depth)
    );
    let mut deep = ExpandOptions::new().with_max_depth(usize::MAX);
    let template = "${A:-".repeat(129) + &"}".repeat(129);
    assert_eq!(kind(deep.expand(&template)), error(LimitKind::Depth));
    assert_eq!(
        depth.expand(r#"$(outer "$(inner)")"#).unwrap(),
        r#"$(outer "$(inner)")"#
    );
    for template in [
        r#"$(outer "$(inner ${A:-ok})")"#,
        "$(outer ((plain)))",
        "$(outer ${A:-${B:-ok}})",
    ] {
        assert_eq!(kind(depth.expand(template)), error(LimitKind::Depth));
    }

    let mut input = ExpandOptions::new().with_max_input_bytes(2);
    assert_eq!(input.expand("é").unwrap(), "é");
    assert_eq!(kind(input.expand("é!")), error(LimitKind::InputBytes));
    let mut output = ExpandOptions::new()
        .with_max_output_bytes(2)
        .with_get(|name| (name == "A").then(|| "é".to_owned()));
    assert_eq!(output.expand("$A").unwrap(), "é");
    assert_eq!(kind(output.expand("é!")), error(LimitKind::OutputBytes));
    assert_eq!(kind(output.expand("$A!")), error(LimitKind::OutputBytes));
    assert_eq!(
        kind(output.expand("${B:-é!}")),
        error(LimitKind::OutputBytes)
    );
    let mut command_output = ExpandOptions::new()
        .with_max_output_bytes(2)
        .with_command_runner(|_| Ok("é!".to_owned()));
    assert_eq!(
        kind(command_output.expand("$(a)")),
        error(LimitKind::OutputBytes)
    );
    let mut command_scratch = ExpandOptions::new()
        .with_max_output_bytes(4)
        .with_command_runner(|_| panic!("argument bytes are over budget"));
    assert_eq!(
        kind(command_scratch.expand("x$(a $(abc))")),
        error(LimitKind::OutputBytes)
    );

    let calls = Cell::new(0);
    let mut commands = ExpandOptions::new()
        .with_max_commands(2)
        .with_command_runner(|_| {
            calls.set(calls.get() + 1);
            Ok("x".to_owned())
        });
    assert_eq!(commands.expand("$(outer $(inner))").unwrap(), "x");
    assert_eq!(calls.get(), 2);
    assert_eq!(
        kind(commands.expand("$(a)$(b)$(c)")),
        error(LimitKind::Commands)
    );
    assert_eq!(calls.get(), 4);
    assert_eq!(commands.expand("$(a)").unwrap(), "x");
    let mut lazy = ExpandOptions::new()
        .with_max_commands(0)
        .with_get(|_| Some("set".to_owned()))
        .with_command_runner(|_| panic!("the operand was not selected"));
    assert_eq!(lazy.expand("${A:-$(ignored)}").unwrap(), "set");
}

#[test]
fn trailing_backslash_before_closing_brace_collapses_per_parity() {
    let lookup = |_: &str| None;
    // Two backslashes before the closing brace are an escaped pair followed
    // by the delimiter, so one backslash survives.
    assert_eq!(
        expand_with(r"${DIR:-C:\Tools\\}", lookup).unwrap(),
        r"C:\Tools\"
    );
    // A single trailing backslash escapes the brace, leaving it unclosed.
    assert!(matches!(
        kind(expand_with(r"${DIR:-C:\Tools\}x", lookup)),
        Err(EnvErrorKind::Syntax {
            reason: neotales_env::SyntaxReason::MissingClosingBrace,
            ..
        })
    ));
}

#[test]
fn unclosed_brace_with_trailing_backslashes_is_syntax_error_not_panic() {
    // Regression: an odd trailing backslash run at end of input used to step
    // the operand scan past the slice end and panic. Without a closing `}`
    // the scan must report `MissingClosingBrace` instead; the trailing-run
    // parity collapse only applies in `text`, after a `}` was confirmed.
    for template in [
        r"${A:-\",
        r"${A:-\\\",
        r"${A:-x\",
        r"${A:-x\\",
        r"${A:-\\",
        r"${A:-${B:-\",
    ] {
        assert!(
            matches!(
                kind(expand_with(template, |_| None)),
                Err(EnvErrorKind::Syntax {
                    reason: neotales_env::SyntaxReason::MissingClosingBrace,
                    ..
                })
            ),
            "template {template:?} must be MissingClosingBrace, not a panic or success"
        );
    }
}

#[test]
fn command_args_and_assignment_limits_count_empty_work() {
    let calls = Cell::new(0);
    let mut limited = ExpandOptions::new()
        .with_max_command_args(2)
        .with_command_runner(|argv| {
            calls.set(calls.get() + 1);
            Ok(argv.join(","))
        });
    // Three arguments ("a" plus two empty quoted words) exceed two slots,
    // even though the empty words contribute no bytes.
    assert_eq!(
        kind(limited.expand(r#"$(a "" '')"#)),
        Err(EnvErrorKind::LimitExceeded {
            kind: LimitKind::CommandArgs
        })
    );
    assert_eq!(calls.get(), 0);
    let mut exact = ExpandOptions::new()
        .with_max_command_args(3)
        .with_command_runner(|argv| Ok(argv.join("|")));
    assert_eq!(exact.expand(r#"$(a "" '')"#).unwrap(), "a||");

    let mut scope = Environment::new(Platform::Unix);
    let mut assigns = ExpandOptions::new().with_max_assignments(2);
    assert_eq!(
        kind(assigns.expand_in("${A:=}${B:=}${C:=}", &mut scope)),
        Err(EnvErrorKind::LimitExceeded {
            kind: LimitKind::Assignments
        })
    );
    assert_eq!(scope.get("A"), Some(""));
    assert_eq!(scope.get("B"), Some(""));
    assert_eq!(scope.get("C"), None);

    // Key length is charged against the assignment byte budget.
    let mut tiny = ExpandOptions::new().with_max_output_bytes(4);
    assert_eq!(
        kind(tiny.expand("${LONGKEY:=}")),
        Err(EnvErrorKind::LimitExceeded {
            kind: LimitKind::Assignments
        })
    );
}

#[test]
fn limit_getters_defaults_and_debug_flags() {
    use neotales_env::MAX_DEPTH;
    assert_eq!(MAX_DEPTH, 128);
    let defaults = ExpandOptions::new();
    assert_eq!(defaults.max_depth(), 16);
    assert_eq!(defaults.max_input_bytes(), 1024 * 1024);
    assert_eq!(defaults.max_output_bytes(), 1024 * 1024);
    assert_eq!(defaults.max_commands(), 32);
    assert_eq!(defaults.max_command_args(), 1024);
    assert_eq!(defaults.max_assignments(), 1024);
    assert_eq!(
        ExpandOptions::new().with_max_depth(usize::MAX).max_depth(),
        MAX_DEPTH
    );
    assert_eq!(ExpandOptions::new().with_max_depth(0).max_depth(), 0);

    let base = Environment::new(Platform::Unix);
    let options = ExpandOptions::new()
        .with_get(|_| None)
        .with_set(|_, _| Ok(()))
        .with_environment(&base)
        .with_positional_args(["hidden-one", "hidden-two"])
        .with_command_runner(|_| Ok(String::new()))
        .with_max_command_args(7)
        .with_max_assignments(9);
    let debug = format!("{options:?}");
    for fragment in [
        "has_get: true",
        "has_set: true",
        "has_runner: true",
        "has_environment: true",
        "positional_args_len: Some(2)",
        "max_command_args: 7",
        "max_assignments: 9",
    ] {
        assert!(debug.contains(fragment), "{debug}");
    }
    assert!(!debug.contains("hidden-one"));
    assert!(!debug.contains("hidden-two"));
    let plain = format!("{:?}", ExpandOptions::new());
    assert!(plain.contains("has_get: false"));
    assert!(plain.contains("positional_args_len: None"));
}

#[test]
fn get_cow_borrows_and_owns() {
    let backing = "borrowed-value".to_owned();
    let mut options = ExpandOptions::new().with_get_cow(|name| match name {
        "PLAIN" => Some(std::borrow::Cow::Borrowed(backing.as_str())),
        "OWNED" => Some(std::borrow::Cow::Owned(format!("owned-{name}"))),
        _ => None,
    });
    assert_eq!(
        options.expand("$PLAIN/$OWNED").unwrap(),
        "borrowed-value/owned-OWNED"
    );
}

#[test]
fn syntax_errors_carry_reason_and_offset_and_required_redacts() {
    use neotales_env::{EnvError, SyntaxReason};
    assert_eq!(
        std::mem::size_of::<EnvError>(),
        std::mem::size_of::<usize>()
    );
    #[cfg(target_pointer_width = "64")]
    assert_eq!(std::mem::size_of::<EnvError>(), 8);

    let error = expand_with("${A", |_| None).unwrap_err();
    assert!(matches!(
        error.kind(),
        EnvErrorKind::Syntax {
            reason: SyntaxReason::MissingClosingBrace,
            offset: 3
        }
    ));
    let debug = format!("{error:?}");
    assert!(debug.contains("MissingClosingBrace"));
    assert!(debug.contains('3'));
    // `Display` delegates to the kind, so `source()` is `None` rather than
    // printing the same message twice in a chain.
    assert!(std::error::Error::source(&error).is_none());
    assert_eq!(
        format!("{error}"),
        "invalid expansion syntax: missing closing brace"
    );

    let secret_key = "SECRETKEYNAME";
    let secret = "SECRET-MESSAGE";
    let error = expand_with(&format!("${{{secret_key}:?{secret}}}"), |_| None).unwrap_err();
    // Explicit structured access is available to authorised callers...
    assert!(matches!(
        error.kind(),
        EnvErrorKind::Required { key, message }
            if key == secret_key && message == secret
    ));
    // ...but neither Display nor Debug echoes caller data.
    let rendered = format!("{error:?} {error}");
    assert!(!rendered.contains(secret_key), "{rendered}");
    assert!(!rendered.contains(secret), "{rendered}");
    assert!(rendered.contains("Required"));

    // Display implementations for the diagnostic enums.
    assert_eq!(
        LimitKind::CommandArgs.to_string(),
        "expansion command argument limit exceeded"
    );
    assert_eq!(
        LimitKind::Assignments.to_string(),
        "expansion assignment limit exceeded"
    );
    assert_eq!(
        SyntaxReason::MissingClosingBrace.to_string(),
        "missing closing brace"
    );
}
