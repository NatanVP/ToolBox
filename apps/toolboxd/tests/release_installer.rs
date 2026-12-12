//! O pacote do release (`scripts/package-release.sh`) e os scripts que vão dentro dele
//! (`install-release.sh`, `uninstall-release.sh`), sob um `HOME` temporário: binários falsos,
//! `sudo`, `pacman`, `dpkg-query`, `udevadm` e `systemctl` falsos na frente do `PATH`, o
//! os-release e a pasta das regras udev dentro do teste. O `sudo` falso só executa `install`/
//! `rm` para a regra temporária e chama o `udevadm` falso. Os gerenciadores de pacotes ficam
//! simulados.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BINARIES: [&str; 3] = ["toolboxd", "toolbox-settings", "toolbox-studio"];
const ENTRIES: [&str; 4] = [
    "applications/toolbox.desktop",
    "applications/toolbox-studio.desktop",
    "applications/toolbox-settings.desktop",
    "krunner/dbusplugins/org.toolbox.krunner.desktop",
];
const VERSION: &str = "9.9.9";
const ICONS: [(&str, &str); 2] = [
    ("22x22/apps/toolbox.png", "PNG de teste"),
    ("scalable/apps/toolbox.svg", "<svg/>"),
];

fn script(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().expect("pasta")).expect("criar pasta");
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("gravar");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// Pasta de um teste, com o pacote do release montado e extraído em `pkg/` e as ferramentas
/// falsas em `fake/`. Apagada no fim (`Drop`).
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    /// `os_release`: conteúdo do os-release falso; `missing`: o que o `pacman -T` falso diz
    /// que falta.
    fn new(name: &str, os_release: &str, missing: &str) -> Self {
        Self::package(name, os_release, missing, false)
    }

    fn package(name: &str, os_release: &str, missing: &str, with_icons: bool) -> Self {
        let root =
            std::env::temp_dir().join(format!("toolbox-release-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fixture = Self { root };
        let root = &fixture.root;

        // Binários "compilados": cada um se identifica, para conferir a cópia.
        for bin in BINARIES {
            script(&root.join("build").join(bin), &format!("echo {bin}"));
        }
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let source = root.join("source");
        std::fs::create_dir(&source).expect("pasta do empacotador");
        let out = Command::new("cp")
            .args(["-a", "--"])
            .args(
                [
                    "scripts",
                    "packaging",
                    "README.md",
                    "LICENSE-MIT",
                    "LICENSE-APACHE",
                ]
                .map(|file| repo.join(file)),
            )
            .arg(&source)
            .output()
            .expect("copiar a fonte do pacote");
        assert_ok("copiar a fonte do pacote", &out);
        // O inventário de licenças sai do workspace (fontes e `cargo metadata`).
        for entry in ["apps", "crates", "docs", "Cargo.toml", "Cargo.lock"] {
            std::os::unix::fs::symlink(
                std::fs::canonicalize(repo.join(entry)).expect("caminho do workspace"),
                source.join(entry),
            )
            .expect("ligar o workspace");
        }
        if with_icons {
            for (relative, content) in ICONS {
                let icon = source.join("packaging/linux/icons/hicolor").join(relative);
                std::fs::create_dir_all(icon.parent().expect("pasta do ícone"))
                    .expect("criar pasta dos ícones");
                std::fs::write(icon, content).expect("gravar ícone de teste");
            }
        }
        let out = Command::new("bash")
            .arg(source.join("scripts/package-release.sh"))
            .arg(VERSION)
            .arg(root.join("build"))
            .arg(root.join("dist"))
            .env("CARGO", env!("CARGO"))
            .env("CARGO_NET_OFFLINE", "true")
            .output()
            .expect("package-release.sh");
        assert_ok("package-release.sh", &out);

        // Como a pessoa faria: confere a soma e extrai.
        let out = Command::new("sha256sum")
            .args(["-c", "SHA256SUMS"])
            .current_dir(root.join("dist"))
            .output()
            .expect("sha256sum");
        assert_ok("sha256sum -c", &out);
        std::fs::create_dir_all(root.join("pkg")).expect("pkg");
        let out = Command::new("tar")
            .arg("-xzf")
            .arg(root.join(format!("dist/ToolBox-{VERSION}-linux-x86_64.tar.gz")))
            .arg("-C")
            .arg(root.join("pkg"))
            .output()
            .expect("tar");
        assert_ok("tar -xzf", &out);

        // Redireciona caminhos do sistema somente na cópia extraída do teste.
        let os_release_path = root.join("os-release");
        let udev_dir = root.join("udev");
        for name in [
            "install-release.sh",
            "uninstall-release.sh",
            "install-common.sh",
        ] {
            let path = fixture.extracted().join(name);
            let text = std::fs::read_to_string(&path).expect("ler script do pacote");
            let text = text
                .replace(
                    "/etc/os-release",
                    os_release_path
                        .to_str()
                        .expect("caminho do os-release em UTF-8"),
                )
                .replace(
                    "/etc/udev/rules.d",
                    udev_dir.to_str().expect("pasta do udev em UTF-8"),
                );
            std::fs::write(path, text).expect("redirecionar caminhos do sistema");
        }

        let log = |name: &str| root.join(format!("{name}.log")).display().to_string();
        script(
            &root.join("fake/sudo"),
            &format!(
                "echo \"$*\" >> '{}'\ncase \"$1\" in
                    install|rm) for arg do last=$arg; done
                        [ \"$last\" = '{}' ] || exit 91
                        exec \"$@\" ;;
                    udevadm) exec \"$@\" ;;
                    pacman|apt-get|dnf) exit 0 ;;
                    *) exit 92 ;;
                esac",
                log("sudo"),
                fixture.udev_rule().display()
            ),
        );
        script(
            &root.join("fake/pacman"),
            &format!(
                "echo \"$*\" >> '{}'\n[ \"$1\" = -T ] && printf '%s' '{missing}' && exit 127\nexit 0",
                log("pacman")
            ),
        );
        // Só o português do Tesseract falta no "Ubuntu".
        script(
            &root.join("fake/dpkg-query"),
            "for a; do last=$a; done\n[ \"$last\" = tesseract-ocr-por ] && printf 'un ' || printf 'ii '",
        );
        script(&root.join("fake/udevadm"), "exit 0");
        script(&root.join("fake/systemctl"), "exit 0");
        std::fs::write(root.join("os-release"), os_release).expect("os-release");
        std::fs::create_dir_all(root.join("home dir")).expect("HOME");
        fixture
    }

    fn extracted(&self) -> PathBuf {
        self.root
            .join(format!("pkg/ToolBox-{VERSION}-linux-x86_64"))
    }

    fn home(&self) -> PathBuf {
        self.root.join("home dir")
    }

    fn udev_rule(&self) -> PathBuf {
        self.root.join("udev/70-toolbox.rules")
    }

    fn log(&self, name: &str) -> String {
        std::fs::read_to_string(self.root.join(format!("{name}.log"))).unwrap_or_default()
    }

    /// O script do pacote extraído, com o `PATH` falso na frente e sessão KDE Wayland; sem
    /// terminal no stdin (como no CI).
    fn command(&self, name: &str, args: &[&str]) -> Command {
        let path = format!(
            "{}:{}",
            self.root.join("fake").display(),
            std::env::var("PATH").expect("PATH")
        );
        let mut command = Command::new("bash");
        command
            .arg(self.extracted().join(name))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.home())
            .env("XDG_CURRENT_DESKTOP", "KDE")
            .env("XDG_SESSION_TYPE", "wayland")
            .stdin(std::process::Stdio::null());
        command
    }

    fn run(&self, name: &str, args: &[&str]) -> String {
        let out = self.command(name, args).output().expect("rodar o script");
        assert_ok(name, &out);
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }

    fn installed(&self) -> Vec<PathBuf> {
        let home = self.home();
        BINARIES
            .iter()
            .map(|b| home.join(".local/bin").join(b))
            .chain(ENTRIES.iter().map(|e| home.join(".local/share").join(e)))
            .chain([home.join(".config/systemd/user/toolboxd.service")])
            .filter(|p| p.exists())
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn assert_ok(what: &str, out: &Output) {
    assert!(
        out.status.success(),
        "{what}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

const CACHYOS: &str = "NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n";

#[test]
fn release_package_has_the_expected_layout() {
    let fx = Fixture::new("layout", CACHYOS, "");
    let base = fx.extracted();
    for file in [
        "bin/toolboxd",
        "bin/toolbox-settings",
        "bin/toolbox-studio",
        "install-release.sh",
        "uninstall-release.sh",
        "install-common.sh",
        "README.md",
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "packaging/linux/toolboxd.service",
        "packaging/linux/70-toolbox.rules",
        "packaging/linux/toolbox.desktop",
        "packaging/linux/org.toolbox.krunner.desktop",
    ] {
        assert!(base.join(file).is_file(), "falta {file} no pacote");
    }
    let mode = std::fs::metadata(base.join("install-release.sh"))
        .expect("install-release.sh")
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "install-release.sh executável");
}

#[test]
fn release_package_carries_the_licenses_of_what_it_embeds() {
    let fx = Fixture::new("licencas", CACHYOS, "");
    let licenses = fx.extracted().join("licenses");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &Path| {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };

    // Cada fonte embutida (`include_bytes!` e a Fira de `lib.rs`) leva a sua OFL, com o nome
    // da fonte no caminho.
    let mut fonts = 0;
    for entry in std::fs::read_dir(repo.join("crates/toolbox-radial/fonts")).expect("fontes") {
        let entry = entry.expect("entrada");
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name();
        let packaged = read(&licenses.join("fonts").join(&name).join("OFL.txt"));
        assert!(packaged.contains("SIL OPEN FONT LICENSE"), "{name:?}");
        assert!(packaged.contains("Copyright"), "{name:?}");
        fonts += 1;
    }
    assert_eq!(fonts, 15, "14 famílias dos temas e a Fira Sans");
    assert!(read(&licenses.join("fonts/fira-sans/OFL.txt")).contains("Mozilla Foundation"));

    let index = read(&licenses.join("THIRD-PARTY.md"));
    for needle in ["`eframe-0.38.0`", "`tiny-skia-", "CursorPie", "Fira Sans"] {
        assert!(index.contains(needle), "falta {needle} no índice");
    }
    assert!(
        !index.contains("`toolbox-radial-"),
        "crates do ToolBox não são terceiros"
    );
    // Cada crate do índice tem a sua pasta, com o texto ou o aviso da licença.
    let mut crates = 0;
    for line in index.lines().filter(|line| line.starts_with("| `")) {
        let folder = line.split('`').nth(1).expect("pasta da crate");
        let files = std::fs::read_dir(licenses.join("crates").join(folder))
            .unwrap_or_else(|e| panic!("{folder}: {e}"))
            .count();
        assert!(files > 0, "{folder} sem licença");
        crates += 1;
    }
    assert!(crates > 100, "{crates} crates");
    assert!(read(&licenses.join("MIT.txt")).contains("Permission is hereby granted"));

    // Avisos que ficam em subpastas das crates, e os originais das que não os publicam.
    for (notice, said) in [
        (
            "regex-syntax-0.8.12/src/unicode_tables/LICENSE-UNICODE",
            "1991-2018 Unicode, Inc.",
        ),
        (
            "ring-0.17.14/src/polyfill/once_cell/LICENSE-APACHE",
            "Apache License",
        ),
        (
            "ring-0.17.14/src/polyfill/once_cell/LICENSE-MIT",
            "Permission is hereby granted",
        ),
        ("ring-0.17.14/third_party/fiat/LICENSE", "fiat-crypto"),
        ("fontdue-0.9.5/licenses/xi-editor/xi-unicode", "Copyright"),
        ("yaml-rust2-0.13.2/MIT-LICENSE", "Copyright"),
        ("cookie-factory-0.3.3/LICENSES/MIT.txt", "Geoffroy Couprie"),
        ("accesskit-0.25.2/LICENSE.chromium", "The Chromium Authors"),
        (
            "accesskit_winit-0.34.2/LICENSE.chromium",
            "The Chromium Authors",
        ),
        ("accesskit-0.25.2/AUTHORS", "AccessKit"),
        ("eframe-0.38.0/LICENSE-MIT", "Permission is hereby granted"),
        ("epaint-0.38.0/LICENSE-APACHE", "Apache License"),
        (
            "profiling-1.0.18/LICENSE-MIT",
            "Permission is hereby granted",
        ),
        ("gl_generator-0.14.0/LICENSE", "Apache License"),
        ("khronos_api-3.1.0/LICENSE", "Apache License"),
        (
            "wayland-protocols-plasma-0.3.12/plasma-wayland-protocols/LICENSES/LGPL-2.1-or-later.txt",
            "GNU LESSER GENERAL PUBLIC LICENSE",
        ),
    ] {
        let text = read(&licenses.join("crates").join(notice));
        assert!(text.contains(said), "{notice} sem {said:?}");
    }
    assert!(index.contains("LGPL-2.1-or-later"), "protocolos do Plasma");

    // LGPL: os XML dos três protocolos, o crédito de cada um e como recompilar.
    let mut credits = 0;
    for protocol in ["zkde-screencast-unstable-v1", "blur", "fake-input"] {
        let xml = read(&licenses.join(format!("protocols/{protocol}.xml")));
        assert!(xml.contains("LGPL-2.1-or-later"), "{protocol}");
        assert!(
            index.contains(&format!("protocols/{protocol}.xml")),
            "{protocol}"
        );
        for line in xml
            .lines()
            .filter_map(|l| l.split_once("SPDX-FileCopyrightText: "))
        {
            let author = line.1.split(" <").next().expect("autor").trim();
            assert!(index.contains(author), "{protocol}: falta {author}");
            credits += 1;
        }
    }
    assert_eq!(credits, 4);
    assert!(index.contains("LGPL-recompilar.md"));
    let rebuild = read(&licenses.join("LGPL-recompilar.md"));
    for needle in ["[patch.crates-io]", "-src.tar.gz", "engenharia reversa"] {
        assert!(rebuild.contains(needle), "{needle}");
    }
    assert!(read(&fx.extracted().join("README.md")).contains("LGPL-recompilar.md"));
    // O documento cita a pasta vendorizada da versão que está no Cargo.lock.
    let folder = index
        .lines()
        .find_map(|l| l.strip_prefix("| `wayland-protocols-plasma-"))
        .and_then(|l| l.split('`').next())
        .expect("wayland-protocols-plasma no índice");
    assert!(rebuild.contains(&format!("vendor/wayland-protocols-plasma-{folder}")));
}

#[test]
fn release_source_archive_is_buildable_offline() {
    let root = std::env::temp_dir().join(format!("toolbox-source-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    let dist = root.join("dist");
    std::fs::create_dir_all(repo.join("scripts")).expect("repo");
    std::fs::create_dir_all(&dist).expect("dist");
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::copy(
        here.join("scripts/package-source.sh"),
        repo.join("scripts/package-source.sh"),
    )
    .expect("copiar o script");
    std::fs::write(repo.join("Cargo.toml"), "[workspace]\n").expect("Cargo.toml");
    for args in [
        &["init", "-q"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "t",
        ],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("git");
        assert_ok("git", &out);
    }
    // O `cargo vendor` real baixa centenas de crates; aqui só o contrato com ele.
    let cargo = root.join("cargo-falso");
    script(
        &cargo,
        "[ \"$*\" = 'vendor --locked --versioned-dirs vendor' ] || exit 9\n\
         mkdir -p vendor/dep-1.0.0 && echo codigo >vendor/dep-1.0.0/lib.rs\n\
         printf '[source.vendored-sources]\\ndirectory = \"vendor\"\\n'",
    );
    // O pacote de binários já pôs a soma dele.
    std::fs::write(dist.join("binarios.tar.gz"), "b").expect("binários");
    let out = Command::new("sh")
        .args(["-c", "sha256sum binarios.tar.gz >SHA256SUMS"])
        .current_dir(&dist)
        .output()
        .expect("sha256sum");
    assert_ok("soma dos binários", &out);

    let out = Command::new("bash")
        .arg(repo.join("scripts/package-source.sh"))
        .arg(VERSION)
        .arg(&dist)
        .env("CARGO", &cargo)
        .output()
        .expect("package-source.sh");
    assert_ok("package-source.sh", &out);

    let out = Command::new("sha256sum")
        .args(["-c", "--strict", "SHA256SUMS"])
        .current_dir(&dist)
        .output()
        .expect("sha256sum");
    assert_ok("sha256sum -c", &out);
    assert_eq!(String::from_utf8_lossy(&out.stdout).lines().count(), 2);
    let archive = dist.join(format!("ToolBox-{VERSION}-src.tar.gz"));
    let out = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&root)
        .output()
        .expect("tar");
    assert_ok("tar -xzf", &out);
    let source = root.join(format!("ToolBox-{VERSION}-src"));
    assert!(source.join("Cargo.toml").is_file());
    assert!(source.join("vendor/dep-1.0.0/lib.rs").is_file());
    let config = std::fs::read_to_string(source.join(".cargo/config.toml")).expect("config");
    assert!(config.contains("vendored-sources"), "{config}");

    // O workflow monta o arquivo e o publica junto do binário.
    let workflow = std::fs::read_to_string(here.join(".github/workflows/release.yml")).unwrap();
    assert!(workflow.contains("scripts/package-source.sh \"$VERSION\" dist"));
    assert!(workflow.contains("dist/\"ToolBox-$VERSION-src.tar.gz\""));
    assert!(
        workflow.find("package-release.sh").unwrap() < workflow.rfind("package-source.sh").unwrap()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn release_package_fails_without_a_license_text() {
    let fx = Fixture::new("sem-licenca", CACHYOS, "");
    let source = fx.root.join("source");
    // Crate que não publica licença: sobram só a procedência e o que não é licença.
    let original = source.join("packaging/third-party/khronos_api-3.1.0");
    let license = original.join("LICENSE");
    assert!(original.join("ORIGEM.txt").is_file());
    let package = || {
        Command::new("bash")
            .arg(source.join("scripts/package-release.sh"))
            .arg(VERSION)
            .arg(fx.root.join("build"))
            .arg(fx.root.join("dist-sem-licenca"))
            .env("CARGO", env!("CARGO"))
            .env("CARGO_NET_OFFLINE", "true")
            .output()
            .expect("package-release.sh")
    };
    let refused = |case: &str| {
        let out = package();
        assert!(!out.status.success(), "empacotou com {case}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("khronos_api 3.1.0"), "{case}: {err}");
        assert!(
            !fx.root.join("dist-sem-licenca/SHA256SUMS").exists(),
            "{case}"
        );
    };
    std::fs::remove_file(&license).expect("tirar o original");
    refused("só ORIGEM.txt");
    for name in ["AUTHORS", "NOTICE"] {
        std::fs::write(original.join(name), "Alguém\n").expect("aviso");
    }
    refused("ORIGEM.txt, AUTHORS e NOTICE");
    std::fs::write(&license, "").expect("licença vazia");
    refused("licença vazia");
    std::fs::write(&license, "Apache License\n").expect("licença");
    assert_ok("empacotar com a licença de volta", &package());
}

#[test]
fn release_installer_installs_the_udev_rule_it_checked() {
    let fx = Fixture::new("udev-troca", CACHYOS, "");
    let source = fx.extracted().join("packaging/linux/70-toolbox.rules");
    let original = std::fs::read_to_string(&source).expect("regra do pacote");
    // Alguém troca o arquivo do pacote enquanto o sudo espera a senha.
    let sudo = fx.root.join("fake/sudo");
    let body = std::fs::read_to_string(&sudo).expect("sudo falso");
    let body = body.replacen(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\necho trocada > '{}'\n", source.display()),
        1,
    );
    std::fs::write(&sudo, body).expect("sudo falso");
    fx.run("install-release.sh", &["--yes"]);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "trocada\n");
    assert_eq!(std::fs::read_to_string(fx.udev_rule()).unwrap(), original);
}

#[test]
fn release_installer_refuses_an_altered_udev_rule() {
    let fx = Fixture::new("udev-adulterada", CACHYOS, "");
    let source = fx.extracted().join("packaging/linux/70-toolbox.rules");
    std::fs::write(&source, "KERNEL==\"event*\", MODE=\"0666\"\n").expect("adulterar");
    let out = fx
        .command("install-release.sh", &["--yes"])
        .output()
        .expect("install-release.sh");
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("não confere"), "{err}");
    assert!(!fx.log("sudo").contains("install -Dm644"));
    assert!(!fx.udev_rule().exists());
}

#[test]
fn release_installer_checks_the_pulse_server() {
    for (os_release, package) in [
        (CACHYOS, "pipewire-pulse"),
        ("ID=debian\n", "pipewire-pulse"),
        ("ID=fedora\n", "pipewire-pulseaudio"),
    ] {
        let fx = Fixture::new(&format!("pulse-{}", os_release.len()), os_release, "");
        let text = std::fs::read_to_string(fx.extracted().join("install-release.sh"))
            .expect("install-release.sh");
        assert!(
            text.lines().any(|line| line.contains("echo pipewire ")
                && line.split_whitespace().any(|word| word == package)),
            "{package}"
        );
    }
    // No pacman a conferência roda de verdade.
    let fx = Fixture::new("pulse", CACHYOS, "");
    fx.run("install-release.sh", &[]);
    let pacman = fx.log("pacman");
    assert!(
        pacman
            .lines()
            .any(|l| l.starts_with("-T ") && l.contains(" pipewire-pulse")),
        "{pacman}"
    );
}

#[test]
fn release_installer_keeps_an_existing_pulseaudio() {
    let fx = Fixture::new("pulseaudio", CACHYOS, "");
    // O pacote `pulseaudio` está instalado; o `pipewire-pulse`, que conflita com ele, não.
    script(
        &fx.root.join("fake/pacman"),
        "[ \"$1\" = -T ] || exit 0\nfor p; do [ \"$p\" = pipewire-pulse ] && echo $p && exit 127; done\nexit 0",
    );
    let out = fx.run("install-release.sh", &["--yes"]);
    assert!(!fx.log("sudo").contains("pipewire-pulse"), "{out}");
    assert!(out.contains("todos instalados"), "{out}");
}

#[test]
fn release_install_is_idempotent_and_uninstall_cleans() {
    let fx = Fixture::new("idem", CACHYOS, "tesseract-data-por\n");
    let first = fx.run("install-release.sh", &["--yes"]);
    assert_eq!(fx.installed().len(), 8, "{:?}", fx.installed());
    let settings = std::fs::read_to_string(fx.home().join(".local/bin/toolbox-settings"))
        .expect("toolbox-settings");
    assert!(
        settings.contains("echo toolbox-settings"),
        "cópia do pacote"
    );
    let main = std::fs::read_to_string(fx.home().join(".local/share").join(ENTRIES[0]))
        .expect("toolbox.desktop");
    assert!(!main.contains("@BINDIR@"), "{main}");
    // Com --yes: pacotes que faltam e regra udev, pelo sudo (falso).
    let sudo = fx.log("sudo");
    assert!(
        sudo.contains("pacman -S --needed --noconfirm tesseract-data-por"),
        "{sudo}"
    );
    assert!(sudo.contains("install -Dm644"), "{sudo}");
    assert!(sudo.contains("udevadm control --reload"), "{sudo}");
    assert!(fx.udev_rule().is_file());
    // Os próximos passos: sair da sessão e abrir as Configurações em Primeiros passos.
    assert!(first.contains("Saia da sessão e entre de novo"), "{first}");
    assert!(first.contains("Primeiros passos"), "{first}");

    // Segunda vez: mesmo resultado, sem reinstalar a regra udev.
    fx.run("install-release.sh", &["--yes"]);
    assert_eq!(fx.log("sudo").matches("install -Dm644").count(), 1);
    assert_eq!(
        fx.log("sudo").matches("udevadm control --reload").count(),
        1
    );
    assert_eq!(fx.installed().len(), 8);
    let backups = std::fs::read_dir(fx.home().join(".config/systemd/user"))
        .expect("unidades")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
        .count();
    assert_eq!(backups, 0, "a unidade não mudou: sem cópia de segurança");

    let out = fx.run("uninstall-release.sh", &["--yes", "--remove-udev"]);
    assert!(fx.installed().is_empty(), "{:?}", fx.installed());
    assert!(!fx.udev_rule().exists(), "{out}");
    assert!(fx.log("sudo").contains("rm -f --"));
}

#[test]
fn release_installer_asks_before_packages_and_udev() {
    let fx = Fixture::new("ask", CACHYOS, "tesseract-data-por\nkwallet\n");
    // Sem --yes e sem terminal: mostra o que faria e não chama o sudo.
    let out = fx.run("install-release.sh", &[]);
    assert!(
        out.contains("faltam pacotes de execução: tesseract-data-por kwallet"),
        "{out}"
    );
    assert!(
        out.contains("sudo pacman -S --needed tesseract-data-por kwallet"),
        "{out}"
    );
    assert!(out.contains("sudo install -Dm644"), "{out}");
    // O alcance da regra é dito antes da pergunta do udev.
    let warning = out
        .find("outros programas do seu usuário")
        .expect("aviso do uinput");
    assert!(warning < out.rfind("sem terminal para confirmar").expect("pergunta"));
    assert!(out.contains("--remove-udev"), "{out}");
    assert!(out.contains("sem terminal para confirmar"), "{out}");
    assert!(fx.log("sudo").is_empty(), "sudo chamado sem confirmação");
    assert!(!fx.udev_rule().exists());
    // O resto da instalação, que não precisa de sudo, segue.
    assert_eq!(fx.installed().len(), 8);
}

#[test]
fn release_installer_respects_no_deps() {
    let fx = Fixture::new("nodeps", CACHYOS, "tesseract-data-por\n");
    let out = fx.run("install-release.sh", &["--yes", "--no-deps"]);
    assert!(out.contains("--no-deps"), "{out}");
    assert!(
        fx.log("pacman").is_empty(),
        "pacman consultado com --no-deps"
    );
    assert!(!fx.log("sudo").contains("pacman"), "{}", fx.log("sudo"));
    // A regra udev continua com a sua própria pergunta.
    assert!(fx.udev_rule().is_file());
}

#[test]
fn release_installer_uses_apt_on_ubuntu() {
    let fx = Fixture::new("apt", "ID=kubuntu\nID_LIKE=\"ubuntu debian\"\n", "");
    fx.run("install-release.sh", &["--yes"]);
    let sudo = fx.log("sudo");
    assert!(
        sudo.contains("apt-get install -y tesseract-ocr-por"),
        "{sudo}"
    );
    assert!(!sudo.contains("kde-spectacle"), "só o que falta: {sudo}");
}

#[test]
fn release_scripts_refuse_root_before_loading_the_package() {
    let fx = Fixture::new("root", CACHYOS, "");
    let sentinel = fx.home().join("common-carregado");
    std::fs::write(
        fx.extracted().join("install-common.sh"),
        "touch -- \"$HOME/common-carregado\"",
    )
    .unwrap();
    for name in ["install-release.sh", "uninstall-release.sh"] {
        // Simula o EUID do Bash só na cópia extraída, mantendo a ordem da guarda e do source.
        let path = fx.extracted().join(name);
        let script = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, script.replace("EUID", "0")).unwrap();
        let out = fx.command(name, &["--yes"]).output().expect(name);
        assert!(!out.status.success(), "{name} aceitou root");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("não rode como root"), "{name}: {stderr}");
        assert!(!sentinel.exists(), "{name} carregou código antes da guarda");
    }
    assert!(fx.installed().is_empty());
    assert!(fx.log("sudo").is_empty());
}

#[test]
fn release_installer_asks_outside_kde_wayland() {
    let fx = Fixture::new("de", CACHYOS, "");
    let out = fx
        .command("install-release.sh", &[])
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .output()
        .expect("install-release.sh");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("KDE Plasma 6.3+ em Wayland"), "{stderr}");
    assert!(stderr.contains("--yes"), "{stderr}");
    assert!(fx.installed().is_empty());
}

#[test]
fn release_installer_ignores_system_paths_from_the_environment() {
    let fx = Fixture::new("paths", CACHYOS, "tesseract-data-por\n");
    let other_os = fx.root.join("other-os");
    std::fs::write(&other_os, "ID=ubuntu\n").unwrap();
    let out = fx
        .command("install-release.sh", &["--yes", "--no-start"])
        .env("TOOLBOX_OS_RELEASE", other_os)
        .env("TOOLBOX_UDEV_RULES_DIR", fx.root.join("other-rules"))
        .output()
        .unwrap();
    assert_ok("ignorar caminhos do ambiente", &out);
    assert!(fx.udev_rule().is_file());
    assert!(fx.log("sudo").contains("pacman -S"));
    assert!(!fx.root.join("other-rules").exists());
}

#[test]
fn release_installer_retries_a_failed_udev_reload() {
    let fx = Fixture::new("retry-udev-install", CACHYOS, "");
    let args = ["--yes", "--no-deps"];
    let udevadm = fx.root.join("fake/udevadm");
    script(&udevadm, "[ \"$1\" != control ] || exit 42");
    let first = fx.command("install-release.sh", &args).output().unwrap();
    assert_eq!(first.status.code(), Some(42));
    assert!(fx.udev_rule().is_file());

    script(&udevadm, "exit 0");
    fx.run("install-release.sh", &args);
    let sudo = fx.log("sudo");
    assert_eq!(sudo.matches("install -Dm644").count(), 1, "{sudo}");
    assert_eq!(
        sudo.matches("udevadm control --reload").count(),
        2,
        "{sudo}"
    );
    assert!(sudo.contains("udevadm trigger"), "{sudo}");
}

#[test]
fn release_uninstall_preserves_the_shared_udev_rule_by_default() {
    let fx = Fixture::new("shared-udev", CACHYOS, "");
    fx.run("install-release.sh", &["--yes", "--no-deps"]);
    fx.run("uninstall-release.sh", &["--yes"]);
    assert!(fx.installed().is_empty());
    assert!(fx.udev_rule().is_file(), "apagou a regra compartilhada");
    fx.run("uninstall-release.sh", &["--remove-udev"]);
    assert!(fx.udev_rule().is_file(), "apagou sem confirmar");
}

#[test]
fn release_uninstall_retries_udev_after_the_rule_has_been_removed() {
    let fx = Fixture::new("retry-udev-uninstall", CACHYOS, "");
    fx.run("install-release.sh", &["--yes", "--no-deps"]);
    let args = ["--yes", "--remove-udev"];
    let udevadm = fx.root.join("fake/udevadm");
    script(&udevadm, "[ \"$1\" != control ] || exit 42");
    let first = fx.command("uninstall-release.sh", &args).output().unwrap();
    assert_eq!(first.status.code(), Some(42));
    assert!(!fx.udev_rule().exists());

    script(&udevadm, "exit 0");
    fx.run("uninstall-release.sh", &args);
    let sudo = fx.log("sudo");
    assert_eq!(sudo.matches("rm -f --").count(), 1, "{sudo}");
    assert_eq!(
        sudo.matches("udevadm control --reload").count(),
        3,
        "{sudo}"
    );
    assert_eq!(sudo.matches("udevadm trigger").count(), 2, "{sudo}");
}

#[test]
fn release_uninstall_cleans_even_without_the_user_systemd_manager() {
    let fx = Fixture::new("no-user-systemd", CACHYOS, "");
    fx.run("install-release.sh", &["--yes", "--no-deps"]);
    script(&fx.root.join("fake/systemctl"), "exit 42");
    fx.run("uninstall-release.sh", &[]);
    assert!(fx.installed().is_empty(), "{:?}", fx.installed());
}

#[test]
fn release_installer_uses_the_shell_uid() {
    let fx = Fixture::new("shell-uid", CACHYOS, "");
    script(&fx.root.join("fake/id"), "echo 0");
    fx.run("install-release.sh", &["--yes", "--no-deps"]);
    assert_eq!(fx.installed().len(), 8);
}

#[test]
fn release_packages_installs_and_removes_hicolor_icons() {
    let fx = Fixture::package("icons", CACHYOS, "", true);
    let installed = fx.home().join(".local/share/icons/hicolor");
    let packed = fx.extracted().join("packaging/linux/icons/hicolor");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("icon-theme.cache"), "cache existente").unwrap();
    std::fs::write(installed.join("outro.svg"), "ícone de outro programa").unwrap();
    for name in ["gtk-update-icon-cache", "kbuildsycoca6"] {
        script(
            &fx.root.join("fake").join(name),
            &format!(
                "echo \"$*\" >> '{}'\nexit 1",
                fx.root.join(format!("{name}.log")).display()
            ),
        );
    }
    fx.run("install-release.sh", &["--yes", "--no-deps"]);
    for (relative, content) in ICONS {
        assert_eq!(
            std::fs::read_to_string(packed.join(relative)).unwrap(),
            content
        );
        assert_eq!(
            std::fs::read_to_string(installed.join(relative)).unwrap(),
            content
        );
    }
    fx.run("uninstall-release.sh", &[]);
    for (relative, _) in ICONS {
        assert!(!installed.join(relative).exists());
    }
    assert!(installed.join("outro.svg").exists());
    for name in ["gtk-update-icon-cache", "kbuildsycoca6"] {
        assert_eq!(fx.log(name).lines().count(), 2, "cache {name}");
    }
}

#[test]
fn readme_stops_before_extracting_an_unverified_archive() {
    let fx = Fixture::new("readme-checksum", CACHYOS, "");
    let dist = fx.root.join("dist");
    let readme = std::fs::read_to_string(fx.extracted().join("README.md")).unwrap();
    // A pasta do download e da extração é nova e só do usuário.
    let download = readme
        .split_once("**1. Baixe o pacote")
        .unwrap()
        .1
        .split_once("**2.")
        .unwrap()
        .0;
    assert!(download.contains("mktemp -d"), "{download}");
    let block = readme
        .split_once("**2. Confira e extraia**")
        .unwrap()
        .1
        .split_once("```bash\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let extracted = dist.join(format!("ToolBox-{VERSION}-linux-x86_64"));
    let run = || {
        Command::new("bash")
            .args(["-c", block])
            .env("v", VERSION)
            .current_dir(&dist)
            .output()
            .unwrap()
    };
    let manifest = dist.join("SHA256SUMS");
    let original = std::fs::read_to_string(&manifest).unwrap();
    let wrong_digest = format!("{}{}", "0".repeat(64), &original[64..]);
    std::fs::write(&manifest, wrong_digest).unwrap();
    assert!(!run().status.success(), "a soma inválida foi ignorada");
    assert!(!extracted.exists(), "extraiu um pacote sem verificação");

    let archive = format!("ToolBox-{VERSION}-linux-x86_64.tar.gz");
    std::fs::copy(dist.join(&archive), dist.join("outro.tar.gz")).unwrap();
    std::fs::write(&manifest, original.replace(&archive, "outro.tar.gz")).unwrap();
    assert!(
        !run().status.success(),
        "outra entrada autorizou a extração"
    );
    assert!(!extracted.exists());

    std::fs::write(&manifest, original).unwrap();
    assert_ok("extrair com soma válida", &run());
    assert!(extracted.join("install-release.sh").is_file());
}
