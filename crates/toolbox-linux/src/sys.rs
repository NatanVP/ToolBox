//! Chamadas de kernel usadas pela captura e pelo teclado virtual: evdev (ler, `EVIOCGRAB`,
//! capacidades), uinput (dispositivos virtuais), eventfd e inotify, e primitivas de descritores.
//!
//! Portado de `research/spikes/input-grab/src/sys.rs` (spike 07, `docs/research/07-spike-input.md`).
//!
//! Atribuição: a fórmula `ioc()` dos números de ioctl e a regra "nunca capturar um dispositivo sob
//! `/devices/virtual/`" foram adaptadas do CursorPie — <https://github.com/sebastvnd/cursorpie>,
//! commit `e68b6e4bcded4786bcce7201044ca7dfc5b050a3`, arquivos `src/platform/linux/evdev_io.rs` e
//! `src/platform/linux/inputdev.rs` — MIT License, Copyright (c) 2026 Sebastvnd. É concedida
//! permissão, livre de encargos, para usar, copiar, modificar e distribuir, desde que este aviso
//! seja mantido; o software é fornecido "como está", sem garantia de nenhum tipo.
//!
//! Só alvos de 64 bits (layout de `input_event` com `timeval` de 64 bits).

use std::ffi::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(not(target_pointer_width = "64"))]
compile_error!("toolbox-linux: só alvos de 64 bits (layout de input_event)");

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const EV_MSC: u16 = 0x04;
pub const SYN_REPORT: u16 = 0;
pub const SYN_DROPPED: u16 = 3;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_SIDE: u16 = 0x113;
pub const BTN_EXTRA: u16 = 0x114;
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_WHEEL: u16 = 0x08;
pub const REL_WHEEL_HI_RES: u16 = 0x0b;
pub const MSC_SCAN: u16 = 0x04;
pub const KEY_CNT: usize = 0x300;
pub const KEY_BYTES: usize = KEY_CNT / 8;

/// `struct input_event` (64 bits).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ev {
    pub sec: i64,
    pub usec: i64,
    pub kind: u16,
    pub code: u16,
    pub value: i32,
}

impl Ev {
    pub fn new(kind: u16, code: u16, value: i32) -> Self {
        Ev {
            kind,
            code,
            value,
            ..Ev::default()
        }
    }

    pub fn at(mut self, t_us: u64) -> Self {
        self.sec = i64::try_from(t_us / 1_000_000).unwrap_or(i64::MAX);
        self.usec = i64::try_from(t_us % 1_000_000).unwrap_or(0);
        self
    }

    pub fn time_us(&self) -> u64 {
        u64::try_from(self.sec).unwrap_or(0) * 1_000_000 + u64::try_from(self.usec).unwrap_or(0)
    }

    pub fn syn() -> Self {
        Ev::new(EV_SYN, SYN_REPORT, 0)
    }
}

pub fn test_bit(bits: &[u8], n: usize) -> bool {
    bits.get(n / 8).is_some_and(|b| b & (1 << (n % 8)) != 0)
}

// ------------------------------------------------------------------------------------- ioctl

const IOC_NONE: c_ulong = 0;
const IOC_WRITE: c_ulong = 1;
const IOC_READ: c_ulong = 2;

/// `_IOC(dir, type, nr, size)` do Linux (layout genérico: x86, ARM, RISC-V). Adaptado do CursorPie.
pub const fn ioc(dir: c_ulong, ty: u8, nr: u8, size: usize) -> c_ulong {
    (dir << 30) | ((size as c_ulong) << 16) | ((ty as c_ulong) << 8) | nr as c_ulong
}

fn check(r: c_int) -> io::Result<c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// Arquivo anônimo 0600, posicionado no início e selado contra alterações no conteúdo.
pub fn sealed_file(name: &std::ffi::CStr, content: &[u8]) -> io::Result<File> {
    use std::io::{Seek as _, Write as _};
    use std::os::unix::fs::PermissionsExt as _;

    // SAFETY: o ponteiro de CStr é válido, terminado em NUL e vive durante a chamada.
    let fd = check(unsafe {
        libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)
    })?;
    // SAFETY: o descritor novo pertence exclusivamente ao File.
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(content)?;
    file.rewind()?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    // SAFETY: o descritor está vivo e o argumento de F_ADD_SEALS é uma máscara inteira.
    check(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) })?;
    Ok(file)
}

fn ioctl_val(fd: RawFd, req: c_ulong, val: c_ulong) -> io::Result<c_int> {
    // SAFETY: o pedido recebe um inteiro por valor, não um ponteiro; um fd inválido só gera EBADF.
    check(unsafe { libc::ioctl(fd, req as _, val) })
}

fn ioctl_buf(fd: RawFd, req: c_ulong, buf: *mut u8) -> io::Result<c_int> {
    // SAFETY: quem chama garante que `buf` aponta para um buffer gravável do tamanho codificado
    // em `req` (todas as chamadas abaixo usam buffers locais do tamanho exato).
    check(unsafe { libc::ioctl(fd, req as _, buf) })
}

pub fn grab(fd: RawFd, on: bool) -> io::Result<()> {
    ioctl_val(fd, ioc(IOC_WRITE, b'E', 0x90, 4), c_ulong::from(on)).map(|_| ())
}

/// `EVIOCSCLOCKID`: timestamps dos eventos no relógio monotônico (o mesmo de [`now_us`]).
pub fn set_monotonic_clock(fd: RawFd) -> io::Result<()> {
    let mut clk: c_int = libc::CLOCK_MONOTONIC;
    ioctl_buf(
        fd,
        ioc(IOC_WRITE, b'E', 0xa0, 4),
        (&mut clk as *mut c_int).cast(),
    )
    .map(|_| ())
}

pub fn name(fd: RawFd) -> io::Result<String> {
    let mut buf = [0u8; 256];
    ioctl_buf(fd, ioc(IOC_READ, b'E', 0x06, buf.len()), buf.as_mut_ptr())?;
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InputId {
    pub bustype: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

pub fn id(fd: RawFd) -> io::Result<InputId> {
    let mut v = InputId::default();
    ioctl_buf(
        fd,
        ioc(IOC_READ, b'E', 0x02, size_of::<InputId>()),
        (&mut v as *mut InputId).cast(),
    )?;
    Ok(v)
}

/// `EVIOCGBIT(ev, len)`.
pub fn bits(fd: RawFd, ev: u16, buf: &mut [u8]) -> io::Result<()> {
    let nr = 0x20u8.wrapping_add(u8::try_from(ev).unwrap_or(0));
    ioctl_buf(fd, ioc(IOC_READ, b'E', nr, buf.len()), buf.as_mut_ptr()).map(|_| ())
}

/// `struct input_absinfo`: faixa de um eixo absoluto.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AbsInfo {
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub resolution: i32,
}

/// `EVIOCGABS(code)`: faixa (`minimum`/`maximum`/`flat`) do eixo `code`.
pub fn abs_info(fd: RawFd, code: u16) -> io::Result<AbsInfo> {
    let nr = 0x40u8.wrapping_add(u8::try_from(code).unwrap_or(0));
    let mut v = AbsInfo::default();
    ioctl_buf(
        fd,
        ioc(IOC_READ, b'E', nr, size_of::<AbsInfo>()),
        (&mut v as *mut AbsInfo).cast(),
    )?;
    Ok(v)
}

/// `EVIOCGKEY`: teclas/botões pressionados agora no dispositivo.
pub fn keys_held(fd: RawFd) -> io::Result<[u8; KEY_BYTES]> {
    let mut buf = [0u8; KEY_BYTES];
    ioctl_buf(fd, ioc(IOC_READ, b'E', 0x18, KEY_BYTES), buf.as_mut_ptr())?;
    Ok(buf)
}

// ---------------------------------------------------------------------------------- E/S

pub fn open_evdev(path: &Path, write: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
}

/// Lê quantos eventos houver (0 = nada agora).
pub fn read_events(fd: RawFd, buf: &mut [Ev]) -> io::Result<usize> {
    // SAFETY: `buf` é memória gravável de `size_of_val(buf)` bytes e `Ev` é POD (`repr(C)`).
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), size_of_val(buf)) };
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::WouldBlock {
            Ok(0)
        } else {
            Err(e)
        };
    }
    Ok(usize::try_from(n).unwrap_or(0) / size_of::<Ev>())
}

pub fn write_events(fd: RawFd, evs: &[Ev]) -> io::Result<()> {
    let bytes = size_of_val(evs);
    let mut done = 0;
    while done < bytes {
        // SAFETY: `evs` é memória válida de `bytes` bytes; escrevemos o restante a partir de `done`.
        let n =
            unsafe { libc::write(fd, evs.as_ptr().cast::<u8>().add(done).cast(), bytes - done) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        done += usize::try_from(n).unwrap_or(0);
    }
    Ok(())
}

pub fn now_us() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` é um timespec válido e gravável; CLOCK_MONOTONIC sempre existe no Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    u64::try_from(ts.tv_sec).unwrap_or(0) * 1_000_000
        + u64::try_from(ts.tv_nsec).unwrap_or(0) / 1000
}

/// `poll(2)` em `fds`; `timeout = None` bloqueia sem prazo.
pub fn poll(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<usize> {
    let ms = timeout.map_or(-1, |t| {
        c_int::try_from(t.as_micros().div_ceil(1000)).unwrap_or(c_int::MAX)
    });
    // SAFETY: `fds` é um array válido de `fds.len()` pollfd.
    let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(0);
        }
        return Err(e);
    }
    Ok(usize::try_from(r).unwrap_or(0))
}

// ------------------------------------------------------------------------------- eventfd

/// Contador do kernel usado para acordar o `poll` de outra thread (controle sem polling).
#[derive(Debug)]
pub struct EventFd(OwnedFd);

impl EventFd {
    pub fn new() -> io::Result<Self> {
        // SAFETY: eventfd sem ponteiros; o fd devolvido é nosso.
        let fd = check(unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) })?;
        // SAFETY: `fd` acabou de ser criado e não pertence a mais ninguém.
        Ok(EventFd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    pub fn wake(&self) {
        let one: u64 = 1;
        // SAFETY: escreve 8 bytes de `one`, o formato exigido pelo eventfd.
        unsafe { libc::write(self.fd(), (&one as *const u64).cast(), 8) };
    }

    /// Zera o contador (não bloqueia).
    pub fn drain(&self) {
        let mut v: u64 = 0;
        // SAFETY: lê 8 bytes para `v`.
        unsafe { libc::read(self.fd(), (&mut v as *mut u64).cast(), 8) };
    }
}

// ------------------------------------------------------------------------------- inotify

/// Observa criação e mudança de atributos em `/dev/input` (hotplug; o udev aplica a ACL depois de
/// criar o nó, por isso `IN_ATTRIB`).
#[derive(Debug)]
pub struct DirWatch(OwnedFd);

impl DirWatch {
    pub fn new(dir: &Path) -> io::Result<Self> {
        Self::with_mask(dir, libc::IN_CREATE | libc::IN_ATTRIB)
    }

    pub fn with_mask(path: &Path, mask: u32) -> io::Result<Self> {
        // SAFETY: inotify_init1 sem ponteiros.
        let fd = check(unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) })?;
        // SAFETY: `fd` acabou de ser criado e não pertence a mais ninguém.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| io::Error::other("caminho com NUL"))?;
        // SAFETY: `path` é uma string C válida durante a chamada.
        check(unsafe { libc::inotify_add_watch(owned.as_raw_fd(), path.as_ptr(), mask) })?;
        Ok(DirWatch(owned))
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Descarta as notificações pendentes.
    pub fn drain(&self) {
        let _ = self.take_events();
    }

    /// Lê as notificações pendentes: `(máscara, nome do arquivo)`.
    pub fn take_events(&self) -> Vec<(u32, String)> {
        let mut buf = [0u8; 4096];
        let mut all = Vec::new();
        loop {
            // SAFETY: lê no máximo `buf.len()` bytes para `buf`.
            let n = unsafe { libc::read(self.fd(), buf.as_mut_ptr().cast(), buf.len()) };
            let Ok(n) = usize::try_from(n) else {
                return all;
            };
            if n == 0 {
                return all;
            }
            all.extend(parse_inotify(&buf[..n]));
        }
    }
}

/// Decodifica um lote de `struct inotify_event` (wd, mask, cookie, len, name[len]).
pub fn parse_inotify(mut buf: &[u8]) -> Vec<(u32, String)> {
    const HEADER: usize = 16;
    let mut out = Vec::new();
    while buf.len() >= HEADER {
        let word = |i: usize| u32::from_ne_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]);
        let (mask, len) = (word(4), word(12) as usize);
        let Some(raw) = buf.get(HEADER..HEADER + len) else {
            break;
        };
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        out.push((mask, String::from_utf8_lossy(&raw[..end]).into_owned()));
        buf = &buf[HEADER + len..];
    }
    out
}

// ------------------------------------------------------------------------------- uinput

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct UinputAbsSetup {
    code: u16,
    pad: u16,
    info: AbsInfo,
}

/// O que um dispositivo virtual anuncia.
#[derive(Debug, Clone)]
pub struct Caps {
    pub name: String,
    pub id: InputId,
    pub keys: Vec<u16>,
    pub rels: Vec<u16>,
    pub msc_scan: bool,
    /// Eixos absolutos (só o controle virtual dos testes usa): `(código, mínimo, máximo, flat)`.
    pub abs: Vec<(u16, i32, i32, i32)>,
}

impl Caps {
    /// Copia as capacidades de um evdev aberto (para o clone).
    pub fn read(fd: RawFd) -> io::Result<Caps> {
        let mut key = [0u8; KEY_BYTES];
        let mut rel = [0u8; 2];
        let mut msc = [0u8; 1];
        bits(fd, EV_KEY, &mut key)?;
        bits(fd, EV_REL, &mut rel)?;
        // MSC é opcional: um mouse sem MSC_SCAN ainda é válido
        let _ = bits(fd, EV_MSC, &mut msc);
        Ok(Caps {
            name: name(fd)?,
            id: id(fd)?,
            keys: (0..KEY_CNT)
                .filter(|&c| test_bit(&key, c))
                .filter_map(|c| u16::try_from(c).ok())
                .collect(),
            rels: (0u16..16)
                .filter(|&c| test_bit(&rel, usize::from(c)))
                .collect(),
            msc_scan: test_bit(&msc, usize::from(MSC_SCAN)),
            abs: Vec::new(),
        })
    }
}

/// Dispositivo virtual em `/dev/uinput`; destruído no `Drop` (e pelo kernel ao fechar o fd).
#[derive(Debug)]
pub struct Uinput {
    file: File,
}

impl Uinput {
    /// Cria uma fixture de teste: recusa, antes de abrir o `/dev/uinput`, um nome sem o prefixo
    /// reservado ([`crate::gamepad::FIXTURE_PREFIX`]). Só com o prefixo os daemons da sessão e os
    /// seletores de controle e de mouse ignoram o dispositivo. `create` fica para os
    /// dispositivos do produto (teclado, mouse do controle e o clone do mouse real).
    pub fn create_fixture(caps: &Caps) -> io::Result<Uinput> {
        if !caps.name.starts_with(crate::gamepad::FIXTURE_PREFIX) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "o nome de uma fixture precisa começar com o prefixo reservado",
            ));
        }
        Self::create(caps)
    }

    pub fn create(caps: &Caps) -> io::Result<Uinput> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let set = |nr: u8, v: u16| ioctl_val(fd, ioc(IOC_WRITE, b'U', nr, 4), c_ulong::from(v));
        set(100, EV_SYN)?; // UI_SET_EVBIT
        if !caps.keys.is_empty() {
            set(100, EV_KEY)?;
        }
        if !caps.rels.is_empty() {
            set(100, EV_REL)?;
        }
        for &k in &caps.keys {
            set(101, k)?; // UI_SET_KEYBIT
        }
        for &r in &caps.rels {
            set(102, r)?; // UI_SET_RELBIT
        }
        for &(code, min, max, flat) in &caps.abs {
            set(100, EV_ABS)?;
            set(103, code)?; // UI_SET_ABSBIT
            let mut setup = UinputAbsSetup {
                code,
                pad: 0,
                info: AbsInfo {
                    minimum: min,
                    maximum: max,
                    flat,
                    ..AbsInfo::default()
                },
            };
            ioctl_buf(
                fd,
                ioc(IOC_WRITE, b'U', 4, size_of::<UinputAbsSetup>()), // UI_ABS_SETUP
                (&mut setup as *mut UinputAbsSetup).cast(),
            )?;
        }
        if caps.msc_scan {
            set(100, EV_MSC)?;
            set(104, MSC_SCAN)?; // UI_SET_MSCBIT
        }
        let mut setup = UinputSetup {
            id: caps.id,
            name: [0; 80],
            ff_effects_max: 0,
        };
        let n = caps.name.len().min(79);
        setup.name[..n].copy_from_slice(&caps.name.as_bytes()[..n]);
        ioctl_buf(
            fd,
            ioc(IOC_WRITE, b'U', 3, size_of::<UinputSetup>()), // UI_DEV_SETUP
            (&mut setup as *mut UinputSetup).cast(),
        )?;
        ioctl_val(fd, ioc(IOC_NONE, b'U', 1, 0), 0)?; // UI_DEV_CREATE
        Ok(Uinput { file })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub fn write(&self, evs: &[Ev]) -> io::Result<()> {
        write_events(self.fd(), evs)
    }

    /// `/dev/input/eventN` do dispositivo criado (via `UI_GET_SYSNAME` + sysfs). A captura o usa
    /// para ignorar o inotify do próprio clone; os testes, para achar o clone e o mouse falso.
    pub fn event_node(&self) -> io::Result<PathBuf> {
        let mut buf = [0u8; 64];
        ioctl_buf(
            self.fd(),
            ioc(IOC_READ, b'U', 44, buf.len()),
            buf.as_mut_ptr(),
        )?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let sys = String::from_utf8_lossy(&buf[..end]).into_owned();
        let dir = PathBuf::from("/sys/devices/virtual/input").join(&sys);
        for _ in 0..100 {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with("event") {
                        return Ok(PathBuf::from("/dev/input").join(n));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(io::Error::other(format!("sem nó event para {sys}")))
    }
}

impl Drop for Uinput {
    fn drop(&mut self) {
        let _ = ioctl_val(self.fd(), ioc(IOC_NONE, b'U', 2, 0), 0); // UI_DEV_DESTROY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_kernel_headers() {
        // valores de <linux/input.h> e <linux/uinput.h> em x86_64
        assert_eq!(ioc(IOC_WRITE, b'E', 0x90, 4), 0x4004_4590); // EVIOCGRAB
        assert_eq!(ioc(IOC_WRITE, b'E', 0xa0, 4), 0x4004_45a0); // EVIOCSCLOCKID
        assert_eq!(ioc(IOC_READ, b'E', 0x02, 8), 0x8008_4502); // EVIOCGID
        assert_eq!(ioc(IOC_READ, b'E', 0x18, KEY_BYTES), 0x8060_4518); // EVIOCGKEY(96)
        assert_eq!(ioc(IOC_NONE, b'U', 1, 0), 0x5501); // UI_DEV_CREATE
        assert_eq!(ioc(IOC_NONE, b'U', 2, 0), 0x5502); // UI_DEV_DESTROY
        assert_eq!(ioc(IOC_WRITE, b'U', 100, 4), 0x4004_5564); // UI_SET_EVBIT
        assert_eq!(ioc(IOC_WRITE, b'U', 3, 92), 0x405c_5503); // UI_DEV_SETUP
        assert_eq!(size_of::<UinputSetup>(), 92);
        assert_eq!(size_of::<Ev>(), 24);
    }

    #[test]
    fn a_fixture_without_the_reserved_prefix_is_refused_before_touching_uinput() {
        let caps = |name: &str| Caps {
            name: name.into(),
            id: InputId {
                bustype: 0x06,
                vendor: 0,
                product: 0,
                version: 1,
            },
            keys: Vec::new(),
            rels: Vec::new(),
            msc_scan: false,
            abs: Vec::new(),
        };
        for name in ["mouse falso", "toolbox Teste", "Toolbox Teste", "ToolBox"] {
            let error = Uinput::create_fixture(&caps(name)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name}");
        }
    }

    #[test]
    fn event_time_roundtrip() {
        let e = Ev::new(EV_REL, REL_X, 1).at(12_345_678_901);
        assert_eq!(e.time_us(), 12_345_678_901);
    }

    #[test]
    fn inotify_batch_is_decoded() {
        let mut b = Vec::new();
        for (mask, name, len) in [
            (libc::IN_CREATE, "event12", 16u32),
            (libc::IN_ATTRIB, "", 0),
        ] {
            b.extend_from_slice(&1i32.to_ne_bytes());
            b.extend_from_slice(&mask.to_ne_bytes());
            b.extend_from_slice(&0u32.to_ne_bytes());
            b.extend_from_slice(&len.to_ne_bytes());
            let mut n = name.as_bytes().to_vec();
            n.resize(len as usize, 0);
            b.extend_from_slice(&n);
        }
        b.extend_from_slice(&[1, 2, 3]); // resto truncado: ignorado
        assert_eq!(
            parse_inotify(&b),
            vec![
                (libc::IN_CREATE, "event12".to_owned()),
                (libc::IN_ATTRIB, String::new())
            ]
        );
    }

    #[test]
    fn eventfd_wakes_poll() {
        let e = EventFd::new().unwrap();
        let mut p = [libc::pollfd {
            fd: e.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        assert_eq!(poll(&mut p, Some(Duration::ZERO)).unwrap(), 0);
        e.wake();
        assert_eq!(poll(&mut p, Some(Duration::ZERO)).unwrap(), 1);
        e.drain();
        assert_eq!(poll(&mut p, Some(Duration::ZERO)).unwrap(), 0);
    }
}
