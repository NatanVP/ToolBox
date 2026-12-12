//! Só invoca o modo auxiliar do binário novo; sem portal, clipboard ou daemon instalado.
use std::io::Write;
use std::process::{Command, Stdio};
#[test]
fn capture_helper_saves_own_png_exclusively_without_wayland() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("relógio")
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "toolbox-capture-test-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir(&directory).expect("pasta de teste");
    let request = format!(
        r#"{{"op":"Save","png":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==","directory":"{}","language":"auto"}}"#,
        directory.display()
    );
    for _ in 0..2 {
        let mut child = Command::new(env!("CARGO_BIN_EXE_toolboxd"))
            .arg("--toolbox-capture-worker")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("auxiliar");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(request.as_bytes())
            .expect("pedido");
        let output = child.wait_with_output().expect("saída");
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(
            String::from_utf8(output.stdout)
                .expect("UTF-8")
                .contains("\"Ok\"")
        );
    }
    assert_eq!(std::fs::read_dir(&directory).expect("pasta").count(), 2);
    std::fs::remove_dir_all(directory).expect("limpeza");
}
