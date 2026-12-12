//! Medidor efêmero: PCM fica só na pilha por 30 ms; apenas o nível é compartilhado.
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Level(Arc<AtomicU32>);
impl PartialEq for Level {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Default for Level {
    /// Sem nível ainda (NaN): a pílula usa a animação de espera.
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(f32::NAN.to_bits())))
    }
}
impl Level {
    pub fn get(&self) -> Option<f32> {
        let value = f32::from_bits(self.0.load(Ordering::Relaxed));
        value.is_finite().then_some(value)
    }
}

#[derive(Debug)]
pub struct Meter {
    stop: UnixStream,
    worker: Option<JoinHandle<()>>,
}
impl Meter {
    /// Abre o medidor e publica em `level` (o mesmo já entregue à pílula).
    pub fn start(level: Level, on_error: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        #[cfg(not(test))]
        let command = {
            let mut command = Command::new("parec");
            command.args([
                "--raw",
                "--format=s16le",
                "--rate=16000",
                "--channels=1",
                "--latency-msec=30",
                "--process-time-msec=30",
                "--client-name=ToolBox nível",
            ]);
            command
        };
        // Filhos falsos mantêm o ciclo real da guarda sem abrir hardware nos gates.
        #[cfg(test)]
        let command = {
            let mut command = Command::new("sleep");
            command.arg("90");
            command
        };
        Self::spawn(command, level, Duration::from_secs(90), on_error)
    }

    fn spawn(
        command: Command,
        latest: Level,
        duration: Duration,
        on_error: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        let deadline = Instant::now() + duration;
        let (stop, wake) = UnixStream::pair()?;
        let worker = std::thread::Builder::new()
            .name("toolbox-mic-level".into())
            .spawn(move || {
                if run(command, wake, deadline, &latest).is_err() {
                    tracing::warn!(
                        source = "mic_level",
                        "medidor indisponível; usando animação"
                    );
                    on_error();
                }
                latest.0.store(f32::NAN.to_bits(), Ordering::Relaxed);
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for Meter {
    fn drop(&mut self) {
        let _ = self.stop.write_all(&[1]);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(command: Command, stop: UnixStream, deadline: Instant, level: &Level) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Ok(());
    }
    let mut child = crate::isolated::spawn_stream(command)?;
    let result = (|| {
        let mut output = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("pipe ausente"))?;
        let mut bytes = [0u8; 960];
        let mut filled = 0;
        let mut smooth = 0.0;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let mut fds = [
                libc::pollfd {
                    fd: stop.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: output.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let timeout = (deadline - now).as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: dois pollfd válidos; timeout limitado ao prazo único da gravação.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if ready < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if ready == 0 || fds[0].revents != 0 {
                break;
            }
            if fds[1].revents != 0 {
                let count = output.read(&mut bytes[filled..])?;
                if count == 0 {
                    return Err(io::Error::other("fluxo do microfone encerrado"));
                }
                filled += count;
                if filled == bytes.len() {
                    smooth = smooth_level(smooth, rms(&bytes));
                    bytes.fill(0);
                    level.0.store(smooth.to_bits(), Ordering::Relaxed);
                    filled = 0;
                }
            }
        }
        Ok(())
    })();
    crate::isolated::abort(&mut child);
    result
}
fn rms(bytes: &[u8]) -> f32 {
    let mut sum = 0.0;
    let mut count = 0;
    for pair in bytes.as_chunks::<2>().0 {
        let sample = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
        sum += sample * sample;
        count += 1;
    }
    if count == 0 {
        0.0
    } else {
        (sum / count as f32).sqrt()
    }
}
fn smooth_level(previous: f32, rms: f32) -> f32 {
    // -60 dB a 0 dB: ataque de ~17 ms, decaimento de ~235 ms por janela de 30 ms.
    let target = ((20.0 * rms.max(0.001).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
    previous + (target - previous) * if target > previous { 0.83 } else { 0.12 }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rms_silence_full_scale_and_partial_sample() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0; 960]), 0.0);
        assert_eq!(rms(&[0, 128, 0, 128, 7]), 1.0);
        assert!((rms(&[0, 64, 0, 192]) - 0.5).abs() < 0.0001);
    }
    #[test]
    fn fast_attack_slow_decay() {
        let high = smooth_level(0.0, 1.0);
        assert!(high > 0.8);
        let low = smooth_level(high, 0.0);
        assert!(low > high * 0.85 && low < high);
    }
    #[test]
    fn stop_and_deadline_reap_a_silent_child() {
        for expire in [false, true] {
            let mut command = Command::new("sleep");
            command.arg("30");
            let start = Instant::now();
            let level = Level::default();
            let mut meter =
                Meter::spawn(command, level.clone(), Duration::from_millis(40), || {}).unwrap();
            if expire {
                // Espera a saída natural pelo prazo, sem depender da velocidade do scheduler.
                meter.worker.take().unwrap().join().unwrap();
            }
            drop(meter);
            assert!(start.elapsed() < Duration::from_secs(2));
            assert_eq!(level.get(), None);
        }
    }
    #[test]
    fn repeated_stop_and_panic_release_the_worker() {
        for _ in 0..32 {
            let mut command = Command::new("sleep");
            command.arg("30");
            let level = Level::default();
            let meter =
                Meter::spawn(command, level.clone(), Duration::from_secs(90), || {}).unwrap();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _meter = meter;
                panic!("cancelamento por unwind");
            }));
            assert_eq!(Arc::strong_count(&level.0), 1);
            assert_eq!(level.get(), None);
        }
    }
    #[test]
    fn eof_reports_failure_without_retaining_audio() {
        let (tx, rx) = std::sync::mpsc::channel();
        let level = Level::default();
        let meter = Meter::spawn(
            Command::new("true"),
            level.clone(),
            Duration::from_secs(90),
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(meter);
        assert_eq!(level.get(), None);
    }
    #[test]
    fn missing_program_keeps_fallback() {
        let level = Level::default();
        let meter = Meter::spawn(
            Command::new("/toolbox-missing-microphone"),
            level.clone(),
            Duration::from_secs(1),
            || {},
        )
        .unwrap();
        drop(meter);
        assert_eq!(level.get(), None);
    }
}
