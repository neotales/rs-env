//! Read-only process behavior in child environments with no inherited bindings.

use neotales_env::{
    EnvErrorKind, ExpandOptions, InvalidKeyReason, NonUnicodeTarget, Platform, process,
};
use std::process::Command;

#[test]
fn process_fixture() {
    let Some(mode) = process::get_var("NEOTALES_ENV_CHILD") else {
        return;
    };
    let platform = Platform::host();
    assert_eq!(process::get_var("NEOTALES_EMPTY"), Some(String::new()));
    assert!(process::has_var("NEOTALES_EMPTY"));
    assert!(!process::has_var("NEOTALES_MISSING"));
    assert!(!process::has_var("invalid=key"));
    assert_eq!(process::get_var("invalid\0key"), None);
    assert!(process::has_path("second"));
    assert!(!process::has_path(""));

    // try_get_var distinguishes present, missing, invalid, and non-Unicode.
    assert_eq!(
        process::try_get_var("NEOTALES_EMPTY").unwrap(),
        Some(String::new())
    );
    assert_eq!(process::try_get_var("NEOTALES_MISSING").unwrap(), None);
    assert!(matches!(
        process::try_get_var("invalid=key"),
        Err(ref e) if matches!(e.kind(), EnvErrorKind::InvalidKey { reason: InvalidKeyReason::ContainsEquals, .. })
    ));
    assert!(matches!(
        process::try_get_var(""),
        Err(ref e) if matches!(e.kind(), EnvErrorKind::InvalidKey { reason: InvalidKeyReason::Empty, .. })
    ));
    assert!(matches!(
        process::try_get_var("a\0b"),
        Err(ref e) if matches!(e.kind(), EnvErrorKind::InvalidKey { reason: InvalidKeyReason::ContainsNul, .. })
    ));
    if mode == "nonunicode" {
        assert!(process::has_var("NEOTALES_RAW"));
        assert_eq!(process::get_var("NEOTALES_RAW"), None);
        assert!(matches!(
            process::try_get_var("NEOTALES_RAW"),
            Err(ref e) if matches!(e.kind(), EnvErrorKind::NonUnicode { target: NonUnicodeTarget::Value })
        ));
        assert_eq!(
            process::vars().unwrap_err().kind().clone(),
            EnvErrorKind::NonUnicode {
                target: neotales_env::NonUnicodeTarget::Value
            }
        );
    } else {
        let strict = process::vars().unwrap();
        assert_eq!(strict.get("NEOTALES_EMPTY"), Some(""));
        assert!(strict.has_path("second"));
        assert_eq!(strict.platform(), platform);
    }

    let lossy = process::vars_lossy();
    assert_eq!(lossy.get("NEOTALES_EMPTY"), Some(""));
    assert_eq!(lossy.get("NEOTALES_RAW"), None);
    assert!(lossy.has_path("second"));
    let mut options = ExpandOptions::new();
    assert_eq!(options.expand("$NEOTALES_ENV_CHILD").unwrap(), "");
    assert_eq!(
        options
            .expand("${NEOTALES_ENV_CHILD:=local}/$NEOTALES_ENV_CHILD")
            .unwrap(),
        "local/local"
    );
    assert_eq!(
        process::get_var("NEOTALES_ENV_CHILD").as_deref(),
        Some(mode.as_str())
    );
    assert_eq!(
        options
            .with_get(process::get_var)
            .expand("$NEOTALES_ENV_CHILD")
            .unwrap(),
        mode
    );
}

fn fixture(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    let platform = Platform::host();
    command
        .env_clear()
        .args(["--exact", "process_fixture"])
        .env("NEOTALES_ENV_CHILD", mode)
        .env("NEOTALES_EMPTY", "")
        .env(platform.path_key(), platform.join_path(["first", "second"]));
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    command
}

#[test]
fn read_only_access_and_pure_expansion_in_child() {
    let output = fixture("unicode").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[cfg(unix)]
#[test]
fn strict_and_lossy_snapshots_disagree_on_non_unicode() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let output = fixture("nonunicode")
        .env("NEOTALES_RAW", OsStr::from_bytes(b"\xff"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn try_get_var_rejects_invalid_keys_without_reading_the_process() {
    use neotales_env::InvalidKeyReason;
    for (key, reason) in [
        ("", InvalidKeyReason::Empty),
        ("a=b", InvalidKeyReason::ContainsEquals),
        ("\u{3d}C:", InvalidKeyReason::ContainsEquals),
    ] {
        assert!(matches!(
            process::try_get_var(key),
            Err(ref e) if matches!(e.kind(), EnvErrorKind::InvalidKey { reason: r, .. } if *r == reason)
        ));
    }
    assert!(matches!(
        process::try_get_var("a\0b"),
        Err(ref e) if matches!(e.kind(), EnvErrorKind::InvalidKey { reason: InvalidKeyReason::ContainsNul, .. })
    ));
}
