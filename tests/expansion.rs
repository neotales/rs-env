//! Public API regressions for template syntax, scopes, budgets, and callbacks.

use neotales_env::{
    EnvError, Environment, ExpandOptions, LimitKind, Platform, expand, expand_with,
};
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
        expand_with("${A:?${B:-c}}", lookup),
        Err(EnvError::Required { message }) if message == "${B:-c}"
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
            matches!(expand_with(template, lookup), Err(EnvError::Syntax { .. })),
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
            options.expand_in("${B:=ok}${C:=${MISSING:?stop}}", &mut scope),
            Err(EnvError::Required { .. })
        ));
        assert_eq!(options.expand_in("$B", &mut scope).unwrap(), "ok");
        assert_eq!(
            options.expand_in("${N:=bad\0value}", &mut scope),
            Err(EnvError::NulValue)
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
        refusing.expand_in("${NO:=x}", &mut scope),
        Err(EnvError::SetFailed { .. })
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
            matches!(windows.expand(input), Err(EnvError::Syntax { .. })),
            "{input}"
        );
    }
}

#[test]
fn positional_arguments_use_the_same_fallback_rules() {
    let mut options = ExpandOptions::new().with_unix_args([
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
        matches!(options.expand("${1:?missing}"), Err(EnvError::Required { message }) if message == "missing")
    );
    for input in ["${1:=bad}", "${+0}", "${1a}", "$1a", "${١}"] {
        assert!(
            matches!(options.expand(input), Err(EnvError::Syntax { .. })),
            "{input}"
        );
    }
    assert!(matches!(
        ExpandOptions::new().expand("${0}"),
        Err(EnvError::Syntax { .. })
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
            options.expand(input),
            Err(EnvError::Syntax { .. })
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
        options.expand("${A:?literal $0 %bad name%}"),
        Err(EnvError::Required { message }) if message == "literal $0 %bad name%"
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
            matches!(options.expand(input), Err(EnvError::Syntax { .. })),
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
        options.expand_in("$(outer ${PRESENT:-%bad name%})", &mut scope),
        Err(EnvError::Syntax { .. })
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
    let error = |kind| Err(EnvError::LimitExceeded { kind });
    let mut depth = ExpandOptions::new().with_max_depth(2);
    assert_eq!(depth.expand("${A:-${B:-ok}}").unwrap(), "ok");
    assert_eq!(
        depth.expand("${A:-${B:-${C:-too deep}}}"),
        error(LimitKind::Depth)
    );
    let mut deep = ExpandOptions::new().with_max_depth(usize::MAX);
    let template = "${A:-".repeat(129) + &"}".repeat(129);
    assert_eq!(deep.expand(&template), error(LimitKind::Depth));
    assert_eq!(
        depth.expand(r#"$(outer "$(inner)")"#).unwrap(),
        r#"$(outer "$(inner)")"#
    );
    for template in [
        r#"$(outer "$(inner ${A:-ok})")"#,
        "$(outer ((plain)))",
        "$(outer ${A:-${B:-ok}})",
    ] {
        assert_eq!(depth.expand(template), error(LimitKind::Depth));
    }

    let mut input = ExpandOptions::new().with_max_input_bytes(2);
    assert_eq!(input.expand("é").unwrap(), "é");
    assert_eq!(input.expand("é!"), error(LimitKind::InputBytes));
    let mut output = ExpandOptions::new()
        .with_max_output_bytes(2)
        .with_get(|name| (name == "A").then(|| "é".to_owned()));
    assert_eq!(output.expand("$A").unwrap(), "é");
    assert_eq!(output.expand("é!"), error(LimitKind::OutputBytes));
    assert_eq!(output.expand("$A!"), error(LimitKind::OutputBytes));
    assert_eq!(output.expand("${B:-é!}"), error(LimitKind::OutputBytes));
    let mut command_output = ExpandOptions::new()
        .with_max_output_bytes(2)
        .with_command_runner(|_| Ok("é!".to_owned()));
    assert_eq!(command_output.expand("$(a)"), error(LimitKind::OutputBytes));
    let mut command_scratch = ExpandOptions::new()
        .with_max_output_bytes(4)
        .with_command_runner(|_| panic!("argument bytes are over budget"));
    assert_eq!(
        command_scratch.expand("x$(a $(abc))"),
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
    assert_eq!(commands.expand("$(a)$(b)$(c)"), error(LimitKind::Commands));
    assert_eq!(calls.get(), 4);
    assert_eq!(commands.expand("$(a)").unwrap(), "x");
    let mut lazy = ExpandOptions::new()
        .with_max_commands(0)
        .with_get(|_| Some("set".to_owned()))
        .with_command_runner(|_| panic!("the operand was not selected"));
    assert_eq!(lazy.expand("${A:-$(ignored)}").unwrap(), "set");
}
