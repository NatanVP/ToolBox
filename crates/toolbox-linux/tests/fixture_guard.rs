//! Exercita a trava dos roteiros com executáveis e processos simulados, sem abrir dispositivos.

use std::fs;
use std::process::{Command, Output};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/check-input-fixture-guard.sh"
);

fn sandbox(command: &str, root: &std::path::Path) -> Output {
    Command::new("bash")
        .args([
            "-ec",
            &format!("source \"$1\"; {command}"),
            "guarda-teste",
            SCRIPT,
        ])
        .arg(root)
        .output()
        .expect("executar a guarda com processos simulados")
}

#[test]
fn the_guard_checks_all_daemons_and_refuses_unreadable_executables() {
    let dir = tempfile::tempdir().unwrap();
    let script = r#"
        pgrep() { printf '%s\n' 100 200; }
        fixture_guard_running_daemons "$2"
    "#;
    for pid in [100, 200] {
        let process = dir.path().join(pid.to_string());
        fs::create_dir(&process).unwrap();
        fs::write(process.join("exe"), b"\x7fELF\0toolbox-fixture-guard-v1\0").unwrap();
    }
    assert!(sandbox(script, dir.path()).status.success());
    let exe = dir.path().join("200/exe");
    fs::write(&exe, b"\x7fELF\0toolboxd antigo\0").unwrap();
    let refused = sandbox(script, dir.path());
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("o toolboxd da sessão é antigo e leria o controle de teste")
    );
    fs::remove_file(exe).unwrap();
    let unreadable = sandbox(script, dir.path());
    assert!(!unreadable.status.success());
    assert!(String::from_utf8_lossy(&unreadable.stderr).contains("verificar o executável"));
}

#[test]
fn an_empty_process_list_is_safe_but_a_failed_process_scan_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let scan = |status| {
        sandbox(
            &format!("pgrep() {{ return {status}; }}; fixture_guard_running_daemons \"$2\""),
            dir.path(),
        )
    };
    assert!(scan(1).status.success());
    assert!(!scan(2).status.success());
}

#[test]
fn the_test_daemon_must_run_the_expected_worktree_executable() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bin = root.join("target/debug");
    fs::create_dir_all(&bin).unwrap();
    let expected = bin.join("toolboxd");
    let other = root.join("outro-toolboxd");
    for path in [&expected, &other] {
        fs::write(path, b"\x7fELF\0toolbox-fixture-guard-v1\0").unwrap();
    }
    let process_exe = root.join("exe");
    let check = || {
        sandbox(
            r#"fixture_guard_test_daemon "$2/target/debug/toolboxd" "$2/exe""#,
            root,
        )
    };
    symlink(&other, &process_exe).unwrap();
    assert!(!check().status.success());
    fs::remove_file(&process_exe).unwrap();
    symlink(&expected, &process_exe).unwrap();
    assert!(check().status.success());
}

#[test]
fn an_open_steam_blocks_the_fixtures_and_a_failed_scan_too() {
    let root = std::env::temp_dir();
    for (status, ok) in [(0, false), (1, true), (2, false)] {
        let out = sandbox(
            &format!("pgrep() {{ return {status}; }}; fixture_guard_no_steam"),
            &root,
        );
        assert_eq!(out.status.success(), ok, "pgrep {status}: {out:?}");
        if status == 0 {
            assert!(String::from_utf8_lossy(&out.stderr).contains("Steam"));
        }
    }
}
