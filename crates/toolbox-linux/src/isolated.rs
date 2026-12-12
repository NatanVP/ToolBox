//! Auxiliar isolado comum às ferramentas de arquivos, captura e miniaturas do histórico.
//!
//! O auxiliar é o próprio binário num modo privado (`--toolbox-…-worker`), iniciado num
//! serviço transitório do `systemd --user`: assim não herda o `ProtectSystem=strict` do daemon
//! (precisa gravar ao lado dos arquivos ou na pasta de imagens) e ganha teto de memória, prazo e
//! rede desligada. Nenhum dado do usuário entra no argv; o pedido segue pelo stdin.
//!
//! A primeira linha do auxiliar é uma saudação fixa, escrita já com os limites aplicados.
//! Sem ela, o processo nunca chegou ao código do ToolBox: a falha é do isolamento, não do
//! trabalho. O código de saída do `systemd-run` não distingue os dois casos.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// Prefixo dos temporários de saída; sobras de um auxiliar morto ficam identificáveis.
pub(crate) const PARTIAL_PREFIX: &str = ".toolbox-parcial-";

/// Argumentos literais do `systemd-run`: o executável e o modo vão como argv, sem shell.
pub fn service_argv(executable: &OsStr, mode: &str) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--user",
        "--collect",
        "--quiet",
        "--wait",
        "--pipe",
        "-p",
        "MemoryMax=1G",
        "-p",
        "RuntimeMaxSec=60",
        "-p",
        "NoNewPrivileges=yes",
        "-p",
        "PrivateNetwork=yes",
        "--",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    if mode == THUMB_MODE
        && let Some(value) = args
            .iter_mut()
            .find(|arg| **arg == OsStr::new("RuntimeMaxSec=60"))
    {
        *value = "RuntimeMaxSec=5".into();
    }
    args.push(executable.to_owned());
    args.push(mode.into());
    args
}

/// Auxiliar em execução, com stdin/stdout em pipe e stderr descartado.
pub(crate) struct Helper {
    pub child: Child,
    /// `false` = `systemd-run` ausente e o auxiliar herdou o sandbox do daemon.
    pub by_systemd: bool,
}

/// Inicia o auxiliar `mode` pelo `systemd-run`. Só se o `systemd-run` não existir
/// (`NotFound`) cai para o executável direto, com aviso; qualquer outra falha é erro.
/// O filho lidera o próprio grupo de processos: [`abort`] mata também os descendentes.
pub(crate) fn spawn(mode: &'static str, source: &'static str) -> Result<Helper, &'static str> {
    let exe = std::env::current_exe().map_err(|_| "executável auxiliar indisponível")?;
    let configure = |command: &mut Command| {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
    };
    let mut command = Command::new("systemd-run");
    command.args(service_argv(exe.as_os_str(), mode));
    configure(&mut command);
    match command.spawn() {
        Ok(child) => {
            tracing::info!(source, backend = "systemd-run", "auxiliar iniciado");
            Ok(Helper {
                child,
                by_systemd: true,
            })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            tracing::warn!(
                source,
                backend = "direct",
                "systemd-run ausente; auxiliar herda o sandbox"
            );
            let mut direct = Command::new(exe);
            direct.arg(mode);
            configure(&mut direct);
            let child = direct
                .spawn()
                .map_err(|_| "não foi possível iniciar o auxiliar direto")?;
            Ok(Helper {
                child,
                by_systemd: false,
            })
        }
        Err(_) => Err("não foi possível iniciar systemd-run"),
    }
}

/// Encerra o auxiliar e o seu grupo, e recolhe o filho. Com `systemd-run`, o serviço
/// transitório termina pelo próprio `RuntimeMaxSec`; matar o cliente não o derruba.
pub(crate) fn abort(child: &mut Child) {
    // Só sinaliza o grupo enquanto o líder não foi recolhido: o PID (e o PGID) ainda é dele.
    if matches!(child.try_wait(), Ok(None))
        && let Ok(pid) = i32::try_from(child.id())
    {
        // SAFETY: kill não recebe ponteiros; `-pid` é o grupo criado por `process_group(0)`,
        // cujo líder ainda não foi recolhido, então o número não foi reaproveitado. Se ele
        // morrer depois do try_wait, vira zumbi e segura o PID até o wait abaixo: o daemon
        // não ignora SIGCHLD nem faz waitpid(-1), e `&mut Child` impede outro recolhedor.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Separa o corpo da resposta da saudação. `Err` = o auxiliar nem começou (isolamento).
pub(crate) fn strip_hello<'a>(
    bytes: &'a [u8],
    hello: &[u8],
    by_systemd: bool,
) -> Result<&'a [u8], &'static str> {
    bytes.strip_prefix(hello).ok_or(if by_systemd {
        "isolamento falhou: o systemd-run não iniciou o auxiliar; nada foi processado"
    } else {
        "o auxiliar não iniciou; nada foi processado"
    })
}

/// Entrada do auxiliar: limites aplicados e saudação escrita. Afeta só este processo.
/// `address_space` e `file_size` em bytes; CPU fica em 30 s e core dump desligado.
pub(crate) fn enter_child(hello: &[u8], address_space: u64, file_size: u64) -> io::Result<()> {
    die_with_parent()?;
    // Com o padrão, passar de RLIMIT_FSIZE mata o auxiliar no meio do write e o temporário
    // fica órfão na pasta do usuário; ignorado, o write falha com EFBIG e o Drop do
    // NamedTempFile apaga o parcial.
    ignore_sigxfsz()?;
    for (resource, value) in [
        (libc::RLIMIT_AS, address_space),
        (libc::RLIMIT_CPU, 30),
        (libc::RLIMIT_FSIZE, file_size),
        (libc::RLIMIT_CORE, 0),
    ] {
        set_limit(resource, value)?;
    }
    let mut stdout = io::stdout().lock();
    stdout.write_all(hello)?;
    stdout.flush()
}

/// O auxiliar recebe SIGKILL se o pai morrer: não continua gravando arquivos sozinho.
fn die_with_parent() -> io::Result<()> {
    // SAFETY: getppid não recebe ponteiros e nunca falha.
    let parent = unsafe { libc::getppid() };
    // SAFETY: prctl recebe só a opção e o sinal constantes; afeta apenas este processo.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: como acima. Fecha a corrida: se o pai morreu antes do prctl, o PPID mudou.
    if unsafe { libc::getppid() } != parent || parent == 1 {
        return Err(io::Error::from_raw_os_error(libc::ECHILD));
    }
    Ok(())
}

fn ignore_sigxfsz() -> io::Result<()> {
    // SAFETY: troca a disposição de um sinal por SIG_IGN, sem handler nem ponteiros.
    if unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Limite rígido e flexível iguais: o auxiliar não consegue subi-lo de volta.
fn set_limit(resource: libc::__rlimit_resource_t, value: u64) -> io::Result<()> {
    let limit = libc::rlimit {
        rlim_cur: value,
        rlim_max: value,
    };
    // SAFETY: ponteiro para um rlimit válido na pilha; só roda na entrada privada do
    // auxiliar, antes do parser, sem mudar limites do daemon.
    if unsafe { libc::setrlimit(resource, &limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_arguments_are_literal_and_keep_resource_limits() {
        let args = service_argv(OsStr::new("/tmp/Tool Box;$(id)"), "--toolbox-file-worker");
        let thumb_args = service_argv(OsStr::new("/tmp/toolboxd"), THUMB_MODE);
        assert!(thumb_args.contains(&OsString::from("RuntimeMaxSec=5")));
        assert_eq!(
            args,
            [
                "--user",
                "--collect",
                "--quiet",
                "--wait",
                "--pipe",
                "-p",
                "MemoryMax=1G",
                "-p",
                "RuntimeMaxSec=60",
                "-p",
                "NoNewPrivileges=yes",
                "-p",
                "PrivateNetwork=yes",
                "--",
                "/tmp/Tool Box;$(id)",
                "--toolbox-file-worker"
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn missing_hello_is_an_isolation_failure() {
        assert_eq!(strip_hello(b"oi/1\n{}", b"oi/1\n", true), Ok(&b"{}"[..]));
        assert!(
            strip_hello(b"", b"oi/1\n", true)
                .unwrap_err()
                .contains("isolamento falhou")
        );
        assert!(
            strip_hello(b"{}", b"oi/1\n", false)
                .unwrap_err()
                .contains("não iniciou")
        );
    }

    #[test]
    fn abort_kills_the_whole_group_and_reaps() {
        // Filho que deixa um neto no mesmo grupo; o neto segura o stdout aberto.
        let mut child = Command::new("sh")
            .args(["-c", "sleep 30 & wait"])
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn()
            .expect("sh de teste");
        let mut out = child.stdout.take().expect("stdout");
        let start = std::time::Instant::now();
        abort(&mut child);
        // Com o grupo morto, ninguém mais segura o pipe: a leitura termina logo, sem os 30 s.
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut out, &mut rest).expect("EOF");
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }
}

/// Maior imagem decodificada para miniatura. A memória é só uma linha (decodificação em fluxo);
/// o limite corta o tempo de CPU de uma imagem gigante (ou de um cabeçalho mentiroso).
const THUMB_MAX_PIXELS: u64 = 50_000_000;
/// Limite de alocação do decodificador PNG (buffers de linha).
const THUMB_DECODER_BYTES: usize = 4 * 1024 * 1024;

/// Decodifica um PNG linha a linha, já reduzindo para caber em `side` px (média por caixa em
/// RGBA pré-multiplicado). Só uma linha da imagem existe na memória por vez. PNG entrelaçado
/// usa só o 7º passe do Adam7 (todas as linhas ímpares, largura inteira).
pub(crate) fn decode_thumb(data: &[u8], side: u32) -> Option<tiny_skia::Pixmap> {
    let (w, h) = crate::clip_window::image_dims("image/png", data)?;
    if !valid_thumb_request(data, side) || u64::from(w) * u64::from(h) > THUMB_MAX_PIXELS {
        return None;
    }
    let mut decoder = png::Decoder::new(data);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    decoder.set_limits(png::Limits {
        bytes: THUMB_DECODER_BYTES,
    });
    let mut reader = decoder.read_info().ok()?;
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight {
        return None;
    }
    let channels = match color {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let k = (side as f32 / w.max(h) as f32).min(1.0);
    let tw = ((w as f32 * k).round() as u32).max(1);
    let th = ((h as f32 * k).round() as u32).max(1);
    let col_of: Vec<usize> = (0..w)
        .map(|x| (u64::from(x) * u64::from(tw) / u64::from(w)) as usize)
        .collect();
    let mut sums = vec![[0u64; 4]; (tw * th) as usize];
    let mut counts = vec![0u32; (tw * th) as usize];
    // O crate não expõe a linha nem o passe; as linhas chegam em ordem, então são contadas.
    let (mut plain, mut pass7) = (0u32, 0u32);
    while let Some(row) = reader.next_interlaced_row().ok()? {
        let y = match row.interlace() {
            png::InterlaceInfo::Null(_) => {
                plain += 1;
                plain - 1
            }
            png::InterlaceInfo::Adam7(info) if *info == png::Adam7Info::new(7, pass7, w) => {
                pass7 += 1;
                pass7 * 2 - 1
            }
            _ => continue,
        };
        if y >= h {
            continue;
        }
        let ty = (u64::from(y) * u64::from(th) / u64::from(h)) as usize;
        for (x, px) in row
            .data()
            .chunks_exact(channels)
            .take(w as usize)
            .enumerate()
        {
            let (r, g, b, a) = match *px {
                [v] => (v, v, v, 255),
                [v, a] => (v, v, v, a),
                [r, g, b] => (r, g, b, 255),
                [r, g, b, a] => (r, g, b, a),
                _ => continue,
            };
            let a32 = u64::from(a);
            let i = ty * tw as usize + col_of[x];
            let sum = &mut sums[i];
            sum[0] += u64::from(r) * a32 / 255;
            sum[1] += u64::from(g) * a32 / 255;
            sum[2] += u64::from(b) * a32 / 255;
            sum[3] += a32;
            counts[i] += 1;
        }
    }
    if counts.iter().all(|&c| c == 0) {
        return None;
    }
    let mut rgba = Vec::with_capacity(sums.len() * 4);
    for (sum, &count) in sums.iter().zip(&counts) {
        let n = u64::from(count.max(1));
        rgba.extend(sum.iter().map(|&v| (v / n) as u8));
    }
    tiny_skia::Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(tw, th)?)
}

/// Modo privado: nenhuma inicialização do daemon ocorre no auxiliar de miniaturas.
pub const THUMB_MODE: &str = "--toolbox-thumb-worker";
const THUMB_HELLO: &[u8] = b"toolbox-thumb-worker/1\n";
const MAX_THUMB_SIDE: u32 = 512;
const MAX_THUMB_REPLY: usize = 8 + MAX_THUMB_SIDE as usize * MAX_THUMB_SIDE as usize * 4;

fn valid_thumb_request(data: &[u8], side: u32) -> bool {
    !data.is_empty()
        && data.len() <= crate::clipboard::MAX_IMAGE_BYTES
        && (1..=MAX_THUMB_SIDE).contains(&side)
}

fn parse_thumb_reply(bytes: &[u8], side: u32, by_systemd: bool) -> Option<tiny_skia::Pixmap> {
    if bytes.len() > THUMB_HELLO.len() + MAX_THUMB_REPLY {
        return None;
    }
    let body = strip_hello(bytes, THUMB_HELLO, by_systemd).ok()?;
    let w = u32::from_le_bytes(body.get(..4)?.try_into().ok()?);
    let h = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
    if w == 0 || h == 0 || w > side || h > side || side > MAX_THUMB_SIDE {
        return None;
    }
    let rgba = body.get(8..)?;
    if rgba.len() != w as usize * h as usize * 4
        || rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3].iter().any(|c| *c > p[3]))
    {
        return None;
    }
    tiny_skia::Pixmap::from_vec(rgba.to_vec(), tiny_skia::IntSize::from_wh(w, h)?)
}

/// Executada pela thread de carregamento, com prazo também para escrita/leitura dos pipes.
pub(crate) fn thumbnail(data: &[u8], side: u32) -> Option<tiny_skia::Pixmap> {
    if !valid_thumb_request(data, side) {
        return None;
    }
    let Helper {
        mut child,
        by_systemd,
    } = spawn(THUMB_MODE, "clip_thumbs").ok()?;
    let pipes = child.stdin.take().zip(child.stdout.take());
    let Some((mut input, output)) = pipes else {
        abort(&mut child);
        return None;
    };
    let data = data.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    let io_thread = std::thread::Builder::new()
        .name("toolbox-thumb-pipe".into())
        .spawn(move || {
            let result = (|| -> io::Result<Vec<u8>> {
                input.write_all(&side.to_le_bytes())?;
                input.write_all(&(data.len() as u32).to_le_bytes())?;
                input.write_all(&data)?;
                drop(input);
                let mut bytes = Vec::new();
                output
                    .take((THUMB_HELLO.len() + MAX_THUMB_REPLY + 1) as u64)
                    .read_to_end(&mut bytes)?;
                Ok(bytes)
            })();
            let _ = tx.send(result);
        });
    if io_thread.is_err() {
        abort(&mut child);
        return None;
    }
    let result = rx.recv_timeout(std::time::Duration::from_secs(5));
    let status = if result.is_ok() {
        crate::handy::wait_command(&mut child, std::time::Duration::from_secs(1)).ok()
    } else {
        None
    };
    if !status.is_some_and(|s| s.success()) {
        abort(&mut child);
        return None;
    }
    parse_thumb_reply(&result.ok()?.ok()?, side, by_systemd)
}

fn serve_thumbnail(mut input: impl Read, mut output: impl Write) -> Option<()> {
    let mut header = [0; 8];
    input.read_exact(&mut header).ok()?;
    let side = u32::from_le_bytes(header[..4].try_into().ok()?);
    let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
    if len == 0 || len > crate::clipboard::MAX_IMAGE_BYTES || !(1..=MAX_THUMB_SIDE).contains(&side)
    {
        return None;
    }
    let mut data = Vec::new();
    input.take(len as u64 + 1).read_to_end(&mut data).ok()?;
    if data.len() != len {
        return None;
    }
    let thumb = decode_thumb(&data, side)?;
    output.write_all(&thumb.width().to_le_bytes()).ok()?;
    output.write_all(&thumb.height().to_le_bytes()).ok()?;
    output.write_all(thumb.data()).ok()?;
    output.flush().ok()
}

/// Aplica os limites antes de ler o cabeçalho ou inicializar o decoder PNG.
pub fn thumbnail_child_entry() -> std::process::ExitCode {
    if enter_child(THUMB_HELLO, 1024 * 1024 * 1024, 0).is_ok()
        && serve_thumbnail(io::stdin().lock(), io::stdout().lock()).is_some()
    {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(test)]
mod thumb_tests {
    use super::*;

    #[test]
    fn protocol_rejects_invalid_frames_and_bounds() {
        assert!(!valid_thumb_request(&[1], 0));
        assert!(!valid_thumb_request(&[1], MAX_THUMB_SIDE + 1));
        assert!(!valid_thumb_request(
            &vec![0; crate::clipboard::MAX_IMAGE_BYTES + 1],
            40
        ));
        let mut reply = THUMB_HELLO.to_vec();
        reply.extend(1u32.to_le_bytes());
        reply.extend(1u32.to_le_bytes());
        reply.extend([100, 50, 0, 128]);
        assert!(parse_thumb_reply(&reply, 40, true).is_some());
        assert!(parse_thumb_reply(&reply, 0, true).is_none());
        let mut bad_alpha = reply.clone();
        *bad_alpha.last_mut().unwrap() = 0;
        assert!(parse_thumb_reply(&bad_alpha, 40, true).is_none());
        let mut bad_size = reply.clone();
        bad_size[THUMB_HELLO.len()..THUMB_HELLO.len() + 4].copy_from_slice(&513u32.to_le_bytes());
        assert!(parse_thumb_reply(&bad_size, 40, true).is_none());
        assert!(parse_thumb_reply(&reply[1..], 40, true).is_none());
        assert!(parse_thumb_reply(&reply[..reply.len() - 1], 40, true).is_none());
        reply.push(0);
        assert!(parse_thumb_reply(&reply, 40, true).is_none());
        assert!(serve_thumbnail(&[0u8; 8][..], Vec::new()).is_none());
        assert!(serve_thumbnail(&[1u8; 8][..], Vec::new()).is_none());
    }

    #[test]
    fn thumbnail_protocol_round_trip() {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_image_data(&[200, 100, 0, 128, 200, 100, 0, 128])
                .unwrap();
        }
        let mut request = 1u32.to_le_bytes().to_vec();
        request.extend((png.len() as u32).to_le_bytes());
        request.extend(png);
        let mut reply = THUMB_HELLO.to_vec();
        assert!(serve_thumbnail(&request[..], &mut reply).is_some());
        let thumb = parse_thumb_reply(&reply, 1, true).unwrap();
        assert_eq!(thumb.data(), &[100, 50, 0, 128]);
        request.push(0);
        assert!(serve_thumbnail(&request[..], Vec::new()).is_none());
    }

    #[test]
    fn clip_window_production_has_no_png_decoder() {
        let source = include_str!("clip_window.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(!source.contains("png::"));
        assert!(!source.contains("decode_thumb("));
        assert!(source.contains("crate::isolated::thumbnail(data, side)"));
    }
}

/// Fluxo efêmero controlado pelo medidor: sem shell, disco, stderr ou descendentes órfãos.
pub(crate) fn spawn_stream(mut command: Command) -> io::Result<Child> {
    let parent = std::process::id();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: o hook só chama prctl/getppid/setrlimit (sem alocação ou locks).
    unsafe {
        command.pre_exec(move || {
            die_with_parent()?;
            // Confere também o PID capturado antes do fork: o pai pode morrer antes do hook.
            if libc::getppid() as u32 != parent {
                return Err(io::Error::from_raw_os_error(libc::ECHILD));
            }
            set_limit(libc::RLIMIT_CORE, 0)?;
            set_limit(libc::RLIMIT_FSIZE, 0)
        });
    }
    command.spawn()
}
