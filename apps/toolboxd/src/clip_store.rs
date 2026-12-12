//! Persistência opt-in do histórico de clipboard (`[clipboard] persist = true`).
//!
//! Diretório `$XDG_DATA_HOME/toolbox/clipboard/` (0700) com:
//! - `index.tsv` (0600): formato próprio, de texto e versionado. A 1ª linha é
//!   `TBCLIP 1`; cada linha seguinte é uma entrada com campos separados por TAB:
//!   `id  criado_ms  usado_ms  flags  app  tipo  dados`. `flags` é `f` (favorito)
//!   ou `-`; `app` vazio = desconhecido. `tipo`: `t` texto curto embutido (`dados` =
//!   texto escapado), `T` texto longo em blob (`dados` = bytes), `i` imagem em blob
//!   (`dados` = `mime<TAB>bytes`). Escapes: `\\`, `\t`, `\n`, `\r`.
//! - `blobs/<id>.txt|png|jpg` (0600): textos longos e imagens, um arquivo por entrada.
//!   Imagens acima de [`PERSIST_IMAGE_MAX`] não vão para o disco (ficam só na memória).
//!
//! A 2ª linha, `#next_id<TAB>n`, guarda o próximo id: ids nunca são reaproveitados.
//!
//! Gravação atômica (arquivo temporário exclusivo + `rename`), blobs inclusive: um blob
//! que este processo não gravou nem leu é sempre sobrescrito. Blobs sem entrada são
//! apagados. Na leitura, entradas comuns acima de `max_total_mib` ficam de fora;
//! favoritos contam só para `max_favorites_mib`. Uma linha ilegível (blob ausente,
//! campo inválido) ou um favorito acima do teto não é perdido: a linha e o blob voltam
//! intactos a cada gravação, até um "limpar". Sem SQLite: poucas centenas de entradas, reescritas
//! inteiras, não justificam a dependência. O conteúdo nunca vai para o log.

use std::{
    collections::HashSet,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use toolbox_core::clip_history::{Capture, ClipHistory, ClipboardConfig, Content, Entry};
use toolbox_linux::clipboard::{ClipEvent, MAX_IMAGE_BYTES, MAX_TEXT_BYTES};

const HEADER: &str = "TBCLIP 1";
/// Linha opcional logo depois do cabeçalho: o próximo id (ids nunca se repetem).
const NEXT_ID_PREFIX: &str = "#next_id\t";
const INDEX: &str = "index.tsv";
const BLOBS: &str = "blobs";
/// Textos até este tamanho ficam embutidos no índice.
const INLINE_MAX: usize = 4096;
/// Imagens maiores ficam só na memória: a persistência não guarda capturas de tela grandes.
pub const PERSIST_IMAGE_MAX: usize = 1024 * 1024;
/// O índice nunca passa disto (≈ 5000 entradas × texto curto); maior = corrompido.
const MAX_INDEX_BYTES: u64 = 32 * 1024 * 1024;

/// Converte um evento do monitor numa cópia do histórico (texto tem preferência
/// sobre imagem). `app` = `app_id` da janela ativa (KWin), se conhecido.
pub fn capture_from_event(event: ClipEvent, app: Option<String>) -> Option<Capture> {
    let content = match (event.text, event.image) {
        (Some(text), _) => Content::Text(text),
        (None, Some((mime, data))) => Content::Image {
            mime,
            data: Arc::from(data),
        },
        (None, None) if event.secret => Content::Text(String::new()),
        (None, None) => return None,
    };
    Some(Capture {
        content,
        app,
        secret_hint: event.secret,
    })
}

/// `$XDG_DATA_HOME/toolbox/clipboard` (ou `~/.local/share/...`).
pub fn default_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
        })?;
    Some(base.join("toolbox").join("clipboard"))
}

/// O índice em `dir` existe e é de outra versão (ou ilegível): não pode ser apagado nem
/// sobrescrito sem um pedido explícito. Não cria nada.
pub fn foreign_index(dir: &Path) -> bool {
    let Ok(file) = open_regular(&dir.join(INDEX), MAX_INDEX_BYTES) else {
        return false;
    };
    let mut first = String::new();
    BufReader::new(file.take(64)).read_line(&mut first).is_err()
        || first.trim_end_matches('\n') != HEADER
}

/// Uma linha do índice que não deu para ler (blob ausente ou ilegível, campo inválido,
/// tamanho acima do limite): volta intacta a cada gravação, com seus blobs, até um
/// "limpar". O `Debug` nunca mostra a linha (ela tem conteúdo copiado).
struct Preserved {
    id: Option<u64>,
    line: Vec<u8>,
}

impl std::fmt::Debug for Preserved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Preserved")
            .field("id", &self.id)
            .field("bytes", &self.line.len())
            .finish()
    }
}

/// Resultado da leitura de uma linha do índice.
enum Parsed {
    Entry(Entry, Option<String>),
    /// Fora do orçamento de `max_total_mib`: sai como sairia pelo limite em memória.
    OverBudget,
    /// Ilegível: preservada no disco.
    Unreadable,
}

#[derive(Debug)]
pub struct ClipStore {
    dir: PathBuf,
    preserved: Vec<Preserved>,
    /// Blobs cujo conteúdo este processo gravou ou leu. Qualquer outro arquivo com o
    /// mesmo nome é sobrescrito (gravação atômica): um blob velho nunca é confiado
    /// só pelo tamanho.
    known_blobs: HashSet<String>,
}

impl ClipStore {
    /// Cria (ou corrige para 0700) o diretório e `blobs/`. Recusa link simbólico.
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        let store = Self {
            dir,
            preserved: Vec::new(),
            known_blobs: HashSet::new(),
        };
        private_dir(&store.dir)?;
        private_dir(&store.blobs())?;
        Ok(store)
    }

    fn blobs(&self) -> PathBuf {
        self.dir.join(BLOBS)
    }

    /// Lê o histórico. Sem índice = histórico vazio; versão desconhecida = erro (o
    /// arquivo não é tocado). Devolve também quantas entradas ficaram de fora.
    ///
    /// Favoritos não contam para `max_total_mib` (eles nunca saem por limite), só para o
    /// teto próprio, `max_favorites_mib`. Linhas ilegíveis e favoritos acima do teto
    /// ficam preservados no disco. O próximo id vem da linha `#next_id` e de todos os ids
    /// do índice, lidos ou não: um id nunca é reaproveitado.
    pub fn load(
        &mut self,
        config: ClipboardConfig,
        now_ms: u64,
    ) -> io::Result<(ClipHistory, usize)> {
        self.preserved.clear();
        self.known_blobs.clear();
        let path = self.dir.join(INDEX);
        let file = match open_regular(&path, MAX_INDEX_BYTES) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok((ClipHistory::new(config), 0));
            }
            Err(e) => return Err(e),
        };
        let mut lines = BufReader::new(file.take(MAX_INDEX_BYTES)).split(b'\n');
        match lines.next().transpose()? {
            Some(header) if header == HEADER.as_bytes() => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "índice do histórico com versão desconhecida",
                ));
            }
        }
        let mut budget = config.max_total_bytes();
        let mut favorites_budget = config.max_favorites_bytes();
        let mut next_id = 1u64;
        let mut entries = Vec::new();
        let mut skipped = 0;
        for line in lines {
            let line = line?;
            if line.is_empty() {
                continue;
            }
            if let Some(value) = line.strip_prefix(NEXT_ID_PREFIX.as_bytes()) {
                if let Some(n) = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok()) {
                    next_id = next_id.max(n);
                }
                continue;
            }
            let id = leading_id(&line);
            if let Some(id) = id {
                next_id = next_id.max(id.saturating_add(1));
            }
            let parsed = match std::str::from_utf8(&line) {
                Ok(text) => self.parse_entry(text, budget, favorites_budget),
                Err(_) => Parsed::Unreadable,
            };
            match parsed {
                Parsed::Entry(entry, blob) => {
                    let len = entry.content.len();
                    if entry.favorite {
                        favorites_budget -= len;
                    } else {
                        budget -= len;
                    }
                    self.known_blobs.extend(blob);
                    entries.push(entry);
                }
                Parsed::OverBudget => skipped += 1,
                Parsed::Unreadable => {
                    skipped += 1;
                    self.preserved.push(Preserved { id, line });
                }
            }
        }
        let mut history = ClipHistory::with_entries(config, entries, now_ms);
        history.reserve_ids(next_id);
        Ok((history, skipped))
    }

    /// `budget`/`favorites_budget`: bytes que ainda cabem para entradas comuns e favoritas.
    fn parse_entry(&self, line: &str, budget: usize, favorites_budget: usize) -> Parsed {
        self.parse_fields(line, budget, favorites_budget)
            .unwrap_or(Parsed::Unreadable)
    }

    /// `None` = ilegível. Um blob acima do orçamento nem é lido.
    fn parse_fields(&self, line: &str, budget: usize, favorites_budget: usize) -> Option<Parsed> {
        let mut fields = line.split('\t');
        let id: u64 = fields.next()?.parse().ok()?;
        let created: u64 = fields.next()?.parse().ok()?;
        let used: u64 = fields.next()?.parse().ok()?;
        let favorite = match fields.next()? {
            "f" => true,
            "-" => false,
            _ => return None,
        };
        let budget = if favorite { favorites_budget } else { budget };
        // Favorito nunca é descartado em silêncio: acima do teto, fica preservado no disco.
        let over = if favorite {
            Parsed::Unreadable
        } else {
            Parsed::OverBudget
        };
        let app = unescape(fields.next()?)?;
        let app = (!app.is_empty()).then_some(app);
        let (content, blob) = match fields.next()? {
            "t" => (Content::Text(unescape(fields.next()?)?), None),
            "T" => {
                let len: usize = fields.next()?.parse().ok()?;
                if len > MAX_TEXT_BYTES {
                    return None;
                }
                if len > budget {
                    return Some(over);
                }
                let name = format!("{id}.txt");
                let bytes = self.read_blob(&name, len)?;
                (Content::Text(String::from_utf8(bytes).ok()?), Some(name))
            }
            "i" => {
                let mime = fields.next()?.to_owned();
                let ext = image_ext(&mime)?;
                let len: usize = fields.next()?.parse().ok()?;
                if len > MAX_IMAGE_BYTES {
                    return None;
                }
                if len > budget {
                    return Some(over);
                }
                let name = format!("{id}.{ext}");
                let data = self.read_blob(&name, len)?;
                let content = Content::Image {
                    mime,
                    data: Arc::from(data),
                };
                (content, Some(name))
            }
            _ => return None,
        };
        if fields.next().is_some() {
            return None;
        }
        if content.len() > budget {
            return Some(over);
        }
        let entry = Entry::restore(id, content, app, created, used, favorite);
        Some(Parsed::Entry(entry, blob))
    }

    fn read_blob(&self, name: &str, len: usize) -> Option<Vec<u8>> {
        let file = open_regular(&self.blobs().join(name), len as u64).ok()?;
        let mut bytes = Vec::with_capacity(len);
        file.take(len as u64 + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() == len).then_some(bytes)
    }

    /// Grava o histórico inteiro: blobs novos, índice atômico (com as linhas preservadas e
    /// o próximo id), e apaga blobs órfãos.
    pub fn save(&mut self, history: &ClipHistory) -> io::Result<()> {
        let blobs = self.blobs();
        let ids: HashSet<u64> = history.entries().iter().map(|e| e.id).collect();
        let next_id = self
            .preserved
            .iter()
            .filter_map(|p| p.id)
            .map(|id| id.saturating_add(1))
            .fold(history.next_id(), u64::max);
        let mut index = format!("{HEADER}\n{NEXT_ID_PREFIX}{next_id}\n").into_bytes();
        let mut keep = HashSet::new();
        for entry in history.entries() {
            let app = entry.app.as_deref().map(escape).unwrap_or_default();
            let flags = if entry.favorite { "f" } else { "-" };
            let body = match &entry.content {
                Content::Text(text) if text.len() <= INLINE_MAX => format!("t\t{}", escape(text)),
                Content::Text(text) => {
                    let name = format!("{}.txt", entry.id);
                    self.write_blob(&blobs, &name, text.as_bytes())?;
                    keep.insert(name);
                    format!("T\t{}", text.len())
                }
                Content::Image { mime, data } => {
                    let Some(ext) = image_ext(mime) else {
                        continue;
                    };
                    if data.len() > PERSIST_IMAGE_MAX {
                        continue;
                    }
                    let name = format!("{}.{ext}", entry.id);
                    self.write_blob(&blobs, &name, data)?;
                    keep.insert(name);
                    format!("i\t{}\t{}", escape(mime), data.len())
                }
            };
            index.extend_from_slice(
                format!(
                    "{}\t{}\t{}\t{flags}\t{app}\t{body}\n",
                    entry.id, entry.created_ms, entry.used_ms
                )
                .as_bytes(),
            );
        }
        for preserved in &self.preserved {
            if preserved.id.is_some_and(|id| ids.contains(&id)) {
                continue;
            }
            index.extend_from_slice(&preserved.line);
            index.push(b'\n');
            if let Some(id) = preserved.id {
                keep.extend(["txt", "png", "jpg"].map(|ext| format!("{id}.{ext}")));
            }
        }
        write_atomic(&self.dir, INDEX, &index)?;
        self.remove_blobs_except(&keep)
    }

    /// Grava o blob, a menos que este processo já o tenha gravado ou lido (o conteúdo de
    /// um id nunca muda e ids não se repetem).
    fn write_blob(&mut self, blobs: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
        if self.known_blobs.contains(name) {
            return Ok(());
        }
        write_atomic(blobs, name, bytes)?;
        self.known_blobs.insert(name.to_owned());
        Ok(())
    }

    /// "Limpar histórico" no disco: apaga o índice e todos os blobs, preservados inclusive.
    pub fn clear(&mut self) -> io::Result<()> {
        self.preserved.clear();
        match fs::remove_file(self.dir.join(INDEX)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.remove_blobs_except(&HashSet::new())
    }

    fn remove_blobs_except(&mut self, keep: &HashSet<String>) -> io::Result<()> {
        self.known_blobs.retain(|name| keep.contains(name));
        for item in fs::read_dir(self.blobs())? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !keep.contains(name) && item.file_type()?.is_file() {
                fs::remove_file(item.path())?;
            }
        }
        Ok(())
    }
}

/// Id no começo de uma linha de entrada (antes do primeiro TAB), se legível.
fn leading_id(line: &[u8]) -> Option<u64> {
    let end = line.iter().position(|b| *b == b'\t').unwrap_or(line.len());
    std::str::from_utf8(&line[..end]).ok()?.parse().ok()
}

fn image_ext(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        _ => None,
    }
}

/// Diretório 0700, nunca um link simbólico.
fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(io::Error::other(
            "diretório do histórico não é um diretório",
        ));
    }
    if meta.permissions().mode() & 0o777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Abre um arquivo regular (não link) de até `max` bytes.
fn open_regular(path: &Path, max: u64) -> io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "arquivo do histórico inválido",
        ));
    }
    File::open(path)
}

/// Grava `dir/name` com 0600 por arquivo temporário exclusivo + `rename`.
fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp.{}", std::process::id()));
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()? {
            '\\' => '\\',
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            _ => return None,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::clip_history::PushOutcome;

    /// Diretório temporário removido no fim (o daemon não tem `tempfile`).
    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "toolbox-clipstore-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn text(t: &str) -> Capture {
        Capture {
            content: Content::Text(t.into()),
            app: Some("org.kde.kate".into()),
            secret_hint: false,
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("metadata").permissions().mode() & 0o777
    }

    #[test]
    fn roundtrip_with_escapes_blobs_favorites_and_permissions() {
        let tmp = TempDir::new("roundtrip");
        let dir = tmp.0.join("toolbox/clipboard");
        let mut store = ClipStore::open(dir.clone()).expect("abre");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        h.push(text("linha 1\nlinha\t2 \\ fim\r"), 1);
        let long = "ç".repeat(INLINE_MAX);
        h.push(text(&long), 2);
        let (PushOutcome::Added(img), _) = h.push(
            Capture {
                content: Content::Image {
                    mime: "image/png".into(),
                    data: Arc::from(&b"\x89PNG fake"[..]),
                },
                app: None,
                secret_hint: false,
            },
            3,
        ) else {
            panic!("imagem não entrou");
        };
        h.toggle_favorite(img);
        store.save(&h).expect("grava");

        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(BLOBS)), 0o700);
        assert_eq!(mode(&dir.join(INDEX)), 0o600);
        assert_eq!(mode(&dir.join(BLOBS).join("2.txt")), 0o600);
        assert_eq!(mode(&dir.join(BLOBS).join(format!("{img}.png"))), 0o600);

        let (loaded, skipped) = store.load(ClipboardConfig::default(), 4).expect("lê");
        assert_eq!(skipped, 0);
        assert_eq!(loaded.entries(), h.entries());
    }

    #[test]
    fn save_removes_orphan_blobs_and_clear_wipes_everything() {
        let tmp = TempDir::new("orphans");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        let (PushOutcome::Added(id), _) = h.push(text(&"x".repeat(INLINE_MAX + 1)), 1) else {
            panic!("não entrou");
        };
        store.save(&h).expect("grava");
        let blob = tmp.0.join(BLOBS).join(format!("{id}.txt"));
        assert!(blob.exists());
        h.remove(id);
        store.save(&h).expect("grava");
        assert!(!blob.exists());
        h.push(text(&"y".repeat(INLINE_MAX + 1)), 2);
        store.save(&h).expect("grava");
        store.clear().expect("limpa");
        assert!(!tmp.0.join(INDEX).exists());
        assert_eq!(fs::read_dir(tmp.0.join(BLOBS)).expect("dir").count(), 0);
        let (empty, _) = store.load(ClipboardConfig::default(), 3).expect("lê");
        assert!(empty.entries().is_empty());
    }

    #[test]
    fn load_skips_bad_lines_missing_blobs_and_over_budget() {
        let tmp = TempDir::new("bad");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let big = vec![0u8; 2 * 1024 * 1024];
        fs::write(tmp.0.join(BLOBS).join("5.png"), &big).expect("blob");
        fs::write(
            tmp.0.join(INDEX),
            format!(
                "{HEADER}\n\
                 1\t10\t10\t-\t\tt\tok\n\
                 lixo\n\
                 2\t10\t10\tx\t\tt\tflag ruim\n\
                 3\t10\t10\t-\t\tt\tescape ruim \\q\n\
                 4\t10\t10\t-\t\tT\t9000\n\
                 5\t10\t10\t-\t\ti\timage/png\t{}\n\
                 6\t10\t10\t-\t\tt\tcampo\textra\n",
                big.len()
            ),
        )
        .expect("índice");
        let config = ClipboardConfig {
            max_total_mib: 1,
            ..ClipboardConfig::default()
        };
        let (h, skipped) = store.load(config, 11).expect("lê");
        assert_eq!(h.entries().len(), 1);
        assert_eq!(skipped, 6);
    }

    #[test]
    fn unknown_version_is_an_error_and_keeps_the_file() {
        let tmp = TempDir::new("version");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        fs::write(tmp.0.join(INDEX), "TBCLIP 2\n").expect("índice");
        let error = store
            .load(ClipboardConfig::default(), 0)
            .expect_err("versão futura");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(tmp.0.join(INDEX).exists());
    }

    #[test]
    fn open_fixes_permissions_and_refuses_symlink() {
        let tmp = TempDir::new("perms");
        fs::create_dir_all(&tmp.0).expect("dir");
        fs::set_permissions(&tmp.0, fs::Permissions::from_mode(0o755)).expect("chmod");
        ClipStore::open(tmp.0.clone()).expect("abre");
        assert_eq!(mode(&tmp.0), 0o700);
        let link = tmp.0.join("link");
        std::os::unix::fs::symlink(tmp.0.join(BLOBS), &link).expect("link");
        assert!(ClipStore::open(link).is_err());
    }

    #[test]
    fn capture_from_event_prefers_text_and_keeps_secret_hint() {
        let event = |text: Option<&str>, image: bool, secret| ClipEvent {
            mimes: vec![],
            text: text.map(Into::into),
            image: image.then(|| ("image/png".into(), vec![1, 2])),
            secret,
        };
        let c = capture_from_event(event(Some("oi"), true, false), None).expect("captura");
        assert_eq!(c.content, Content::Text("oi".into()));
        let c = capture_from_event(event(None, true, false), None).expect("captura");
        assert!(matches!(c.content, Content::Image { .. }));
        assert!(capture_from_event(event(None, false, false), None).is_none());
        let c = capture_from_event(event(None, false, true), None).expect("segredo");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        assert!(matches!(h.push(c, 1).0, PushOutcome::Ignored(_)));
    }

    #[test]
    fn large_images_stay_in_memory_only() {
        let tmp = TempDir::new("bigimage");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        let image = |len: usize| Capture {
            content: Content::Image {
                mime: "image/png".into(),
                data: Arc::from(vec![7u8; len]),
            },
            app: None,
            secret_hint: false,
        };
        h.push(image(PERSIST_IMAGE_MAX + 1), 1);
        h.push(image(16), 2);
        store.save(&h).expect("grava");
        let (loaded, _) = store.load(ClipboardConfig::default(), 3).expect("lê");
        assert_eq!(loaded.entries().len(), 1);
        assert_eq!(loaded.total_bytes(), 16);
        assert_eq!(fs::read_dir(tmp.0.join(BLOBS)).expect("blobs").count(), 1);
    }

    #[test]
    fn foreign_index_detects_other_versions_without_creating_anything() {
        let tmp = TempDir::new("foreign");
        assert!(!foreign_index(&tmp.0));
        assert!(!tmp.0.exists());
        fs::create_dir_all(&tmp.0).expect("dir");
        fs::write(tmp.0.join(INDEX), "TBCLIP 1\n").expect("índice");
        assert!(!foreign_index(&tmp.0));
        fs::write(tmp.0.join(INDEX), "TBCLIP 2\n").expect("índice");
        assert!(foreign_index(&tmp.0));
    }

    fn favorite(h: &mut ClipHistory, t: &str, now: u64) -> u64 {
        let (PushOutcome::Added(id), _) = h.push(text(t), now) else {
            panic!("não entrou");
        };
        assert!(h.toggle_favorite(id));
        id
    }

    #[test]
    fn favorites_load_outside_the_total_budget() {
        let tmp = TempDir::new("favbudget");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let config = ClipboardConfig {
            max_total_mib: 1,
            max_favorites_mib: 2,
            ..ClipboardConfig::default()
        };
        let mut h = ClipHistory::new(config.clone());
        let big = "f".repeat(900 * 1024);
        let fav = favorite(&mut h, &big, 1);
        h.push(text(&"c".repeat(900 * 1024)), 2);
        assert_eq!(h.entries().len(), 2, "favoritos não contam para o limite");
        store.save(&h).expect("grava");
        let (loaded, skipped) = store.load(config, 3).expect("lê");
        assert_eq!(skipped, 0);
        assert_eq!(loaded.entries().len(), 2);
        assert!(loaded.get(fav).expect("favorito").favorite);
    }

    #[test]
    fn unreadable_lines_and_favorites_over_their_cap_survive_a_save() {
        let tmp = TempDir::new("preserve");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        let fav = favorite(&mut h, &"g".repeat(INLINE_MAX + 10), 1);
        let (PushOutcome::Added(broken), _) = h.push(text(&"q".repeat(INLINE_MAX + 20)), 2) else {
            panic!("não entrou");
        };
        h.push(text("comum"), 3);
        store.save(&h).expect("grava");
        // Blob truncado: a linha fica ilegível, mas não pode sumir do disco.
        let broken_blob = tmp.0.join(BLOBS).join(format!("{broken}.txt"));
        fs::write(&broken_blob, "curto").expect("trunca");
        let small = ClipboardConfig {
            max_favorites_mib: 1,
            ..ClipboardConfig::default()
        };
        let fav_blob = tmp.0.join(BLOBS).join(format!("{fav}.txt"));
        let (loaded, skipped) = store.load(small.clone(), 4).expect("lê");
        assert_eq!(skipped, 1, "só o blob truncado");
        assert_eq!(loaded.entries().len(), 2);
        let mut loaded = loaded;
        let novo = loaded.push(text("novo"), 5).0;
        let PushOutcome::Added(novo) = novo else {
            panic!("não entrou");
        };
        assert!(novo > broken, "id da linha ilegível não é reaproveitado");
        store.save(&loaded).expect("grava");
        assert!(broken_blob.exists(), "blob da linha ilegível mantido");
        assert!(fav_blob.exists());
        let index = fs::read_to_string(tmp.0.join(INDEX)).expect("índice");
        assert!(index.lines().any(|l| l.starts_with(&format!("{broken}\t"))));

        // Favorito maior que o teto do load: fica preservado no disco, não é apagado.
        store.clear().expect("limpa");
        let mut h = ClipHistory::new(ClipboardConfig {
            max_favorites_mib: 4,
            ..ClipboardConfig::default()
        });
        let big = favorite(&mut h, &"h".repeat(1024 * 1024 + 1), 6);
        store.save(&h).expect("grava");
        let big_blob = tmp.0.join(BLOBS).join(format!("{big}.txt"));
        let (loaded, skipped) = store.load(small, 7).expect("lê");
        assert_eq!((loaded.entries().len(), skipped), (0, 1));
        store.save(&loaded).expect("grava");
        assert!(big_blob.exists(), "favorito acima do teto não é perdido");
        store.clear().expect("limpa");
        assert!(!big_blob.exists(), "limpar apaga também o preservado");
    }

    #[test]
    fn next_id_is_persisted_and_stale_blobs_are_overwritten() {
        let tmp = TempDir::new("nextid");
        let mut store = ClipStore::open(tmp.0.clone()).expect("abre");
        let mut h = ClipHistory::new(ClipboardConfig::default());
        h.push(text("a"), 1);
        let (PushOutcome::Added(last), _) = h.push(text("b"), 2) else {
            panic!("não entrou");
        };
        h.remove(last);
        store.save(&h).expect("grava");
        let mut fresh = ClipStore::open(tmp.0.clone()).expect("abre");
        let (mut loaded, _) = fresh.load(ClipboardConfig::default(), 3).expect("lê");
        assert_eq!(loaded.next_id(), last + 1, "o id removido não volta");

        // Um blob velho com o nome e o tamanho do novo nunca é confiado.
        let long = "n".repeat(INLINE_MAX + 1);
        let (PushOutcome::Added(id), _) = loaded.push(text(&long), 4) else {
            panic!("não entrou");
        };
        let blob = tmp.0.join(BLOBS).join(format!("{id}.txt"));
        fs::write(&blob, "v".repeat(long.len())).expect("blob velho");
        fresh.save(&loaded).expect("grava");
        assert_eq!(fs::read_to_string(&blob).expect("blob"), long);
        assert_eq!(mode(&blob), 0o600);
    }

    #[test]
    fn escape_roundtrip() {
        for s in ["", "a\\b", "\t\n\r", "fim\\", "ação"] {
            assert_eq!(unescape(&escape(s)).as_deref(), Some(s));
        }
        assert_eq!(unescape("termina em \\"), None);
    }
}
