//! Autoteste ao vivo do ciclo "app seleciona → ToolBox lê → ToolBox esvazia → app seleciona
//! de novo" (máx. ~15 s). Imprime só TAMANHOS e marcadores sintéticos, nunca texto do usuário.
//!
//! O monitor de clipboard é criado como no daemon (uma instância de longa duração). Um "app"
//! falso, um segundo cliente Wayland com conexão própria, toma posse da PRIMARY com um
//! marcador ("A1", "B1"...), como um navegador faz ao marcar texto. A cada rodada: o app põe
//! "A", a leitura (a mesma `read_primary_text` das ferramentas) deve ver "A"; o ToolBox chama
//! `clear_primary`; a leitura deve sair vazia; o app põe "B"; a leitura deve ver "B". Repete
//! três vezes. Não envia teclas nem cola nada (só leitura), e o CLIPBOARD não é tocado. A
//! PRIMARY do usuário é trocada pelos marcadores e esvaziada no fim.
//!
//! Segunda parte, só com `TOOLBOX_TEST_CLIPBOARD=1` (ela troca o CLIPBOARD: rode num KWin
//! isolado, nunca na sessão do usuário): o app copia "N", e depois copia "N" de novo (um
//! Ctrl+C sobre o número que já estava no clipboard). O texto não muda; o contador de trocas
//! do monitor (`selection_changes`) precisa subir, e não pode subir sem cópia.
//!
//! Uso: `timeout 30 cargo run -p toolbox-linux --example primary_cycle_live`. KWin isolado:
//! `dbus-run-session -- kwin_wayland --virtual --socket tbx-teste --no-lockscreen` e
//! `WAYLAND_DISPLAY=tbx-teste TOOLBOX_TEST_CLIPBOARD=1 target/debug/examples/primary_cycle_live`.

use std::fs::File;
use std::io::Write;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use toolbox_linux::clipboard::ClipboardMonitor;
use toolbox_linux::selection::{read_clipboard_text, read_primary_text};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

const MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// Estado do app falso: termina quando a PRIMARY dele é substituída (`cancelled`).
struct App {
    text: String,
    cancelled: bool,
}

impl Dispatch<WlRegistry, GlobalListContents> for App {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for App {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // O app falso não lê seleções: só libera as ofertas que recebe.
        match event {
            ext_data_control_device_v1::Event::Selection { id: Some(o) }
            | ext_data_control_device_v1::Event::PrimarySelection { id: Some(o) } => o.destroy(),
            _ => {}
        }
    }

    event_created_child!(App, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        _: <ExtDataControlOfferV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlSourceV1, ()> for App {
    fn event(
        state: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { fd, .. } => {
                let _ = File::from(fd).write_all(state.text.as_bytes());
            }
            ext_data_control_source_v1::Event::Cancelled => {
                source.destroy();
                state.cancelled = true;
            }
            _ => {}
        }
    }
}

/// O app falso toma posse da PRIMARY com `text` e atende os pedidos até perdê-la. Devolve
/// depois que o compositor processou o `set_primary_selection`.
fn app_selects(text: &str) -> Result<JoinHandle<()>, String> {
    app_offers(text, true)
}

/// Como [`app_selects`], para o CLIPBOARD (`primary` falso): um Ctrl+C no app.
fn app_offers(text: &str, primary: bool) -> Result<JoinHandle<()>, String> {
    let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
    let (globals, mut queue) =
        registry_queue_init::<App>(&connection).map_err(|e| e.to_string())?;
    let qh = queue.handle();
    let manager: ExtDataControlManagerV1 =
        globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| e.to_string())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let source = manager.create_data_source(&qh, ());
    for m in MIMES {
        source.offer(m.into());
    }
    if primary {
        device.set_primary_selection(Some(&source));
    } else {
        device.set_selection(Some(&source));
    }
    let mut app = App {
        text: text.to_owned(),
        cancelled: false,
    };
    queue.roundtrip(&mut app).map_err(|e| e.to_string())?;
    Ok(std::thread::spawn(move || {
        while !app.cancelled {
            if queue.blocking_dispatch(&mut app).is_err() {
                break;
            }
        }
        device.destroy();
        manager.destroy();
        let _ = connection.flush();
    }))
}

/// Lê a PRIMARY e compara com o esperado (`None`: vazia). Só imprime marcadores sintéticos.
fn check(label: &str, want: Option<&str>) -> bool {
    let got = match read_primary_text() {
        Ok(t) => t,
        Err(e) => {
            println!("  {label}: leitura falhou ({:?})", e.kind());
            return false;
        }
    };
    let ok = got.as_deref() == want;
    println!(
        "  {label}: esperado {} bytes, lido {:?} bytes → {}",
        want.map_or(0, str::len),
        got.as_deref().map(str::len),
        if ok { "ok" } else { "ERRADO" }
    );
    ok
}

/// Espera o contador passar de `from` (até `limit`); devolve o valor visto.
fn changes_after(monitor: &ClipboardMonitor, from: u64, limit: Duration) -> u64 {
    let end = Instant::now() + limit;
    loop {
        let now = monitor.selection_changes();
        if now != from || Instant::now() >= end {
            return now;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Recópia do mesmo texto: o texto não muda, o contador sobe; sem cópia, não sobe.
fn clipboard_part(monitor: &ClipboardMonitor, apps: &mut Vec<JoinHandle<()>>) -> bool {
    println!("clipboard (recópia do mesmo texto)");
    let mut ok = true;
    let mut offer = |t: &str| match app_offers(t, false) {
        Ok(h) => apps.push(h),
        Err(e) => {
            eprintln!("app falso falhou: {e}");
            std::process::exit(2);
        }
    };
    let start = monitor.selection_changes();
    offer("N1");
    let c0 = changes_after(monitor, start, Duration::from_secs(1));
    let before = read_clipboard_text().ok().flatten();
    // Nenhuma cópia: o contador fica parado (é o "nada selecionado" da reserva).
    let idle = changes_after(monitor, c0, Duration::from_millis(500));
    println!(
        "  sem cópia: contador {c0} → {idle} → {}",
        if idle == c0 { "ok" } else { "ERRADO" }
    );
    ok &= idle == c0;
    offer("N1");
    let c1 = changes_after(monitor, c0, Duration::from_secs(1));
    let after = read_clipboard_text().ok().flatten();
    let same = before.as_deref() == Some("N1") && after.as_deref() == Some("N1");
    println!(
        "  recópia: antes {:?} bytes, depois {:?} bytes (regra antiga, só texto: {}); contador {c0} → {c1} → {}",
        before.as_deref().map(str::len),
        after.as_deref().map(str::len),
        if same { "\"nada copiado\"" } else { "copiado" },
        if c1 > c0 { "copiado (ok)" } else { "ERRADO" }
    );
    ok && same && c1 > c0
}

fn main() {
    let (tx, _rx) = mpsc::channel();
    let monitor = match ClipboardMonitor::spawn(tx) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("monitor de clipboard indisponível: {e}");
            std::process::exit(2);
        }
    };
    let mut ok = true;
    let mut apps = Vec::new();
    for round in 1..=3 {
        println!("rodada {round}");
        let a = format!("A{round}");
        let b = format!("B{round}");
        match app_selects(&a) {
            Ok(h) => apps.push(h),
            Err(e) => {
                eprintln!("app falso falhou: {e}");
                std::process::exit(2);
            }
        }
        ok &= check("app pôs A", Some(&a));
        if let Err(e) = monitor.clear_primary(Duration::from_secs(2)) {
            println!("  clear_primary falhou: {:?}", e.kind());
            ok = false;
        }
        ok &= check("após clear_primary", None);
        match app_selects(&b) {
            Ok(h) => apps.push(h),
            Err(e) => {
                eprintln!("app falso falhou: {e}");
                std::process::exit(2);
            }
        }
        ok &= check("app pôs B", Some(&b));
        // Mesmo texto de novo depois de esvaziar (o usuário reseleciona o mesmo trecho).
        let _ = monitor.clear_primary(Duration::from_secs(2));
        match app_selects(&b) {
            Ok(h) => apps.push(h),
            Err(e) => {
                eprintln!("app falso falhou: {e}");
                std::process::exit(2);
            }
        }
        ok &= check("app reselecionou B", Some(&b));
    }
    let _ = monitor.clear_primary(Duration::from_secs(2));
    if std::env::var_os("TOOLBOX_TEST_CLIPBOARD").is_some() {
        ok &= clipboard_part(&monitor, &mut apps);
    }
    // Os apps que ainda são donos de uma seleção (o último do CLIPBOARD) nunca recebem
    // `cancelled`: não há o que esperar; as conexões fecham com o processo.
    drop(apps);
    if ok {
        println!("OK: o monitor e o compositor deixam a PRIMARY nova ser lida após o esvaziamento");
    } else {
        println!("FALHOU");
        std::process::exit(1);
    }
}
