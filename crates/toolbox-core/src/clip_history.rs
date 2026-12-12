//! Histórico de clipboard, parte pura: deduplicação, favoritos, pesquisa, limites,
//! expiração e filtros (app excluído, dica de segredo, padrão de segredo, seleção
//! transitória do ditado e restauração do Handy).
//!
//! Sem relógio nem disco: o chamador passa `now_ms` (Unix, em ms) e a persistência
//! fica no daemon (`apps/toolboxd/src/clip_store.rs`). O conteúdo nunca vai para o
//! log; quem chama registra só o [`PushOutcome`].

use std::{
    collections::hash_map::{DefaultHasher, RandomState},
    hash::{BuildHasher, Hash, Hasher},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::profile::glob_match;

/// Faixa aceita para `max_entries`.
pub const MAX_ENTRIES_RANGE: std::ops::RangeInclusive<usize> = 1..=5000;
/// Teto de `max_total_mib` (o histórico vive na memória do daemon).
pub const MAX_TOTAL_MIB: u32 = 512;
/// Padrão de `max_favorites_mib`.
pub const DEFAULT_FAVORITES_MIB: u32 = 32;
/// Janela em que a seleção do ditado e a restauração do Handy são ignoradas.
pub const TRANSIENT_WINDOW_MS: u64 = 3000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// `[clipboard]` do `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ClipboardConfig {
    /// Liga o histórico.
    pub enabled: bool,
    /// Grava o histórico em `$XDG_DATA_HOME/toolbox/clipboard/` (desligado = só memória).
    pub persist: bool,
    /// Entradas mantidas, sem contar os favoritos.
    pub max_entries: usize,
    /// Soma de texto e imagens das entradas comuns, em MiB; passou disso, saem as mais
    /// antigas. Favoritos contam só para `max_favorites_mib`.
    pub max_total_mib: u32,
    /// `app_id`s (globs simples) cujas cópias nunca entram no histórico.
    pub exclude_apps: Vec<String>,
    /// Dias até uma entrada expirar; 0 = nunca. Favoritos não expiram.
    pub ttl_days: u32,
    /// Ignora textos com cara de segredo (chaves de API, tokens, chaves privadas).
    pub ignore_secret_patterns: bool,
    /// Soma dos favoritos, em MiB. Favoritos não saem por limite, então têm teto próprio:
    /// acima dele, favoritar é recusado ([`FavoriteOutcome::OverLimit`]).
    pub max_favorites_mib: u32,
    /// Tema da janela do histórico; vazio segue o tema geral ([`crate::Config::clipboard_theme`]).
    /// Só o formato do nome é validado aqui; a existência, no daemon.
    pub theme: String,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            persist: false,
            max_entries: 200,
            max_total_mib: 64,
            exclude_apps: default_exclude_apps(),
            ttl_days: 30,
            ignore_secret_patterns: true,
            max_favorites_mib: DEFAULT_FAVORITES_MIB,
            theme: String::new(),
        }
    }
}

/// Gerenciadores de senha conhecidos (além da dica `x-kde-passwordManagerHint`).
pub fn default_exclude_apps() -> Vec<String> {
    vec![
        "org.keepassxc.KeePassXC".into(),
        "keepassxc".into(),
        "*bitwarden*".into(),
        "1password".into(),
    ]
}

impl ClipboardConfig {
    pub fn validate(&self, errors: &mut Vec<String>) {
        if !MAX_ENTRIES_RANGE.contains(&self.max_entries) {
            errors.push(format!(
                "clipboard.max_entries = {} fora de {}..={}",
                self.max_entries,
                MAX_ENTRIES_RANGE.start(),
                MAX_ENTRIES_RANGE.end()
            ));
        }
        if self.max_total_mib == 0 || self.max_total_mib > MAX_TOTAL_MIB {
            errors.push(format!(
                "clipboard.max_total_mib = {} fora de 1..={MAX_TOTAL_MIB}",
                self.max_total_mib
            ));
        }
        if self.max_favorites_mib == 0 || self.max_favorites_mib > MAX_TOTAL_MIB {
            errors.push(format!(
                "clipboard.max_favorites_mib = {} fora de 1..={MAX_TOTAL_MIB}",
                self.max_favorites_mib
            ));
        }
        if self.exclude_apps.iter().any(|p| p.trim().is_empty()) {
            errors.push("clipboard.exclude_apps com padrão vazio".into());
        }
        if !self.theme.is_empty() && !crate::theme::is_valid_theme_name(&self.theme) {
            errors.push(format!(
                "clipboard.theme = \"{}\" inválido: use letras minúsculas, dígitos, - e _ (vazio segue o geral)",
                self.theme
            ));
        }
    }

    pub fn max_total_bytes(&self) -> usize {
        self.max_total_mib as usize * 1024 * 1024
    }

    pub fn max_favorites_bytes(&self) -> usize {
        self.max_favorites_mib as usize * 1024 * 1024
    }
}

/// Conteúdo de uma entrada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Text(String),
    /// Imagem como veio da origem (`image/png` ou `image/jpeg`).
    Image {
        mime: String,
        data: Arc<[u8]>,
    },
}

impl Content {
    pub fn len(&self) -> usize {
        match self {
            Content::Text(text) => text.len(),
            Content::Image { data, .. } => data.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Content::Text(text) => text.trim().is_empty(),
            Content::Image { data, .. } => data.is_empty(),
        }
    }

    /// Hash em memória para a deduplicação (nunca persistido; igualdade confirmada
    /// comparando o conteúdo).
    fn digest(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Content::Text(text) => (0u8, text).hash(&mut hasher),
            Content::Image { mime, data } => (1u8, mime, &data[..]).hash(&mut hasher),
        }
        hasher.finish()
    }
}

/// Uma cópia observada, já sem a PRIMARY (ver `toolbox_linux::clipboard::ClipEvent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    pub content: Content,
    /// `app_id` da janela ativa no momento da cópia (KWin), se conhecido.
    pub app: Option<String>,
    /// A origem marcou o conteúdo como segredo (`x-kde-passwordManagerHint=secret`).
    pub secret_hint: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Identificador estável (também nome dos blobs no disco).
    pub id: u64,
    pub content: Content,
    pub app: Option<String>,
    /// Primeira vez que o conteúdo foi copiado.
    pub created_ms: u64,
    /// Última cópia ou colagem (ordena a lista).
    pub used_ms: u64,
    pub favorite: bool,
    digest: u64,
}

impl Entry {
    /// Reconstrói uma entrada lida do disco.
    pub fn restore(
        id: u64,
        content: Content,
        app: Option<String>,
        created_ms: u64,
        used_ms: u64,
        favorite: bool,
    ) -> Self {
        let digest = content.digest();
        Self {
            id,
            content,
            app,
            created_ms,
            used_ms,
            favorite,
            digest,
        }
    }
}

/// Por que uma cópia não entrou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoreReason {
    Disabled,
    Empty,
    SecretHint,
    SecretPattern,
    ExcludedApp,
    /// Texto que o ditado acabou de pôr na seleção para colar.
    Dictation,
    /// O Handy devolvendo o clipboard anterior depois de colar.
    HandyRestore,
    TooLarge,
}

impl IgnoreReason {
    /// Motivo que marca o conteúdo como sensível: uma cópia igual logo depois (a
    /// restauração do Handy) herda o motivo.
    fn is_sensitive(self) -> bool {
        matches!(
            self,
            IgnoreReason::SecretHint | IgnoreReason::ExcludedApp | IgnoreReason::SecretPattern
        )
    }
}

/// Resultado de [`ClipHistory::set_favorite`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FavoriteOutcome {
    /// Estado aplicado (ou já era esse).
    Set,
    NotFound,
    /// A soma dos favoritos passaria de `max_favorites_mib`: o chamador avisa o usuário.
    OverLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    Added(u64),
    /// Já existia: subiu para o topo.
    Bumped(u64),
    Ignored(IgnoreReason),
}

/// Última cópia observada, inclusive as ignoradas. `digest = None`: conteúdo não lido
/// (dica de segredo, que o monitor nunca lê).
#[derive(Debug, Clone, Copy)]
struct Seen {
    digest: Option<u64>,
    reason: Option<IgnoreReason>,
}

/// Seleção transitória esperada (ditado), com o topo de antes para reconhecer a
/// restauração do Handy.
#[derive(Debug, Clone)]
struct Transient {
    /// Impressões digitais com chave efêmera. O filtro não retém cópias das transcrições.
    texts: Vec<u64>,
    restore_digest: Option<u64>,
    /// A cópia anterior ao ditado foi ignorada por ser sensível: o Handy vai devolver
    /// esse conteúdo, que herda o motivo.
    sensitive: Option<Seen>,
    until_ms: u64,
}

/// Histórico em memória, do mais recente para o mais antigo.
#[derive(Debug, Clone)]
pub struct ClipHistory {
    config: ClipboardConfig,
    entries: Vec<Entry>,
    next_id: u64,
    transient: Option<Transient>,
    transient_key: RandomState,
    last_seen: Option<Seen>,
}

impl ClipHistory {
    pub fn new(config: ClipboardConfig) -> Self {
        Self {
            config,
            entries: Vec::new(),
            next_id: 1,
            transient: None,
            transient_key: RandomState::new(),
            last_seen: None,
        }
    }

    /// Histórico com entradas lidas do disco (aplica os limites atuais).
    pub fn with_entries(config: ClipboardConfig, mut entries: Vec<Entry>, now_ms: u64) -> Self {
        entries.sort_by_key(|e| std::cmp::Reverse(e.used_ms));
        let mut seen = std::collections::HashSet::new();
        entries.retain(|e| seen.insert(e.id));
        let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        let mut history = Self {
            config,
            entries,
            next_id,
            transient: None,
            transient_key: RandomState::new(),
            last_seen: None,
        };
        history.enforce(now_ms);
        history
    }

    /// Próximo id que uma entrada nova recebe (persistido pelo daemon).
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Garante que ids novos comecem em `next` ou depois: um id já usado (entrada
    /// removida, linha do índice que não deu para ler) nunca é reaproveitado.
    pub fn reserve_ids(&mut self, next: u64) {
        self.next_id = self.next_id.max(next);
    }

    pub fn config(&self) -> &ClipboardConfig {
        &self.config
    }

    /// Troca a configuração (recarga) e reaplica os limites; devolve os ids removidos.
    pub fn set_config(&mut self, config: ClipboardConfig, now_ms: u64) -> Vec<u64> {
        self.config = config;
        if !self.config.enabled {
            return self.clear(true);
        }
        self.enforce(now_ms)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn total_bytes(&self) -> usize {
        self.entries.iter().map(|e| e.content.len()).sum()
    }

    /// O ditado vai pôr `text` na seleção para colar: ignora essa cópia e a
    /// restauração do clipboard anterior pelo Handy durante [`TRANSIENT_WINDOW_MS`].
    pub fn expect_transient(&mut self, text: &str, now_ms: u64) {
        self.expect_transient_any(&[text], now_ms);
    }

    /// Como [`ClipHistory::expect_transient`], para um ditado que pode colar qualquer um de
    /// `texts` (o hook devolve o original quando o daemon não responde a tempo). Vazios e
    /// repetidos são ignorados.
    pub fn expect_transient_any(&mut self, texts: &[&str], now_ms: u64) {
        let mut expected = Vec::with_capacity(texts.len());
        for text in texts.iter().filter(|t| !t.is_empty()) {
            let digest = self.transient_key.hash_one(text);
            if !expected.contains(&digest) {
                expected.push(digest);
            }
        }
        if expected.is_empty() {
            return;
        }
        self.transient = Some(Transient {
            texts: expected,
            restore_digest: self.entries.first().map(|e| e.digest),
            sensitive: self
                .last_seen
                .filter(|seen| seen.reason.is_some_and(IgnoreReason::is_sensitive)),
            until_ms: now_ms.saturating_add(TRANSIENT_WINDOW_MS),
        });
    }

    /// Registra uma cópia. Devolve o resultado e os ids removidos pelos limites.
    pub fn push(&mut self, capture: Capture, now_ms: u64) -> (PushOutcome, Vec<u64>) {
        let digest = capture.content.digest();
        let reason = self.reject(&capture, digest, now_ms);
        if !matches!(
            reason,
            Some(IgnoreReason::Disabled | IgnoreReason::Dictation | IgnoreReason::HandyRestore)
        ) {
            self.last_seen = Some(Seen {
                digest: (!capture.secret_hint).then_some(digest),
                reason,
            });
        }
        if let Some(reason) = reason {
            return (PushOutcome::Ignored(reason), Vec::new());
        }
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| e.digest == digest && e.content == capture.content)
        {
            let mut entry = self.entries.remove(pos);
            entry.used_ms = now_ms;
            if capture.app.is_some() {
                entry.app = capture.app;
            }
            let id = entry.id;
            self.entries.insert(0, entry);
            return (PushOutcome::Bumped(id), self.enforce(now_ms));
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.insert(
            0,
            Entry {
                id,
                content: capture.content,
                app: capture.app,
                created_ms: now_ms,
                used_ms: now_ms,
                favorite: false,
                digest,
            },
        );
        let removed = self.enforce(now_ms);
        (PushOutcome::Added(id), removed)
    }

    fn reject(&mut self, capture: &Capture, digest: u64, now_ms: u64) -> Option<IgnoreReason> {
        if !self.config.enabled {
            return Some(IgnoreReason::Disabled);
        }
        // Antes dos outros filtros: a restauração de um segredo herda o motivo dele.
        if let Some(reason) = self.transient_reason(&capture.content, digest, now_ms) {
            return Some(reason);
        }
        if capture.secret_hint {
            return Some(IgnoreReason::SecretHint);
        }
        if capture.content.is_empty() {
            return Some(IgnoreReason::Empty);
        }
        if capture.content.len() > self.config.max_total_bytes() {
            return Some(IgnoreReason::TooLarge);
        }
        if let Some(app) = &capture.app
            && self
                .config
                .exclude_apps
                .iter()
                .any(|pattern| glob_match(pattern, app))
        {
            return Some(IgnoreReason::ExcludedApp);
        }
        if self.config.ignore_secret_patterns
            && let Content::Text(text) = &capture.content
            && looks_like_secret(text)
        {
            return Some(IgnoreReason::SecretPattern);
        }
        None
    }

    fn transient_reason(
        &mut self,
        content: &Content,
        digest: u64,
        now_ms: u64,
    ) -> Option<IgnoreReason> {
        let transient = self.transient.as_ref()?;
        if now_ms > transient.until_ms {
            self.transient = None;
            return None;
        }
        if let Content::Text(t) = content
            && transient.texts.contains(&self.transient_key.hash_one(t))
        {
            return Some(IgnoreReason::Dictation);
        }
        if let Some(Seen {
            digest: seen,
            reason: Some(reason),
        }) = transient.sensitive
            // Conteúdo não lido (dica de segredo): qualquer cópia na janela pode ser a
            // restauração, então a primeira é descartada.
            && seen.is_none_or(|seen| seen == digest)
        {
            self.transient = None;
            return Some(reason);
        }
        if Some(digest) == transient.restore_digest
            && self
                .entries
                .first()
                .is_some_and(|e| e.digest == digest && e.content == *content)
        {
            // Restauração vista: a janela termina aqui.
            self.transient = None;
            return Some(IgnoreReason::HandyRestore);
        }
        None
    }

    /// Marca ou desmarca favorito; `false` se o id não existe ou se o teto de
    /// `max_favorites_mib` recusou (use [`ClipHistory::set_favorite`] para saber qual).
    pub fn toggle_favorite(&mut self, id: u64) -> bool {
        let Some(current) = self.get(id).map(|e| e.favorite) else {
            return false;
        };
        self.set_favorite(id, !current) == FavoriteOutcome::Set
    }

    /// Marca ou desmarca favorito. Marcar é recusado se a soma dos favoritos passaria de
    /// `max_favorites_mib`; desmarcar sempre funciona.
    pub fn set_favorite(&mut self, id: u64, favorite: bool) -> FavoriteOutcome {
        let favorites = self.favorite_bytes();
        let limit = self.config.max_favorites_bytes();
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return FavoriteOutcome::NotFound;
        };
        if favorite && !entry.favorite && favorites.saturating_add(entry.content.len()) > limit {
            return FavoriteOutcome::OverLimit;
        }
        entry.favorite = favorite;
        FavoriteOutcome::Set
    }

    /// Soma dos favoritos, em bytes.
    pub fn favorite_bytes(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.favorite)
            .map(|e| e.content.len())
            .sum()
    }

    /// A entrada foi colada: sobe para o topo.
    pub fn touch(&mut self, id: u64, now_ms: u64) -> bool {
        let Some(pos) = self.entries.iter().position(|e| e.id == id) else {
            return false;
        };
        let mut entry = self.entries.remove(pos);
        entry.used_ms = now_ms;
        self.entries.insert(0, entry);
        true
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    /// "Limpar histórico": remove tudo, ou tudo menos os favoritos. Devolve os ids removidos.
    pub fn clear(&mut self, include_favorites: bool) -> Vec<u64> {
        let mut removed = Vec::new();
        self.entries.retain(|e| {
            let keep = e.favorite && !include_favorites;
            if !keep {
                removed.push(e.id);
            }
            keep
        });
        removed
    }

    /// Remove as expiradas (rodar ao abrir a janela ou ao carregar).
    pub fn expire(&mut self, now_ms: u64) -> Vec<u64> {
        self.enforce(now_ms)
    }

    /// Aplica TTL, `max_entries` e `max_total_mib`, das mais antigas para as mais
    /// novas; favoritos nunca saem por limite nem contam para ele (têm teto próprio).
    fn enforce(&mut self, now_ms: u64) -> Vec<u64> {
        let ttl_ms = u64::from(self.config.ttl_days).saturating_mul(DAY_MS);
        let mut removed = Vec::new();
        if ttl_ms > 0 {
            self.entries.retain(|e| {
                let keep = e.favorite || now_ms.saturating_sub(e.used_ms) <= ttl_ms;
                if !keep {
                    removed.push(e.id);
                }
                keep
            });
        }
        let max_bytes = self.config.max_total_bytes();
        let mut count = self.entries.iter().filter(|e| !e.favorite).count();
        let mut bytes = self.total_bytes() - self.favorite_bytes();
        let mut i = self.entries.len();
        while i > 0 && (count > self.config.max_entries || bytes > max_bytes) {
            i -= 1;
            if self.entries[i].favorite {
                continue;
            }
            let entry = self.entries.remove(i);
            count -= 1;
            bytes -= entry.content.len();
            removed.push(entry.id);
        }
        removed
    }

    /// Entradas de texto que contêm `query`, sem diferenciar maiúsculas nem acentos;
    /// imagens só aparecem com a busca vazia. Favoritos primeiro, depois recência.
    pub fn search(&self, query: &str) -> Vec<&Entry> {
        let needle = fold(query.trim());
        let mut hits: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| match &e.content {
                Content::Text(text) => needle.is_empty() || fold(text).contains(&needle),
                Content::Image { .. } => needle.is_empty(),
            })
            .collect();
        hits.sort_by_key(|e| !e.favorite);
        hits
    }
}

/// Minúsculas sem diacríticos (latim, o que cobre pt-BR e as línguas europeias comuns).
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ř' => 'r',
            'ś' | 'š' | 'ş' => 's',
            'ť' | 'ţ' => 't',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        })
        .collect()
}

/// Heurística de segredo: chave privada PEM ou um token isolado com prefixo de
/// provedor conhecido (OpenAI, Anthropic, GitHub, GitLab, Slack, AWS, Google, JWT).
/// Texto comum com essas palavras no meio não casa: o token precisa ser o conteúdo
/// inteiro (sem espaços), como numa cópia de chave.
pub fn looks_like_secret(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.contains("-----BEGIN") && trimmed.contains("PRIVATE KEY-----") {
        return true;
    }
    if trimmed.len() < 16 || trimmed.len() > 4096 || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let token_chars = |s: &str, min: usize| {
        s.len() >= min
            && s.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '+' | '=')
            })
    };
    const PREFIXES: [(&str, usize); 11] = [
        ("sk-ant-", 20),
        ("sk-proj-", 20),
        ("sk-", 20),
        ("ghp_", 30),
        ("gho_", 30),
        ("ghs_", 30),
        ("github_pat_", 30),
        ("glpat-", 16),
        ("xoxb-", 16),
        ("xoxp-", 16),
        ("AIza", 30),
    ];
    for (prefix, min) in PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            // Palavras com hífen (`sk-learn-...`) não têm dígitos; tokens reais têm.
            return token_chars(rest, min - prefix.len().min(min))
                && rest.chars().any(|c| c.is_ascii_digit());
        }
    }
    // AWS: AKIA + 16 maiúsculas/dígitos.
    if let Some(rest) = trimmed.strip_prefix("AKIA") {
        return rest.len() == 16
            && rest
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    }
    // JWT: três partes base64url, as duas primeiras começando por `eyJ` (`{"`).
    let parts: Vec<&str> = trimmed.split('.').collect();
    parts.len() == 3
        && parts[0].starts_with("eyJ")
        && parts[1].starts_with("eyJ")
        && parts.iter().all(|p| token_chars(p, 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Capture {
        Capture {
            content: Content::Text(t.into()),
            app: Some("org.kde.kate".into()),
            secret_hint: false,
        }
    }

    fn history() -> ClipHistory {
        ClipHistory::new(ClipboardConfig::default())
    }

    fn texts(h: &ClipHistory) -> Vec<&str> {
        h.entries()
            .iter()
            .map(|e| match &e.content {
                Content::Text(t) => t.as_str(),
                Content::Image { .. } => "<img>",
            })
            .collect()
    }

    #[test]
    fn filtro_de_ditado_nao_guarda_o_original_em_texto_claro() {
        let mut history = ClipHistory::new(ClipboardConfig::default());
        let text = "transcrição sintética exclusiva";
        history.expect_transient(text, 100);
        assert!(!format!("{history:?}").contains(text));
    }

    #[test]
    fn dedupe_bumps_to_top_keeping_id_and_creation() {
        let mut h = history();
        let (PushOutcome::Added(a), _) = h.push(text("um"), 10) else {
            panic!("não adicionou");
        };
        h.push(text("dois"), 20);
        assert_eq!(h.push(text("um"), 30).0, PushOutcome::Bumped(a));
        assert_eq!(texts(&h), ["um", "dois"]);
        let e = h.get(a).expect("entrada");
        assert_eq!((e.created_ms, e.used_ms), (10, 30));
    }

    #[test]
    fn images_dedupe_by_bytes() {
        let mut h = history();
        let img = |b: &[u8]| Capture {
            content: Content::Image {
                mime: "image/png".into(),
                data: Arc::from(b),
            },
            app: None,
            secret_hint: false,
        };
        h.push(img(b"png1"), 1);
        h.push(img(b"png2"), 2);
        assert!(matches!(h.push(img(b"png1"), 3).0, PushOutcome::Bumped(_)));
        assert_eq!(h.entries().len(), 2);
        assert_eq!(h.total_bytes(), 8);
    }

    #[test]
    fn max_entries_evicts_oldest_but_keeps_favorites() {
        let mut h = ClipHistory::new(ClipboardConfig {
            max_entries: 2,
            ..ClipboardConfig::default()
        });
        let (PushOutcome::Added(fav), _) = h.push(text("favorito"), 1) else {
            panic!("não adicionou");
        };
        assert!(h.toggle_favorite(fav));
        h.push(text("a"), 2);
        h.push(text("b"), 3);
        let (_, removed) = h.push(text("c"), 4);
        assert_eq!(texts(&h), ["c", "b", "favorito"]);
        assert_eq!(removed.len(), 1);
    }

    #[test]
    fn byte_limit_evicts_oldest_and_rejects_oversized() {
        let mut h = ClipHistory::new(ClipboardConfig {
            max_total_mib: 1,
            ..ClipboardConfig::default()
        });
        let half = "x".repeat(600 * 1024);
        h.push(text(&half), 1);
        h.push(text(&format!("{half}y")), 2);
        assert_eq!(h.entries().len(), 1);
        let huge = "z".repeat(2 * 1024 * 1024);
        assert_eq!(
            h.push(text(&huge), 3).0,
            PushOutcome::Ignored(IgnoreReason::TooLarge)
        );
    }

    #[test]
    fn ttl_expires_but_not_favorites() {
        let mut h = ClipHistory::new(ClipboardConfig {
            ttl_days: 1,
            ..ClipboardConfig::default()
        });
        h.push(text("velho"), 0);
        let (PushOutcome::Added(fav), _) = h.push(text("fav"), 0) else {
            panic!("não adicionou");
        };
        h.toggle_favorite(fav);
        h.push(text("novo"), DAY_MS);
        assert_eq!(h.expire(DAY_MS + 1).len(), 1);
        assert_eq!(texts(&h), ["novo", "fav"]);
        let zero = ClipHistory::with_entries(
            ClipboardConfig {
                ttl_days: 0,
                ..ClipboardConfig::default()
            },
            vec![Entry::restore(
                7,
                Content::Text("x".into()),
                None,
                0,
                0,
                false,
            )],
            u64::MAX,
        );
        assert_eq!(zero.entries().len(), 1, "ttl 0 = nunca expira");
    }

    #[test]
    fn search_ignores_case_and_accents_with_favorites_first() {
        let mut h = history();
        h.push(text("Reunião às 15h"), 1);
        h.push(text("nada a ver"), 2);
        let (PushOutcome::Added(fav), _) = h.push(text("ACAO urgente"), 3) else {
            panic!("não adicionou");
        };
        h.push(text("ação final"), 4);
        h.toggle_favorite(fav);
        let hits: Vec<u64> = h.search("ação").iter().map(|e| e.id).collect();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0], fav);
        assert_eq!(h.search("REUNIAO AS").len(), 1);
        assert_eq!(h.search("  ").len(), 4);
    }

    #[test]
    fn filters_disabled_secret_hint_empty_and_excluded_apps() {
        let mut h = history();
        let mut c = text("senha123");
        c.secret_hint = true;
        assert_eq!(
            h.push(c, 1).0,
            PushOutcome::Ignored(IgnoreReason::SecretHint)
        );
        assert_eq!(
            h.push(text("   \n"), 1).0,
            PushOutcome::Ignored(IgnoreReason::Empty)
        );
        let mut c = text("conta");
        c.app = Some("org.keepassxc.KeePassXC".into());
        assert_eq!(
            h.push(c, 1).0,
            PushOutcome::Ignored(IgnoreReason::ExcludedApp)
        );
        let mut c = text("conta");
        c.app = Some("com.bitwarden.desktop".into());
        assert_eq!(
            h.push(c, 1).0,
            PushOutcome::Ignored(IgnoreReason::ExcludedApp)
        );
        h.push(text("fica"), 2);
        let removed = h.set_config(
            ClipboardConfig {
                enabled: false,
                ..ClipboardConfig::default()
            },
            3,
        );
        assert_eq!(removed.len(), 1);
        assert_eq!(
            h.push(text("x"), 4).0,
            PushOutcome::Ignored(IgnoreReason::Disabled)
        );
    }

    #[test]
    fn secret_patterns() {
        for secret in [
            concat!("sk-proj-", "abcdefghijklmnopqrstuvwxyz0123"),
            concat!("sk-ant-", "api03-abcdefghijklmnopqrstuv"),
            concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789"),
            concat!("github_pat_", "11ABCDEFG0123456789_abcdefghijklmnop"),
            concat!("glpat-", "abcdefghij0123456789"),
            concat!("AKIA", "IOSFODNN7EXAMPLE"),
            concat!("AIza", "SyA-abcdefghijklmnopqrstuvwxyz012"),
            concat!("xoxb-", "1234567890-abcdefghij"),
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.abcdEFGH_ijkl",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXk\n-----END OPENSSH PRIVATE KEY-----",
        ] {
            assert!(looks_like_secret(secret), "não reconheceu {secret:.12}");
        }
        for normal in [
            "sk-",
            "use a chave sk-proj-abcdefghijklmnopqrstuvwxyz no .env",
            "https://example.com/caminho/longo/qualquer",
            concat!("AKIA", "lowercase0000000"),
            "ask-me-anything-about-rust",
            "a.b.c",
            "sk-learn-is-a-python-library",
            "Reunião às 15h",
        ] {
            assert!(!looks_like_secret(normal), "falso positivo: {normal}");
        }
        let mut h = history();
        assert_eq!(
            h.push(
                text(concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789")),
                1
            )
            .0,
            PushOutcome::Ignored(IgnoreReason::SecretPattern)
        );
        let mut h = ClipHistory::new(ClipboardConfig {
            ignore_secret_patterns: false,
            ..ClipboardConfig::default()
        });
        assert!(matches!(
            h.push(
                text(concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789")),
                1
            )
            .0,
            PushOutcome::Added(_)
        ));
    }

    #[test]
    fn dictation_may_paste_the_rewrite_or_the_original() {
        // O hook caiu para o original (daemon sem resposta a tempo): o Handy cola o original.
        let mut h = history();
        h.push(text("antes"), 1_000);
        h.expect_transient_any(&["Reescrito.", "reescrito", ""], 2_000);
        assert_eq!(
            h.push(text("reescrito"), 2_100).0,
            PushOutcome::Ignored(IgnoreReason::Dictation)
        );
        assert_eq!(
            h.push(text("antes"), 2_300).0,
            PushOutcome::Ignored(IgnoreReason::HandyRestore)
        );
        // Ou o reescrito.
        h.expect_transient_any(&["Reescrito.", "reescrito"], 3_000);
        assert_eq!(
            h.push(text("Reescrito."), 3_100).0,
            PushOutcome::Ignored(IgnoreReason::Dictation)
        );
        assert_eq!(texts(&h), ["antes"]);
        // Só vazios: nada esperado.
        h.expect_transient_any(&["", ""], 20_000);
        assert!(matches!(
            h.push(text("novo"), 20_100).0,
            PushOutcome::Added(_)
        ));
    }

    #[test]
    fn dictation_selection_and_handy_restore_are_ignored_within_window() {
        let mut h = history();
        h.push(text("antes"), 1_000);
        h.expect_transient("texto ditado", 2_000);
        assert_eq!(
            h.push(text("texto ditado"), 2_100).0,
            PushOutcome::Ignored(IgnoreReason::Dictation)
        );
        // O Handy devolve o clipboard anterior: não mexe em `used_ms`.
        assert_eq!(
            h.push(text("antes"), 2_300).0,
            PushOutcome::Ignored(IgnoreReason::HandyRestore)
        );
        assert_eq!(h.entries()[0].used_ms, 1_000);
        // Depois da restauração a janela acabou: copiar de novo conta.
        assert!(matches!(
            h.push(text("antes"), 2_400).0,
            PushOutcome::Bumped(_)
        ));
        // Fora da janela, o texto ditado copiado pelo usuário entra.
        h.expect_transient("outro", 10_000);
        assert!(matches!(
            h.push(text("outro"), 10_000 + TRANSIENT_WINDOW_MS + 1).0,
            PushOutcome::Added(_)
        ));
        // Uma cópia diferente durante a janela entra normalmente.
        h.expect_transient("mais um", 20_000);
        assert!(matches!(
            h.push(text("novo"), 20_100).0,
            PushOutcome::Added(_)
        ));
    }

    #[test]
    fn touch_remove_and_clear() {
        let mut h = history();
        let (PushOutcome::Added(a), _) = h.push(text("a"), 1) else {
            panic!("não adicionou");
        };
        h.push(text("b"), 2);
        h.push(text("c"), 3);
        assert!(h.touch(a, 4));
        assert_eq!(texts(&h), ["a", "c", "b"]);
        h.toggle_favorite(a);
        assert!(h.remove(h.entries()[1].id));
        assert!(!h.remove(999));
        assert_eq!(h.clear(false).len(), 1);
        assert_eq!(texts(&h), ["a"]);
        assert_eq!(h.clear(true), vec![a]);
        assert!(h.entries().is_empty());
    }

    #[test]
    fn restored_entries_are_sorted_deduped_and_continue_ids() {
        let h = ClipHistory::with_entries(
            ClipboardConfig::default(),
            vec![
                Entry::restore(3, Content::Text("a".into()), None, 1, 5, false),
                Entry::restore(9, Content::Text("b".into()), None, 1, 8, true),
                Entry::restore(3, Content::Text("dup".into()), None, 1, 1, false),
            ],
            10,
        );
        assert_eq!(texts(&h), ["b", "a"]);
        let mut h = h;
        assert_eq!(h.push(text("novo"), 11).0, PushOutcome::Added(10));
    }

    #[test]
    fn config_validation() {
        let mut errors = Vec::new();
        ClipboardConfig::default().validate(&mut errors);
        assert!(errors.is_empty());
        ClipboardConfig {
            max_entries: 0,
            max_total_mib: 0,
            max_favorites_mib: MAX_TOTAL_MIB + 1,
            exclude_apps: vec![" ".into()],
            ..ClipboardConfig::default()
        }
        .validate(&mut errors);
        assert_eq!(errors.len(), 4);
    }

    #[test]
    fn handy_restoring_an_ignored_secret_inherits_the_reason() {
        // Senha copiada do KeePassXC (app excluído), depois um ditado: o Handy cola e
        // devolve a senha ao clipboard, com o foco já num terminal.
        let mut h = history();
        h.push(text("antes"), 1_000);
        let mut senha = text("hunter2-correto");
        senha.app = Some("org.keepassxc.KeePassXC".into());
        assert_eq!(
            h.push(senha, 1_500).0,
            PushOutcome::Ignored(IgnoreReason::ExcludedApp)
        );
        h.expect_transient("texto ditado", 2_000);
        assert_eq!(
            h.push(text("texto ditado"), 2_100).0,
            PushOutcome::Ignored(IgnoreReason::Dictation)
        );
        let mut restaurada = text("hunter2-correto");
        restaurada.app = Some("org.kde.konsole".into());
        assert_eq!(
            h.push(restaurada, 2_300).0,
            PushOutcome::Ignored(IgnoreReason::ExcludedApp)
        );
        assert_eq!(texts(&h), ["antes"]);

        // Padrão de segredo: mesmo com `ignore_secret_patterns`, a restauração herda.
        let token = concat!("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789");
        assert_eq!(
            h.push(text(token), 3_000).0,
            PushOutcome::Ignored(IgnoreReason::SecretPattern)
        );
        h.expect_transient("outro ditado", 3_100);
        assert_eq!(
            h.push(text(token), 3_300).0,
            PushOutcome::Ignored(IgnoreReason::SecretPattern)
        );
        assert_eq!(texts(&h), ["antes"]);
    }

    #[test]
    fn handy_restoring_an_unread_secret_hint_is_ignored() {
        // A dica de segredo nunca é lida: sem digest, a primeira cópia da janela que não
        // é o texto ditado é tratada como a restauração.
        let mut h = history();
        let hint = Capture {
            content: Content::Text(String::new()),
            app: Some("org.kde.konsole".into()),
            secret_hint: true,
        };
        assert_eq!(
            h.push(hint, 1_000).0,
            PushOutcome::Ignored(IgnoreReason::SecretHint)
        );
        h.expect_transient("ditado", 2_000);
        h.push(text("ditado"), 2_050);
        assert_eq!(
            h.push(text("a senha em texto"), 2_200).0,
            PushOutcome::Ignored(IgnoreReason::SecretHint)
        );
        // A janela terminou com a restauração: a próxima cópia entra.
        assert!(matches!(
            h.push(text("cópia normal"), 2_400).0,
            PushOutcome::Added(_)
        ));
        // Sem segredo antes do ditado, a restauração comum segue como antes.
        h.expect_transient("mais um", 5_000);
        assert_eq!(
            h.push(text("cópia normal"), 5_100).0,
            PushOutcome::Ignored(IgnoreReason::HandyRestore)
        );
        assert_eq!(texts(&h), ["cópia normal"]);
    }

    #[test]
    fn reserved_ids_are_never_reused() {
        let mut h = history();
        h.reserve_ids(50);
        assert_eq!(h.next_id(), 50);
        assert_eq!(h.push(text("a"), 1).0, PushOutcome::Added(50));
        h.reserve_ids(10);
        assert_eq!(h.next_id(), 51, "reservar menos não volta atrás");
        h.remove(50);
        assert_eq!(h.push(text("b"), 2).0, PushOutcome::Added(51));
    }

    #[test]
    fn favorites_have_their_own_budget() {
        let mut h = ClipHistory::new(ClipboardConfig {
            max_favorites_mib: 1,
            ..ClipboardConfig::default()
        });
        let big = "x".repeat(700 * 1024);
        let (PushOutcome::Added(a), _) = h.push(text(&big), 1) else {
            panic!("não adicionou");
        };
        let (PushOutcome::Added(b), _) = h.push(text(&format!("{big}y")), 2) else {
            panic!("não adicionou");
        };
        assert_eq!(h.set_favorite(a, true), FavoriteOutcome::Set);
        assert_eq!(h.set_favorite(b, true), FavoriteOutcome::OverLimit);
        assert!(!h.toggle_favorite(b), "recusado acima do teto");
        assert!(!h.get(b).expect("b").favorite);
        assert_eq!(h.set_favorite(999, true), FavoriteOutcome::NotFound);
        assert_eq!(h.favorite_bytes(), big.len());
        // Desmarcar sempre funciona e libera o teto.
        assert!(h.toggle_favorite(a));
        assert_eq!(h.set_favorite(b, true), FavoriteOutcome::Set);
    }
}
