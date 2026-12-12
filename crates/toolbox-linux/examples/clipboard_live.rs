//! Autoteste ao vivo do monitor de clipboard (máx. ~10 s). Imprime só MIME e TAMANHOS.
//!
//! Um segundo cliente (conexão própria) vira dono da seleção com dados sintéticos: texto,
//! um blob "png" falso e um item marcado como segredo. O conteúdo real do clipboard do usuário
//! só é observado, nunca impresso. Uso: `timeout 20 cargo run -p toolbox-linux --example clipboard_live`.

use std::fs::File;
use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

use toolbox_linux::clipboard::ClipboardMonitor;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

struct Fake {
    payloads: Vec<(String, Vec<u8>)>,
}

macro_rules! noop {
    ($t:ty, $d:ty) => {
        impl Dispatch<$t, $d> for Fake {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &$d,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    };
}
noop!(WlRegistry, GlobalListContents);
noop!(WlSeat, ());
noop!(ExtDataControlManagerV1, ());
noop!(ExtDataControlOfferV1, ());

impl Dispatch<ExtDataControlDeviceV1, ()> for Fake {
    fn event(
        _: &mut Self,
        _: &ExtDataControlDeviceV1,
        _: ext_data_control_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    wayland_client::event_created_child!(Fake, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlSourceV1, ()> for Fake {
    fn event(
        state: &mut Self,
        _: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_source_v1::Event::Send { mime_type, fd } = event
            && let Some((_, data)) = state.payloads.iter().find(|(m, _)| *m == mime_type)
        {
            let mut file = File::from(fd);
            let _ = file.write_all(data);
        }
    }
}

fn main() {
    let (tx, rx) = mpsc::channel();
    let _monitor = match ClipboardMonitor::spawn(tx) {
        Ok(m) => m,
        Err(e) => {
            println!("monitor indisponível: {e}");
            std::process::exit(1);
        }
    };
    let sets: Vec<Vec<(&str, Vec<u8>)>> = vec![
        vec![("text/plain;charset=utf-8", b"texto sintetico".to_vec())],
        vec![
            ("image/png", vec![0x89; 5000]),
            ("text/plain", b"x".to_vec()),
        ],
        vec![
            ("text/plain;charset=utf-8", b"segredo sintetico".to_vec()),
            ("x-kde-passwordManagerHint", b"secret".to_vec()),
        ],
    ];
    let conn = Connection::connect_to_env().expect("wayland");
    let (globals, mut queue) = registry_queue_init::<Fake>(&conn).expect("registry");
    let qh = queue.handle();
    let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).expect("manager");
    let seat: WlSeat = globals.bind(&qh, 1..=1, ()).expect("seat");
    let device = manager.get_data_device(&seat, &qh, ());
    let mut fake = Fake { payloads: vec![] };
    for set in sets {
        let source = manager.create_data_source(&qh, ());
        for (mime, _) in &set {
            source.offer((*mime).to_owned());
        }
        fake.payloads = set.into_iter().map(|(m, d)| (m.to_owned(), d)).collect();
        device.set_selection(Some(&source));
        // Atende os `send` do monitor até chegar o evento correspondente.
        let event = loop {
            queue.roundtrip(&mut fake).expect("roundtrip");
            if let Ok(ev) = rx.recv_timeout(Duration::from_millis(300)) {
                break ev;
            }
        };
        println!(
            "mudança: mimes={:?} texto={:?}B imagem={:?} segredo={}",
            event.mimes,
            event.text.as_ref().map(String::len),
            event.image.as_ref().map(|(m, b)| (m.as_str(), b.len())),
            event.secret
        );
        source.destroy();
    }
}
