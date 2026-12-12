//! Autoteste ao vivo das ferramentas de imagem e PDF pelo caminho real do daemon (máx. ~2 min):
//! leitura do clipboard por `ext_data_control_v1` e o auxiliar isolado via `systemd-run --user`.
//!
//! Um "app" falso (cliente Wayland próprio) copia para o CLIPBOARD o que o Dolphin oferece num
//! Ctrl+C sobre arquivos (`text/uri-list`, `x-special/gnome-copied-files`,
//! `application/x-kde-cutselection`, `text/plain` com o caminho) ou o que o Spectacle oferece
//! depois do Meta+Shift+S (`image/png`). Cada operação do menu roda por
//! `file_tools::spawn`, como no daemon; o resultado é conferido decodificando de volta. Os
//! arquivos de teste são gerados aqui, numa pasta temporária apagada no fim. Imprime só
//! marcadores, tamanhos e dimensões.
//!
//! TROCA O CLIPBOARD: rode só num KWin isolado, nunca na sessão do usuário. O exemplo se
//! recusa a rodar sem `TOOLBOX_TEST_CLIPBOARD=1`.
//!
//! ```text
//! dbus-run-session -- kwin_wayland --virtual --socket tbx-teste --no-lockscreen &
//! cargo build -p toolbox-linux --example files_live
//! WAYLAND_DISPLAY=tbx-teste TOOLBOX_TEST_CLIPBOARD=1 \
//!   systemd-run --user --scope -q -p MemoryMax=2G -p MemorySwapMax=0 \
//!   timeout 180 target/debug/examples/files_live
//! ```

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use image::{DynamicImage, ImageDecoder};
use lopdf::{Document, Object, dictionary};
use toolbox_core::Action;
use toolbox_core::files::{ImageFormat, ImageOp, PdfOp};
use toolbox_linux::capture::CaptureTools;
use toolbox_linux::clipboard::{FileSource, SelectionContent, read_file_source};
use toolbox_linux::file_tools::{self, FileOutcome};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1::{self, ExtDataControlDeviceV1},
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1,
    ext_data_control_source_v1::{self, ExtDataControlSourceV1},
};

// ------------------------------------------------------------------------------ app falso

/// O app falso: oferece cada MIME com os seus bytes até a cópia ser substituída.
struct App {
    offers: Vec<(String, Vec<u8>)>,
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
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                if let Some((_, data)) = state.offers.iter().find(|(m, _)| *m == mime_type) {
                    let _ = File::from(fd).write_all(data);
                }
            }
            ext_data_control_source_v1::Event::Cancelled => {
                source.destroy();
                state.cancelled = true;
            }
            _ => {}
        }
    }
}

/// Copia `offers` para o CLIPBOARD; devolve depois que o compositor processou a cópia.
fn app_copies(offers: Vec<(String, Vec<u8>)>) -> JoinHandle<()> {
    let connection = Connection::connect_to_env().expect("compositor de teste");
    let (globals, mut queue) = registry_queue_init::<App>(&connection).expect("registro");
    let qh = queue.handle();
    let manager: ExtDataControlManagerV1 = globals.bind(&qh, 1..=1, ()).expect("data-control");
    let seat: WlSeat = globals.bind(&qh, 1..=1, ()).expect("seat");
    let device = manager.get_data_device(&seat, &qh, ());
    let source = manager.create_data_source(&qh, ());
    for (mime, _) in &offers {
        source.offer(mime.clone());
    }
    device.set_selection(Some(&source));
    let mut app = App {
        offers,
        cancelled: false,
    };
    queue.roundtrip(&mut app).expect("roundtrip");
    std::thread::spawn(move || {
        while !app.cancelled {
            if queue.blocking_dispatch(&mut app).is_err() {
                break;
            }
        }
        device.destroy();
        manager.destroy();
        let _ = connection.flush();
    })
}

/// O que o Dolphin oferece num Ctrl+C sobre `paths` (uri-list com `\r\n`).
fn dolphin_offers(paths: &[&Path]) -> Vec<(String, Vec<u8>)> {
    let uris: Vec<String> = paths
        .iter()
        .map(|p| format!("file://{}", p.display()))
        .collect();
    let plain = paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    vec![
        (
            "text/uri-list".into(),
            format!("{}\r\n", uris.join("\r\n")).into_bytes(),
        ),
        (
            "application/x-kde4-urilist".into(),
            format!("{}\r\n", uris.join("\r\n")).into_bytes(),
        ),
        (
            "x-special/gnome-copied-files".into(),
            format!("copy\n{}", uris.join("\n")).into_bytes(),
        ),
        ("application/x-kde-cutselection".into(), b"0".to_vec()),
        (
            "text/plain;charset=utf-8".into(),
            plain.clone().into_bytes(),
        ),
        ("text/plain".into(), plain.into_bytes()),
    ]
}

/// O que o Spectacle oferece depois do Meta+Shift+S.
fn spectacle_offers(png: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![
        ("image/png".into(), png.to_vec()),
        // O Qt anuncia também o alias interno; `x-kde-onlyReplaceEmpty` NÃO entra (o KWin só
        // deixaria a cópia valer com o clipboard vazio).
        ("application/x-qt-image".into(), png.to_vec()),
    ]
}

// ------------------------------------------------------------------------------ fixtures

fn png_fixture(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([
            (x * 2) as u8,
            (y * 3) as u8,
            120,
            if x < w / 2 { 255 } else { 128 },
        ])
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("png");
    out
}

/// JPEG com segmento APP1 EXIF que aponta para um GPS IFD.
fn jpeg_with_gps(w: u32, h: u32) -> Vec<u8> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&DynamicImage::new_rgb8(w, h))
        .expect("jpeg");
    let exif: &[u8] = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0\x01\0\0\0\x01\0\x04\0\0\0\x02\x03\0\0\0\0\0\0";
    let mut segment = vec![0xff, 0xe1];
    segment.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(exif);
    jpeg.splice(2..2, segment);
    jpeg
}

fn has_exif(jpeg: &[u8]) -> bool {
    image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(jpeg))
        .ok()
        .and_then(|mut d| d.exif_metadata().ok().flatten())
        .is_some()
}

fn pdf_fixture(path: &Path, pages: usize) {
    let mut doc = Document::with_version("1.5");
    let parent = doc.new_object_id();
    let kids: Vec<Object> = (0..pages)
        .map(|_| {
            doc.add_object(dictionary! { "Type" => "Page", "Parent" => parent })
                .into()
        })
        .collect();
    doc.objects.insert(
        parent,
        dictionary! { "Type" => "Pages", "Count" => pages as i64, "Kids" => kids,
        "MediaBox" => vec![0.into(), 0.into(), 400.into(), 800.into()],
        "Resources" => dictionary! {} }
        .into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    doc.trailer.set("Root", root);
    doc.save(path).expect("pdf");
}

// ------------------------------------------------------------------------------ execução

fn listing(dir: &Path) -> BTreeSet<PathBuf> {
    std::fs::read_dir(dir)
        .expect("pasta")
        .map(|e| e.expect("entrada").path())
        .collect()
}

/// Roda a ação como o daemon (`file_tools::spawn`) e espera o resultado.
fn run(action: Action) -> Result<FileOutcome, String> {
    let (tx, rx) = mpsc::channel();
    file_tools::spawn(action, move |r| {
        let _ = tx.send(r);
    })
    .map_err(|e| format!("spawn: {e}"))?;
    rx.recv_timeout(Duration::from_secs(90))
        .map_err(|_| "sem resposta em 90 s".to_owned())?
}

fn image(
    op: ImageOp,
    format: Option<ImageFormat>,
    quality: Option<u8>,
    percent: Option<u16>,
) -> Action {
    Action::ImageTool {
        op,
        format,
        quality,
        max_width: None,
        percent,
    }
}

struct Row {
    case: String,
    ok: bool,
    detail: String,
}

/// Uma operação sobre arquivos copiados no "Dolphin": confere os arquivos novos.
fn file_case(
    rows: &mut Vec<Row>,
    apps: &mut Vec<JoinHandle<()>>,
    dir: &Path,
    case: &str,
    inputs: &[&Path],
    action: Action,
    check: impl Fn(&[PathBuf]) -> Result<String, String>,
) {
    let originals: Vec<Vec<u8>> = inputs
        .iter()
        .map(|p| std::fs::read(p).expect("original"))
        .collect();
    apps.push(app_copies(dolphin_offers(inputs)));
    let before = listing(dir);
    let result = run(action);
    let created: Vec<PathBuf> = listing(dir).difference(&before).cloned().collect();
    let preserved = inputs
        .iter()
        .zip(&originals)
        .all(|(p, o)| std::fs::read(p).ok().as_ref() == Some(o));
    let (ok, detail) = match result {
        Ok(FileOutcome::Files(report)) => match check(&created) {
            Ok(d) if preserved => (true, format!("{d}; pílula: \"{}\"", report.pill_text())),
            Ok(_) => (false, "original alterado".into()),
            Err(e) => (false, e),
        },
        Ok(other) => (false, format!("resultado inesperado {other:?}")),
        Err(e) => (false, format!("erro: {e}")),
    };
    rows.push(Row {
        case: case.into(),
        ok,
        detail,
    });
}

fn decoded(path: &Path, want: image::ImageFormat) -> Result<(u32, u32), String> {
    let bytes = std::fs::read(path).map_err(|_| "saída ilegível".to_owned())?;
    let got = image::guess_format(&bytes).map_err(|_| "formato desconhecido".to_owned())?;
    if got != want {
        return Err(format!("formato {got:?}, esperado {want:?}"));
    }
    let img = image::load_from_memory(&bytes).map_err(|_| "não decodifica".to_owned())?;
    Ok((img.width(), img.height()))
}

fn one_image(
    created: &[PathBuf],
    ext: &str,
    want: image::ImageFormat,
) -> Result<(String, (u32, u32)), String> {
    let [path] = created else {
        return Err(format!("{} arquivos criados, esperado 1", created.len()));
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if path.extension().and_then(|e| e.to_str()) != Some(ext) {
        return Err(format!("extensão errada em {name}"));
    }
    let dims = decoded(path, want)?;
    Ok((name, dims))
}

fn pages(path: &Path) -> Result<Vec<i64>, String> {
    let doc = Document::load(path).map_err(|_| "PDF não abre".to_owned())?;
    let mut rotations = Vec::new();
    for id in doc.get_pages().into_values() {
        let dict = doc.get_dictionary(id).map_err(|_| "página".to_owned())?;
        rotations.push(dict.get(b"Rotate").and_then(Object::as_i64).unwrap_or(0));
    }
    Ok(rotations)
}

/// Uma operação sobre a imagem copiada pelo "Spectacle": o resultado vai ao CLIPBOARD (pelo
/// mesmo `CaptureTools::offer` do daemon) e é relido dali, como outro app colaria.
fn clip_case(
    rows: &mut Vec<Row>,
    apps: &mut Vec<JoinHandle<()>>,
    clipboard: &CaptureTools,
    case: &str,
    png: &[u8],
    action: Action,
    want: (&str, image::ImageFormat, (u32, u32)),
) {
    apps.push(app_copies(spectacle_offers(png)));
    let (ok, detail) = match run(action) {
        Ok(FileOutcome::ClipImage { mime, data, notice }) => {
            let offered = clipboard.offer(SelectionContent::image(mime, data.into()));
            match (offered, read_file_source()) {
                (Ok(()), Ok(FileSource::Image { mime, data })) => {
                    let format = image::guess_format(&data).ok();
                    let dims = image::load_from_memory(&data)
                        .ok()
                        .map(|i| (i.width(), i.height()));
                    let ok = mime == want.0 && format == Some(want.1) && dims == Some(want.2);
                    (
                        ok,
                        format!(
                            "clipboard {mime}, {} bytes, {:?} → {}; pílula: \"{notice}\"",
                            data.len(),
                            dims,
                            if ok { "ok" } else { "ERRADO" }
                        ),
                    )
                }
                (offered, read) => (false, format!("oferta {offered:?}, releitura {read:?}")),
            }
        }
        Ok(other) => (false, format!("resultado inesperado {other:?}")),
        Err(e) => (false, format!("erro: {e}")),
    };
    rows.push(Row {
        case: case.into(),
        ok,
        detail,
    });
}

/// Um caso que precisa falhar com a frase `want`.
fn error_case(rows: &mut Vec<Row>, case: &str, action: Action, want: &str) {
    let (ok, detail) = match run(action) {
        Err(e) => (e.contains(want), format!("erro: \"{e}\"")),
        Ok(o) => (false, format!("não falhou: {o:?}")),
    };
    rows.push(Row {
        case: case.into(),
        ok,
        detail,
    });
}

fn main() -> std::process::ExitCode {
    // O próprio exemplo é o auxiliar que o `systemd-run` inicia (como o daemon faz).
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == file_tools::WORKER_MODE)
    {
        return file_tools::child_entry();
    }
    if std::env::var_os("TOOLBOX_TEST_CLIPBOARD").is_none() {
        eprintln!(
            "recusado: troca o CLIPBOARD; rode num KWin isolado com TOOLBOX_TEST_CLIPBOARD=1"
        );
        return std::process::ExitCode::from(2);
    }
    let temp = tempfile::Builder::new()
        .prefix("toolbox-files-live-")
        .tempdir()
        .expect("pasta temporária");
    let dir = temp.path();
    let png = dir.join("foto.png");
    let png_bytes = png_fixture(120, 80);
    std::fs::write(&png, &png_bytes).expect("png");
    let jpg = dir.join("gps.jpg");
    let jpg_bytes = jpeg_with_gps(64, 48);
    assert!(has_exif(&jpg_bytes), "fixture sem EXIF");
    std::fs::write(&jpg, &jpg_bytes).expect("jpg");
    let pdf_a = dir.join("contrato.pdf");
    let pdf_b = dir.join("anexo.pdf");
    pdf_fixture(&pdf_a, 2);
    pdf_fixture(&pdf_b, 3);

    let mut rows = Vec::new();
    let mut apps = Vec::new();
    use image::ImageFormat as Codec;

    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: convert png→jpeg",
        &[&png],
        image(ImageOp::Convert, Some(ImageFormat::Jpeg), None, None),
        |c| {
            let (n, d) = one_image(c, "jpg", Codec::Jpeg)?;
            (d == (120, 80))
                .then(|| format!("{n} {d:?}"))
                .ok_or_else(|| format!("{d:?}"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: convert png→webp",
        &[&png],
        image(ImageOp::Convert, Some(ImageFormat::Webp), None, None),
        |c| {
            let (n, d) = one_image(c, "webp", Codec::WebP)?;
            (d == (120, 80))
                .then(|| format!("{n} {d:?}"))
                .ok_or_else(|| format!("{d:?}"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: convert jpeg→png",
        &[&jpg],
        image(ImageOp::Convert, Some(ImageFormat::Png), None, None),
        |c| {
            let (n, d) = one_image(c, "png", Codec::Png)?;
            (d == (64, 48))
                .then(|| format!("{n} {d:?}"))
                .ok_or_else(|| format!("{d:?}"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: compress q80",
        &[&png],
        image(ImageOp::Compress, None, Some(80), None),
        |c| {
            let (n, d) = one_image(c, "jpg", Codec::Jpeg)?;
            (d == (120, 80))
                .then(|| format!("{n} {d:?}"))
                .ok_or_else(|| format!("{d:?}"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: resize 50%",
        &[&png],
        image(ImageOp::Resize, None, None, Some(50)),
        |c| {
            let (n, d) = one_image(c, "png", Codec::Png)?;
            (d == (60, 40))
                .then(|| format!("{n} {d:?}"))
                .ok_or_else(|| format!("{d:?}"))
        },
    );
    let jpg_check = jpg.clone();
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: strip_metadata (EXIF/GPS)",
        &[&jpg],
        image(ImageOp::StripMetadata, None, None, None),
        move |c| {
            let (n, d) = one_image(c, "jpg", Codec::Jpeg)?;
            let out = std::fs::read(&c[0]).map_err(|_| "saída".to_owned())?;
            let original_kept =
                has_exif(&std::fs::read(&jpg_check).map_err(|_| "original".to_owned())?);
            if has_exif(&out) || !original_kept {
                return Err("EXIF continua na saída (ou sumiu do original)".into());
            }
            Ok(format!("{n} {d:?}, EXIF: original sim, saída não"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: pdf merge (2+3 págs.)",
        &[&pdf_a, &pdf_b],
        Action::PdfTool { op: PdfOp::Merge },
        |c| {
            let [p] = c else {
                return Err(format!("{} arquivos", c.len()));
            };
            let n = pages(p)?.len();
            (n == 5)
                .then(|| {
                    format!(
                        "{} com {n} páginas",
                        p.file_name().unwrap_or_default().to_string_lossy()
                    )
                })
                .ok_or_else(|| format!("{n} páginas"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: pdf split (3 págs.)",
        &[&pdf_b],
        Action::PdfTool { op: PdfOp::Split },
        |c| {
            let counts = c
                .iter()
                .map(|p| pages(p).map(|r| r.len()))
                .collect::<Result<Vec<_>, _>>()?;
            (counts == [1, 1, 1])
                .then(|| "3 PDFs de 1 página".to_owned())
                .ok_or_else(|| format!("{counts:?}"))
        },
    );
    file_case(
        &mut rows,
        &mut apps,
        dir,
        "arquivo: pdf rotate",
        &[&pdf_a],
        Action::PdfTool { op: PdfOp::Rotate },
        |c| {
            let [p] = c else {
                return Err(format!("{} arquivos", c.len()));
            };
            let r = pages(p)?;
            (r == [90, 90])
                .then(|| format!("2 páginas com Rotate {r:?}"))
                .ok_or_else(|| format!("{r:?}"))
        },
    );

    let clipboard = CaptureTools::default();
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle): convert → jpeg",
        &png_bytes,
        image(ImageOp::Convert, Some(ImageFormat::Jpeg), None, None),
        ("image/jpeg", Codec::Jpeg, (120, 80)),
    );
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle): convert → webp",
        &png_bytes,
        image(ImageOp::Convert, Some(ImageFormat::Webp), None, None),
        ("image/webp", Codec::WebP, (120, 80)),
    );
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle): compress q80",
        &png_bytes,
        image(ImageOp::Compress, None, Some(80), None),
        ("image/jpeg", Codec::Jpeg, (120, 80)),
    );
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle): resize 50%",
        &png_bytes,
        image(ImageOp::Resize, None, None, Some(50)),
        ("image/png", Codec::Png, (60, 40)),
    );
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle): strip_metadata",
        &png_bytes,
        image(ImageOp::StripMetadata, None, None, None),
        ("image/png", Codec::Png, (120, 80)),
    );
    // Captura de tela inteira 4K: o pedido e a resposta passam de vários buffers de pipe.
    let screen = png_fixture(3840, 2160);
    println!("captura 4K de teste: {} bytes", screen.len());
    clip_case(
        &mut rows,
        &mut apps,
        &clipboard,
        "clipboard (Spectacle 4K): convert → jpeg",
        &screen,
        image(ImageOp::Convert, Some(ImageFormat::Jpeg), None, None),
        ("image/jpeg", Codec::Jpeg, (3840, 2160)),
    );

    apps.push(app_copies(spectacle_offers(&png_bytes)));
    error_case(
        &mut rows,
        "clipboard com imagem: pdf merge",
        Action::PdfTool { op: PdfOp::Merge },
        "copie os PDFs no Dolphin",
    );
    apps.push(app_copies(vec![(
        "text/plain;charset=utf-8".into(),
        b"so texto".to_vec(),
    )]));
    error_case(
        &mut rows,
        "clipboard só com texto: convert",
        image(ImageOp::Convert, Some(ImageFormat::Jpeg), None, None),
        "o clipboard não tem nenhuma",
    );
    error_case(
        &mut rows,
        "clipboard só com texto: pdf rotate",
        Action::PdfTool { op: PdfOp::Rotate },
        "copie os PDFs no Dolphin",
    );

    // Os apps que ainda têm uma cópia não recebem `cancelled`: as conexões fecham com o processo.
    drop(apps);
    let failed = rows.iter().filter(|r| !r.ok).count();
    println!("| operação | resultado | detalhe |\n|---|---|---|");
    for r in &rows {
        println!(
            "| {} | {} | {} |",
            r.case,
            if r.ok { "OK" } else { "FALHOU" },
            r.detail
        );
    }
    println!("{} casos, {failed} falha(s)", rows.len());
    if failed == 0 {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}
