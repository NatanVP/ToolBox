//! Fuso local para as transformações de data (Fase 3, Tasks 2 e 3).
//!
//! O `toolbox-core` não conhece o fuso: recebe uma função `fn(i64) -> i32` em
//! `toolbox_core::transform::Options::utc_offset`. Esta é a do Linux.
//!
//! A `localtime_r` da glibc só relê `/etc/localtime` quando o `TZ` muda (ou num `tzset`, que
//! não é seguro com threads rodando): trocar o fuso do sistema só valeria depois de reiniciar
//! o daemon. Por isso o fuso é lido aqui mesmo, num parser TZif pequeno (RFC 8536: transições
//! de 64 bits e a regra POSIX do rodapé, que cobre os anos depois da última transição). A cada
//! consulta, `TZ` e a identidade do arquivo (alvo do link, dispositivo, inode, mtime, ctime e
//! tamanho) são comparados com os do cache; se algo mudou, o arquivo é relido. As consultas são
//! raras (só quando o usuário transforma uma data), então o `stat` por chamada não pesa, e
//! nada é verificado em segundo plano.
//!
//! Escolha: parser próprio em vez do `tz-rs`. O `tz-rs` (MIT OR Apache-2.0) também serviria,
//! mas não está no Cargo.lock e o que este uso precisa (só o deslocamento de um instante) cabe
//! em poucas centenas de linhas testadas contra a glibc, sem dependência nova.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};

const LOCALTIME: &str = "/etc/localtime";
const ZONEINFO: &str = "/usr/share/zoneinfo";
/// Teto de leitura de um TZif: os maiores da base (com transições até 2037) têm poucos KiB.
const MAX_TZIF: u64 = 256 * 1024;

/// Deslocamento do fuso local, em segundos, no instante Unix `unix` (ex.: -10800 em Brasília).
/// Percebe troca do `/etc/localtime` e do `TZ` sem reiniciar o processo.
pub fn utc_offset(unix: i64) -> i32 {
    static CACHE: Mutex<Option<Cached>> = Mutex::new(None);
    let source = Source::from_env();
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    offset_cached(&mut cache, &source, unix)
}

/// De onde vem o fuso: o `TZ` lido no momento e os caminhos (injetáveis nos testes).
#[derive(Debug, Clone)]
struct Source {
    tz: Option<OsString>,
    localtime: PathBuf,
    zoneinfo: PathBuf,
}

impl Source {
    fn from_env() -> Self {
        // Só leitura do ambiente (a std a serializa com as escritas); nada de setenv/tzset.
        let zoneinfo = std::env::var_os("TZDIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from(ZONEINFO));
        Self {
            tz: std::env::var_os("TZ"),
            localtime: PathBuf::from(LOCALTIME),
            zoneinfo,
        }
    }

    /// Interpreta o `TZ` como a glibc: ausente → `/etc/localtime`; vazio → UTC; `:` inicial
    /// ignorado; caminho absoluto → esse arquivo; nome da base (sem `..`) → arquivo em
    /// `zoneinfo`; o resto, regra POSIX (`<-03>3`, `CET-1CEST,M3.5.0,M10.5.0/3`).
    fn spec(&self) -> Spec {
        let Some(tz) = &self.tz else {
            return Spec::File(self.localtime.clone());
        };
        let bytes = tz.as_bytes();
        let bytes = bytes.strip_prefix(b":").unwrap_or(bytes);
        if bytes.is_empty() {
            return Spec::Utc;
        }
        let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
        if path.is_absolute() {
            return Spec::File(path.to_path_buf());
        }
        if path.components().all(|c| matches!(c, Component::Normal(_))) {
            let candidate = self.zoneinfo.join(path);
            // Encaminha também FIFO/dispositivo ao leitor, que os rejeita sem bloquear.
            // Tratá-los como regra POSIX faria o fallback da libc reabrir esse caminho.
            if candidate.exists() {
                return Spec::File(candidate);
            }
        }
        Spec::Posix(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Spec {
    File(PathBuf),
    Posix(String),
    Utc,
}

/// Identidade do arquivo de fuso: muda quando ele é trocado (link novo, `rename` atômico,
/// reescrita no lugar).
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileId {
    link: Option<PathBuf>,
    dev: u64,
    ino: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    len: u64,
}

impl FileId {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            link: std::fs::read_link(path).ok(),
            dev: meta.dev(),
            ino: meta.ino(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            len: meta.size(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    tz: Option<OsString>,
    spec: Spec,
    file: Option<FileId>,
}

#[derive(Debug)]
struct Cached {
    key: Key,
    zone: Zone,
}

fn offset_cached(cache: &mut Option<Cached>, source: &Source, unix: i64) -> i32 {
    let spec = source.spec();
    let file = match &spec {
        Spec::File(path) => FileId::of(path),
        _ => None,
    };
    let key = Key {
        tz: source.tz.clone(),
        spec,
        file,
    };
    match cache {
        Some(cached) if cached.key == key => cached.zone.offset(unix),
        _ => {
            let zone = load(&key);
            let offset = zone.offset(unix);
            *cache = Some(Cached { key, zone });
            offset
        }
    }
}

fn load(key: &Key) -> Zone {
    match &key.spec {
        Spec::Utc => Zone::Fixed(0),
        // Sem o arquivo, a glibc também usa UTC.
        Spec::File(_) if key.file.is_none() => Zone::Fixed(0),
        Spec::File(path) => match read_bounded(path).and_then(|data| Tzif::parse(&data)) {
            Some(tzif) => Zone::Tzif(tzif),
            None => {
                // A libc reabriria o mesmo caminho (que pode ser um FIFO) sem os nossos
                // limites. Arquivo inválido ou não regular recebe o fallback seguro UTC.
                tracing::warn!("arquivo de fuso ilegível; usando UTC");
                Zone::Fixed(0)
            }
        },
        Spec::Posix(rule) => match PosixTz::parse(rule.as_bytes()) {
            Some(posix) => Zone::Posix(posix),
            None => {
                tracing::warn!("TZ não reconhecido; usando a localtime_r da libc");
                Zone::Libc
            }
        },
    }
}

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    // Um TZ arbitrário pode apontar para FIFO/dispositivo. Nunca espere um escritor,
    // inclusive se o caminho for trocado entre o stat do cache e esta abertura.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    file.take(MAX_TZIF + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= MAX_TZIF).then_some(data)
}

#[derive(Debug)]
enum Zone {
    Fixed(i32),
    Tzif(Tzif),
    Posix(PosixTz),
    /// Último recurso para um fuso que este parser não entende: o comportamento antigo.
    Libc,
}

impl Zone {
    fn offset(&self, unix: i64) -> i32 {
        match self {
            Zone::Fixed(offset) => *offset,
            Zone::Tzif(tzif) => tzif.offset(unix),
            Zone::Posix(posix) => posix.offset(unix),
            Zone::Libc => libc_offset(unix),
        }
    }
}

/// Deslocamento pela `localtime_r` (que pode estar com o fuso da partida do processo).
/// Se a libc não souber converter o instante (ano fora da faixa de `tm`), UTC (0).
fn libc_offset(unix: i64) -> i32 {
    // Só alvos de 64 bits (como o resto do crate): `time_t` é `i64`.
    let t: libc::time_t = unix;
    // SAFETY: `libc::tm` só tem inteiros e um ponteiro (`tm_zone`); todos zerados formam um valor
    // válido, que a `localtime_r` sobrescreve.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `t` e `tm` são locais válidos durante a chamada; a `localtime_r` é reentrante e só
    // escreve em `tm`. O `tm_zone` que ela deixa aponta para memória da libc e não é lido aqui.
    let r = unsafe { libc::localtime_r(&t, &mut tm) };
    if r.is_null() {
        return 0;
    }
    i32::try_from(tm.tm_gmtoff).unwrap_or(0)
}

/// Conteúdo útil de um TZif: instantes de transição, o tipo que vale a partir de cada um,
/// os tipos (deslocamento e se é horário de verão) e a regra do rodapé.
#[derive(Debug)]
struct Tzif {
    transitions: Vec<i64>,
    indices: Vec<u8>,
    types: Vec<(i32, bool)>,
    footer: Option<PosixTz>,
}

/// Contadores do cabeçalho TZif, na ordem do arquivo.
#[derive(Debug, Clone, Copy)]
struct Counts {
    isut: usize,
    isstd: usize,
    leap: usize,
    time: usize,
    types: usize,
    chars: usize,
}

struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if n > self.data.len() {
            return None;
        }
        let (head, tail) = self.data.split_at(n);
        self.data = tail;
        Some(head)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}

impl Tzif {
    fn parse(data: &[u8]) -> Option<Self> {
        let mut r = Reader { data };
        let (version, counts) = Self::header(&mut r)?;
        if version == 0 {
            return Self::body(&mut r, counts, 4, None);
        }
        // v2+: pula o bloco de 32 bits e lê o de 64, seguido do rodapé `\n<regra>\n`.
        r.take(Self::body_len(counts, 4)?)?;
        let (_, counts) = Self::header(&mut r)?;
        let mut body = Reader {
            data: r.take(Self::body_len(counts, 8)?)?,
        };
        if r.take(1)? != b"\n" {
            return None;
        }
        let end = r.data.iter().position(|&b| b == b'\n')?;
        let rule = &r.data[..end];
        // Regra vazia: depois da última transição vale o último tipo. Regra que este parser
        // não entende, idem (a glibc faz o mesmo).
        let footer = if rule.is_empty() {
            None
        } else {
            PosixTz::parse(rule)
        };
        Self::body(&mut body, counts, 8, footer)
    }

    fn header(r: &mut Reader<'_>) -> Option<(u8, Counts)> {
        if r.take(4)? != b"TZif" {
            return None;
        }
        let version = match r.take(1)?[0] {
            0 => 0,
            b'2'..=b'9' => 2,
            _ => return None,
        };
        r.take(15)?;
        let mut next = || r.u32().and_then(|n| usize::try_from(n).ok());
        let counts = Counts {
            isut: next()?,
            isstd: next()?,
            leap: next()?,
            time: next()?,
            types: next()?,
            chars: next()?,
        };
        let ok_flags = |n| n == 0 || n == counts.types;
        (counts.types > 0 && counts.types <= 256 && ok_flags(counts.isut) && ok_flags(counts.isstd))
            .then_some((version, counts))
    }

    fn body_len(c: Counts, time_size: usize) -> Option<usize> {
        let transitions = c.time.checked_mul(time_size + 1)?;
        let types = c.types.checked_mul(6)?;
        let leaps = c.leap.checked_mul(time_size + 4)?;
        transitions
            .checked_add(types)?
            .checked_add(c.chars)?
            .checked_add(leaps)?
            .checked_add(c.isstd)?
            .checked_add(c.isut)
    }

    fn body(
        r: &mut Reader<'_>,
        c: Counts,
        time_size: usize,
        footer: Option<PosixTz>,
    ) -> Option<Self> {
        let raw = r.take(c.time.checked_mul(time_size)?)?;
        let transitions: Vec<i64> = raw
            .chunks_exact(time_size)
            .map(|b| match time_size {
                4 => i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]])),
                _ => i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            })
            .collect();
        if transitions.windows(2).any(|w| w[0] >= w[1]) {
            return None;
        }
        let indices = r.take(c.time)?.to_vec();
        if indices.iter().any(|&i| usize::from(i) >= c.types) {
            return None;
        }
        let types = r
            .take(c.types * 6)?
            .as_chunks::<6>()
            .0
            .iter()
            .map(|b| {
                let utoff = i32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                // RFC 8536: −2³¹ é proibido; isdst só pode ser 0 ou 1.
                (utoff != i32::MIN && b[4] <= 1).then_some((utoff, b[4] == 1))
            })
            .collect::<Option<Vec<_>>>()?;
        // Abreviações, segundos bissextos e indicadores std/ut não mudam o deslocamento.
        Some(Self {
            transitions,
            indices,
            types,
            footer,
        })
    }

    fn offset(&self, unix: i64) -> i32 {
        let Some(&last) = self.transitions.last() else {
            return match &self.footer {
                Some(footer) => footer.offset(unix),
                None => self.types[0].0,
            };
        };
        if unix >= last
            && let Some(footer) = &self.footer
        {
            return footer.offset(unix);
        }
        // Quantas transições já aconteceram em `unix`.
        let passed = self.transitions.partition_point(|&t| t <= unix);
        match passed.checked_sub(1) {
            Some(i) => self.types[usize::from(self.indices[i])].0,
            // Antes da primeira transição, como a glibc: o primeiro tipo sem horário de verão.
            None => {
                self.types
                    .iter()
                    .find(|(_, dst)| !dst)
                    .unwrap_or(&self.types[0])
                    .0
            }
        }
    }
}

/// Regra POSIX de `TZ` (e do rodapé TZif): `std offset [dst [offset] [,início[/hora],fim[/hora]]]`.
/// Deslocamentos guardados como na `tm_gmtoff` (leste positivo).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PosixTz {
    std: i32,
    dst: Option<Dst>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Dst {
    offset: i32,
    start: Rule,
    end: Rule,
}

/// Dia da troca e hora local (em segundos; a extensão v3 permite de −167h a +167h).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rule {
    date: RuleDate,
    time: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleDate {
    /// `Jn`: 1 a 365, sem contar 29 de fevereiro.
    Julian1(u16),
    /// `n`: 0 a 365, contando 29 de fevereiro.
    Julian0(u16),
    /// `Mm.w.d`: dia `d` (0 = domingo) da semana `w` (5 = última) do mês `m`.
    Month { month: u8, week: u8, day: u8 },
}

struct Posix<'a> {
    s: &'a [u8],
}

impl Posix<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.first().copied()
    }
    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.s = &self.s[1..];
            true
        } else {
            false
        }
    }
    fn number(&mut self, max: u32) -> Option<u32> {
        let digits = self.s.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 3 {
            return None;
        }
        let (head, tail) = self.s.split_at(digits);
        self.s = tail;
        let n = head.iter().fold(0u32, |n, &d| n * 10 + u32::from(d - b'0'));
        (n <= max).then_some(n)
    }
    /// Abreviação: 3+ letras, ou `<...>` com letras, dígitos, `+` e `-`.
    fn name(&mut self) -> Option<()> {
        let quoted = self.eat(b'<');
        let len = self
            .s
            .iter()
            .take_while(|b| {
                b.is_ascii_alphabetic()
                    || (quoted && (b.is_ascii_digit() || **b == b'+' || **b == b'-'))
            })
            .count();
        self.s = &self.s[len..];
        (len >= 3 && (!quoted || self.eat(b'>'))).then_some(())
    }
    /// `[+-]hh[:mm[:ss]]` em segundos.
    fn hms(&mut self, max_hours: u32) -> Option<i32> {
        let negative = if self.eat(b'-') {
            true
        } else {
            self.eat(b'+');
            false
        };
        let mut secs = self.number(max_hours)? * 3600;
        if self.eat(b':') {
            secs += self.number(59)? * 60;
            if self.eat(b':') {
                secs += self.number(59)?;
            }
        }
        let secs = i32::try_from(secs).ok()?;
        Some(if negative { -secs } else { secs })
    }
    fn rule(&mut self) -> Option<Rule> {
        let date = if self.eat(b'J') {
            RuleDate::Julian1(u16::try_from(self.number(365)?).ok().filter(|&n| n >= 1)?)
        } else if self.eat(b'M') {
            let month = u8::try_from(self.number(12)?).ok().filter(|&m| m >= 1)?;
            self.eat(b'.').then_some(())?;
            let week = u8::try_from(self.number(5)?).ok().filter(|&w| w >= 1)?;
            self.eat(b'.').then_some(())?;
            let day = u8::try_from(self.number(6)?).ok()?;
            RuleDate::Month { month, week, day }
        } else {
            RuleDate::Julian0(u16::try_from(self.number(365)?).ok()?)
        };
        let time = if self.eat(b'/') {
            self.hms(167)?
        } else {
            2 * 3600
        };
        Some(Rule { date, time })
    }
}

impl PosixTz {
    fn parse(s: &[u8]) -> Option<Self> {
        let mut p = Posix { s };
        p.name()?;
        // POSIX conta o deslocamento a oeste de Greenwich: `<-03>3` é UTC−3.
        let std = -p.hms(24)?;
        if p.s.is_empty() {
            return Some(Self { std, dst: None });
        }
        p.name()?;
        let offset = match p.peek() {
            Some(b'+' | b'-' | b'0'..=b'9') => -p.hms(24)?,
            _ => std + 3600,
        };
        let (start, end) = if p.eat(b',') {
            let start = p.rule()?;
            p.eat(b',').then_some(())?;
            (start, p.rule()?)
        } else {
            // Sem regra, a glibc usa a dos EUA (segundo domingo de março ao primeiro de novembro).
            let us = |month, week| Rule {
                date: RuleDate::Month {
                    month,
                    week,
                    day: 0,
                },
                time: 2 * 3600,
            };
            (us(3, 2), us(11, 1))
        };
        p.s.is_empty().then_some(Self {
            std,
            dst: Some(Dst { offset, start, end }),
        })
    }

    fn offset(&self, unix: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std;
        };
        // Limita a ±35 milhões de anos: a aritmética de datas abaixo não transborda.
        let t = unix.clamp(-(1 << 50), 1 << 50);
        let (year, _, _) = civil_from_days((t + i64::from(self.std)).div_euclid(86_400));
        // A hora de início é dada no horário padrão; a de fim, no de verão.
        let start = dst.start.local(year) - i64::from(self.std);
        let end = dst.end.local(year) - i64::from(dst.offset);
        let in_dst = if start <= end {
            start <= t && t < end
        } else {
            // Hemisfério sul: o verão atravessa a virada do ano.
            !(end <= t && t < start)
        };
        if in_dst { dst.offset } else { self.std }
    }
}

impl Rule {
    /// Instante local da troca no ano `year`, em segundos desde 1970 sem deslocamento.
    fn local(&self, year: i64) -> i64 {
        let jan1 = days_from_civil(year, 1, 1);
        let day = match self.date {
            RuleDate::Julian1(n) => {
                let n = i64::from(n) - 1;
                jan1 + n + i64::from(is_leap(year) && n >= 59)
            }
            RuleDate::Julian0(n) => jan1 + i64::from(n),
            RuleDate::Month { month, week, day } => {
                let first = days_from_civil(year, u32::from(month), 1);
                // 1970-01-01 foi quinta-feira (4).
                let weekday = (first + 4).rem_euclid(7);
                let mut d = first + (i64::from(day) - weekday).rem_euclid(7);
                d += 7 * (i64::from(week) - 1);
                let next_month = if month == 12 {
                    days_from_civil(year + 1, 1, 1)
                } else {
                    days_from_civil(year, u32::from(month) + 1, 1)
                };
                while d >= next_month {
                    d -= 7;
                }
                d
            }
        };
        day * 86_400 + i64::from(self.time)
    }
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// Dias desde 1970-01-01 (algoritmo de Howard Hinnant, calendário gregoriano proléptico).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    // Faixas garantidas pelo algoritmo: dia 1..=31, mês 1..=12; a conversão não trunca.
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAO_PAULO: &str = "/usr/share/zoneinfo/America/Sao_Paulo";
    const BERLIN: &str = "/usr/share/zoneinfo/Europe/Berlin";

    fn tzif(path: &str) -> Tzif {
        Tzif::parse(&std::fs::read(path).expect("zoneinfo do sistema")).expect("TZif válido")
    }

    fn posix(s: &str) -> PosixTz {
        PosixTz::parse(s.as_bytes()).expect(s)
    }

    #[test]
    fn offset_is_a_sane_number_of_seconds() {
        for unix in [0, 1_700_000_000, -1_000_000_000, i64::MAX, i64::MIN] {
            let off = utc_offset(unix);
            assert!((-16 * 3600..=16 * 3600).contains(&off), "{off}");
        }
    }

    #[test]
    fn sao_paulo_had_summer_time_until_2019() {
        let sp = tzif(SAO_PAULO);
        // 2018-01-15 12:00 UTC: horário de verão (−02).
        assert_eq!(sp.offset(1_516_017_600), -7200);
        // 2025-06-01 12:00 UTC e 2100-01-01: −03 (a regra final não tem verão).
        assert_eq!(sp.offset(1_748_779_200), -10800);
        assert_eq!(sp.offset(4_102_444_800), -10800);
    }

    #[test]
    fn berlin_switches_exactly_at_the_transitions() {
        let berlin = tzif(BERLIN);
        // 2025-03-30 01:00 UTC entra o CEST; 2025-10-26 01:00 UTC volta o CET.
        assert_eq!(berlin.offset(1_743_296_400 - 1), 3600);
        assert_eq!(berlin.offset(1_743_296_400), 7200);
        assert_eq!(berlin.offset(1_761_440_400 - 1), 7200);
        assert_eq!(berlin.offset(1_761_440_400), 3600);
        // 2100: depois de qualquer transição listada, vale a regra POSIX do rodapé.
        assert_eq!(berlin.offset(4_102_444_800), 3600);
        assert_eq!(berlin.offset(4_118_083_200), 7200);
        assert_eq!(berlin.footer, Some(posix("CET-1CEST,M3.5.0,M10.5.0/3")));
    }

    #[test]
    fn posix_rules_cover_both_hemispheres_and_all_date_forms() {
        assert_eq!(posix("<-03>3").offset(0), -10800);
        assert_eq!(posix("UTC0").offset(1_700_000_000), 0);
        assert_eq!(posix("<+0530>-5:30").offset(0), 19800);
        let ny = posix("EST5EDT,M3.2.0,M11.1.0");
        // 2025-03-09 07:00 UTC (02:00 EST) começa o EDT; 2025-11-02 06:00 UTC termina.
        assert_eq!(ny.offset(1_741_503_600 - 1), -18000);
        assert_eq!(ny.offset(1_741_503_600), -14400);
        assert_eq!(ny.offset(1_762_063_200 - 1), -14400);
        assert_eq!(ny.offset(1_762_063_200), -18000);
        assert_eq!(posix("EST5EDT"), ny, "sem regra: a dos EUA");
        let sydney = posix("AEST-10AEDT,M10.1.0,M4.1.0/3");
        assert_eq!(sydney.offset(1_736_942_400), 39600, "janeiro: verão");
        assert_eq!(sydney.offset(1_751_371_200), 36000, "julho: padrão");
        // `Jn` não conta 29/02; `n` conta: em 2024 (bissexto) J60 é 1º/03 e 59 é 29/02.
        let start = |s: &str| posix(s).dst.expect("dst").start.local(2024) / 86_400;
        assert_eq!(start("AAA0BBB,J60,J300"), days_from_civil(2024, 3, 1));
        assert_eq!(start("AAA0BBB,59,300"), days_from_civil(2024, 2, 29));
        // Verão o ano todo (extensão v3).
        assert_eq!(posix("EST5EDT,0/0,J365/25").offset(1_700_000_000), -14400);
        for bad in [
            "",
            "AB3",
            "CET",
            "CET-1CEST,M13.1.0,M10.5.0",
            "<ab>3",
            "CET-1x",
            "X99Y",
            "CET-1CEST,M3.5.0",
        ] {
            assert_eq!(PosixTz::parse(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn timezone_reader_rejects_fifo_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().expect("pasta");
        let path = dir.path().join("timezone.fifo");
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).expect("caminho");
        // SAFETY: name é uma string C válida durante a chamada; cria só o FIFO do teste.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(read_bounded(&path).is_none());
        assert!(read_bounded(dir.path()).is_none());
        let source = Source {
            tz: Some(path.into_os_string()),
            localtime: PathBuf::from(LOCALTIME),
            zoneinfo: PathBuf::from(ZONEINFO),
        };
        let mut cache = None;
        assert_eq!(offset_cached(&mut cache, &source, 0), 0);
        assert!(matches!(cache.expect("cache").zone, Zone::Fixed(0)));
        let source = Source {
            tz: Some("timezone.fifo".into()),
            zoneinfo: dir.path().to_path_buf(),
            ..source
        };
        let mut cache = None;
        assert_eq!(offset_cached(&mut cache, &source, 0), 0);
        assert!(matches!(cache.expect("cache").zone, Zone::Fixed(0)));
    }

    #[test]
    fn hostile_tzif_is_rejected_without_panicking() {
        let good = std::fs::read(BERLIN).expect("zoneinfo");
        for len in 0..good.len() {
            assert!(Tzif::parse(&good[..len]).is_none(), "truncado em {len}");
        }
        let mut huge = good.clone();
        huge[32..36].copy_from_slice(&u32::MAX.to_be_bytes()); // timecnt do bloco v1
        assert!(Tzif::parse(&huge).is_none());
        assert!(Tzif::parse(b"TZjf2\0\0\0").is_none());
    }

    #[test]
    fn same_answer_as_glibc_for_the_startup_zone() {
        // A glibc leu o mesmo fuso na partida do processo; os dois têm de concordar.
        let source = Source::from_env();
        let mut cache = None;
        for year in (1900..=2100).step_by(7) {
            for month in [1, 4, 7, 10] {
                let t = days_from_civil(year, month, 15) * 86_400 + 43_200;
                assert_eq!(
                    offset_cached(&mut cache, &source, t),
                    libc_offset(t),
                    "{year}-{month}"
                );
            }
        }
    }

    #[test]
    fn zone_change_is_seen_without_restarting() {
        let dir = tempfile::tempdir().expect("pasta");
        let link = dir.path().join("localtime");
        std::os::unix::fs::symlink(SAO_PAULO, &link).expect("link");
        let mut source = Source {
            tz: None,
            localtime: link.clone(),
            zoneinfo: PathBuf::from(ZONEINFO),
        };
        let july = 1_751_371_200; // 2025-07-01 12:00 UTC
        let mut cache = None;
        assert_eq!(offset_cached(&mut cache, &source, july), -10800);

        // Troca como o timedatectl faz: link novo e `rename` por cima.
        let next = dir.path().join("localtime.new");
        std::os::unix::fs::symlink(BERLIN, &next).expect("link");
        std::fs::rename(&next, &link).expect("rename");
        assert_eq!(offset_cached(&mut cache, &source, july), 7200);

        // Arquivo comum reescrito no lugar (cópia, sem link).
        std::fs::remove_file(&link).expect("remove");
        std::fs::copy(SAO_PAULO, &link).expect("cópia");
        assert_eq!(offset_cached(&mut cache, &source, july), -10800);
        std::fs::write(&link, std::fs::read(BERLIN).expect("zoneinfo")).expect("reescrita");
        assert_eq!(offset_cached(&mut cache, &source, july), 7200);

        // `TZ` vence o arquivo e também é relido a cada consulta.
        source.tz = Some("America/Sao_Paulo".into());
        assert_eq!(offset_cached(&mut cache, &source, july), -10800);
        source.tz = Some(":Europe/Berlin".into());
        assert_eq!(offset_cached(&mut cache, &source, july), 7200);
        source.tz = Some(SAO_PAULO.into());
        assert_eq!(offset_cached(&mut cache, &source, july), -10800);
        source.tz = Some("<+05>-5".into());
        assert_eq!(offset_cached(&mut cache, &source, july), 18000);
        source.tz = Some("".into());
        assert_eq!(offset_cached(&mut cache, &source, july), 0);

        // Sem o arquivo (e sem `TZ`): UTC, como a glibc.
        source.tz = None;
        std::fs::remove_file(&link).expect("remove");
        assert_eq!(offset_cached(&mut cache, &source, july), 0);
    }

    #[test]
    fn tz_names_never_escape_the_zone_database() {
        let source = Source {
            tz: Some("../../etc/passwd".into()),
            localtime: PathBuf::from(LOCALTIME),
            zoneinfo: PathBuf::from(ZONEINFO),
        };
        assert_eq!(source.spec(), Spec::Posix("../../etc/passwd".into()));
    }

    #[test]
    fn civil_round_trip() {
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }
}
