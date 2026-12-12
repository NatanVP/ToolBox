//! Controle virtual + roteiro do menu radial pelo controle (Leva 4, Task 8).
//!
//! **Só roda num KWin isolado** com o `toolboxd --no-devices` isolado já rodando
//! (`scripts/test-pad-kwin.sh` monta tudo): cria um controle virtual pelo uinput (capacidades
//! de gamepad: botões `BTN_SOUTH`…, eixos `ABS_X/Y/RX/RY` e o D-pad `ABS_HAT0X/Y`), aperta e
//! solta botões e confere se o menu abriu, apontou e ativou o item certo. Cada item do menu de
//! teste cria um arquivo `m<N>` em `TOOLBOX_PAD_MARKERS`. Nunca cria mouse nem teclado virtual.
//!
//! Leva 5: o analógico direito ativa direto; o esquerdo e o D-pad só destacam e `A` ativa;
//! soltar o gatilho com esses dois não fecha o menu; botões de atalho (X, Y, LT analógico) e o
//! modo `stay_open` (`PAD_LIVE_STAY_OPEN=1`, com a mesma opção ligada no config do daemon).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::Duration;

use toolbox_linux::gamepad::{
    FIXTURE_PREFIX, check_fixture_guard, guard_fixture_event, guard_fixture_keys,
};

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const BTN_SOUTH: u16 = 0x130;
const BTN_EAST: u16 = 0x131;
const BTN_SELECT: u16 = 0x13a;
const ABS_X: u16 = 0;
const ABS_Y: u16 = 1;
const ABS_RX: u16 = 3;
const ABS_RY: u16 = 4;
const ABS_Z: u16 = 2;
const BTN_NORTH: u16 = 0x133;
const BTN_WEST: u16 = 0x134;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

const UI_DEV_CREATE: u64 = 0x5501;
const UI_DEV_DESTROY: u64 = 0x5502;
const UI_SET_EVBIT: u64 = 0x4004_5564;
const UI_SET_KEYBIT: u64 = 0x4004_5565;
const UI_SET_ABSBIT: u64 = 0x4004_5567;

struct Pad {
    file: File,
}

impl Pad {
    fn create(name: &str) -> std::io::Result<Pad> {
        if !name.starts_with(FIXTURE_PREFIX) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "o nome da fixture precisa começar com o prefixo reservado",
            ));
        }
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let ioctl = |req: u64, v: libc::c_ulong| {
            // SAFETY: pedido uinput que recebe um inteiro por valor; o fd é nosso.
            if unsafe { libc::ioctl(fd, req as _, v) } < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        ioctl(UI_SET_EVBIT, libc::c_ulong::from(EV_KEY))?;
        ioctl(UI_SET_EVBIT, libc::c_ulong::from(EV_ABS))?;
        // Nunca BTN_MODE (Guide): o Steam abre o Big Picture com ele (ver `guard_fixture_event`).
        // O botão do Alt+Tab do roteiro é o clique do analógico direito (BTN_THUMBR, 0x13e).
        let keys = [
            BTN_SOUTH, BTN_EAST, 0x133, 0x134, 0x136, 0x137, BTN_SELECT, 0x13b, 0x13e,
        ];
        guard_fixture_keys(&keys);
        for k in keys {
            ioctl(UI_SET_KEYBIT, libc::c_ulong::from(k))?;
        }
        // `struct uinput_user_dev`: nome[80], id, ff_effects_max, absmax/min/fuzz/flat[64].
        let mut dev = vec![0u8; 80 + 8 + 4 + 4 * 64 * 4];
        let name = name.as_bytes();
        let len = name.len().min(79);
        dev[..len].copy_from_slice(&name[..len]);
        dev[80..82].copy_from_slice(&3u16.to_ne_bytes()); // BUS_USB
        dev[82..84].copy_from_slice(&0x045eu16.to_ne_bytes());
        dev[84..86].copy_from_slice(&0x028eu16.to_ne_bytes());
        let abs_at = |kind: usize, code: u16| 92 + kind * 256 + usize::from(code) * 4;
        for (code, min, max, flat) in [
            // (código, mínimo, máximo, flat)
            (ABS_X, -32768i32, 32767i32, 128i32),
            (ABS_Y, -32768, 32767, 128),
            (ABS_RX, -32768, 32767, 128),
            (ABS_RY, -32768, 32767, 128),
            (ABS_Z, 0, 255, 0),
            (ABS_HAT0X, -1, 1, 0),
            (ABS_HAT0Y, -1, 1, 0),
        ] {
            ioctl(UI_SET_ABSBIT, libc::c_ulong::from(code))?;
            dev[abs_at(0, code)..abs_at(0, code) + 4].copy_from_slice(&max.to_ne_bytes());
            dev[abs_at(1, code)..abs_at(1, code) + 4].copy_from_slice(&min.to_ne_bytes());
            dev[abs_at(3, code)..abs_at(3, code) + 4].copy_from_slice(&flat.to_ne_bytes());
        }
        (&file).write_all(&dev)?;
        ioctl(UI_DEV_CREATE, 0)?;
        Ok(Pad { file })
    }

    fn emit(&self, kind: u16, code: u16, value: i32) {
        guard_fixture_event(kind, code);
        let mut ev = [0u8; 24];
        ev[16..18].copy_from_slice(&kind.to_ne_bytes());
        ev[18..20].copy_from_slice(&code.to_ne_bytes());
        ev[20..24].copy_from_slice(&value.to_ne_bytes());
        let mut syn = [0u8; 24];
        syn[16..18].copy_from_slice(&EV_SYN.to_ne_bytes());
        let mut both = ev.to_vec();
        both.extend_from_slice(&syn);
        let _ = (&self.file).write_all(&both);
    }

    fn key(&self, code: u16, down: bool) {
        self.emit(EV_KEY, code, i32::from(down));
    }

    fn axis(&self, code: u16, value: i32) {
        self.emit(EV_ABS, code, value);
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        // SAFETY: pedido sem argumento ao uinput que criamos.
        unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY as _, 0) };
    }
}

fn ms(n: u64) {
    sleep(Duration::from_millis(n));
}

fn marker(dir: &Path, n: usize) -> PathBuf {
    dir.join(format!("m{n}"))
}

/// Apaga os marcadores e devolve quais existiam.
fn take_markers(dir: &Path) -> Vec<usize> {
    (0..4)
        .filter(|&n| std::fs::remove_file(marker(dir, n)).is_ok())
        .collect()
}

enum Press {
    Key(u16),
    Axis(u16),
}

/// `stay_open = true`: soltar o gatilho nunca fecha nem ativa.
fn stay_open_scenario(
    pad: &Pad,
    dir: &Path,
    check: &mut impl FnMut(&str, Vec<usize>, &[usize]),
    settle: impl Fn(),
    hold: impl Fn(),
) {
    // Soltar sem nada destacado não cancela: B na raiz fecha.
    pad.key(BTN_SELECT, true);
    hold();
    pad.key(BTN_SELECT, false);
    ms(500);
    pad.key(BTN_EAST, true);
    ms(60);
    pad.key(BTN_EAST, false);
    settle();
    check(
        "stay_open: soltar no centro não ativa",
        take_markers(dir),
        &[],
    );
    // Soltar com o esquerdo apontado mantém aberto; `A` ativa o item 0.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    pad.key(BTN_SELECT, false);
    ms(500);
    check(
        "stay_open: soltar com destaque não ativa",
        take_markers(dir),
        &[],
    );
    pad.key(BTN_SOUTH, true);
    ms(60);
    pad.key(BTN_SOUTH, false);
    settle();
    pad.axis(ABS_Y, 0);
    check("stay_open: A ativa o item 0", take_markers(dir), &[0]);
    // O analógico direito ainda ativa direto, mesmo com o gatilho já solto.
    pad.key(BTN_SELECT, true);
    hold();
    pad.key(BTN_SELECT, false);
    ms(300);
    pad.axis(ABS_RX, 26000);
    ms(300);
    check("stay_open: direito ativa o item 1", take_markers(dir), &[1]);
    settle();
    pad.axis(ABS_RX, 0);
    ms(300);
}

/// Alt+Tab radial pelo controle (`PAD_LIVE_SWITCHER=1`, com `switcher = 318` (R3) no config): só manda
/// os eventos; `scripts/test-pad-switcher-kwin.sh` confere no log do daemon o que foi focado.
fn switcher_scenario(pad: &Pad) {
    // R3 (BTN_THUMBR): o Steam não usa este botão para nada global (o Guide abre o Big Picture).
    const GUIDE: u16 = 0x13e;
    let hold = || ms(450);
    // 1. Toque curto no botão do Alt+Tab: nada abre.
    pad.key(GUIDE, true);
    ms(80);
    pad.key(GUIDE, false);
    ms(900);
    // 2. Segurar e soltar sem destaque: cancela.
    pad.key(GUIDE, true);
    hold();
    pad.key(GUIDE, false);
    ms(900);
    // 3. Direito para a direita: escolhe na hora (foca 1).
    pad.key(GUIDE, true);
    hold();
    pad.axis(ABS_RX, 26000);
    ms(500);
    pad.axis(ABS_RX, 0);
    pad.key(GUIDE, false);
    ms(900);
    // 4. Esquerdo para cima destaca; soltar mantém aberto; B cancela.
    pad.key(GUIDE, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    pad.key(GUIDE, false);
    ms(300);
    pad.key(BTN_EAST, true);
    ms(60);
    pad.key(BTN_EAST, false);
    pad.axis(ABS_Y, 0);
    ms(900);
    // 5. Esquerdo para cima destaca; A confirma (foca 2).
    pad.key(GUIDE, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    pad.key(GUIDE, false);
    ms(300);
    pad.key(BTN_SOUTH, true);
    ms(60);
    pad.key(BTN_SOUTH, false);
    pad.axis(ABS_Y, 0);
    ms(900);
}

/// Fechar janelas no Alt+Tab pelo controle (`PAD_LIVE_SWITCHER_CLOSE=1`, duas janelas de teste):
/// X fecha a janela destacada e o seletor segue aberto com a outra; B sai sem escolher; X na
/// última janela esvazia a lista e o seletor fecha sozinho. Só manda os eventos; o roteiro
/// confere o efeito no log do daemon e nos processos das janelas.
fn switcher_close_scenario(pad: &Pad) {
    const GUIDE: u16 = 0x13e;
    let hold = || ms(450);
    let tap = |code: u16| {
        pad.key(code, true);
        ms(60);
        pad.key(code, false);
    };
    for last in [false, true] {
        // Segura o R3, o esquerdo para cima destaca, soltar mantém aberto; X fecha.
        pad.key(GUIDE, true);
        hold();
        pad.axis(ABS_Y, -26000);
        ms(200);
        pad.key(GUIDE, false);
        ms(300);
        tap(BTN_NORTH);
        pad.axis(ABS_Y, 0);
        // A janela fecha e a lista nova chega (até ~0,5 s esperando a janela sumir).
        ms(1500);
        if !last {
            // Sobrou uma janela: o seletor continua aberto; B sai sem escolher.
            tap(BTN_EAST);
            ms(900);
        }
    }
    // Sem janelas, o seletor já fechou: B não faz nada.
    tap(BTN_EAST);
    ms(600);
}

fn report(failures: u32) -> ExitCode {
    if failures == 0 {
        println!("TUDO CERTO");
        ExitCode::SUCCESS
    } else {
        println!("{failures} falha(s)");
        ExitCode::FAILURE
    }
}

fn main() -> ExitCode {
    if std::env::var_os("TOOLBOX_ISOLATED_KWIN").is_none() {
        eprintln!("pad_live só roda no KWin isolado (TOOLBOX_ISOLATED_KWIN=1)");
        return ExitCode::FAILURE;
    }
    let Some(dir) = std::env::var_os("TOOLBOX_PAD_MARKERS").map(PathBuf::from) else {
        eprintln!("faltou TOOLBOX_PAD_MARKERS");
        return ExitCode::FAILURE;
    };
    // Identidade única do controle virtual: o daemon do roteiro só abre um controle com este
    // nome exato (`TOOLBOX_PAD_ONLY_NAME`), então o controle real do usuário nunca é tocado.
    let Some(name) = std::env::var("TOOLBOX_PAD_NAME")
        .ok()
        .filter(|n| n.starts_with(FIXTURE_PREFIX) && n.len() < 80)
    else {
        eprintln!("faltou TOOLBOX_PAD_NAME (nome único do controle virtual)");
        return ExitCode::FAILURE;
    };
    if std::env::var("TOOLBOX_PAD_ONLY_NAME").ok().as_deref() != Some(name.as_str()) {
        eprintln!("TOOLBOX_PAD_ONLY_NAME precisa ser igual a TOOLBOX_PAD_NAME");
        return ExitCode::FAILURE;
    }
    let Some(go) = std::env::var_os("TOOLBOX_PAD_GO").map(PathBuf::from) else {
        eprintln!("faltou TOOLBOX_PAD_GO");
        return ExitCode::FAILURE;
    };
    let Some(daemon_pid) = std::env::var("TOOLBOX_PAD_DAEMON_PID")
        .ok()
        .and_then(|pid| pid.parse().ok())
    else {
        eprintln!("faltou o PID do toolboxd de teste; use scripts/test-pad-kwin.sh");
        return ExitCode::FAILURE;
    };
    if let Err(error) = check_fixture_guard(Some(daemon_pid)) {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    let pad = match Pad::create(&name) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("uinput indisponível: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("controle virtual criado; esperando o roteiro confirmar que só ele foi aberto");
    // Nenhum evento sai antes de o roteiro verificar, no log do daemon, que o único controle
    // aberto é este.
    for _ in 0..300 {
        if go.exists() {
            break;
        }
        ms(50);
    }
    if !go.exists() {
        eprintln!("o roteiro não confirmou a seleção do controle; nenhum evento foi enviado");
        return ExitCode::FAILURE;
    }
    let mut failures = 0u32;
    let mut check = |name: &str, got: Vec<usize>, want: &[usize]| {
        let ok = got == want;
        println!(
            "{} {name}: esperado {want:?}, obtido {got:?}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            failures += 1;
        }
    };
    let settle = || ms(900); // fechar o menu (animação) e liberar o gesto
    let hold = || ms(450); // além do tempo de segurar (250 ms) e do centro na tela (300 ms)

    // 1. Toque curto: nada abre, nada é ativado.
    pad.key(BTN_SELECT, true);
    ms(80);
    pad.key(BTN_SELECT, false);
    settle();
    check("toque curto não faz nada", take_markers(&dir), &[]);

    if std::env::var_os("PAD_LIVE_SWITCHER_CLOSE").is_some() {
        switcher_close_scenario(&pad);
        drop(pad);
        ms(500);
        return report(failures);
    }

    if std::env::var_os("PAD_LIVE_SWITCHER").is_some() {
        switcher_scenario(&pad);
        drop(pad);
        ms(500);
        return report(failures);
    }

    if std::env::var_os("PAD_LIVE_STAY_OPEN").is_some() {
        stay_open_scenario(&pad, &dir, &mut check, settle, hold);
        drop(pad);
        ms(500);
        return report(failures);
    }

    // 2. Analógico esquerdo para cima + soltar: só destaca, o menu fica aberto; `A` ativa o 0.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    pad.key(BTN_SELECT, false);
    ms(400);
    check("soltar com o esquerdo não ativa", take_markers(&dir), &[]);
    pad.key(BTN_SOUTH, true);
    ms(60);
    pad.key(BTN_SOUTH, false);
    settle();
    pad.axis(ABS_Y, 0);
    check(
        "A ativa o destacado do esquerdo (0)",
        take_markers(&dir),
        &[0],
    );

    // 3. Analógico DIREITO para a direita: ativa sozinho, sem soltar o gatilho.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_RX, 26000);
    ms(300);
    check("direito ativa o item 1 na hora", take_markers(&dir), &[1]);
    settle();
    pad.key(BTN_SELECT, false);
    pad.axis(ABS_RX, 0);
    ms(300);
    check("soltar depois não repete", take_markers(&dir), &[]);

    // 4. Analógico no centro ao soltar: cancela.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, 26000);
    ms(150);
    pad.axis(ABS_Y, 0);
    ms(150);
    pad.key(BTN_SELECT, false);
    settle();
    check("centro ao soltar cancela", take_markers(&dir), &[]);

    // 5. A confirma com o gatilho ainda segurado (item 2, para baixo).
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, 26000);
    ms(200);
    pad.key(BTN_SOUTH, true);
    ms(60);
    pad.key(BTN_SOUTH, false);
    settle();
    pad.key(BTN_SELECT, false);
    pad.axis(ABS_Y, 0);
    ms(300);
    check("A confirma o item 2", take_markers(&dir), &[2]);

    // 6. B cancela: apontou o item 0, mas B vence (na raiz, fecha).
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    pad.key(BTN_EAST, true);
    ms(60);
    pad.key(BTN_EAST, false);
    settle();
    pad.key(BTN_SELECT, false);
    pad.axis(ABS_Y, 0);
    ms(300);
    check("B cancela", take_markers(&dir), &[]);

    // 7. D-pad para a esquerda + soltar: só destaca; `A` ativa o item 3.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_HAT0X, -1);
    ms(200);
    pad.key(BTN_SELECT, false);
    ms(400);
    check("soltar com o D-pad não ativa", take_markers(&dir), &[]);
    pad.key(BTN_SOUTH, true);
    ms(60);
    pad.key(BTN_SOUTH, false);
    settle();
    pad.axis(ABS_HAT0X, 0);
    check("A ativa o destacado do D-pad (3)", take_markers(&dir), &[3]);

    // 8. Zona morta: um movimento pequeno não aponta nada (solta = cancela).
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, -4000);
    ms(200);
    pad.key(BTN_SELECT, false);
    settle();
    pad.axis(ABS_Y, 0);
    check("dentro da zona morta cancela", take_markers(&dir), &[]);

    // 9. Atalhos de botão (o menu de teste liga X ao item 0, Y ao 3 e LT ao 2).
    for (name, press, want) in [
        ("atalho X escolhe o item 0", Press::Key(BTN_NORTH), 0),
        ("atalho Y escolhe o item 3", Press::Key(BTN_WEST), 3),
        (
            "atalho LT analógico escolhe o item 2",
            Press::Axis(ABS_Z),
            2,
        ),
    ] {
        pad.key(BTN_SELECT, true);
        hold();
        match press {
            Press::Key(code) => {
                pad.key(code, true);
                ms(60);
                pad.key(code, false);
            }
            Press::Axis(code) => {
                pad.axis(code, 255);
                ms(60);
                pad.axis(code, 0);
            }
        }
        settle();
        pad.key(BTN_SELECT, false);
        ms(300);
        check(name, take_markers(&dir), &[want]);
    }

    // 9b. Depois de tudo, um gesto novo ainda funciona (a máquina não ficou presa).
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_RY, -26000);
    ms(300);
    check(
        "gesto novo: direito para cima ativa o 0",
        take_markers(&dir),
        &[0],
    );
    settle();
    pad.key(BTN_SELECT, false);
    pad.axis(ABS_RY, 0);
    ms(300);

    // 10. Desconectar com o menu aberto cancela e não deixa nada preso.
    pad.key(BTN_SELECT, true);
    hold();
    pad.axis(ABS_Y, -26000);
    ms(200);
    drop(pad);
    ms(1200);
    check(
        "desconectar com o menu aberto cancela",
        take_markers(&dir),
        &[],
    );

    report(failures)
}
