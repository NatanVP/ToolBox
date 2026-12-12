//! Chamadas de kernel do spike: evdev (ler, `EVIOCGRAB`, capacidades) e uinput (o clone).
//!
//! Atribuição: a fórmula `ioc()` dos números de ioctl e a regra "nunca capturar um dispositivo sob
//! `/devices/virtual/` (o próprio clone)" foram adaptadas do CursorPie
//! (https://github.com/sebastvnd/cursorpie, `src/platform/linux/evdev_io.rs` e
//! `src/platform/linux/inputdev.rs`), MIT License, Copyright (c) 2026 Sebastvnd. Permissão
//! concedida, livre de encargos, para usar, copiar, modificar e distribuir, desde que este aviso
//! seja mantido; o software é fornecido "como está", sem garantia de nenhum tipo.
//!
//! Só x86_64/aarch64 (layout de `input_event` com `timeval` de 64 bits).

use std::ffi::{c_int, c_ulong};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[cfg(not(target_pointer_width = "64"))]
compile_error!("spike: só alvos de 64 bits (layout de input_event)");

pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_MSC: u16 = 0x04;
pub const SYN_REPORT: u16 = 0;
pub const SYN_DROPPED: u16 = 3;
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const BTN_SIDE: u16 = 0x113;
pub const BTN_EXTRA: u16 = 0x114;
pub const BTN_TASK: u16 = 0x117;
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_HWHEEL: u16 = 0x06;
pub const REL_WHEEL: u16 = 0x08;
pub const REL_WHEEL_HI_RES: u16 = 0x0b;
pub const REL_HWHEEL_HI_RES: u16 = 0x0c;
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
        self.sec = (t_us / 1_000_000) as i64;
        self.usec = (t_us % 1_000_000) as i64;
        self
    }

    pub fn time_us(&self) -> u64 {
        (self.sec.max(0) as u64) * 1_000_000 + self.usec.max(0) as u64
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

fn ioctl_val(fd: RawFd, req: c_ulong, val: c_ulong) -> io::Result<c_int> {
    // SAFETY: o pedido recebe um inteiro por valor (não um ponteiro).
    check(unsafe { libc::ioctl(fd, req as _, val) })
}

fn ioctl_buf(fd: RawFd, req: c_ulong, buf: *mut u8) -> io::Result<c_int> {
    // SAFETY: `buf` aponta para um buffer do tamanho codificado em `req`.
    check(unsafe { libc::ioctl(fd, req as _, buf) })
}

pub fn grab(fd: RawFd, on: bool) -> io::Result<()> {
    ioctl_val(fd, ioc(IOC_WRITE, b'E', 0x90, 4), on as c_ulong).map(|_| ())
}

/// `EVIOCSCLOCKID`: timestamps dos eventos no relógio monotônico (mesmo de `now_us`).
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

/// `EVIOCGBIT(ev, len)`; `ev = 0` devolve os tipos de evento.
pub fn bits(fd: RawFd, ev: u16, buf: &mut [u8]) -> io::Result<()> {
    ioctl_buf(
        fd,
        ioc(IOC_READ, b'E', 0x20 + ev as u8, buf.len()),
        buf.as_mut_ptr(),
    )
    .map(|_| ())
}

/// `EVIOCGKEY`: teclas/botões pressionados agora.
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
    // SAFETY: `buf` é memória válida de `size_of_val(buf)` bytes; `Ev` é POD.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), size_of_val(buf)) };
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.kind() == io::ErrorKind::WouldBlock {
            Ok(0)
        } else {
            Err(e)
        };
    }
    Ok(n as usize / size_of::<Ev>())
}

pub fn write_events(fd: RawFd, evs: &[Ev]) -> io::Result<()> {
    let bytes = size_of_val(evs);
    let mut done = 0;
    while done < bytes {
        // SAFETY: a fatia é memória válida; escrevemos o restante dela.
        let n =
            unsafe { libc::write(fd, evs.as_ptr().cast::<u8>().add(done).cast(), bytes - done) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        done += n as usize;
    }
    Ok(())
}

pub fn now_us() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` é um timespec válido.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}

/// CPU (usuário + sistema) da thread chamadora, em µs.
pub fn thread_cpu_us() -> u64 {
    // SAFETY: `ru` é preenchido pelo kernel.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut ru) };
    let tv = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
    tv(ru.ru_utime) + tv(ru.ru_stime)
}

/// (VmRSS, VmHWM) em KiB, de `/proc/self/status`.
pub fn rss_kib() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |k: &str| {
        s.lines()
            .find(|l| l.starts_with(k))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    };
    (field("VmRSS:"), field("VmHWM:"))
}

// ------------------------------------------------------------------------------- guardas

/// Segura o `EVIOCGRAB` e o solta no `Drop` (também num panic com unwind). O kernel solta sozinho
/// se o processo morrer (o fd é fechado).
pub struct GrabGuard {
    fd: RawFd,
}

impl GrabGuard {
    pub fn take(fd: RawFd) -> io::Result<Self> {
        grab(fd, true)?;
        Ok(GrabGuard { fd })
    }
}

impl Drop for GrabGuard {
    fn drop(&mut self) {
        let _ = grab(self.fd, false);
    }
}

// --------------------------------------------------------------------------------- uinput

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

/// Dispositivo virtual criado em `/dev/uinput`; destruído no `Drop` (e pelo kernel ao fechar).
pub struct Uinput {
    file: File,
}

/// O que copiar do dispositivo de origem.
pub struct Caps {
    pub name: String,
    pub id: InputId,
    pub keys: Vec<u16>,
    pub rels: Vec<u16>,
    pub msc_scan: bool,
}

impl Caps {
    pub fn read(fd: RawFd) -> io::Result<Caps> {
        let mut key = [0u8; KEY_BYTES];
        let mut rel = [0u8; 2];
        let mut msc = [0u8; 1];
        bits(fd, EV_KEY, &mut key)?;
        bits(fd, EV_REL, &mut rel)?;
        let _ = bits(fd, EV_MSC, &mut msc);
        Ok(Caps {
            name: name(fd)?,
            id: id(fd)?,
            keys: (0..KEY_CNT)
                .filter(|&c| test_bit(&key, c))
                .map(|c| c as u16)
                .collect(),
            rels: (0..16)
                .filter(|&c| test_bit(&rel, c))
                .map(|c| c as u16)
                .collect(),
            msc_scan: test_bit(&msc, MSC_SCAN as usize),
        })
    }

    /// Um mouse de teste com o mesmo formato do mouse físico desta máquina.
    pub fn fake_mouse(name: &str) -> Caps {
        Caps {
            name: name.into(),
            id: InputId {
                bustype: 0x06, // BUS_VIRTUAL
                vendor: 0x1234,
                product: 0x5678,
                version: 1,
            },
            keys: (BTN_LEFT..=BTN_TASK).collect(),
            rels: vec![
                REL_X,
                REL_Y,
                REL_HWHEEL,
                REL_WHEEL,
                REL_WHEEL_HI_RES,
                REL_HWHEEL_HI_RES,
            ],
            msc_scan: true,
        }
    }
}

impl Uinput {
    pub fn create(caps: &Caps) -> io::Result<Uinput> {
        let file = OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open("/dev/uinput")?;
        let fd = file.as_raw_fd();
        let set = |nr: u8, v: u16| ioctl_val(fd, ioc(IOC_WRITE, b'U', nr, 4), v as c_ulong);
        set(100, EV_SYN)?;
        set(100, EV_KEY)?;
        set(100, EV_REL)?;
        for &k in &caps.keys {
            set(101, k)?;
        }
        for &r in &caps.rels {
            set(102, r)?;
        }
        if caps.msc_scan {
            set(100, EV_MSC)?;
            set(104, MSC_SCAN)?;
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
            ioc(IOC_WRITE, b'U', 3, size_of::<UinputSetup>()),
            (&mut setup as *mut UinputSetup).cast(),
        )?;
        ioctl_val(fd, ioc(IOC_NONE, b'U', 1, 0), 0)?; // UI_DEV_CREATE
        Ok(Uinput { file })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// `/dev/input/eventN` do dispositivo criado (via `UI_GET_SYSNAME` + sysfs).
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
            std::thread::sleep(std::time::Duration::from_millis(10));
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
        assert_eq!(ioc(IOC_NONE, b'U', 1, 0), 0x5501); // UI_DEV_CREATE
        assert_eq!(ioc(IOC_NONE, b'U', 2, 0), 0x5502); // UI_DEV_DESTROY
        assert_eq!(ioc(IOC_WRITE, b'U', 100, 4), 0x4004_5564); // UI_SET_EVBIT
        assert_eq!(ioc(IOC_WRITE, b'U', 3, 92), 0x405c_5503); // UI_DEV_SETUP
        assert_eq!(size_of::<UinputSetup>(), 92);
        assert_eq!(size_of::<Ev>(), 24);
    }

    #[test]
    fn event_time_roundtrip() {
        let e = Ev::new(EV_REL, REL_X, 1).at(12_345_678_901);
        assert_eq!(e.time_us(), 12_345_678_901);
    }
}
