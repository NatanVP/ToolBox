//! Imagens/PDF em processo auxiliar com teto de memória, CPU, tamanho e prazo.
//! A thread coordenadora não bloqueia o input/ditado. Nunca registra caminhos ou conteúdo.

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use image::{DynamicImage, ImageDecoder, ImageEncoder};
use lopdf::{Document, Object, ObjectId, dictionary};
use serde::{Deserialize, Serialize};
use toolbox_core::Action;
use toolbox_core::files::{self, FileKind, ImageFormat, ImageOp, MAX_FILE_BYTES, PdfOp};

use crate::clipboard::{FileSource, FileSourceError};
use crate::isolated::{self, PARTIAL_PREFIX};

const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 256 * 1024 * 1024;
const MAX_OUTPUT_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PAGES: usize = 512;
const MAX_REPLY: u64 = 1024 * 1024;
/// Teto da imagem que volta do auxiliar para o clipboard (um PNG de 16 megapixels cabe).
const MAX_CLIP_OUTPUT: u64 = 64 * 1024 * 1024;
/// Primeira linha que o auxiliar escreve, já com os limites aplicados. Sem ela, o processo
/// nunca chegou ao código do ToolBox: a falha é do isolamento (unidade não subiu, exec
/// recusado, gerenciador de usuário inacessível), não do arquivo.
const HELLO: &[u8] = b"toolbox-file-worker/1\n";
/// Modo privado do binário que roda este auxiliar.
pub const WORKER_MODE: &str = "--toolbox-file-worker";
/// Sobras `.toolbox-parcial-*` mais velhas que isto são apagadas.
const STALE_PARTIAL: Duration = Duration::from_secs(60 * 60);
static BUSY: AtomicBool = AtomicBool::new(false);

/// Pedido ao auxiliar: uma linha JSON no stdin; com `image_mime`, os bytes da imagem do
/// clipboard seguem logo depois do `\n` (o JSON compacto nunca tem quebra de linha).
#[derive(Debug, Serialize, Deserialize)]
struct Request {
    action: Action,
    paths: Vec<PathBuf>,
    /// Trabalha sobre a imagem do clipboard (MIME de origem) em vez de arquivos.
    #[serde(default)]
    image_mime: Option<String>,
}
/// Resposta: a saudação, uma linha JSON e, com `image`, os bytes da imagem nova depois do `\n`.
#[derive(Debug, Serialize, Deserialize)]
struct Reply {
    result: Result<FileReport, String>,
    /// Temporários parciais antigos apagados no início do lote (só a contagem).
    #[serde(default)]
    swept: usize,
    /// Formato da imagem devolvida para o clipboard, quando o pedido veio do clipboard.
    #[serde(default)]
    image: Option<ImageFormat>,
}

/// Resultado de uma ferramenta de arquivos.
pub enum FileOutcome {
    /// Arquivos novos gravados ao lado dos originais.
    Files(FileReport),
    /// Imagem do clipboard processada: o chamador a põe no clipboard com `mime`.
    ClipImage {
        mime: &'static str,
        data: Vec<u8>,
        /// Frase fixa para a pílula ("Imagem convertida para JPEG e copiada").
        notice: String,
    },
}
impl std::fmt::Debug for FileOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Files(report) => f.debug_tuple("Files").field(&report.written).finish(),
            Self::ClipImage { mime, data, .. } => f
                .debug_struct("ClipImage")
                .field("mime", mime)
                .field("bytes", &data.len())
                .finish(),
        }
    }
}

/// Só contagens e diretórios para a bandeja; nunca enviar isto ao log.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct FileReport {
    pub written: usize,
    pub failed: usize,
    pub failure_reason: Option<String>,
    pub directories: BTreeSet<PathBuf>,
    /// Nome (só o nome, sem pasta) do primeiro arquivo criado, para a pílula.
    #[serde(default)]
    pub first_name: Option<String>,
}
impl FileReport {
    /// Frase curta da pílula: onde ficou o resultado. Leva no máximo o nome do primeiro
    /// arquivo criado; nunca vai para o log.
    pub fn pill_text(&self) -> String {
        let name = self.first_name.as_deref().unwrap_or("arquivo novo");
        let mut text = if self.written == 1 {
            format!("Criado ao lado do original: {name}")
        } else {
            format!(
                "{} arquivos criados ao lado dos originais ({name}…)",
                self.written
            )
        };
        if self.failed != 0 {
            text.push_str(&format!("; {} falha(s)", self.failed));
        }
        text
    }

    pub fn notice(&self) -> String {
        let location = if self.directories.len() == 1 {
            self.directories
                .first()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else {
            "nas pastas dos originais".into()
        };
        let reason = self
            .failure_reason
            .as_ref()
            .map(|r| format!(" {r}."))
            .unwrap_or_default();
        format!(
            "Arquivos: {} saída(s) em {}; {} falha(s).{} Originais preservados.",
            self.written, location, self.failed, reason
        )
    }
}

/// Uma operação por vez, sem fila ilimitada nem trabalho de codec no worker do ditado.
/// Lê o clipboard: arquivos copiados (`text/uri-list`) geram arquivos novos ao lado dos
/// originais; sem eles, uma imagem copiada (ex.: Meta+Shift+S do Spectacle) é processada e
/// devolvida em [`FileOutcome::ClipImage`] para o chamador pôr no clipboard.
pub fn spawn(
    action: Action,
    done: impl FnOnce(Result<FileOutcome, String>) + Send + 'static,
) -> io::Result<()> {
    action
        .validate()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "opções de arquivo inválidas"))?;
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "uma ferramenta de arquivos já está trabalhando",
        ));
    }
    let result = std::thread::Builder::new()
        .name("toolbox-file-tools".into())
        .spawn(move || {
            struct Release;
            impl Drop for Release {
                fn drop(&mut self) {
                    BUSY.store(false, Ordering::Release);
                }
            }
            let _release = Release;
            let source = crate::clipboard::read_file_source();
            done(run_source(action, source));
        });
    if result.is_err() {
        BUSY.store(false, Ordering::Release);
    }
    result.map(|_| ())
}

/// Leva o que o clipboard deu ao auxiliar. Erros são frases fixas, sem caminhos.
fn run_source(
    action: Action,
    source: Result<FileSource, FileSourceError>,
) -> Result<FileOutcome, String> {
    let pdf = matches!(action, Action::PdfTool { .. });
    match source {
        Ok(FileSource::Uris(text)) => {
            let paths = files::parse_uri_list(&text).map_err(str::to_owned)?;
            let request = Request {
                action,
                paths,
                image_mime: None,
            };
            let (reply, _) = run_worker(&request, None)?;
            reply.result.map(FileOutcome::Files)
        }
        Ok(FileSource::Image { .. }) if pdf => {
            Err("copie os PDFs no Dolphin (o clipboard tem uma imagem)".into())
        }
        Ok(FileSource::Image { mime, data }) => {
            let request = Request {
                action,
                paths: Vec::new(),
                image_mime: Some(mime),
            };
            let (reply, image) = run_worker(&request, Some(data))?;
            reply.result?;
            let format = reply
                .image
                .filter(|_| !image.is_empty())
                .ok_or("o auxiliar não devolveu a imagem")?;
            Ok(FileOutcome::ClipImage {
                mime: format.mime(),
                data: image,
                notice: clip_notice(&request.action, format),
            })
        }
        Err(FileSourceError::Nothing) if pdf => {
            Err("copie os PDFs no Dolphin; o clipboard não tem arquivos".into())
        }
        Err(FileSourceError::Nothing) => Err(
            "copie imagens no Dolphin ou uma imagem (ex.: Meta+Shift+S); o clipboard não tem nenhuma"
                .into(),
        ),
        Err(e) => Err(e.message().into()),
    }
}

/// Frase da pílula para a imagem devolvida ao clipboard.
fn clip_notice(action: &Action, format: ImageFormat) -> String {
    let name = format.label();
    match action {
        Action::ImageTool {
            op: ImageOp::Convert,
            ..
        } => format!("Imagem convertida para {name} e copiada"),
        Action::ImageTool {
            op: ImageOp::Compress,
            ..
        } => format!("Imagem comprimida ({name}) e copiada"),
        Action::ImageTool {
            op: ImageOp::Resize,
            ..
        } => format!("Imagem redimensionada ({name}) e copiada"),
        _ => format!("Imagem sem metadados ({name}) copiada"),
    }
}

fn run_worker(request: &Request, payload: Option<Vec<u8>>) -> Result<(Reply, Vec<u8>), String> {
    let mut data = serde_json::to_vec(request).map_err(|_| "pedido de arquivo inválido")?;
    if data.len() > files::MAX_URI_BYTES
        || payload
            .as_ref()
            .is_some_and(|p| p.len() > crate::clipboard::MAX_TOOL_IMAGE_BYTES)
    {
        return Err("pedido grande demais".into());
    }
    if payload.is_some() {
        data.push(b'\n');
    }
    let isolated::Helper {
        mut child,
        by_systemd,
    } = isolated::spawn(WORKER_MODE, "file_tools")?;
    let Some(output) = child.stdout.take() else {
        isolated::abort(&mut child);
        return Err("saída auxiliar indisponível".into());
    };
    // A leitura começa antes do envio: com a imagem, o pedido passa do buffer do pipe.
    let limit = MAX_REPLY
        + if payload.is_some() {
            MAX_CLIP_OUTPUT
        } else {
            0
        };
    let reader = std::thread::Builder::new()
        .name("toolbox-file-reply".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            output
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        });
    let reader = match reader {
        Ok(reader) => reader,
        Err(_) => {
            isolated::abort(&mut child);
            return Err("não foi possível acompanhar o auxiliar".into());
        }
    };
    // O pedido cabe no limite do protocolo. Em erro, o filho é encerrado e recolhido; fechar
    // o stdin (o `drop` do `input`) marca o fim do pedido.
    let sent = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin indisponível"))
        .and_then(|mut input| {
            input.write_all(&data)?;
            if let Some(payload) = payload {
                input.write_all(&payload)?;
            }
            Ok(())
        });
    drop(data);
    if sent.is_err() {
        isolated::abort(&mut child);
        let _ = reader.join();
        return Err("auxiliar recusou o pedido".into());
    }
    let status = crate::handy::wait_command(&mut child, Duration::from_secs(60));
    if !matches!(&status, Ok(s) if s.success()) {
        isolated::abort(&mut child);
    }
    let bytes = reader
        .join()
        .map_err(|_| "leitura do auxiliar falhou")?
        .map_err(|_| "resposta do auxiliar indisponível")?;
    let (reply, image) = interpret(
        &bytes,
        limit,
        matches!(status, Ok(s) if s.success()),
        by_systemd,
    )?;
    if reply.swept != 0 {
        tracing::info!(
            source = "file_tools",
            removed = reply.swept,
            "temporários parciais antigos removidos"
        );
    }
    // Reaproveita o buffer recebido: não duplica até 64 MiB ao extrair a imagem.
    let offset = bytes.len() - image.len();
    let mut bytes = bytes;
    bytes.drain(..offset);
    Ok((reply, bytes))
}

/// Separa falha do isolamento (o auxiliar nem começou) de falha no arquivo (o auxiliar
/// começou e morreu por limite, ou respondeu erro). O código de saída do systemd-run não
/// basta: ele devolve 1 tanto sem barramento quanto quando o serviço morre por sinal.
/// Devolve a resposta e os bytes que seguem a linha JSON (a imagem para o clipboard).
fn interpret(
    bytes: &[u8],
    limit: u64,
    success: bool,
    by_systemd: bool,
) -> Result<(Reply, &[u8]), String> {
    if bytes.len() as u64 > limit {
        return Err("resposta do auxiliar excedeu o limite".into());
    }
    let body = isolated::strip_hello(bytes, HELLO, by_systemd)?;
    if !success {
        return Err("arquivo recusado: limite de memória/CPU/prazo ou formato inválido".into());
    }
    let (json, tail) = split_line(body);
    if json.len() as u64 > MAX_REPLY || tail.len() as u64 > MAX_CLIP_OUTPUT {
        return Err("resposta do auxiliar excedeu o limite".into());
    }
    let reply =
        serde_json::from_slice::<Reply>(json).map_err(|_| "resposta do auxiliar inválida")?;
    if reply.image.is_some() != !tail.is_empty() || (reply.image.is_some() && reply.result.is_err())
    {
        return Err("resposta do auxiliar inválida".into());
    }
    Ok((reply, tail))
}

/// Separa a primeira linha (JSON) do resto; sem `\n`, tudo é a linha.
fn split_line(bytes: &[u8]) -> (&[u8], &[u8]) {
    match bytes.iter().position(|&b| b == b'\n') {
        Some(i) => (&bytes[..i], &bytes[i + 1..]),
        None => (bytes, &[]),
    }
}

/// Entrada privada do mesmo binário, antes de inicializar daemon, logs, clipboard ou input.
/// Usada somente pelo coordenador; erros nunca imprimem caminhos nem detalhes do parser.
pub fn child_entry() -> std::process::ExitCode {
    if isolated::enter_child(HELLO, 1024 * 1024 * 1024, MAX_FILE_BYTES).is_err() {
        return std::process::ExitCode::FAILURE;
    }
    let mut stdout = io::stdout().lock();
    let mut data = Vec::new();
    let mut swept = 0;
    let mut image = None;
    let limit = files::MAX_URI_BYTES + 1 + crate::clipboard::MAX_TOOL_IMAGE_BYTES;
    let result = io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| "pedido de arquivo ilegível".to_owned())
        .and_then(|_| {
            let (json, payload) = split_line(&data);
            if data.len() > limit
                || json.len() > files::MAX_URI_BYTES
                || payload.len() > crate::clipboard::MAX_TOOL_IMAGE_BYTES
            {
                return Err("pedido grande demais".into());
            }
            let request = serde_json::from_slice::<Request>(json)
                .map_err(|_| "pedido de arquivo inválido".to_owned())?;
            Ok((request, payload))
        })
        .and_then(|(request, payload)| {
            if let Some(mime) = &request.image_mime {
                let converted =
                    std::panic::catch_unwind(|| process_clip_image(&request.action, mime, payload))
                        .unwrap_or_else(|_| {
                            Err("imagem corrompida ou estrutura não suportada".into())
                        })?;
                image = Some(converted);
                return Ok(FileReport {
                    written: 1,
                    ..FileReport::default()
                });
            }
            if !payload.is_empty() {
                return Err("pedido de arquivo com bytes inesperados".into());
            }
            swept = sweep_partials(&request.paths);
            std::panic::catch_unwind(|| process(&request.action, &request.paths))
                .unwrap_or_else(|_| Err("arquivo corrompido ou estrutura não suportada".into()))
        });
    let reply = Reply {
        result,
        swept,
        image: image.as_ref().map(|(format, _)| *format),
    };
    let written = serde_json::to_writer(&mut stdout, &reply).is_ok()
        && match &image {
            Some((_, bytes)) => stdout
                .write_all(b"\n")
                .and_then(|_| stdout.write_all(bytes))
                .is_ok(),
            None => true,
        }
        && stdout.flush().is_ok();
    if written {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

/// Apaga, nas pastas de saída do lote, sobras `.toolbox-parcial-*` com mais de 1 h deixadas
/// por um auxiliar morto (OOM, CPU, prazo). Só arquivo regular do próprio usuário; `lstat`
/// nunca segue links e `unlink` de um link trocado no meio apagaria só o link. Falhas são
/// ignoradas: limpeza nunca impede a operação. Devolve só a contagem.
pub(crate) fn sweep_partials(paths: &[PathBuf]) -> usize {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid não recebe ponteiros e nunca falha.
    let uid = unsafe { libc::geteuid() };
    let now = std::time::SystemTime::now();
    let dirs: BTreeSet<&Path> = paths
        .iter()
        .filter(|p| p.is_absolute())
        .filter_map(|p| p.parent())
        .collect();
    let mut removed = 0;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry
                .file_name()
                .as_encoded_bytes()
                .starts_with(PARTIAL_PREFIX.as_bytes())
            {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            let old = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age > STALE_PARTIAL);
            if meta.file_type().is_file()
                && meta.uid() == uid
                && old
                && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

fn error(message: &'static str) -> String {
    message.to_owned()
}

/// Só arquivo regular, sem seguir symlinks ou aguardar FIFO/dispositivo. A leitura também
/// tem teto: tamanho obtido antes não impede que outro processo aumente o arquivo depois.
fn read_input(path: &Path) -> Result<Vec<u8>, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| error("não foi possível abrir arquivo regular (links não são aceitos)"))?;
    let metadata = file
        .metadata()
        .map_err(|_| error("não foi possível verificar o arquivo"))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(error("arquivo não regular ou maior que 200 MiB"));
    }
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| error("falha na leitura do arquivo"))?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(error("arquivo maior que 200 MiB"));
    }
    Ok(data)
}

struct Output {
    bytes: u64,
    report: FileReport,
}
impl Output {
    /// A escrita fica num temporário na mesma pasta; publicação exclusiva evita corridas,
    /// symlinks e saída parcialmente codificada. Falha não toca no original/existente.
    fn write(
        &mut self,
        input: &Path,
        label: &str,
        extension: &str,
        encode: impl FnOnce(&mut File) -> Result<(), String>,
    ) -> Result<(), String> {
        let parent = input.parent().ok_or("arquivo sem pasta")?;
        // Saída com as permissões do original (nunca mais abertas; umask ainda se aplica):
        // o padrão 0600 do tempfile escondia de outros usuários o que o original mostrava.
        // Prefixo reconhecível: se o auxiliar for morto (memória/CPU/prazo), o temporário
        // órfão fica identificável como sobra do ToolBox.
        let mode = std::fs::symlink_metadata(input)
            .map(|m| m.permissions().mode() & 0o666)
            .unwrap_or(0o600);
        let mut temp = tempfile::Builder::new()
            .prefix(PARTIAL_PREFIX)
            .permissions(std::fs::Permissions::from_mode(mode))
            .tempfile_in(parent)
            .map_err(|_| error("pasta sem permissão para criar saída"))?;
        encode(temp.as_file_mut())?;
        let size = temp
            .as_file()
            .metadata()
            .map_err(|_| error("saída indisponível"))?
            .len();
        if size > MAX_FILE_BYTES || self.bytes.saturating_add(size) > MAX_OUTPUT_BYTES {
            return Err(error("saídas excederiam o limite do lote"));
        }
        temp.as_file()
            .sync_all()
            .map_err(|_| error("falha ao concluir saída"))?;
        for _ in 0..100 {
            let target =
                files::output_path(input, label, extension, |p| p.symlink_metadata().is_ok())
                    .map_err(str::to_owned)?;
            match temp.persist_noclobber(&target) {
                Ok(_) => {
                    self.bytes += size;
                    self.report.written += 1;
                    if self.report.first_name.is_none() {
                        self.report.first_name =
                            target.file_name().map(|n| n.to_string_lossy().into_owned());
                    }
                    self.report.directories.insert(parent.to_owned());
                    return Ok(());
                }
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.file,
                Err(_) => return Err(error("não foi possível publicar saída sem sobrescrever")),
            }
        }
        Err(error("pasta mudou durante a criação; tente novamente"))
    }
}

/// Interface síncrona de codec: chamada no auxiliar limitado. Testes só usam dados próprios.
fn process(action: &Action, paths: &[PathBuf]) -> Result<FileReport, String> {
    action.validate()?;
    if paths.is_empty() || paths.len() > files::MAX_FILES {
        return Err(error("copie de 1 a 128 arquivos no Dolphin"));
    }
    if paths.iter().any(|p| !p.is_absolute()) {
        return Err(error("só caminhos absolutos são aceitos"));
    }
    let mut output = Output {
        bytes: 0,
        report: FileReport::default(),
    };
    let mut total = 0_u64;
    let mut first_error = None;
    match action {
        Action::ImageTool { .. } => {
            for path in paths {
                let result = read_input(path).and_then(|data| {
                    total = total.saturating_add(data.len() as u64);
                    if total > MAX_BATCH_BYTES {
                        return Err(error("lote maior que 256 MiB"));
                    }
                    image_tool(path, &data, action, &mut output)
                });
                if let Err(e) = result {
                    output.report.failed += 1;
                    first_error.get_or_insert(e);
                }
            }
        }
        Action::PdfTool { op: PdfOp::Merge } => {
            if paths.len() < 2 {
                return Err(error("juntar PDF exige pelo menos dois arquivos"));
            }
            let mut docs = Vec::new();
            for path in paths {
                let data = read_input(path)?;
                total = total.saturating_add(data.len() as u64);
                if total > MAX_BATCH_BYTES {
                    return Err(error("lote PDF maior que 256 MiB"));
                }
                docs.push(load_pdf(path, &data)?);
            }
            let mut doc = merge_pdfs(docs)?;
            write_pdf(&mut output, &paths[0], "unido", &mut doc)?;
        }
        Action::PdfTool { op } => {
            for path in paths {
                let result = read_input(path).and_then(|data| {
                    total = total.saturating_add(data.len() as u64);
                    if total > MAX_BATCH_BYTES {
                        return Err(error("lote PDF maior que 256 MiB"));
                    }
                    let mut doc = load_pdf(path, &data)?;
                    match op {
                        PdfOp::Split => {
                            let pages: Vec<u32> = doc.get_pages().into_keys().collect();
                            for page in &pages {
                                let mut single = doc.clone();
                                single.delete_pages(
                                    &pages
                                        .iter()
                                        .copied()
                                        .filter(|p| p != page)
                                        .collect::<Vec<_>>(),
                                );
                                write_pdf(
                                    &mut output,
                                    path,
                                    &format!("página {page}"),
                                    &mut single,
                                )?;
                            }
                        }
                        PdfOp::Rotate => {
                            for id in doc.get_pages().into_values() {
                                let angle = inherited_rotation(&doc, id)?;
                                doc.get_object_mut(id)
                                    .and_then(Object::as_dict_mut)
                                    .map_err(|_| error("página PDF corrompida"))?
                                    .set("Rotate", (angle + 90).rem_euclid(360));
                            }
                            write_pdf(&mut output, path, "girado", &mut doc)?;
                        }
                        PdfOp::Merge => unreachable!("merge tratado no ramo anterior"),
                    }
                    Ok(())
                });
                if let Err(e) = result {
                    output.report.failed += 1;
                    first_error.get_or_insert(e);
                }
            }
        }
        _ => return Err(error("ação não é ferramenta de arquivos")),
    }
    if output.report.written == 0 {
        return Err(first_error.unwrap_or_else(|| error("nenhum arquivo compatível")));
    }
    output.report.failure_reason = first_error;
    Ok(output.report)
}

fn image_tool(
    path: &Path,
    data: &[u8],
    action: &Action,
    output: &mut Output,
) -> Result<(), String> {
    let Some(FileKind::Image(source)) = files::detect_kind(path, data) else {
        return Err(error("imagem inválida: extensão e assinatura não conferem"));
    };
    let job = transform_image(source, data, action)?;
    output.write(path, job.label, job.target.extension(), |file| {
        job.encode(file)
    })
}

/// A imagem do clipboard: o MIME diz o formato e a assinatura precisa conferir. Devolve o
/// formato e os bytes da imagem nova, que voltam ao clipboard; nada é gravado em disco.
fn process_clip_image(
    action: &Action,
    mime: &str,
    data: &[u8],
) -> Result<(ImageFormat, Vec<u8>), String> {
    action.validate()?;
    let source =
        ImageFormat::from_mime(mime).ok_or_else(|| error("formato de imagem não suportado"))?;
    // A extensão é a do MIME: assim `detect_kind` confere a assinatura dos bytes.
    let probe = PathBuf::from(format!("clipboard.{}", source.extension()));
    if files::detect_kind(&probe, data) != Some(FileKind::Image(source)) {
        return Err(error(
            "imagem do clipboard não confere com o formato anunciado",
        ));
    }
    let job = transform_image(source, data, action)?;
    let mut bytes = Vec::new();
    job.encode(&mut bytes)?;
    if bytes.len() as u64 > MAX_CLIP_OUTPUT {
        return Err(error("imagem resultante passa de 64 MiB"));
    }
    Ok((job.target, bytes))
}

/// Imagem já decodificada e transformada, pronta para codificar no formato de saída.
struct ImageJob {
    image: DynamicImage,
    target: ImageFormat,
    quality: Option<u8>,
    label: &'static str,
}

fn transform_image(source: ImageFormat, data: &[u8], action: &Action) -> Result<ImageJob, String> {
    let Action::ImageTool {
        op,
        format,
        quality,
        max_width,
        percent,
    } = *action
    else {
        return Err(error("ação não é ferramenta de imagem"));
    };
    let codec = match source {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Webp => image::ImageFormat::WebP,
    };
    let mut reader = image::ImageReader::with_format(BufReader::new(io::Cursor::new(data)), codec);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .map_err(|_| error("imagem corrompida ou acima dos limites de decodificação"))?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || decoder.total_bytes() > MAX_DECODE_BYTES
    {
        return Err(error("imagem excede 16 megapixels ou 64 MiB decodificados"));
    }
    let orientation = decoder
        .orientation()
        .map_err(|_| error("metadados de orientação inválidos"))?;
    let mut image = DynamicImage::from_decoder(decoder)
        .map_err(|_| error("imagem corrompida durante a decodificação"))?;
    image.apply_orientation(orientation);
    if op == ImageOp::Resize {
        let (w, h) = (image.width(), image.height());
        let target = max_width.map(|n| n.min(w)).unwrap_or_else(|| {
            (u64::from(w) * u64::from(percent.unwrap_or(100)) / 100).max(1) as u32
        });
        let height = (u64::from(h) * u64::from(target) / u64::from(w)).max(1) as u32;
        image = image.resize_exact(target, height, image::imageops::FilterType::Lanczos3);
    }
    let target = if op == ImageOp::Compress {
        ImageFormat::Jpeg
    } else {
        format.unwrap_or(source)
    };
    let label = match op {
        ImageOp::Convert => "convertida",
        ImageOp::Compress => "comprimida",
        ImageOp::Resize => "redimensionada",
        ImageOp::StripMetadata => "sem metadados",
    };
    Ok(ImageJob {
        image,
        target,
        quality,
        label,
    })
}

impl ImageJob {
    /// Codifica sem metadados (os encoders não copiam EXIF/GPS).
    fn encode(&self, out: impl Write) -> Result<(), String> {
        let image = &self.image;
        let result = match self.target {
            ImageFormat::Jpeg => {
                // JPEG não tem alpha: compõe sobre branco em vez de descartar transparência.
                let mut rgb = image::RgbImage::new(image.width(), image.height());
                for (dst, src) in rgb.pixels_mut().zip(image.to_rgba8().pixels()) {
                    let a = u32::from(src[3]);
                    for c in 0..3 {
                        dst[c] = ((u32::from(src[c]) * a + 255 * (255 - a) + 127) / 255) as u8;
                    }
                }
                image::codecs::jpeg::JpegEncoder::new_with_quality(out, self.quality.unwrap_or(85))
                    .encode_image(&DynamicImage::ImageRgb8(rgb))
            }
            ImageFormat::Png => image::codecs::png::PngEncoder::new_with_quality(
                out,
                image::codecs::png::CompressionType::Best,
                image::codecs::png::FilterType::Adaptive,
            )
            .write_image(
                image.to_rgba8().as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            ),
            ImageFormat::Webp => image::codecs::webp::WebPEncoder::new_lossless(out).write_image(
                image.to_rgba8().as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgba8,
            ),
        };
        result.map_err(|_| error("falha ao codificar imagem; saída não publicada"))
    }
}

fn load_pdf(path: &Path, data: &[u8]) -> Result<Document, String> {
    if files::detect_kind(path, data) != Some(FileKind::Pdf) {
        return Err(error("PDF inválido: extensão e assinatura não conferem"));
    }
    let doc = Document::load_mem(data)
        .map_err(|_| error("PDF corrompido, criptografado ou não suportado"))?;
    if doc.is_encrypted() {
        return Err(error("PDF criptografado não é aceito"));
    }
    let count = doc.get_pages().len();
    if count == 0 || count > MAX_PAGES || doc.objects.len() > 100_000 {
        return Err(error(
            "PDF vazio ou acima do limite de 512 páginas/100 mil objetos",
        ));
    }
    Ok(doc)
}
fn write_pdf(
    output: &mut Output,
    path: &Path,
    label: &str,
    doc: &mut Document,
) -> Result<(), String> {
    doc.prune_objects();
    output.write(path, label, "pdf", |file| {
        doc.save_to(file).map_err(|_| error("falha ao gravar PDF"))
    })
}
fn merge_pdfs(docs: Vec<Document>) -> Result<Document, String> {
    let mut merged = Document::with_version("1.7");
    let root = merged.new_object_id();
    let mut kids = Vec::<Object>::new();
    let mut count = 0;
    for mut doc in docs {
        count += doc.get_pages().len();
        if count > MAX_PAGES {
            return Err(error("PDF unido excederia 512 páginas"));
        }
        doc.renumber_objects_with(merged.max_id + 1);
        let pages = doc
            .catalog()
            .and_then(|c| c.get(b"Pages"))
            .and_then(Object::as_reference)
            .map_err(|_| error("árvore de páginas inválida"))?;
        // Mantém a árvore original: Resources, MediaBox, CropBox e Rotate herdados continuam
        // ligados às próprias páginas. A ordem de Kids é a ordem recebida no URI-list.
        doc.get_object_mut(pages)
            .and_then(Object::as_dict_mut)
            .map_err(|_| error("árvore de páginas inválida"))?
            .set("Parent", root);
        kids.push(pages.into());
        merged.max_id = doc.max_id;
        merged.objects.extend(doc.objects);
    }
    merged.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count as i64 }.into(),
    );
    let catalog = merged.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    merged.trailer.set("Root", catalog);
    Ok(merged)
}
fn inherited_rotation(doc: &Document, mut id: ObjectId) -> Result<i64, String> {
    let mut seen = BTreeSet::new();
    for _ in 0..64 {
        if !seen.insert(id) {
            return Err(error("ciclo na árvore de páginas PDF"));
        }
        let dict = doc
            .get_dictionary(id)
            .map_err(|_| error("página PDF inválida"))?;
        if let Ok(value) = dict.get(b"Rotate") {
            let value = doc
                .dereference(value)
                .and_then(|(_, o)| o.as_i64())
                .map_err(|_| error("rotação PDF inválida"))?;
            if value % 90 != 0 {
                return Err(error("rotação PDF não é múltiplo de 90 graus"));
            }
            return Ok(value.rem_euclid(360));
        }
        let Ok(parent) = dict.get(b"Parent") else {
            return Ok(0);
        };
        id = parent
            .as_reference()
            .map_err(|_| error("árvore PDF inválida"))?;
    }
    Err(error("árvore PDF profunda demais"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;
    use tempfile::TempDir;

    fn action(op: ImageOp, format: Option<ImageFormat>) -> Action {
        Action::ImageTool {
            op,
            format,
            quality: None,
            max_width: None,
            percent: None,
        }
    }
    fn image_fixture(dir: &TempDir, name: &str) -> PathBuf {
        let path = dir.path().join(name);
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            80,
            40,
            image::Rgba([30, 80, 120, 128]),
        ));
        image
            .save_with_format(&path, image::ImageFormat::Png)
            .expect("fixture válida");
        path
    }
    fn outputs(dir: &TempDir, label: &str) -> Vec<PathBuf> {
        let mut paths = std::fs::read_dir(dir.path())
            .expect("fixture válida")
            .map(|e| e.expect("fixture válida").path())
            .filter(|p| {
                p.file_name()
                    .expect("fixture válida")
                    .to_string_lossy()
                    .contains(label)
            })
            .collect::<Vec<_>>();
        paths.sort();
        paths
    }
    #[test]
    fn converts_all_formats_and_preserves_original_and_colliding_output() {
        let dir = TempDir::new().expect("fixture válida");
        let input = image_fixture(&dir, "entrada.png");
        let original = std::fs::read(&input).expect("fixture válida");
        let occupied = dir.path().join("entrada (convertida).webp");
        std::fs::write(&occupied, b"nao sobrescrever").expect("fixture válida");
        for format in [ImageFormat::Jpeg, ImageFormat::Webp, ImageFormat::Png] {
            let report = process(
                &action(ImageOp::Convert, Some(format)),
                std::slice::from_ref(&input),
            )
            .expect("fixture válida");
            assert_eq!(report.written, 1);
            assert_eq!(report.failed, 0);
        }
        assert_eq!(std::fs::read(&input).expect("fixture válida"), original);
        assert_eq!(
            std::fs::read(&occupied).expect("fixture válida"),
            b"nao sobrescrever"
        );
        let webp = dir.path().join("entrada (convertida) 1.webp");
        assert_eq!(
            image::open(webp).expect("fixture válida").dimensions(),
            (80, 40)
        );
        // Também decodifica JPEG e WebP como entrada, não só PNG.
        for path in [
            dir.path().join("entrada (convertida).jpg"),
            dir.path().join("entrada (convertida) 1.webp"),
        ] {
            process(&action(ImageOp::Convert, Some(ImageFormat::Png)), &[path])
                .expect("fixture válida");
        }
    }
    #[test]
    fn resizes_by_width_and_percent_without_upscaling() {
        let dir = TempDir::new().expect("fixture válida");
        let input = image_fixture(&dir, "foto.png");
        for (width, percent, expected) in [
            (Some(20), None, (20, 10)),
            (None, Some(50), (40, 20)),
            (Some(200), None, (80, 40)),
        ] {
            let job = Action::ImageTool {
                op: ImageOp::Resize,
                format: Some(ImageFormat::Webp),
                quality: None,
                max_width: width,
                percent,
            };
            process(&job, std::slice::from_ref(&input)).expect("fixture válida");
            let last = outputs(&dir, "redimensionada")
                .into_iter()
                .find(|p| image::open(p).expect("fixture válida").dimensions() == expected);
            assert!(last.is_some(), "dimensão {expected:?}");
        }
    }
    #[test]
    fn compression_quality_changes_output_and_flattens_transparency_on_white() {
        let dir = TempDir::new().expect("fixture válida");
        let input = image_fixture(&dir, "foto.png");
        for quality in [20, 95] {
            process(
                &Action::ImageTool {
                    op: ImageOp::Compress,
                    format: None,
                    quality: Some(quality),
                    max_width: None,
                    percent: None,
                },
                std::slice::from_ref(&input),
            )
            .expect("fixture válida");
        }
        let files = outputs(&dir, "comprimida");
        assert_eq!(files.len(), 2);
        assert_ne!(
            std::fs::read(&files[0]).expect("fixture válida"),
            std::fs::read(&files[1]).expect("fixture válida")
        );
        let pixel = image::open(&files[0])
            .expect("fixture válida")
            .to_rgb8()
            .get_pixel(0, 0)
            .0;
        assert!(pixel[0] > 120 && pixel[1] > 150 && pixel[2] > 170);
    }
    #[test]
    fn reencode_removes_real_exif_gps_segment_and_keeps_dimensions() {
        let dir = TempDir::new().expect("fixture válida");
        let input = dir.path().join("gps.jpg");
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&DynamicImage::new_rgb8(32, 16))
            .expect("fixture válida");
        // TIFF little-endian: IFD0 aponta para GPS IFD (tag 0x8825); GPSVersionID inline.
        let exif: &[u8] = b"Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x25\x88\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0\x01\0\0\0\x01\0\x04\0\0\0\x02\x03\0\0\0\0\0\0";
        let mut segment = vec![0xff, 0xe1];
        segment.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        segment.extend_from_slice(exif);
        jpeg.splice(2..2, segment);
        std::fs::write(&input, &jpeg).expect("fixture válida");
        let mut decoder =
            image::codecs::jpeg::JpegDecoder::new(io::Cursor::new(&jpeg)).expect("fixture válida");
        assert!(decoder.exif_metadata().expect("fixture válida").is_some());
        process(
            &action(ImageOp::StripMetadata, None),
            std::slice::from_ref(&input),
        )
        .expect("fixture válida");
        let result = std::fs::read(&outputs(&dir, "sem metadados")[0]).expect("fixture válida");
        let mut decoder = image::codecs::jpeg::JpegDecoder::new(io::Cursor::new(&result))
            .expect("fixture válida");
        assert!(decoder.exif_metadata().expect("fixture válida").is_none());
        assert_eq!(decoder.dimensions(), (32, 16));
        assert_eq!(std::fs::read(&input).expect("fixture válida"), jpeg);
    }
    #[test]
    fn corrupt_mismatched_oversized_and_nonregular_inputs_are_clear_errors() {
        let dir = TempDir::new().expect("fixture válida");
        let path = dir.path().join("ruim.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\ntruncado").expect("fixture válida");
        let error = process(
            &action(ImageOp::Convert, Some(ImageFormat::Png)),
            std::slice::from_ref(&path),
        )
        .unwrap_err();
        assert!(error.contains("corrompida"));
        assert!(outputs(&dir, "convertida").is_empty());
        let sparse = dir.path().join("grande.png");
        File::create(&sparse)
            .expect("fixture válida")
            .set_len(MAX_FILE_BYTES + 1)
            .expect("fixture válida");
        assert!(read_input(&sparse).unwrap_err().contains("200 MiB"));
        assert!(read_input(dir.path()).is_err());
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(&path, &link).expect("fixture válida");
        assert!(read_input(&link).is_err());
    }
    #[test]
    fn malicious_png_dimensions_are_rejected_before_pixel_allocation() {
        let dir = TempDir::new().expect("fixture válida");
        let path = dir.path().join("bomba.png");
        // Encoder só escreve um cabeçalho com dimensões enormes; nenhum buffer de pixels.
        let file = File::create(&path).expect("fixture válida");
        let encoder = png::Encoder::new(file, 30_000, 30_000);
        let writer = encoder.write_header().expect("fixture válida");
        writer.finish().expect("fixture válida");
        assert!(process(&action(ImageOp::Convert, Some(ImageFormat::Png)), &[path]).is_err());
        assert!(outputs(&dir, "convertida").is_empty());
    }
    fn pdf_fixture(path: &Path, pages: usize, width: i64, rotation: i64) {
        let mut doc = Document::with_version("1.5");
        let parent = doc.new_object_id();
        let mut kids = Vec::<Object>::new();
        for _ in 0..pages {
            let id = doc.add_object(dictionary! { "Type" => "Page", "Parent" => parent });
            kids.push(id.into());
        }
        doc.objects.insert(
            parent,
            dictionary! { "Type" => "Pages", "Count" => pages as i64, "Kids" => kids,
            "MediaBox" => vec![0.into(), 0.into(), width.into(), 800.into()], "Rotate" => rotation,
            "Resources" => dictionary! {} }
            .into(),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
        doc.trailer.set("Root", root);
        doc.save(path).expect("fixture válida");
    }
    fn inherited_width(doc: &Document, mut id: ObjectId) -> i64 {
        loop {
            let dict = doc.get_dictionary(id).expect("fixture válida");
            if let Ok(Object::Array(boxes)) = dict.get(b"MediaBox") {
                return boxes[2].as_i64().expect("fixture válida");
            }
            id = dict
                .get(b"Parent")
                .expect("fixture válida")
                .as_reference()
                .expect("fixture válida");
        }
    }
    #[test]
    fn pdf_merge_preserves_selection_order_and_inherited_page_attributes() {
        let dir = TempDir::new().expect("fixture válida");
        let a = dir.path().join("z.pdf");
        let b = dir.path().join("a.pdf");
        pdf_fixture(&a, 2, 410, 90);
        pdf_fixture(&b, 3, 620, 180);
        let original = std::fs::read(&a).expect("fixture válida");
        let occupied = dir.path().join("z (unido).pdf");
        std::fs::write(&occupied, b"existente").expect("fixture válida");
        let report = process(&Action::PdfTool { op: PdfOp::Merge }, &[a.clone(), b])
            .expect("fixture válida");
        assert_eq!(report.written, 1);
        let doc = Document::load(dir.path().join("z (unido) 1.pdf")).expect("fixture válida");
        let pages = doc.get_pages();
        assert_eq!(pages.len(), 5);
        assert_eq!(
            pages
                .values()
                .map(|id| inherited_width(&doc, *id))
                .collect::<Vec<_>>(),
            [410, 410, 620, 620, 620]
        );
        assert_eq!(
            inherited_rotation(&doc, pages[&1]).expect("fixture válida"),
            90
        );
        assert_eq!(
            inherited_rotation(&doc, pages[&5]).expect("fixture válida"),
            180
        );
        assert_eq!(std::fs::read(&a).expect("fixture válida"), original);
        assert_eq!(
            std::fs::read(&occupied).expect("fixture válida"),
            b"existente"
        );
    }
    #[test]
    fn pdf_split_and_rotate_keep_page_count_and_inherited_rotation() {
        let dir = TempDir::new().expect("fixture válida");
        let input = dir.path().join("doc.pdf");
        pdf_fixture(&input, 3, 500, 270);
        let split = process(
            &Action::PdfTool { op: PdfOp::Split },
            std::slice::from_ref(&input),
        )
        .expect("fixture válida");
        assert_eq!(split.written, 3);
        for page in outputs(&dir, "página") {
            let doc = Document::load(page).expect("fixture válida");
            assert_eq!(doc.get_pages().len(), 1);
        }
        process(
            &Action::PdfTool { op: PdfOp::Rotate },
            std::slice::from_ref(&input),
        )
        .expect("fixture válida");
        let doc = Document::load(&outputs(&dir, "girado")[0]).expect("fixture válida");
        assert_eq!(doc.get_pages().len(), 3);
        for id in doc.get_pages().into_values() {
            assert_eq!(inherited_rotation(&doc, id).expect("fixture válida"), 0);
        }
    }
    #[test]
    fn bad_pdf_is_not_published_and_batch_reports_partial_success() {
        let dir = TempDir::new().expect("fixture válida");
        let bad = dir.path().join("ruim.pdf");
        std::fs::write(&bad, b"%PDF-1.7\ncorrompido").expect("fixture válida");
        assert!(
            process(&Action::PdfTool { op: PdfOp::Rotate }, &[bad])
                .unwrap_err()
                .contains("corrompido")
        );
        let good = image_fixture(&dir, "boa.png");
        let bad = dir.path().join("ruim.png");
        std::fs::write(&bad, "não é imagem").expect("fixture válida");
        let report = process(
            &action(ImageOp::Convert, Some(ImageFormat::Webp)),
            &[bad, good],
        )
        .expect("fixture válida");
        assert_eq!((report.written, report.failed), (1, 1));
        assert_eq!(outputs(&dir, "convertida").len(), 1);
    }
    #[test]
    fn concurrent_publication_keeps_both_outputs_without_overwrite() {
        let dir = TempDir::new().expect("pasta de teste");
        let input = dir.path().join("original.png");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for content in [b"primeiro".as_slice(), b"segundo".as_slice()] {
                let input = &input;
                let barrier = &barrier;
                scope.spawn(move || {
                    let mut output = Output {
                        bytes: 0,
                        report: FileReport::default(),
                    };
                    output
                        .write(input, "nova", "png", |file| {
                            file.write_all(content).expect("saída de teste");
                            barrier.wait();
                            Ok(())
                        })
                        .expect("publicação exclusiva");
                });
            }
        });
        let mut contents = outputs(&dir, "nova")
            .iter()
            .map(|p| std::fs::read(p).expect("saída"))
            .collect::<Vec<_>>();
        contents.sort();
        assert_eq!(contents, [b"primeiro".to_vec(), b"segundo".to_vec()]);
        assert!(!input.exists());
    }

    #[test]
    fn output_never_gets_wider_permissions_than_the_original() {
        let dir = TempDir::new().expect("fixture válida");
        let input = image_fixture(&dir, "privada.png");
        std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o600))
            .expect("fixture válida");
        process(
            &action(ImageOp::Convert, Some(ImageFormat::Webp)),
            std::slice::from_ref(&input),
        )
        .expect("fixture válida");
        let out = &outputs(&dir, "convertida")[0];
        let mode = std::fs::metadata(out).expect("saída").permissions().mode() & 0o777;
        assert_eq!(mode & !0o600, 0, "modo {mode:o}");
        assert!(
            !std::fs::read_dir(dir.path())
                .expect("fixture válida")
                .any(|e| {
                    e.expect("entrada")
                        .file_name()
                        .to_string_lossy()
                        .starts_with(".toolbox-parcial-")
                })
        );
    }

    #[test]
    fn sweep_removes_only_old_regular_partials_without_following_links() {
        let dir = TempDir::new().expect("fixture válida");
        let outside = TempDir::new().expect("fixture válida");
        let old = std::time::SystemTime::now() - Duration::from_secs(2 * 60 * 60);
        let make = |name: &str, age: std::time::SystemTime| {
            let path = dir.path().join(name);
            File::create(&path)
                .expect("fixture válida")
                .set_modified(age)
                .expect("fixture válida");
            path
        };
        let stale = make(".toolbox-parcial-velho", old);
        let fresh = make(".toolbox-parcial-novo", std::time::SystemTime::now());
        let unrelated = make(".tmp-velho", old);
        let target = outside.path().join(".toolbox-parcial-alvo");
        File::create(&target)
            .expect("fixture válida")
            .set_modified(old)
            .expect("fixture válida");
        let link = dir.path().join(".toolbox-parcial-link");
        std::os::unix::fs::symlink(&target, &link).expect("fixture válida");
        std::fs::create_dir(dir.path().join(".toolbox-parcial-pasta")).expect("fixture válida");
        let input = dir.path().join("foto.png");
        assert_eq!(sweep_partials(&[input.clone(), input]), 1);
        assert!(!stale.exists());
        assert!(fresh.exists() && unrelated.exists() && target.exists());
        assert!(link.symlink_metadata().is_ok());
        assert!(dir.path().join(".toolbox-parcial-pasta").is_dir());
    }

    #[test]
    fn missing_hello_is_isolation_failure_not_file_failure() {
        let reply = |body: &str| [HELLO, body.as_bytes()].concat();
        let ok = r#"{"result":{"Ok":{"written":1,"failed":0,"failure_reason":null,"directories":[]}},"swept":2}"#;
        let bytes = reply(ok);
        let (parsed, tail) = interpret(&bytes, MAX_REPLY, true, true).expect("resposta válida");
        assert_eq!(parsed.swept, 2);
        assert!(tail.is_empty() && parsed.image.is_none());
        assert_eq!(parsed.result.expect("ok").written, 1);
        // Unidade não subiu (sem barramento, exec recusado): nem a saudação chegou.
        let e = interpret(b"", MAX_REPLY, false, true).unwrap_err();
        assert!(e.contains("isolamento falhou"), "{e}");
        assert!(
            interpret(b"", MAX_REPLY, false, false)
                .unwrap_err()
                .contains("não iniciou")
        );
        // O auxiliar começou e morreu por limite: culpa do arquivo, não do isolamento.
        let e = interpret(HELLO, MAX_REPLY, false, true).unwrap_err();
        assert!(e.contains("limite de memória"), "{e}");
        assert!(
            interpret(&reply("lixo"), MAX_REPLY, true, true)
                .unwrap_err()
                .contains("inválida")
        );
        // Imagem para o clipboard: os bytes seguem a linha JSON, mesmo com `\n` no meio.
        let with_image = [
            HELLO,
            br#"{"result":{"Ok":{"written":1,"failed":0,"failure_reason":null,"directories":[]}},"image":"jpeg"}"#,
            b"\n\xff\xd8\n\xff",
        ]
        .concat();
        let (parsed, tail) =
            interpret(&with_image, MAX_REPLY, true, true).expect("resposta válida");
        assert_eq!(parsed.image, Some(ImageFormat::Jpeg));
        assert_eq!(tail, b"\xff\xd8\n\xff");
        assert!(
            interpret(&with_image, 8, true, true)
                .unwrap_err()
                .contains("limite")
        );
    }

    #[test]
    fn reply_rejects_unannounced_missing_or_oversized_data() {
        let plain = br#"{"result":{"Err":"recusado"}}"#;
        let unexpected = [HELLO, plain, b"\nx"].concat();
        assert!(interpret(&unexpected, MAX_REPLY, true, true).is_err());
        let missing = [HELLO, br#"{"result":{"Err":"recusado"},"image":"png"}"#].concat();
        assert!(interpret(&missing, MAX_REPLY, true, true).is_err());
        // Pouco mais de 1 MiB basta para testar o limite independente da linha JSON.
        let mut oversized = HELLO.to_vec();
        oversized.extend_from_slice(plain);
        oversized.resize(HELLO.len() + MAX_REPLY as usize + 1, b' ');
        assert!(interpret(&oversized, MAX_REPLY + MAX_CLIP_OUTPUT, true, true).is_err());
    }

    #[test]
    fn clipboard_image_is_converted_in_memory_and_checked_against_its_mime() {
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            40,
            20,
            image::Rgba([200, 10, 10, 255]),
        ))
        .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("fixture válida");
        for (format, codec) in [
            (ImageFormat::Jpeg, image::ImageFormat::Jpeg),
            (ImageFormat::Webp, image::ImageFormat::WebP),
            (ImageFormat::Png, image::ImageFormat::Png),
        ] {
            let (got, bytes) =
                process_clip_image(&action(ImageOp::Convert, Some(format)), "image/png", &png)
                    .expect("conversão");
            assert_eq!(got, format);
            assert_eq!(image::guess_format(&bytes).expect("formato"), codec);
            assert_eq!(
                image::load_from_memory(&bytes)
                    .expect("decodifica")
                    .dimensions(),
                (40, 20)
            );
        }
        let resize = Action::ImageTool {
            op: ImageOp::Resize,
            format: None,
            quality: None,
            max_width: None,
            percent: Some(50),
        };
        let (got, bytes) = process_clip_image(&resize, "image/png", &png).expect("redução");
        assert_eq!(got, ImageFormat::Png);
        assert_eq!(
            image::load_from_memory(&bytes)
                .expect("decodifica")
                .dimensions(),
            (20, 10)
        );
        // MIME e assinatura precisam conferir; MIME desconhecido é recusado.
        let convert = action(ImageOp::Convert, Some(ImageFormat::Jpeg));
        assert!(process_clip_image(&convert, "image/jpeg", &png).is_err());
        assert!(process_clip_image(&convert, "image/bmp", &png).is_err());
    }

    #[test]
    fn clipboard_source_errors_name_the_real_cause() {
        let image = action(ImageOp::Convert, Some(ImageFormat::Jpeg));
        let pdf = Action::PdfTool { op: PdfOp::Merge };
        let e = run_source(pdf.clone(), Err(FileSourceError::Nothing)).unwrap_err();
        assert!(e.contains("copie os PDFs no Dolphin"), "{e}");
        let e = run_source(
            pdf,
            Ok(FileSource::Image {
                mime: "image/png".into(),
                data: vec![1],
            }),
        )
        .unwrap_err();
        assert!(e.contains("copie os PDFs"), "{e}");
        let e = run_source(image.clone(), Err(FileSourceError::Nothing)).unwrap_err();
        assert!(e.contains("imagem"), "{e}");
        let e = run_source(image, Err(FileSourceError::TimedOut)).unwrap_err();
        assert_eq!(e, FileSourceError::TimedOut.message());
        assert_eq!(
            clip_notice(
                &action(ImageOp::Convert, Some(ImageFormat::Jpeg)),
                ImageFormat::Jpeg
            ),
            "Imagem convertida para JPEG e copiada"
        );
    }

    #[test]
    fn pill_text_says_where_the_files_are() {
        let mut report = FileReport {
            written: 1,
            first_name: Some("foto (convertida).jpg".into()),
            ..FileReport::default()
        };
        assert_eq!(
            report.pill_text(),
            "Criado ao lado do original: foto (convertida).jpg"
        );
        report.written = 2;
        report.failed = 1;
        assert_eq!(
            report.pill_text(),
            "2 arquivos criados ao lado dos originais (foto (convertida).jpg…); 1 falha(s)"
        );
    }

    #[test]
    fn failed_encoder_never_publishes_partial_output() {
        let dir = TempDir::new().expect("fixture válida");
        let input = dir.path().join("arquivo.pdf");
        let mut output = Output {
            bytes: 0,
            report: FileReport::default(),
        };
        assert!(
            output
                .write(&input, "teste", "pdf", |file| {
                    file.write_all(b"parcial").expect("fixture válida");
                    Err("codec falhou".into())
                })
                .is_err()
        );
        assert_eq!(
            std::fs::read_dir(dir.path())
                .expect("fixture válida")
                .count(),
            0
        );
    }
}
