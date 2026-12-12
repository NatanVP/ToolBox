//! Captura por janela no KWin. A página possui os streams do Wayland; o cliente PipeWire e a
//! redução dos quadros rodam numa thread de trabalho própria, que só existe enquanto a página
//! está aberta. A thread do overlay não mexe em pixels de captura: recebe o quadro já reduzido
//! (só o mais novo de cada janela) e um byte no fd de acordar que ela já espera no `poll`.

use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    io::{self, Cursor, Read, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::net::UnixStream,
    },
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use pipewire as pw;
use pw::{
    spa::{
        self,
        param::{ParamType, format::*, video::*},
        pod::{Pod, Value, serialize::PodSerializer},
        support::system::IoFlags,
        utils::{Direction, Fraction, Rectangle, SpaTypes},
    },
    stream::{StreamFlags, StreamListener, StreamRc, StreamState},
};
use tiny_skia::Pixmap;
use wayland_client::{Dispatch, QueueHandle};
use wayland_protocols_plasma::screencast::v1::client::{
    zkde_screencast_stream_unstable_v1::ZkdeScreencastStreamUnstableV1 as WaylandStream,
    zkde_screencast_unstable_v1::{Pointer, ZkdeScreencastUnstableV1},
};

const BASE_CAPTURE_TIMEOUT: Duration = Duration::from_millis(900);
const EXTRA_TIMEOUT_PER_WINDOW_MS: u64 = 75;
const MAX_SOURCE_DIM: usize = 16384;

/// Orçamento máximo de memória RGBA (24 MiB) somando todas as miniaturas de uma página aberta.
/// Cobre resolução 1:1 (cartão focado × escala) em 1080p e 1440p para 1..=20 janelas e impede
/// picos excessivos em 4K/HiDPI (ex.: 20 cartões em 4K@2× caem de >120 MiB para <= 24 MiB).
pub(crate) const MAX_PAGE_THUMBNAIL_BYTES: usize = 24 * 1024 * 1024;

/// Prazo máximo por lote de captura: 900 ms até 8 janelas e escala suavemente até 1800 ms em 20.
/// No caminho feliz cada stream fecha assim que entrega o primeiro quadro, sem esperar o prazo.
pub(crate) fn capture_timeout(count: usize) -> Duration {
    let extra = count.saturating_sub(8) as u64 * EXTRA_TIMEOUT_PER_WINDOW_MS;
    BASE_CAPTURE_TIMEOUT + Duration::from_millis(extra)
}

/// Tamanho máximo da miniatura em pixels físicos: cartão em foco × escala, respeitando o
/// orçamento total de [`MAX_PAGE_THUMBNAIL_BYTES`] para os `count` cartões da página.
pub(crate) fn target_size(card_size: (f32, f32), scale: f32, count: usize) -> (usize, usize) {
    let scale = if scale.is_finite() {
        scale.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let card_w = if card_size.0.is_finite() {
        card_size.0.clamp(1.0, MAX_SOURCE_DIM as f32)
    } else {
        330.0
    };
    let card_h = if card_size.1.is_finite() {
        card_size.1.clamp(1.0, MAX_SOURCE_DIM as f32)
    } else {
        206.0
    };
    let raw_w = ((card_w * scale).ceil() as usize).clamp(1, MAX_SOURCE_DIM);
    let raw_h = ((card_h * scale).ceil() as usize).clamp(1, MAX_SOURCE_DIM);
    let n = count.max(1);
    let max_pixels_per_card = (MAX_PAGE_THUMBNAIL_BYTES / 4) / n;
    let raw_pixels = raw_w.saturating_mul(raw_h);
    if raw_pixels <= max_pixels_per_card {
        return (raw_w, raw_h);
    }
    let factor = (max_pixels_per_card as f64 / raw_pixels as f64).sqrt();
    let mut w = ((raw_w as f64 * factor).floor() as usize).max(1);
    let mut h = ((raw_h as f64 * factor).floor() as usize).max(1);
    while w.saturating_mul(h).saturating_mul(4).saturating_mul(n) > MAX_PAGE_THUMBNAIL_BYTES {
        if w >= h && w > 1 {
            w -= 1;
        } else if h > 1 {
            h -= 1;
        } else {
            break;
        }
    }
    (w, h)
}

/// Resolve ID de nó PipeWire em `object.serial` ignorando nós pré-existentes (como os da página
/// anterior ainda sendo desmontados pelo KWin) até o `core.done` do `sync` inicial.
#[derive(Debug, Default)]
struct NodeSerials {
    synced: bool,
    entries: HashMap<u32, Option<u64>>,
}

impl NodeSerials {
    fn on_global(&mut self, id: u32, serial: u64) {
        if !self.synced {
            return;
        }
        self.entries.entry(id).or_insert(Some(serial));
    }

    fn on_remove(&mut self, id: u32) {
        if !self.synced {
            return;
        }
        // Não reaproveite um ID criado e removido durante esta página.
        if let Some(serial) = self.entries.get_mut(&id) {
            *serial = None;
        }
    }

    fn mark_synced(&mut self) {
        self.synced = true;
    }

    fn is_synced(&self) -> bool {
        self.synced
    }

    fn resolve(&self, id: u32) -> Option<Option<u64>> {
        self.entries.get(&id).copied()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum PixelOrder {
    Bgr,
    Rgb,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FrameLayout {
    pub width: usize,
    pub height: usize,
    pub offset: usize,
    pub stride: usize,
    pub size: usize,
    pub order: PixelOrder,
}

pub(crate) fn reduce_frame(
    bytes: &[u8],
    f: FrameLayout,
    max_size: (usize, usize),
) -> Option<Pixmap> {
    if f.width == 0
        || f.height == 0
        || f.width > MAX_SOURCE_DIM
        || f.height > MAX_SOURCE_DIM
        || max_size.0 == 0
        || max_size.1 == 0
    {
        return None;
    }
    let row = f.width.checked_mul(4)?;
    let used = f
        .height
        .checked_sub(1)?
        .checked_mul(f.stride)?
        .checked_add(row)?;
    if row == 0 || f.stride < row || used > f.size {
        return None;
    }
    let source = bytes.get(f.offset..f.offset.checked_add(used)?)?;
    let scale = (max_size.0 as f64 / f.width as f64)
        .min(max_size.1 as f64 / f.height as f64)
        .min(1.0);
    let width = (f.width as f64 * scale).round().max(1.0) as usize;
    let height = (f.height as f64 * scale).round().max(1.0) as usize;
    let mut pixmap = Pixmap::new(width as u32, height as u32)?;
    let (r_off, b_off) = match f.order {
        PixelOrder::Bgr => (2usize, 0usize),
        PixelOrder::Rgb => (0usize, 2usize),
    };
    if width == f.width && height == f.height {
        for (y, target) in pixmap.data_mut().chunks_exact_mut(width * 4).enumerate() {
            let line = y * f.stride;
            let src_row = &source[line..line + row];
            for (out, src) in target
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0)
            {
                *out = [src[r_off], src[1], src[b_off], 255];
            }
        }
        return Some(pixmap);
    }
    // Média por área (box filter): evita serrilhado em texto de janelas ao reduzir.
    for (y, target) in pixmap.data_mut().chunks_exact_mut(width * 4).enumerate() {
        let y0 = y * f.height / height;
        let y1 = ((y + 1) * f.height / height).max(y0 + 1).min(f.height);
        for (x, out) in target.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x0 = x * f.width / width;
            let x1 = ((x + 1) * f.width / width).max(x0 + 1).min(f.width);
            let mut sum_r = 0u64;
            let mut sum_g = 0u64;
            let mut sum_b = 0u64;
            let x_byte0 = x0 * 4;
            let x_byte1 = x1 * 4;
            for sy in y0..y1 {
                let line = sy * f.stride;
                let span = &source[line + x_byte0..line + x_byte1];
                for px in span.as_chunks::<4>().0 {
                    sum_r += u64::from(px[r_off]);
                    sum_g += u64::from(px[1]);
                    sum_b += u64::from(px[b_off]);
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            let half = count / 2;
            *out = [
                ((sum_r + half) / count) as u8,
                ((sum_g + half) / count) as u8,
                ((sum_b + half) / count) as u8,
                255,
            ];
        }
    }
    Some(pixmap)
}

/// Quadros prontos, no máximo um por janela: um quadro novo substitui o anterior ainda não
/// retirado, então a memória e o trabalho do overlay não crescem com o ritmo da captura.
/// `None` marca a janela cuja captura falhou.
#[derive(Default)]
struct LatestFrames(HashMap<usize, Option<Pixmap>>);

impl LatestFrames {
    fn put(&mut self, index: usize, frame: Option<Pixmap>) {
        self.0.insert(index, frame);
    }

    fn take_all(&mut self) -> Vec<(usize, Option<Pixmap>)> {
        self.0.drain().collect()
    }
}

/// Ponto de encontro entre a thread de trabalho e a do overlay: quadros prontos, pedidos e
/// os dois sentidos do par de sockets que acorda quem está dormindo.
struct Shared {
    latest: Mutex<LatestFrames>,
    /// Pedidos do overlay à thread de trabalho.
    commands: Mutex<VecDeque<Command>>,
    /// O registro do PipeWire já foi sincronizado: a página já pode abrir os streams.
    synced: AtomicBool,
    /// A thread de trabalho terminou sem que o overlay pedisse: a captura não volta.
    failed: AtomicBool,
    /// A página foi encerrada: a thread de trabalho para de reduzir e de publicar.
    cancelled: AtomicBool,
    /// Ponta do overlay (não bloqueante): o `poll` dele espera aqui; escrever acorda a thread.
    overlay_end: UnixStream,
    /// Ponta da thread de trabalho (não bloqueante): o laço do PipeWire espera aqui.
    worker_end: UnixStream,
}

impl Shared {
    /// Cria o ponto de encontro. Falha (sem pânico) se o processo estiver sem descritores.
    fn new() -> io::Result<Arc<Self>> {
        let (overlay_end, worker_end) = UnixStream::pair()?;
        overlay_end.set_nonblocking(true)?;
        worker_end.set_nonblocking(true)?;
        Ok(Arc::new(Self {
            latest: Mutex::new(LatestFrames::default()),
            commands: Mutex::new(VecDeque::new()),
            synced: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            overlay_end,
            worker_end,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, LatestFrames> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Acorda o overlay. Cheio (WouldBlock) significa que já há um aviso pendente; basta um.
    fn wake(&self) {
        let _ = (&self.worker_end).write(&[1]);
    }

    /// Guarda o quadro (ou a falha) da janela e acorda o overlay. Página encerrada: descarta.
    fn publish(&self, index: usize, frame: Option<Pixmap>) {
        if self.cancelled() {
            return;
        }
        self.lock().put(index, frame);
        self.wake();
    }

    fn take_all(&self) -> Vec<(usize, Option<Pixmap>)> {
        self.lock().take_all()
    }

    /// Enfileira um pedido e acorda a thread de trabalho.
    fn send(&self, command: Command) {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(command);
        let _ = (&self.overlay_end).write(&[1]);
    }

    fn take_commands(&self) -> VecDeque<Command> {
        std::mem::take(&mut *self.commands.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Marca a falha terminal e acorda o overlay para ele largar a captura.
    fn fail(&self) {
        self.failed.store(true, Ordering::Release);
        self.wake();
    }

    /// Encerra a página: a thread de trabalho para antes do próximo quadro ou `pump`.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = (&self.overlay_end).write(&[1]);
    }
}

struct FrameReader {
    shared: Arc<Shared>,
    index: usize,
    format: VideoInfoRaw,
    max_size: (usize, usize),
    done: bool,
}

impl FrameReader {
    fn process(&mut self, stream: &pw::stream::Stream) {
        let Some(mut buffer) = stream.dequeue_buffer() else {
            return;
        };
        // Página encerrada: nem começa a reduzir (o `publish` também descarta).
        if self.done || self.shared.cancelled() {
            return;
        }
        let Some(data) = buffer.datas_mut().first_mut() else {
            return;
        };
        if !data.chunk().flags().is_empty() {
            return;
        }
        let order = match self.format.format() {
            VideoFormat::BGRx | VideoFormat::BGRA => PixelOrder::Bgr,
            VideoFormat::RGBx | VideoFormat::RGBA => PixelOrder::Rgb,
            _ => return,
        };
        let chunk = data.chunk();
        let Ok(stride) = usize::try_from(chunk.stride()) else {
            return;
        };
        let layout = FrameLayout {
            width: self.format.size().width as usize,
            height: self.format.size().height as usize,
            offset: chunk.offset() as usize,
            stride,
            size: chunk.size() as usize,
            order,
        };
        // Roda na thread de trabalho: a redução nunca passa pela thread do overlay.
        if let Some(image) = data
            .data()
            .and_then(|bytes| reduce_frame(bytes, layout, self.max_size))
        {
            self.done = true;
            self.shared.publish(self.index, Some(image));
        }
    }
}

struct Reader {
    // O listener sai primeiro, antes do objeto cujos eventos aceita.
    _listener: StreamListener<FrameReader>,
    _stream: StreamRc,
}

impl Reader {
    fn new(
        core: &pw::core::CoreRc,
        serial: u64,
        max_size: (usize, usize),
        index: usize,
        shared: Arc<Shared>,
    ) -> Option<Self> {
        let properties = pw::properties::properties! {
            "media.type" => "Video",
            "media.category" => "Capture",
            "target.object" => serial.to_string(),
            "node.dont-fallback" => "true",
            "node.dont-reconnect" => "true",
            "node.dont-move" => "true",
        };
        let stream = StreamRc::new(core.clone(), "toolbox-window-thumbnail", properties).ok()?;
        let data = FrameReader {
            shared,
            index,
            format: VideoInfoRaw::default(),
            max_size,
            done: false,
        };
        let listener = stream
            .add_local_listener_with_user_data(data)
            .state_changed(|_, reader, _, state| {
                if matches!(state, StreamState::Error(_) | StreamState::Unconnected) && !reader.done
                {
                    reader.done = true;
                    reader.shared.publish(reader.index, None);
                }
            })
            .param_changed(|_, reader, id, param| {
                if id == ParamType::Format.as_raw()
                    && let Some(param) = param
                {
                    reader.format = VideoInfoRaw::default();
                    let _ = reader.format.parse(param);
                }
            })
            .process(|stream, reader| reader.process(stream))
            .register()
            .ok()?;
        let formats = video_formats(max_size)?;
        stream
            .connect(
                Direction::Input,
                None,
                StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
                &mut [Pod::from_bytes(&formats)?],
            )
            .ok()?;
        Some(Self {
            _listener: listener,
            _stream: stream,
        })
    }
}

fn video_formats(preferred: (usize, usize)) -> Option<Vec<u8>> {
    let pref_w = preferred.0.clamp(1, MAX_SOURCE_DIM) as u32;
    let pref_h = preferred.1.clamp(1, MAX_SOURCE_DIM) as u32;
    // Sem modificadores de DMA-BUF: o compositor negocia memória mapeável pela CPU.
    let format = spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle {
                width: pref_w,
                height: pref_h
            },
            Rectangle {
                width: 1,
                height: 1
            },
            Rectangle {
                width: 16384,
                height: 16384
            }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 30, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    );
    Some(
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(format))
            .ok()?
            .0
            .into_inner(),
    )
}

struct PipeWire {
    // Listeners saem antes do registro, core e loop cujos eventos aceitam.
    _core_listener: pw::core::Listener,
    _listener: pw::registry::Listener,
    _registry: pw::registry::RegistryRc,
    core: pw::core::CoreRc,
    main_loop: pw::main_loop::MainLoopRc,
    serials: Rc<RefCell<NodeSerials>>,
}

impl PipeWire {
    fn connect() -> Option<Self> {
        pw::init();
        let main_loop = pw::main_loop::MainLoopRc::new(None).ok()?;
        let context = pw::context::ContextRc::new(&main_loop, None).ok()?;
        let core = context.connect_rc(None).ok()?;
        let registry = core.get_registry_rc().ok()?;
        let serials = Rc::new(RefCell::new(NodeSerials::default()));
        let added = serials.clone();
        let removed = serials.clone();
        let listener = registry
            .add_listener_local()
            .global(move |object| {
                if object.type_ != pw::types::ObjectType::Node {
                    return;
                }
                let Some(props) = object.props else {
                    return;
                };
                if let Some(serial) = props.get("object.serial").and_then(|val| val.parse().ok()) {
                    added.borrow_mut().on_global(object.id, serial);
                }
            })
            .global_remove(move |id| {
                removed.borrow_mut().on_remove(id);
            })
            .register();
        let synced = serials.clone();
        let sync_seq = core.sync(0).ok()?;
        let core_listener = core
            .add_listener_local()
            .done(move |id, seq| {
                if id == pw::core::PW_ID_CORE && seq == sync_seq {
                    synced.borrow_mut().mark_synced();
                }
            })
            .register();
        // Envia registro + sync ao daemon PipeWire imediatamente, sem bloquear.
        if main_loop.loop_().iterate(pw::loop_::Timeout::None) < 0 {
            return None;
        }
        Some(Self {
            _core_listener: core_listener,
            _listener: listener,
            _registry: registry,
            core,
            main_loop,
            serials,
        })
    }
}

/// Pedidos da thread do overlay à thread de trabalho.
enum Command {
    /// O KWin anunciou o nó PipeWire da janela `index`: abrir o leitor.
    Node { index: usize, node: u32 },
    /// A janela terminou (quadro entregue, falha ou página encerrada): soltar o leitor.
    Release(usize),
}

/// Leitores e pedidos em andamento; vive só na thread de trabalho.
#[derive(Default)]
struct WorkerState {
    waiting: HashMap<usize, u32>,
    readers: HashMap<usize, Reader>,
}

impl WorkerState {
    fn apply(&mut self, command: Command) {
        match command {
            Command::Node { index, node } => {
                self.waiting.insert(index, node);
            }
            Command::Release(index) => {
                self.waiting.remove(&index);
                self.readers.remove(&index);
            }
        }
    }

    /// Abre o leitor dos nós cujo `object.serial` já apareceu no registro.
    fn pump(&mut self, pipewire: &PipeWire, shared: &Arc<Shared>, max_size: (usize, usize)) {
        let serials = pipewire.serials.borrow();
        let readers = &mut self.readers;
        self.waiting
            .retain(|&index, &mut node| match serials.resolve(node) {
                None => true,
                Some(serial) => {
                    let reader = serial.and_then(|serial| {
                        Reader::new(&pipewire.core, serial, max_size, index, shared.clone())
                    });
                    match reader {
                        Some(reader) => {
                            readers.insert(index, reader);
                        }
                        None => shared.publish(index, None),
                    }
                    false
                }
            });
    }
}

/// Fd da thread de trabalho que o laço do PipeWire vigia: chegou pedido ou cancelamento.
struct WorkerFd(Arc<Shared>);

impl AsRawFd for WorkerFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.worker_end.as_raw_fd()
    }
}

/// Dorme até o PipeWire ou o overlay acordarem o laço; nada de timer periódico.
/// `Timeout::None` viraria 0 ms e faria o laço girar sem parar, ocupando um núcleo.
/// Devolve o número de fds tratados ou um erro (negativo).
fn wait_for_events(main_loop: &pw::main_loop::MainLoopRc) -> i32 {
    main_loop.loop_().iterate(pw::loop_::Timeout::Infinite)
}

/// Corpo da thread de trabalho: dono do PipeWire e de todo o trabalho de pixels.
fn worker_main(shared: Arc<Shared>, max_size: (usize, usize)) {
    run_worker(&shared, max_size);
    finish_worker(&shared);
}

/// Saiu sem o overlay pedir (falha ao conectar ou erro no laço): avisa para ele largar a
/// captura e fechar os streams já, em vez de esperar o prazo.
fn finish_worker(shared: &Shared) {
    if !shared.cancelled() {
        shared.fail();
    }
}

fn run_worker(shared: &Arc<Shared>, max_size: (usize, usize)) {
    let Some(pipewire) = PipeWire::connect() else {
        return;
    };
    // Declarados nesta ordem para soltar a fonte de fd, os leitores e só então o PipeWire.
    let state = Rc::new(RefCell::new(WorkerState::default()));
    let _requests = {
        let state = state.clone();
        pipewire.main_loop.loop_().add_io(
            WorkerFd(shared.clone()),
            IoFlags::IN,
            move |fd: &mut WorkerFd| {
                let mut sink = [0; 64];
                while matches!((&fd.0.worker_end).read(&mut sink), Ok(n) if n > 0) {}
                for command in fd.0.take_commands() {
                    state.borrow_mut().apply(command);
                }
            },
        )
    };
    let mut announced = false;
    while !shared.cancelled() {
        let result = wait_for_events(&pipewire.main_loop);
        if result == -libc::EINTR {
            continue;
        }
        if result < 0 || shared.cancelled() {
            break;
        }
        if !announced && pipewire.serials.borrow().is_synced() {
            announced = true;
            shared.synced.store(true, Ordering::Release);
            shared.wake();
        }
        state.borrow_mut().pump(&pipewire, shared, max_size);
    }
}

struct Capture {
    node: Option<u32>,
    stream: WaylandStream,
    index: usize,
    shared: Arc<Shared>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.send(Command::Release(self.index));
        self.stream.close();
    }
}

/// Um lote por página. Tirar uma entrada fecha os dois lados; o resto sai no Drop.
struct Pending<S>(HashMap<usize, S>);

impl<S> Pending<S> {
    fn complete(&mut self, index: usize, image: Option<Pixmap>) -> Option<(usize, Pixmap)> {
        self.0.remove(&index)?;
        image.map(|image| (index, image))
    }
}

/// Chave de uma captura: a página e o tamanho físico pedido. Mudou a escala (ou o cartão em
/// foco) com o seletor aberto, os quadros já capturados não servem mais.
pub(crate) fn capture_key(
    page: usize,
    card_size: (f32, f32),
    scale: f32,
    count: usize,
) -> (usize, (usize, usize)) {
    (page, target_size(card_size, scale, count))
}

pub(crate) struct WindowThumbs {
    queued: Vec<(usize, String)>,
    pending: Pending<Capture>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    start: Instant,
    timeout: Duration,
}

impl Drop for WindowThumbs {
    fn drop(&mut self) {
        // A thread para antes do próximo quadro ou `pump`; quem a recolhe é outra thread
        // curta, para o overlay nunca esperar por ela.
        self.shared.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = thread::Builder::new()
                .name("toolbox-thumbs-fim".into())
                .spawn(move || {
                    let _ = worker.join();
                });
        }
    }
}

impl WindowThumbs {
    /// `Ok(None)` quando não há janela a capturar. A thread de trabalho inicializa o PipeWire
    /// sozinha e avisa pelo fd; o overlay não espera por ela.
    pub(crate) fn start<D>(
        protocol: &ZkdeScreencastUnstableV1,
        queue: &QueueHandle<D>,
        max_size: (usize, usize),
        windows: impl Iterator<Item = (usize, String)>,
    ) -> io::Result<Option<Self>>
    where
        D: Dispatch<WaylandStream, usize> + 'static,
    {
        let start = Instant::now();
        let queued: Vec<_> = windows.collect();
        if queued.is_empty() {
            return Ok(None);
        }
        let timeout = capture_timeout(queued.len());
        let shared = Shared::new()?;
        let worker_shared = shared.clone();
        let worker = thread::Builder::new()
            .name("toolbox-thumbs".into())
            .spawn(move || worker_main(worker_shared, max_size))?;
        let mut thumbs = Self {
            queued,
            pending: Pending(HashMap::new()),
            shared,
            worker: Some(worker),
            start,
            timeout,
        };
        thumbs.flush_queued(protocol, queue);
        Ok(Some(thumbs))
    }

    fn flush_queued<D>(&mut self, protocol: &ZkdeScreencastUnstableV1, queue: &QueueHandle<D>)
    where
        D: Dispatch<WaylandStream, usize> + 'static,
    {
        if self.queued.is_empty() || !self.shared.synced.load(Ordering::Acquire) {
            return;
        }
        for (index, id) in self.queued.drain(..) {
            let stream = protocol.stream_window(id, Pointer::Hidden.into(), queue, index);
            self.pending.0.insert(
                index,
                Capture {
                    node: None,
                    stream,
                    index,
                    shared: self.shared.clone(),
                },
            );
        }
    }

    pub(crate) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.start + self.timeout
    }

    /// Fd que o overlay espera no `poll`: acorda quando a thread de trabalho tem novidade.
    pub(crate) fn fd(&self) -> RawFd {
        self.shared.overlay_end.as_raw_fd()
    }

    /// A thread de trabalho morreu ou não conseguiu conectar: a captura não volta.
    pub(crate) fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Acquire)
    }

    pub(crate) fn done(&self) -> bool {
        self.queued.is_empty() && self.pending.0.is_empty()
    }

    pub(crate) fn has_open_streams(&self) -> bool {
        !self.pending.0.is_empty()
    }

    pub(crate) fn wayland_event(
        &mut self,
        stream: &WaylandStream,
        index: usize,
        node: Option<u32>,
    ) {
        let Some(capture) = self.pending.0.get_mut(&index) else {
            return;
        };
        if capture.stream != *stream {
            return;
        }
        if let Some(node) = node {
            if capture.node.replace(node).is_none() {
                self.shared.send(Command::Node { index, node });
            }
        } else {
            self.pending.complete(index, None);
        }
    }

    pub(crate) fn update<D>(
        &mut self,
        ready: bool,
        protocol: &ZkdeScreencastUnstableV1,
        queue: &QueueHandle<D>,
    ) -> Vec<(usize, Pixmap)>
    where
        D: Dispatch<WaylandStream, usize> + 'static,
    {
        if ready {
            // Esvazia o aviso antes de retirar os quadros: um aviso novo depois disso
            // volta a acordar o `poll`.
            let mut sink = [0; 64];
            while matches!((&self.shared.overlay_end).read(&mut sink), Ok(n) if n > 0) {}
        }
        self.flush_queued(protocol, queue);
        self.shared
            .take_all()
            .into_iter()
            .filter_map(|(index, image)| self.pending.complete(index, image))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn first_frame_releases_its_stream_and_end_of_page_releases_the_others() {
        struct FakeStream(Rc<Cell<usize>>);
        impl Drop for FakeStream {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let closed = Rc::new(Cell::new(0));
        let mut page = Pending(HashMap::from([
            (0, FakeStream(closed.clone())),
            (1, FakeStream(closed.clone())),
        ]));
        let first = Pixmap::new(1, 1).unwrap();
        assert_eq!(
            page.complete(1, Some(first.clone())).map(|(i, _)| i),
            Some(1)
        );
        assert_eq!(closed.get(), 1);
        assert!(page.complete(1, Some(first)).is_none());
        drop(page);
        assert_eq!(closed.get(), 2);
    }

    fn pixmap_of_width(width: u32) -> Pixmap {
        Pixmap::new(width, 1).expect("pixmap")
    }

    #[test]
    fn latest_frames_keep_only_the_newest_frame_per_window() {
        let mut latest = LatestFrames::default();
        // Captura mais rápida que o overlay: nada acumula além de um quadro por janela.
        for width in 1..=1000 {
            latest.put(7, Some(pixmap_of_width(width)));
            assert_eq!(latest.0.len(), 1);
        }
        latest.put(2, None);
        let mut taken = latest.take_all();
        taken.sort_by_key(|(index, _)| *index);
        assert_eq!(taken.len(), 2);
        assert!(taken[0].1.is_none());
        assert_eq!(taken[1].1.as_ref().map(Pixmap::width), Some(1000));
        assert!(latest.take_all().is_empty());
    }

    #[test]
    fn frames_published_by_a_worker_thread_wake_the_overlay_fd_and_arrive_newest_only() {
        let shared = Shared::new().expect("par de sockets");
        let worker = shared.clone();
        thread::Builder::new()
            .name("toolbox-thumbs-teste".into())
            .spawn(move || {
                for width in 1..=200 {
                    worker.publish(3, Some(pixmap_of_width(width)));
                }
            })
            .expect("thread")
            .join()
            .expect("sem pânico");
        let mut byte = [0; 1];
        assert!(
            matches!((&shared.overlay_end).read(&mut byte), Ok(1)),
            "o fd acordou"
        );
        let frames = shared.take_all();
        assert_eq!(frames.len(), 1, "sem fila: só o quadro mais novo");
        assert_eq!(frames[0].1.as_ref().map(Pixmap::width), Some(200));
    }

    #[test]
    fn frames_published_after_the_page_is_cancelled_are_dropped() {
        let shared = Shared::new().expect("par de sockets");
        shared.publish(1, Some(pixmap_of_width(2)));
        shared.cancel();
        shared.publish(2, Some(pixmap_of_width(3)));
        let frames = shared.take_all();
        assert_eq!(frames.len(), 1, "só o quadro de antes do cancelamento");
        assert_eq!(frames[0].0, 1);
        assert!(shared.cancelled());
    }

    #[test]
    fn requests_reach_the_worker_in_order_and_wake_its_fd() {
        let shared = Shared::new().expect("par de sockets");
        shared.send(Command::Node { index: 4, node: 9 });
        shared.send(Command::Release(4));
        let mut byte = [0; 1];
        assert!(
            matches!((&shared.worker_end).read(&mut byte), Ok(1)),
            "a thread de trabalho acordou"
        );
        let mut commands = shared.take_commands();
        assert!(matches!(
            commands.pop_front(),
            Some(Command::Node { index: 4, node: 9 })
        ));
        assert!(matches!(commands.pop_front(), Some(Command::Release(4))));
        assert!(shared.take_commands().is_empty());
    }

    #[test]
    fn worker_failure_wakes_the_overlay_and_marks_the_capture_failed() {
        let shared = Shared::new().expect("par de sockets");
        assert!(!shared.failed.load(Ordering::Acquire));
        // A thread de trabalho sai sem pedido (conexão ou laço falhou).
        let worker = shared.clone();
        thread::spawn(move || worker_main_exit_without_request(&worker))
            .join()
            .expect("sem pânico");
        assert!(shared.failed.load(Ordering::Acquire));
        let mut byte = [0; 1];
        assert!(matches!((&shared.overlay_end).read(&mut byte), Ok(1)));
    }

    #[test]
    fn worker_exit_after_cancel_is_not_a_failure() {
        let shared = Shared::new().expect("par de sockets");
        shared.cancel();
        worker_main_exit_without_request(&shared);
        assert!(!shared.failed.load(Ordering::Acquire));
    }

    /// Mesmo desfecho de `worker_main` quando `run_worker` volta, sem precisar do PipeWire.
    fn worker_main_exit_without_request(shared: &Arc<Shared>) {
        finish_worker(shared);
    }

    #[test]
    fn worker_loop_sleeps_until_woken_instead_of_spinning() {
        let main_loop = pw::main_loop::MainLoopRc::new(None).expect("laço do PipeWire");
        let (waker, watched) = UnixStream::pair().expect("par de sockets");
        waker.set_nonblocking(true).expect("não bloqueante");
        watched.set_nonblocking(true).expect("não bloqueante");
        let _source = main_loop
            .loop_()
            .add_io(watched, IoFlags::IN, |fd: &mut UnixStream| {
                let mut sink = [0; 8];
                let _ = fd.read(&mut sink);
            });
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            (&waker).write_all(&[1]).expect("acordar");
            waker
        });
        let started = Instant::now();
        let handled = wait_for_events(&main_loop);
        let waited = started.elapsed();
        let _waker = writer.join().expect("sem pânico");
        assert_eq!(handled, 1);
        assert!(
            waited >= Duration::from_millis(250),
            "voltou em {waited:?}: o laço não dormiu, giraria um núcleo sem eventos"
        );
    }

    #[test]
    fn capture_key_changes_with_scale_page_and_card_size() {
        let card = (330.0, 206.0);
        let base = capture_key(0, card, 1.0, 6);
        assert_eq!(base, capture_key(0, card, 1.0, 6));
        assert_ne!(base, capture_key(0, card, 2.0, 6), "escala 1× → 2×");
        assert_ne!(base, capture_key(1, card, 1.0, 6), "outra página");
        assert_ne!(base, capture_key(0, (400.0, 250.0), 1.0, 6), "outro cartão");
    }

    #[test]
    fn a_poisoned_frame_store_does_not_take_the_overlay_down() {
        let shared = Shared::new().expect("par de sockets");
        let poisoner = shared.clone();
        let _ = thread::spawn(move || {
            let _guard = poisoner.lock();
            panic!("falha simulada na thread de trabalho");
        })
        .join();
        shared.publish(1, Some(pixmap_of_width(2)));
        assert_eq!(shared.take_all().len(), 1);
    }

    #[test]
    fn mapped_frame_uses_the_chunk_offset_stride_and_channel_order() {
        let mut bytes = [0; 24];
        bytes[4..12].copy_from_slice(&[0, 0, 240, 0, 0, 230, 0, 0]);
        bytes[16..24].copy_from_slice(&[220, 0, 0, 0, 1, 2, 3, 0]);
        let format = FrameLayout {
            width: 2,
            height: 2,
            offset: 4,
            stride: 12,
            size: 20,
            order: PixelOrder::Bgr,
        };
        let image = reduce_frame(&bytes, format, (330, 206)).expect("quadro válido");
        assert_eq!(
            image.data(),
            &[240, 0, 0, 255, 0, 230, 0, 255, 0, 0, 220, 255, 3, 2, 1, 255]
        );
        assert!(reduce_frame(&bytes[..23], format, (330, 206)).is_none());
    }

    #[test]
    fn node_serials_ignores_preexisting_nodes_and_allows_recycled_ids_after_sync() {
        let mut serials = NodeSerials::default();
        // Nó pré-existente da página anterior (antes do sync do PipeWire).
        serials.on_global(46, 191);
        assert_eq!(serials.resolve(46), None);
        assert!(!serials.is_synced());

        serials.mark_synced();
        assert!(serials.is_synced());
        // Remoção tardia do nó antigo não envenena o ID reciclado para a página nova.
        serials.on_remove(46);
        assert_eq!(serials.resolve(46), None);

        serials.on_global(46, 217);
        assert_eq!(serials.resolve(46), Some(Some(217)));
    }

    #[test]
    fn node_serials_poisons_id_created_and_removed_during_same_page() {
        let mut serials = NodeSerials::default();
        serials.mark_synced();
        serials.on_global(46, 217);
        assert_eq!(serials.resolve(46), Some(Some(217)));

        serials.on_remove(46);
        assert_eq!(serials.resolve(46), Some(None));

        // Dentro da mesma página, o ID removido não é reaproveitado.
        serials.on_global(46, 218);
        assert_eq!(serials.resolve(46), Some(None));
    }

    #[test]
    fn reduce_frame_scales_down_rgb_and_rejects_invalid_dimensions() {
        let width = 800usize;
        let height = 400usize;
        let mut bytes = vec![0u8; width * height * 4];
        for px in bytes.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[10, 20, 30, 0]);
        }
        let image = reduce_frame(
            &bytes,
            FrameLayout {
                width,
                height,
                offset: 0,
                stride: width * 4,
                size: bytes.len(),
                order: PixelOrder::Rgb,
            },
            target_size((330.0, 206.0), 1.0, 8),
        )
        .expect("quadro RGB reduzido");
        assert_eq!((image.width(), image.height()), (330, 165));
        assert_eq!(&image.data()[..4], &[10, 20, 30, 255]);

        assert!(
            reduce_frame(
                &bytes,
                FrameLayout {
                    width: 20_000,
                    height: 1,
                    offset: 0,
                    stride: 80_000,
                    size: 80_000,
                    order: PixelOrder::Rgb,
                },
                (330, 206),
            )
            .is_none()
        );
    }

    #[test]
    fn box_filter_preserves_midtone_on_fine_stripes_instead_of_aliasing() {
        // Listras alternadas de 1 px (0 e 255) simulando traços finos de texto:
        // vizinho mais próximo escolheria só 0 ou só 255 (aliasing); filtro por área
        // preserva o meio-tom (~128) e mantém traços finos legíveis.
        let width = 660usize;
        let height = 412usize;
        let mut bytes = vec![0u8; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let v = if x % 2 == 0 { 0u8 } else { 255u8 };
                let off = (y * width + x) * 4;
                bytes[off..off + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let image = reduce_frame(
            &bytes,
            FrameLayout {
                width,
                height,
                offset: 0,
                stride: width * 4,
                size: bytes.len(),
                order: PixelOrder::Rgb,
            },
            target_size((330.0, 206.0), 1.0, 8),
        )
        .expect("miniatura reduzida em escala 1");
        assert_eq!((image.width(), image.height()), (330, 206));
        for px in image.data().as_chunks::<4>().0 {
            assert!(
                (120..=135).contains(&px[0])
                    && (120..=135).contains(&px[1])
                    && (120..=135).contains(&px[2])
                    && px[3] == 255,
                "esperava meio-tom preservado pela média por área, veio {px:?}"
            );
        }

        // Em escala 2, guarda o tamanho completo do cartão apontado (660×412), sem encolher para 400×250.
        let hidpi = reduce_frame(
            &bytes,
            FrameLayout {
                width,
                height,
                offset: 0,
                stride: width * 4,
                size: bytes.len(),
                order: PixelOrder::Rgb,
            },
            target_size((330.0, 206.0), 2.0, 8),
        )
        .expect("miniatura em escala 2");
        assert_eq!((hidpi.width(), hidpi.height()), (660, 412));
    }

    #[test]
    fn target_size_matches_large_cards_and_enforces_page_memory_budget() {
        use toolbox_radial::thumbnail_layout::ThumbnailLayout;

        // Poucas janelas em 1080p@1×: cartão grande capturado em resolução total (sem cortar).
        let two_1080 = ThumbnailLayout::new(1920.0, 1080.0, 2);
        let two_focused = two_1080.max_focused_card_size();
        let (tw, th) = target_size(two_focused, 1.0, 2);
        assert_eq!(tw, two_focused.0.ceil() as usize);
        assert_eq!(th, two_focused.1.ceil() as usize);
        assert!(tw >= 900, "cartão grande deve capturar nítido: {tw}x{th}");

        // 20 cartões em 1080p@1× e 1440p@1× cabem integralmente dentro do orçamento.
        for (mw, mh) in [(1920.0, 1080.0), (2560.0, 1440.0)] {
            let layout = ThumbnailLayout::new(mw, mh, 20);
            let focused = layout.max_focused_card_size();
            let (w, h) = target_size(focused, 1.0, 20);
            assert_eq!(w, focused.0.ceil() as usize);
            assert_eq!(h, focused.1.ceil() as usize);
            assert!(w * h * 4 * 20 <= MAX_PAGE_THUMBNAIL_BYTES);
        }

        // Em 4K@2× com 20 janelas, sem limite passaria de 100 MiB; o teto mantém <= MAX_PAGE_THUMBNAIL_BYTES
        // preservando proporção 16:10 e boa nitidez.
        let four_k_20 = ThumbnailLayout::new(3840.0, 2160.0, 20);
        let focused_4k = four_k_20.max_focused_card_size();
        let (w, h) = target_size(focused_4k, 2.0, 20);
        let total_bytes = w * h * 4 * 20;
        assert!(
            total_bytes <= MAX_PAGE_THUMBNAIL_BYTES,
            "memória excedeu teto: {total_bytes} > {MAX_PAGE_THUMBNAIL_BYTES}"
        );
        assert!(w >= 640 && h >= 400, "resolução útil mantida: {w}x{h}");
        assert!(((w as f64 / h as f64) - 1.6).abs() < 0.05);

        // Para todas as combinações de escala e contagem, nunca excede o teto.
        for scale in [1.0f32, 1.25, 1.5, 2.0, 3.0, f32::NAN] {
            for count in [1usize, 3, 8, 20] {
                let (cw, ch) = target_size((1800.0, 1125.0), scale, count);
                assert!(cw >= 1 && ch >= 1);
                assert!(
                    cw * ch * 4 * count <= MAX_PAGE_THUMBNAIL_BYTES,
                    "scale={scale} count={count} -> {cw}x{ch}"
                );
            }
        }
    }

    #[test]
    fn capture_timeout_keeps_fast_deadline_up_to_eight_and_scales_for_twenty() {
        assert_eq!(capture_timeout(1), Duration::from_millis(900));
        assert_eq!(capture_timeout(8), Duration::from_millis(900));
        assert!(capture_timeout(20) >= Duration::from_millis(1500));
        assert!(capture_timeout(20) <= Duration::from_millis(2000));
    }
}
