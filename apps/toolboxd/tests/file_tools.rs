//! Exercita o binário recém-compilado apenas no modo auxiliar: sem daemon/compositor/clipboard.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("fixture válida")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("toolbox-file-test-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).expect("fixture válida");
        Self(dir)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn pdf(path: &Path, pages: usize) {
    let mut bytes = b"%PDF-1.4\n".to_vec();
    let mut objects = vec!["<< /Type /Catalog /Pages 2 0 R >>".to_owned()];
    let kids = (0..pages)
        .map(|n| format!("{} 0 R", n + 3))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push(format!(
        "<< /Type /Pages /Kids [{kids}] /Count {pages} /MediaBox [0 0 400 800] >>"
    ));
    for _ in 0..pages {
        objects.push("<< /Type /Page /Parent 2 0 R >>".into());
    }
    let mut offsets = vec![0];
    for (index, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        write!(bytes, "{} 0 obj\n{}\nendobj\n", index + 1, object).expect("fixture válida");
    }
    let xref = bytes.len();
    write!(bytes, "xref\n0 {}\n0000000000 65535 f \n", offsets.len()).expect("fixture válida");
    for offset in offsets.iter().skip(1) {
        writeln!(bytes, "{offset:010} 00000 n ").expect("fixture válida");
    }
    write!(
        bytes,
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len()
    )
    .expect("fixture válida");
    std::fs::write(path, bytes).expect("fixture válida");
}
fn run(request: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_toolboxd"))
        .arg("--toolbox-file-worker")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("fixture válida");
    child
        .stdin
        .take()
        .expect("fixture válida")
        .write_all(request.as_bytes())
        .expect("fixture válida");
    child.wait_with_output().expect("fixture válida")
}
#[test]
fn helper_merges_own_pdfs_without_starting_daemon_or_logging_paths() {
    let f = Fixture::new();
    let a = f.0.join("primeiro.pdf");
    let b = f.0.join("segundo.pdf");
    pdf(&a, 2);
    pdf(&b, 3);
    let original = std::fs::read(&a).expect("fixture válida");
    // O diretório de teste só tem caracteres controlados; nenhum caminho de usuário entra aqui.
    let request = format!(
        r#"{{"action":{{"type":"pdf_tool","op":"merge"}},"paths":["{}","{}"]}}"#,
        a.display(),
        b.display()
    );
    let output = run(&request);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(
        String::from_utf8(output.stdout)
            .expect("fixture válida")
            .contains("\"written\":1")
    );
    assert!(f.0.join("primeiro (unido).pdf").is_file());
    assert_eq!(std::fs::read(&a).expect("fixture válida"), original);
}
#[test]
fn helper_rejects_invalid_request_without_daemon_startup() {
    let output = run("not JSON");
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    assert!(
        String::from_utf8(output.stdout)
            .expect("fixture válida")
            .contains("pedido de arquivo inválido")
    );
}
