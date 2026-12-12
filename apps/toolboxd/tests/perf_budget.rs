//! Orçamento de desempenho: sobe o daemon sem dispositivos, espera ficar ocioso e mede.
//!
//! Isolamento: `HOME` e `XDG_*` temporários (config, socket e histórico próprios), sem Wayland
//! nem X11, `PATH` vazio e, no lugar dos barramentos de sessão e de sistema, um `dbus-daemon`
//! privado sem ativação de serviços: não há KWin, KWallet nem bandeja do usuário ao alcance.
//! `--no-devices` impede abrir o mouse e o `/dev/uinput`. A configuração temporária desliga o
//! controle. Sem `dbus-daemon` instalado, o teste mede sem barramento.
//!
//! Fora da medida (precisam de hardware ou compositor): captura, overlay e monitor do
//! clipboard. Esses entram na linha "desempenho" do `toolboxd doctor`.

#[path = "../src/perf.rs"]
mod perf;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Espera depois do "pronto", para as conexões de partida assentarem.
const SETTLE: Duration = Duration::from_secs(2);
/// Janela de medida (o teste todo fica abaixo de 15 s).
const WINDOW: Duration = Duration::from_secs(8);

/// Limites deste daemon reduzido (sem captura, overlay e clipboard), mais apertados que os do
/// serviço completo. A memória aqui é só a anônima mais o swap: o executável de debug tem
/// centenas de MiB e as páginas dele no residente (~30 MiB) não dizem nada sobre o produto.
/// Medido: 3,4 MiB, 2 despertares/s, 0% de CPU. Os despertares são trocas voluntárias, que a
/// carga da máquina não aumenta; 6/s reprova um timer novo de 5 Hz ou mais.
const LIMITS: perf::Budget = perf::Budget {
    memory_kib: 12 * 1024,
    wakeups_per_sec: 6.0,
    cpu_percent: 1.0,
};

struct Fixture {
    dir: PathBuf,
    children: Vec<Child>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for child in self.children.iter_mut().rev() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn private_bus(mut command: Command, dir: &Path, children: &mut Vec<Child>) -> Option<String> {
    let config = dir.join("bus.conf");
    let socket = dir.join("run/bus");
    std::fs::write(
        &config,
        format!(
            "<busconfig><type>session</type><listen>unix:path={}</listen>\
             <auth>EXTERNAL</auth><policy context=\"default\">\
             <allow send_destination=\"*\" eavesdrop=\"true\"/><allow eavesdrop=\"true\"/>\
             <allow own=\"*\"/></policy></busconfig>",
            socket.display()
        ),
    )
    .expect("config do barramento");
    let mut child = command
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take();
    // Entra na lista antes da leitura: nenhum caminho daqui em diante deixa o processo órfão.
    children.push(child);
    let mut address = String::new();
    BufReader::new(stdout?).read_line(&mut address).ok()?;
    // Endereço vazio nunca chega ao daemon: o zbus poderia cair no barramento real.
    let address = address.trim();
    (!address.is_empty()).then(|| address.to_owned())
}

#[test]
fn idle_daemon_stays_within_the_budget() {
    let dir = std::env::temp_dir().join(format!("toolbox-perf-it-{}", std::process::id()));
    // Sobra de uma execução interrompida com o mesmo PID (o socket antigo impediria o barramento).
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["run", "config/toolbox", "data", "cache", "bin"] {
        std::fs::create_dir_all(dir.join(sub)).expect("fixture");
    }
    let mut fixture = Fixture {
        dir: dir.clone(),
        children: Vec::new(),
    };
    std::fs::write(
        dir.join("config/toolbox/config.toml"),
        "[gamepad]\nenabled = false\n",
    )
    .expect("desligar os controles na configuração isolada");
    let bus = private_bus(Command::new("dbus-daemon"), &dir, &mut fixture.children)
        .unwrap_or_else(|| format!("unix:path={}", dir.join("sem-barramento").display()));

    let mut daemon = Command::new(env!("CARGO_BIN_EXE_toolboxd"))
        .arg("--no-devices")
        .env_clear()
        .env("HOME", &dir)
        .env("PATH", dir.join("bin"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("DBUS_SESSION_BUS_ADDRESS", &bus)
        .env("DBUS_SYSTEM_BUS_ADDRESS", &bus)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("subir o daemon");
    let proc_dir = PathBuf::from(format!("/proc/{}", daemon.id()));
    let log = BufReader::new(daemon.stderr.take().expect("stderr"));
    fixture.children.push(daemon);

    // A thread continua drenando o log, para o daemon nunca bloquear no pipe.
    let (ready_tx, ready) = mpsc::channel();
    std::thread::spawn(move || {
        for line in log.lines().map_while(Result::ok) {
            if line.contains("toolboxd pronto") {
                let _ = ready_tx.send(());
            }
        }
    });
    ready
        .recv_timeout(Duration::from_secs(30))
        .expect("o daemon não ficou pronto");
    std::thread::sleep(SETTLE);

    let before = perf::read(&proc_dir).expect("primeira leitura");
    let start = Instant::now();
    std::thread::sleep(WINDOW);
    let after = perf::read(&proc_dir).expect("segunda leitura");
    let usage = perf::usage(&before, &after, start.elapsed());
    println!("{}", usage.summary());

    // Prova de que não se mediu um processo morto ou o errado.
    assert!(usage.rss_kib > 0, "daemon morreu: {}", usage.summary());
    let has = |name| after.threads.values().any(|t| t.name == name);
    assert!(
        has("toolbox-ipc") && has("toolbox-worker"),
        "daemon incompleto"
    );
    assert!(!has("toolbox-input"), "o modo de teste abriu a captura");
    assert!(usage.anon_kib > 0, "sem RssAnon no /proc");
    let own = perf::Usage {
        rss_kib: usage.anon_kib,
        ..usage.clone()
    };
    let over = own.over(LIMITS);
    assert!(
        over.is_empty(),
        "{over:?} (anônima {} KiB)\n{}",
        usage.anon_kib,
        usage.summary()
    );
}

/// Barramento que sai sem endereço ou imprime lixo: sem endereço, e o processo fica no
/// `children` para o `Fixture` encerrar.
#[test]
fn bus_without_a_usable_address_falls_back_and_is_still_reaped() {
    let dir = std::env::temp_dir().join(format!("toolbox-perf-bus-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("run")).expect("fixture");
    let mut fixture = Fixture {
        dir: dir.clone(),
        children: Vec::new(),
    };
    for script in ["exit 1", "printf '\\377\\n'; exec sleep 30"] {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        assert_eq!(private_bus(command, &dir, &mut fixture.children), None);
    }
    assert_eq!(fixture.children.len(), 2);
}
