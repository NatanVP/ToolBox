//! O instalador e o desinstalador sob um `HOME` temporário, com `cargo`, `rustc`, `jq` e
//! `systemctl` falsos no `PATH` e uma sessão KDE Plasma Wayland declarada no ambiente: nada do
//! usuário real é tocado.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

const ENTRIES: [&str; 4] = [
    "applications/toolbox.desktop",
    "applications/toolbox-studio.desktop",
    "applications/toolbox-settings.desktop",
    "krunner/dbusplugins/org.toolbox.krunner.desktop",
];

/// O ícone no tema hicolor do usuário: o SVG escalável e os PNGs de cada tamanho.
const ICONS: [&str; 10] = [
    "icons/hicolor/scalable/apps/toolbox.svg",
    "icons/hicolor/16x16/apps/toolbox.png",
    "icons/hicolor/22x22/apps/toolbox.png",
    "icons/hicolor/24x24/apps/toolbox.png",
    "icons/hicolor/32x32/apps/toolbox.png",
    "icons/hicolor/48x48/apps/toolbox.png",
    "icons/hicolor/64x64/apps/toolbox.png",
    "icons/hicolor/128x128/apps/toolbox.png",
    "icons/hicolor/256x256/apps/toolbox.png",
    "icons/hicolor/512x512/apps/toolbox.png",
];

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("pasta")).expect("criar pasta");
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("gravar");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// O script `name` com o `PATH` falso na frente, `HOME` em `root` e sessão KDE Wayland; sem
/// terminal no stdin (como no CI).
fn command(root: &Path, name: &str) -> Command {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path = format!(
        "{}:{}",
        root.join("fake").display(),
        std::env::var("PATH").expect("PATH")
    );
    let mut command = Command::new("bash");
    command
        .arg(repo.join("scripts").join(name))
        .env_clear()
        .env("PATH", path)
        .env("HOME", root.join("home dir"))
        .env("XDG_CURRENT_DESKTOP", "KDE")
        .env("XDG_SESSION_TYPE", "wayland")
        .stdin(std::process::Stdio::null());
    command
}

fn run(root: &Path, name: &str) -> String {
    let out = command(root, name).output().expect("rodar o script");
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Ferramentas falsas mínimas para o instalador passar das checagens.
fn fake_tools(root: &Path, rustc: &str, pkg_config: &str) {
    script(&root.join("fake/cargo"), "exit 0");
    script(&root.join("fake/jq"), "exit 0");
    script(&root.join("fake/systemctl"), "exit 0");
    script(
        &root.join("fake/rustc"),
        &format!("echo 'rustc {rustc} (falso)'"),
    );
    script(&root.join("fake/pkg-config"), pkg_config);
    std::fs::create_dir_all(root.join("home dir")).expect("HOME");
}

/// Roda o instalador esperando falha e devolve o stderr.
fn install_fails(root: &Path, env: &[(&str, &str)]) -> String {
    let mut command = command(root, "install-user.sh");
    for (key, value) in env {
        command.env(key, value);
    }
    let out = command.output().expect("rodar install-user.sh");
    assert!(!out.status.success(), "deveria falhar");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn desktop_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            desktop_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            found.push(path);
        }
    }
}

#[test]
fn installer_is_idempotent_and_uninstall_cleans() {
    let root = std::env::temp_dir().join(format!("toolbox-installer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let target = root.join("target");
    for bin in ["toolboxd", "toolbox-settings", "toolbox-studio"] {
        script(&target.join("release").join(bin), "exit 0");
    }
    script(&root.join("fake/cargo"), "exit 0");
    script(
        &root.join("fake/jq"),
        &format!("echo '{}'", target.display()),
    );
    script(&root.join("fake/systemctl"), "exit 0");
    script(&root.join("fake/rustc"), "echo 'rustc 1.95.0 (falso)'");
    // Os renovadores de cache anotam a chamada e falham: a instalação segue mesmo assim.
    let calls = root.join("cache-calls");
    for tool in ["gtk-update-icon-cache", "kbuildsycoca6"] {
        script(
            &root.join("fake").join(tool),
            &format!("echo {tool} \"$@\" >> '{}'; exit 1", calls.display()),
        );
    }
    let home = root.join("home dir");
    std::fs::create_dir_all(&home).expect("HOME");
    let data = home.join(".local/share");
    // Um cache do tema que já existia é renovado; sem ele, nenhum é criado (ver o script).
    std::fs::create_dir_all(data.join("icons/hicolor")).expect("hicolor");
    std::fs::write(data.join("icons/hicolor/icon-theme.cache"), "").expect("cache");

    run(&root, "install-user.sh");
    let out = run(&root, "install-user.sh");
    // No fim, os passos que ficam com a pessoa, na ordem.
    let steps = [
        "sudo install -Dm644",
        "/etc/udev/rules.d/70-toolbox.rules",
        "sudo udevadm control --reload",
        "Saia da sessão e entre de novo",
        "Handy",
        "toolboxd handy-hook install",
        "toolboxd chatgpt login",
        "toolboxd doctor",
    ];
    let mut at = 0;
    for step in steps {
        let found = out[at..]
            .find(step)
            .unwrap_or_else(|| panic!("falta {step:?}: {out}"));
        at += found + step.len();
    }

    let mut found = Vec::new();
    desktop_files(&data, &mut found);
    assert_eq!(found.len(), ENTRIES.len(), "{found:?}");
    for entry in ENTRIES {
        let text = std::fs::read_to_string(data.join(entry)).expect(entry);
        assert!(!text.contains("@BINDIR@"), "{entry}: sem substituir");
    }
    let main = std::fs::read_to_string(data.join(ENTRIES[0])).expect("toolbox.desktop");
    let bin = home.join(".local/bin/toolboxd");
    assert!(main.contains(&format!("Exec=\"{}\" ctl menu", bin.display())));
    assert!(main.contains("Actions=pause;clipboard;"));
    // Todas as entradas usam o ícone do ToolBox.
    for entry in ENTRIES {
        let text = std::fs::read_to_string(data.join(entry)).expect(entry);
        assert!(
            text.lines().any(|l| l == "Icon=toolbox"),
            "{entry}: sem Icon=toolbox"
        );
    }
    let repo_icons = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux/icons");
    for icon in ICONS {
        let installed = std::fs::read(data.join(icon)).unwrap_or_else(|_| panic!("falta {icon}"));
        let source = std::fs::read(repo_icons.join(icon.trim_start_matches("icons/")))
            .unwrap_or_else(|_| panic!("falta no repositório: {icon}"));
        assert_eq!(installed, source, "{icon}");
    }
    let log = std::fs::read_to_string(&calls).expect("caches renovados");
    let hicolor = data.join("icons/hicolor");
    assert!(
        log.contains(&format!(
            "gtk-update-icon-cache -q -t -f {}",
            hicolor.display()
        )),
        "{log}"
    );
    assert!(log.contains("kbuildsycoca6"), "{log}");

    std::fs::remove_file(&calls).expect("zera o registro");
    run(&root, "uninstall-user.sh");
    let mut left = Vec::new();
    desktop_files(&data, &mut left);
    assert!(left.is_empty(), "{left:?}");
    for icon in ICONS {
        assert!(!data.join(icon).exists(), "sobrou {icon}");
    }
    let log = std::fs::read_to_string(&calls).expect("caches renovados ao desinstalar");
    assert!(log.contains("gtk-update-icon-cache"), "{log}");
    assert!(log.contains("kbuildsycoca6"), "{log}");
    std::fs::remove_dir_all(&root).expect("limpar");
}

#[test]
fn installer_reports_missing_pipewire_dev_headers_clearly() {
    let root = std::env::temp_dir().join(format!("toolbox-installer-pw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    fake_tools(&root, "1.95.0", "exit 1");
    let stderr = install_fails(&root, &[]);
    assert!(
        stderr.contains("libpipewire-0.3"),
        "mensagem clara esperada, veio: {stderr}"
    );
    std::fs::remove_dir_all(&root).expect("limpar");
}

#[test]
fn installer_reports_missing_xkbcommon_dev_headers() {
    let root = std::env::temp_dir().join(format!("toolbox-installer-xkb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    // Só o PipeWire existe.
    fake_tools(&root, "1.95.0", r#"[ "$2" = libpipewire-0.3 ]"#);
    let stderr = install_fails(&root, &[]);
    assert!(stderr.contains("xkbcommon"), "{stderr}");
    std::fs::remove_dir_all(&root).expect("limpar");
}

#[test]
fn installer_refuses_rust_older_than_the_msrv() {
    let root = std::env::temp_dir().join(format!("toolbox-installer-rs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    fake_tools(&root, "1.94.1", "exit 0");
    let stderr = install_fails(&root, &[]);
    assert!(
        stderr.contains("1.94.1") && stderr.contains("1.95"),
        "{stderr}"
    );
    // Nada foi compilado nem instalado.
    assert!(!root.join("home dir/.local/bin").exists());
    std::fs::remove_dir_all(&root).expect("limpar");
}

#[test]
fn installer_asks_before_installing_outside_kde_wayland() {
    let root = std::env::temp_dir().join(format!("toolbox-installer-de-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    fake_tools(&root, "1.95.0", "exit 0");
    for env in [
        [
            ("XDG_CURRENT_DESKTOP", "GNOME"),
            ("XDG_SESSION_TYPE", "wayland"),
        ],
        [("XDG_CURRENT_DESKTOP", "KDE"), ("XDG_SESSION_TYPE", "x11")],
    ] {
        let stderr = install_fails(&root, &env);
        assert!(stderr.contains("KDE Plasma 6.3+ em Wayland"), "{stderr}");
        // Sem terminal para confirmar, recusa e diz como seguir.
        assert!(stderr.contains("--yes"), "{stderr}");
    }
    assert!(!root.join("home dir/.local/bin").exists());
    std::fs::remove_dir_all(&root).expect("limpar");
}
