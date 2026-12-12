//! Ícones do tema freedesktop para o menu radial: busca pela especificação
//! Icon Theme, rasterização (SVG com resvg, PNG com tiny-skia) e cache.
//!
//! Só o nome do ícone vai para o log em caso de falha, nunca o conteúdo de arquivos.
//! Nada aqui roda com o menu fechado: o cache é preenchido na primeira abertura.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use resvg::{tiny_skia, usvg};
use toolbox_radial::RadialIcon;

/// Item que mostra o ícone do aplicativo (freedesktop), e não um glifo do ToolBox: abrir app,
/// janela do seletor radial e a gaveta de janelas de um app. Vale no menu radial e no editor
/// das Configurações, para o mesmo item ter a mesma cara nos dois.
pub fn keeps_app_icon(item: &toolbox_core::menu::MenuItem) -> bool {
    matches!(
        item.action,
        Some(
            toolbox_core::action::Action::Launch { .. }
                | toolbox_core::action::Action::FocusWindow { .. }
        )
    ) || (item.is_submenu()
        && !toolbox_core::window_switcher::is_more_drawer(item)
        && toolbox_core::window_switcher::has_focus_window(&item.items))
}

/// Glifo do ToolBox que o item mostra, no radial e no editor: nenhum para apps
/// ([`keeps_app_icon`]) e para nomes sem desenho; a pasta aberta para uma ação com o ícone da
/// gaveta, que fica só para o submenu.
pub fn item_glyph(
    item: &toolbox_core::menu::MenuItem,
) -> Option<&'static toolbox_radial::glyphs::Glyph> {
    if keeps_app_icon(item) {
        return None;
    }
    let glyph = toolbox_radial::glyphs::find(item.icon.as_deref()?)?;
    if glyph.name == "gaveta" && item.action.is_some() {
        return toolbox_radial::glyphs::find("pasta");
    }
    Some(glyph)
}

/// Só ações usam glyphs próprios; aplicativos (e apps do seletor radial de janelas) conservam o
/// ícone freedesktop.
pub(crate) fn action_glyph(
    item: &toolbox_core::menu::MenuItem,
    theme: &toolbox_core::theme::Theme,
    size: u32,
    index: usize,
) -> Option<Arc<RadialIcon>> {
    let name = item_glyph(item)?.name;
    let normal = RadialIcon::glyph(name, &theme.icons, size, theme.item.icon)?;
    let color = theme
        .item_focus
        .icon
        .get(index)
        .copied()
        .unwrap_or(theme.item.icon);
    let focus = RadialIcon::glyph(name, &theme.icons, size, color)?;
    Some(RadialIcon::with_focus(normal, focus))
}

/// Temas tentados depois do tema do usuário e dos que ele herda. O fundo do menu
/// é escuro: `breeze-dark` (glifos claros) vem antes de `breeze`; `hicolor` é
/// o último, como manda a especificação.
const FALLBACK_THEMES: [&str; 3] = ["breeze-dark", "breeze", "hicolor"];
/// Arquivos maiores que isto são ignorados (ícone de tema nunca chega perto).
const MAX_ICON_BYTES: u64 = 1 << 20;
/// Limite do cache; passou disso, recomeça (um menu usa poucas dezenas).
const CACHE_MAX: usize = 256;
/// Máximo de temas na cadeia de `Inherits`, contra ciclos.
const MAX_THEMES: usize = 8;
/// Máximo de nomes examinados ao seguir `Inherits` (cada tema pode listar milhares).
const MAX_INHERIT_VISITS: usize = 64;
/// Faixa aceita para `Size`, `MinSize`, `MaxSize`, `Threshold` e `Scale` do `index.theme`.
const INDEX_RANGE: std::ops::RangeInclusive<u32> = 1..=1024;
/// Lado máximo de um PNG, lido do cabeçalho antes de decodificar.
const MAX_RASTER_SIDE: u32 = 4096;
/// Área máxima de um PNG (4 Mpx = 16 MiB em RGBA), também antes de decodificar.
const MAX_RASTER_PIXELS: u64 = 4 * 1024 * 1024;
/// Máximo de elementos num SVG de ícone (os do Breeze têm poucas dezenas).
const MAX_SVG_ELEMENTS: usize = 10_000;
/// Máximo de `<use>`: cada um replica uma subárvore, e encadeados multiplicam.
const MAX_SVG_USES: usize = 8;
/// Maior lado aceito do tamanho intrínseco do SVG, em unidades do usuário.
const MAX_SVG_EXTENT: f32 = 100_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirKind {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirInfo {
    path: String,
    size: u32,
    min: u32,
    max: u32,
    threshold: u32,
    scale: u32,
    kind: DirKind,
}

impl DirInfo {
    /// Distância em pixels entre a pasta e o tamanho pedido (0 = serve exatamente).
    fn distance(&self, px: u32) -> u32 {
        // As faixas são validadas em `parse_index`; a aritmética saturante protege
        // contra `DirInfo` montado de outra forma.
        let s = self.scale.max(1);
        let outside = |lo: u32, hi: u32| {
            if px < lo {
                lo - px
            } else {
                px.saturating_sub(hi)
            }
        };
        match self.kind {
            DirKind::Fixed => self.size.saturating_mul(s).abs_diff(px),
            DirKind::Scalable => outside(self.min.saturating_mul(s), self.max.saturating_mul(s)),
            DirKind::Threshold => outside(
                self.size.saturating_sub(self.threshold).saturating_mul(s),
                self.size.saturating_add(self.threshold).saturating_mul(s),
            ),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ThemeIndex {
    inherits: Vec<String>,
    dirs: Vec<DirInfo>,
}

/// Lê `Theme=` da seção `[Icons]` do `kdeglobals` (só essa chave).
fn parse_theme_key(text: &str) -> Option<String> {
    let mut in_icons = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_icons = line == "[Icons]";
        } else if in_icons && let Some(value) = line.strip_prefix("Theme=") {
            let value = value.trim();
            return (!value.is_empty()).then(|| value.to_owned());
        }
    }
    None
}

fn parse_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_index(text: &str) -> ThemeIndex {
    let mut sections: Vec<(String, HashMap<String, String>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name.to_owned(), HashMap::new()));
        } else if let Some((key, value)) = line.split_once('=')
            && let Some((_, map)) = sections.last_mut()
        {
            map.entry(key.trim().to_owned())
                .or_insert_with(|| value.trim().to_owned());
        }
    }
    let mut index = ThemeIndex::default();
    let Some((_, header)) = sections.iter().find(|(n, _)| n == "Icon Theme") else {
        return index;
    };
    if let Some(v) = header.get("Inherits") {
        index.inherits = parse_list(v);
    }
    let mut names = header
        .get("Directories")
        .map(|v| parse_list(v))
        .unwrap_or_default();
    if let Some(v) = header.get("ScaledDirectories") {
        names.extend(parse_list(v));
    }
    for name in names {
        let Some((_, map)) = sections.iter().find(|(n, _)| *n == name) else {
            continue;
        };
        // Valor ausente → `None`; presente fora da faixa → pasta descartada.
        let number = |key: &str| -> Result<Option<u32>, ()> {
            match map.get(key) {
                None => Ok(None),
                Some(v) => match v.parse::<u32>() {
                    Ok(n) if INDEX_RANGE.contains(&n) => Ok(Some(n)),
                    _ => Err(()),
                },
            }
        };
        let (Ok(Some(size)), Ok(min), Ok(max), Ok(threshold), Ok(scale)) = (
            number("Size"),
            number("MinSize"),
            number("MaxSize"),
            number("Threshold"),
            number("Scale"),
        ) else {
            continue;
        };
        let (min, max) = (min.unwrap_or(size), max.unwrap_or(size));
        if min > max {
            continue;
        }
        let kind = match map.get("Type").map(String::as_str) {
            Some("Fixed") => DirKind::Fixed,
            Some("Scalable") => DirKind::Scalable,
            _ => DirKind::Threshold,
        };
        index.dirs.push(DirInfo {
            path: name,
            size,
            min,
            max,
            threshold: threshold.unwrap_or(2),
            scale: scale.unwrap_or(1),
            kind,
        });
    }
    index
}

/// Lê um arquivo de texto de até `MAX_ICON_BYTES` (o `index.theme` do Papirus tem ~100 KiB).
fn read_small_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_ICON_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_ICON_BYTES).then_some(text)
}

/// Aceita só nomes simples do tema; caminhos absolutos são tratados à parte.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains("..") && !name.contains('\0')
}

/// Busca, rasteriza e guarda em cache os ícones do menu.
#[derive(Debug)]
pub struct Icons {
    bases: Vec<PathBuf>,
    pixmaps: Vec<PathBuf>,
    theme: String,
    indexes: HashMap<String, Option<Arc<ThemeIndex>>>,
    chain: Option<Vec<String>>,
    cache: HashMap<(String, u32), Option<Arc<RadialIcon>>>,
}

impl Icons {
    /// Tema atual do KDE (`[Icons] Theme` do `kdeglobals`) e diretórios XDG.
    pub fn new() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join(".config")));
        let theme = config
            .and_then(|c| fs::read_to_string(c.join("kdeglobals")).ok())
            .and_then(|text| parse_theme_key(&text))
            .unwrap_or_else(|| "breeze-dark".into());
        let mut bases = Vec::new();
        if let Some(h) = &home {
            bases.push(h.join(".local/share/icons"));
            bases.push(h.join(".icons"));
        }
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        bases.extend(
            data_dirs
                .split(':')
                .filter(|d| !d.is_empty())
                .map(|d| Path::new(d).join("icons")),
        );
        Self::with_dirs(bases, vec![PathBuf::from("/usr/share/pixmaps")], theme)
    }

    fn with_dirs(bases: Vec<PathBuf>, pixmaps: Vec<PathBuf>, theme: String) -> Self {
        Self {
            bases,
            pixmaps,
            theme,
            indexes: HashMap::new(),
            chain: None,
            cache: HashMap::new(),
        }
    }

    /// Ícone `size`×`size` pronto para o desenho; `None` se não existe ou é inválido
    /// (a ausência também fica em cache: nada é procurado de novo a cada quadro).
    pub fn get(&mut self, name: &str, size: u32) -> Option<Arc<RadialIcon>> {
        let size = size.clamp(8, 512);
        let key = (name.to_owned(), size);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        if self.cache.len() >= CACHE_MAX {
            self.cache.clear();
        }
        let loaded = self
            .resolve(name, size)
            .and_then(|path| rasterize(&path, size))
            .map(Arc::new);
        if loaded.is_none() {
            tracing::debug!(source = "icons", icon = name, "ícone não encontrado");
        }
        self.cache.insert(key, loaded.clone());
        loaded
    }

    fn index(&mut self, theme: &str) -> Option<Arc<ThemeIndex>> {
        if let Some(cached) = self.indexes.get(theme) {
            return cached.clone();
        }
        let parsed = valid_name(theme)
            .then(|| {
                self.bases
                    .iter()
                    .find_map(|b| read_small_text(&b.join(theme).join("index.theme")))
            })
            .flatten()
            .map(|text| Arc::new(parse_index(&text)));
        self.indexes.insert(theme.to_owned(), parsed.clone());
        parsed
    }

    /// Tema do usuário, os que ele herda e os de reserva, sem repetir.
    fn themes(&mut self) -> Vec<String> {
        if let Some(chain) = &self.chain {
            return chain.clone();
        }
        // Busca em largura, deduplicada ao enfileirar e com teto de nomes
        // examinados: um `Inherits` com milhares de repetições custa O(limite).
        let mut chain: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::from([self.theme.clone()]);
        let mut queue = VecDeque::from([self.theme.clone()]);
        let mut visits = 0usize;
        while let Some(theme) = queue.pop_front() {
            if chain.len() >= MAX_THEMES {
                break;
            }
            if let Some(index) = self.index(&theme) {
                for parent in &index.inherits {
                    visits += 1;
                    if visits > MAX_INHERIT_VISITS {
                        break;
                    }
                    if seen.insert(parent.clone()) {
                        queue.push_back(parent.clone());
                    }
                }
            }
            chain.push(theme);
        }
        for fallback in FALLBACK_THEMES {
            if !chain.iter().any(|t| t == fallback) {
                chain.push(fallback.into());
            }
        }
        self.chain = Some(chain.clone());
        chain
    }

    fn resolve(&mut self, name: &str, size: u32) -> Option<PathBuf> {
        if Path::new(name).is_absolute() {
            return Path::new(name).is_file().then(|| PathBuf::from(name));
        }
        if !valid_name(name) {
            return None;
        }
        for theme in self.themes() {
            let Some(index) = self.index(&theme) else {
                continue;
            };
            if let Some(path) = find_in_theme(&self.bases, &theme, &index, name, size) {
                return Some(path);
            }
        }
        // Último recurso da especificação: /usr/share/pixmaps.
        self.pixmaps.iter().find_map(|dir| {
            ["svg", "png"]
                .iter()
                .map(|ext| dir.join(format!("{name}.{ext}")))
                .find(|p| p.is_file())
        })
    }
}

impl Default for Icons {
    fn default() -> Self {
        Self::new()
    }
}

/// Pastas do tema da mais próxima à mais distante do tamanho pedido; o primeiro
/// arquivo encontrado ganha (SVG antes de PNG no mesmo diretório).
fn find_in_theme(
    bases: &[PathBuf],
    theme: &str,
    index: &ThemeIndex,
    name: &str,
    size: u32,
) -> Option<PathBuf> {
    let mut dirs: Vec<(u32, &DirInfo)> = index.dirs.iter().map(|d| (d.distance(size), d)).collect();
    dirs.sort_by_key(|(distance, _)| *distance);
    for (_, dir) in dirs {
        for base in bases {
            let folder = base.join(theme).join(&dir.path);
            for ext in ["svg", "png"] {
                let file = folder.join(format!("{name}.{ext}"));
                if file.is_file() {
                    return Some(file);
                }
            }
        }
    }
    None
}

fn rasterize(path: &Path, size: u32) -> Option<RadialIcon> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_ICON_BYTES {
        return None;
    }
    let data = fs::read(path).ok()?;
    if data.len() as u64 > MAX_ICON_BYTES {
        // O arquivo cresceu entre o `metadata` e a leitura.
        return None;
    }
    let mut target = tiny_skia::Pixmap::new(size, size)?;
    match path.extension().and_then(|e| e.to_str()) {
        Some("svg") => {
            if !svg_is_reasonable(&data) {
                return None;
            }
            let tree = usvg::Tree::from_data(&data, &svg_options()).ok()?;
            let (w, h) = (tree.size().width(), tree.size().height());
            if !(w > 0.0 && h > 0.0 && w <= MAX_SVG_EXTENT && h <= MAX_SVG_EXTENT) {
                return None;
            }
            if count_nodes(tree.root(), MAX_SVG_ELEMENTS) > MAX_SVG_ELEMENTS {
                return None;
            }
            let fit = size as f32 / w.max(h);
            let transform = tiny_skia::Transform::from_row(
                fit,
                0.0,
                0.0,
                fit,
                (size as f32 - w * fit) / 2.0,
                (size as f32 - h * fit) / 2.0,
            );
            resvg::render(&tree, transform, &mut target.as_mut());
        }
        Some("png") => {
            let (pw, ph) = png_dimensions(&data)?;
            if !raster_fits(pw, ph) {
                return None;
            }
            let source = tiny_skia::Pixmap::decode_png(&data).ok()?;
            let (w, h) = (source.width() as f32, source.height() as f32);
            let fit = size as f32 / w.max(h);
            let paint = tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bicubic,
                ..tiny_skia::PixmapPaint::default()
            };
            let transform = tiny_skia::Transform::from_row(
                fit,
                0.0,
                0.0,
                fit,
                (size as f32 - w * fit) / 2.0,
                (size as f32 - h * fit) / 2.0,
            );
            target.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
        }
        _ => return None,
    }
    RadialIcon::new(size, size, target.take())
}

/// Largura e altura do chunk IHDR (sempre o primeiro, logo após a assinatura).
fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let header = data.get(..24)?;
    if header[..8] != SIGNATURE || &header[12..16] != b"IHDR" {
        return None;
    }
    let be = |at: usize| {
        u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]])
    };
    Some((be(16), be(20)))
}

fn raster_fits(w: u32, h: u32) -> bool {
    (1..=MAX_RASTER_SIDE).contains(&w)
        && (1..=MAX_RASTER_SIDE).contains(&h)
        && u64::from(w) * u64::from(h) <= MAX_RASTER_PIXELS
}

/// Varredura textual antes do parser: limita elementos e `<use>` (a expansão de
/// `<use>` encadeados acontece dentro do parser, onde não dá para medir) e recusa
/// entidades DTD, `<image>` e `<feImage>` (raster embutido ou arquivo externo).
///
/// Recusa também:
/// - SVG comprimido (gzip, `1f 8b`): o usvg o descomprimiria sem limite, e a varredura
///   veria só bytes comprimidos. Temas instalam `.svg` sem compressão; `.svgz` nem é
///   procurado.
/// - `<marker>` e qualquer `marker` em atributo ou estilo (`marker-start`, `marker-end`,
///   `marker: url(#m)`): o usvg instancia o marcador em cada vértice do caminho, o que
///   multiplica os nós depois da varredura. Ícones de tema não usam marcadores; a busca
///   é pela palavra em qualquer lugar, sem diferenciar maiúsculas (recusar um ícone a
///   mais só custa o ícone).
fn svg_is_reasonable(data: &[u8]) -> bool {
    if data.starts_with(&[0x1f, 0x8b]) {
        return false;
    }
    if data.windows(6).any(|w| w.eq_ignore_ascii_case(b"marker")) {
        return false;
    }
    let (mut elements, mut uses) = (0usize, 0usize);
    for (at, _) in data.iter().enumerate().filter(|(_, b)| **b == b'<') {
        let rest = &data[at + 1..];
        let end = rest
            .iter()
            .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            .unwrap_or(rest.len());
        let tag = &rest[..end];
        if tag.starts_with(b"!ENTITY") {
            return false;
        }
        if tag.first().is_none_or(|b| matches!(b, b'!' | b'?')) {
            continue;
        }
        // Sem o prefixo de namespace (`svg:use` conta como `use`).
        let local = tag.rsplit(|b| *b == b':').next().unwrap_or(tag);
        match local {
            b"image" | b"feImage" => return false,
            b"use" => uses += 1,
            _ => {}
        }
        elements += 1;
        if elements > MAX_SVG_ELEMENTS || uses > MAX_SVG_USES {
            return false;
        }
    }
    true
}

/// Sem acesso a arquivos nem imagens embutidas: os dois resolvedores recusam tudo
/// (o padrão do usvg leria caminhos absolutos do disco).
fn svg_options() -> usvg::Options<'static> {
    usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    }
}

/// Conta os nós da árvore já expandida, parando logo depois de `limit`.
fn count_nodes(group: &usvg::Group, limit: usize) -> usize {
    let mut count = 0usize;
    let mut stack = vec![group];
    while let Some(g) = stack.pop() {
        for node in g.children() {
            count += 1;
            if count > limit {
                return count;
            }
            if let usvg::Node::Group(child) = node {
                stack.push(child);
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = "[Icon Theme]\nName=Teste\nInherits=pai, avo\nDirectories=16x16/actions,48x48/apps,scalable/apps\n\n[16x16/actions]\nSize=16\nType=Fixed\n\n[48x48/apps]\nSize=48\nType=Threshold\nThreshold=4\n\n[scalable/apps]\nSize=48\nMinSize=8\nMaxSize=256\nType=Scalable\n";
    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect width="24" height="24" fill="#ff0000"/></svg>"##;

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("pai")).expect("pastas");
        fs::write(path, bytes).expect("arquivo");
    }

    fn fixture() -> (tempfile::TempDir, Icons) {
        let dir = tempfile::tempdir().expect("tmp");
        let base = dir.path().join("icons");
        write(&base.join("meu/index.theme"), INDEX.as_bytes());
        let icons = Icons::with_dirs(vec![base], vec![dir.path().join("pixmaps")], "meu".into());
        (dir, icons)
    }

    #[test]
    fn reads_only_theme_key_of_icons_section() {
        let text = "[General]\nTheme=errado\n[Icons]\nTheme=Papirus-Dark\n[Outra]\nTheme=x\n";
        assert_eq!(parse_theme_key(text).as_deref(), Some("Papirus-Dark"));
        assert_eq!(parse_theme_key("[Icons]\nTheme=\n"), None);
        assert_eq!(parse_theme_key("[General]\nTheme=x\n"), None);
    }

    #[test]
    fn parses_index_directories_and_inherits() {
        let index = parse_index(INDEX);
        assert_eq!(index.inherits, ["pai", "avo"]);
        assert_eq!(index.dirs.len(), 3);
        assert_eq!(index.dirs[1].kind, DirKind::Threshold);
        assert_eq!(index.dirs[1].threshold, 4);
        assert_eq!(index.dirs[2].min, 8);
    }

    #[test]
    fn directory_distance_follows_the_spec() {
        let index = parse_index(INDEX);
        let [fixed, threshold, scalable] = [&index.dirs[0], &index.dirs[1], &index.dirs[2]];
        assert_eq!(fixed.distance(16), 0);
        assert_eq!(fixed.distance(28), 12);
        assert_eq!(threshold.distance(50), 0);
        assert_eq!(threshold.distance(30), 14);
        assert_eq!(scalable.distance(28), 0);
        assert_eq!(scalable.distance(512), 256);
        let scaled = DirInfo {
            scale: 2,
            ..fixed.clone()
        };
        assert_eq!(scaled.distance(32), 0);
    }

    #[test]
    fn picks_closest_directory_and_svg_over_png() {
        let (dir, mut icons) = fixture();
        let base = dir.path().join("icons/meu");
        write(&base.join("16x16/actions/copy.png"), b"x");
        write(&base.join("scalable/apps/copy.svg"), SVG.as_bytes());
        // 16 px: a pasta fixa de 16 px é a mais próxima.
        assert_eq!(
            icons.resolve("copy", 16),
            Some(base.join("16x16/actions/copy.png"))
        );
        // 28 px: só a scalable serve exatamente.
        assert_eq!(
            icons.resolve("copy", 28),
            Some(base.join("scalable/apps/copy.svg"))
        );
    }

    #[test]
    fn falls_back_to_inherited_and_fallback_themes() {
        let (dir, mut icons) = fixture();
        let base = dir.path().join("icons");
        write(
            &base.join("pai/index.theme"),
            b"[Icon Theme]\nDirectories=16x16/actions\n\n[16x16/actions]\nSize=16\nType=Fixed\n",
        );
        write(&base.join("pai/16x16/actions/herdado.png"), b"x");
        write(
            &base.join("hicolor/index.theme"),
            b"[Icon Theme]\nDirectories=16x16/apps\n\n[16x16/apps]\nSize=16\nType=Fixed\n",
        );
        write(&base.join("hicolor/16x16/apps/reserva.png"), b"x");
        assert_eq!(
            icons.resolve("herdado", 16),
            Some(base.join("pai/16x16/actions/herdado.png"))
        );
        assert_eq!(
            icons.resolve("reserva", 16),
            Some(base.join("hicolor/16x16/apps/reserva.png"))
        );
        assert_eq!(icons.resolve("inexistente", 16), None);
        let chain = icons.themes();
        assert_eq!(chain.first().map(String::as_str), Some("meu"));
        assert_eq!(chain.last().map(String::as_str), Some("hicolor"));
    }

    #[test]
    fn pixmaps_and_absolute_paths_and_unsafe_names() {
        let (dir, mut icons) = fixture();
        let pixmap = dir.path().join("pixmaps/solto.svg");
        write(&pixmap, SVG.as_bytes());
        assert_eq!(icons.resolve("solto", 16), Some(pixmap.clone()));
        assert_eq!(
            icons.resolve(&pixmap.to_string_lossy(), 16),
            Some(pixmap.clone())
        );
        assert_eq!(icons.resolve("../pixmaps/solto", 16), None);
        assert_eq!(icons.resolve("a/b", 16), None);
        assert_eq!(icons.resolve("/nao/existe.svg", 16), None);
    }

    #[test]
    fn rasterizes_svg_to_premultiplied_rgba_at_requested_size() {
        let (dir, mut icons) = fixture();
        write(&dir.path().join("pixmaps/vermelho.svg"), SVG.as_bytes());
        let icon = icons.get("vermelho", 32).expect("ícone");
        assert_eq!((icon.width(), icon.height()), (32, 32));
        let center = &icon.rgba()[(16 * 32 + 16) * 4..][..4];
        assert_eq!(center, [255, 0, 0, 255]);
    }

    #[test]
    fn rasterizes_png_scaled_and_caches_misses() {
        let (dir, mut icons) = fixture();
        let mut source = tiny_skia::Pixmap::new(4, 4).expect("pixmap");
        source.fill(tiny_skia::Color::from_rgba8(0, 0, 255, 255));
        write(
            &dir.path().join("pixmaps/azul.png"),
            &source.encode_png().expect("png"),
        );
        let icon = icons.get("azul", 16).expect("ícone");
        let center = &icon.rgba()[(8 * 16 + 8) * 4..][..4];
        assert_eq!(center, [0, 0, 255, 255]);
        assert!(icons.get("nada", 16).is_none());
        // O arquivo aparece depois, mas a ausência já está em cache.
        write(&dir.path().join("pixmaps/nada.svg"), SVG.as_bytes());
        assert!(icons.get("nada", 16).is_none());
        assert!(icons.get("nada", 24).is_some());
    }

    #[test]
    fn corrupt_or_oversized_files_are_ignored() {
        let (dir, mut icons) = fixture();
        write(&dir.path().join("pixmaps/quebrado.svg"), b"<svg");
        write(&dir.path().join("pixmaps/quebrado2.png"), b"nao e png");
        assert!(icons.get("quebrado", 16).is_none());
        assert!(icons.get("quebrado2", 16).is_none());
        let grande = vec![b' '; MAX_ICON_BYTES as usize + 1];
        write(&dir.path().join("pixmaps/grande.svg"), &grande);
        assert!(icons.get("grande", 16).is_none());
    }

    /// PNG 1×1 válido com o IHDR reescrito: o cabeçalho anuncia `w`×`h`, mas o
    /// arquivo continua minúsculo (o caso do PNG uniforme gigante comprimido).
    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        let mut bytes = tiny_skia::Pixmap::new(1, 1)
            .expect("pixmap")
            .encode_png()
            .expect("png");
        bytes[16..20].copy_from_slice(&w.to_be_bytes());
        bytes[20..24].copy_from_slice(&h.to_be_bytes());
        bytes
    }

    #[test]
    fn png_dimensions_are_checked_before_decoding() {
        let (dir, mut icons) = fixture();
        let huge = png_claiming(60_000, 60_000);
        assert!(huge.len() < 200, "arquivo pequeno, cabeçalho gigante");
        assert_eq!(png_dimensions(&huge), Some((60_000, 60_000)));
        write(&dir.path().join("pixmaps/gigante.png"), &huge);
        assert!(icons.get("gigante", 16).is_none());
        // Lado dentro do limite, mas área acima de 4 Mpx.
        write(
            &dir.path().join("pixmaps/faixa.png"),
            &png_claiming(4096, 2048),
        );
        assert!(icons.get("faixa", 16).is_none());
        assert!(raster_fits(4096, 1024));
        assert!(!raster_fits(4097, 1));
        assert!(!raster_fits(0, 16));
        assert_eq!(png_dimensions(b"\x89PNG\r\n\x1a\n curto"), None);
        assert_eq!(png_dimensions(&[0u8; 32]), None);
    }

    #[test]
    fn svg_limits_reject_expensive_or_embedded_content() {
        let (dir, mut icons) = fixture();
        let svg = |body: &str, viewbox: &str| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="{viewbox}">{body}</svg>"##
            )
        };
        let base = r##"<rect id="r" width="24" height="24" fill="#00ff00"/>"##;
        let cases = [
            (
                "ok",
                svg(&format!("{base}<use xlink:href=\"#r\"/>"), "0 0 24 24"),
                true,
            ),
            (
                "usos",
                svg(
                    &format!(
                        "{base}{}",
                        "<use xlink:href=\"#r\"/>".repeat(MAX_SVG_USES + 1)
                    ),
                    "0 0 24 24",
                ),
                false,
            ),
            (
                "prefixo",
                svg(
                    &format!(
                        "{base}{}",
                        "<svg:use xlink:href=\"#r\"/>".repeat(MAX_SVG_USES + 1)
                    ),
                    "0 0 24 24",
                ),
                false,
            ),
            (
                "nos",
                svg(&"<g/>".repeat(MAX_SVG_ELEMENTS + 1), "0 0 24 24"),
                false,
            ),
            (
                "imagem",
                svg(
                    r##"<image width="24" height="24" xlink:href="data:image/png;base64,AAAA"/>"##,
                    "0 0 24 24",
                ),
                false,
            ),
            (
                "feimage",
                svg(
                    r##"<filter id="f"><feImage xlink:href="#r"/></filter>"##,
                    "0 0 24 24",
                ),
                false,
            ),
            ("vasto", svg(base, "0 0 1000000 1000000"), false),
            (
                "marcador",
                svg(
                    r##"<marker id="m"><rect width="1" height="1"/></marker><path d="M0 0L1 1L2 2" marker-mid="url(#m)"/>"##,
                    "0 0 24 24",
                ),
                false,
            ),
            (
                "estilo-marcador",
                svg(
                    r##"<path d="M0 0L1 1" style="MARKER-END:url(#m)"/>"##,
                    "0 0 24 24",
                ),
                false,
            ),
        ];
        for (name, text, accepted) in &cases {
            write(
                &dir.path().join(format!("pixmaps/{name}.svg")),
                text.as_bytes(),
            );
            assert_eq!(icons.get(name, 16).is_some(), *accepted, "caso {name}");
        }
        let entity = format!(
            "<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY a \"aaaa\">]>{}",
            svg(base, "0 0 24 24")
        );
        assert!(!svg_is_reasonable(entity.as_bytes()));
        assert!(svg_is_reasonable(cases[0].1.as_bytes()));
        // SVG comprimido (gzip) com o nome `.svg`: recusado antes de chegar ao usvg, que
        // descomprimiria sem limite.
        let mut gz = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03];
        gz.extend_from_slice(cases[0].1.as_bytes());
        assert!(!svg_is_reasonable(&gz));
        write(&dir.path().join("pixmaps/comprimido.svg"), &gz);
        assert!(icons.get("comprimido", 16).is_none());
    }

    #[test]
    fn svg_resolvers_never_read_files() {
        let (dir, mut icons) = fixture();
        // Mesmo que um `<image>` escapasse da varredura, o resolvedor recusa.
        let options = svg_options();
        let path = dir.path().join("pixmaps/qualquer.png");
        assert!(
            (options.image_href_resolver.resolve_string)(&path.to_string_lossy(), &options)
                .is_none()
        );
        let _ = icons.get("nada", 16);
    }

    #[test]
    fn huge_inherits_lists_are_deduplicated_and_bounded() {
        let (dir, mut icons) = fixture();
        let base = dir.path().join("icons");
        let mut many: Vec<String> = vec!["pai".into(); 5000];
        many.extend((0..5000).map(|i| format!("t{i}")));
        let header = format!("[Icon Theme]\nInherits={}\n", many.join(","));
        write(&base.join("meu/index.theme"), header.as_bytes());
        write(&base.join("pai/index.theme"), header.as_bytes());
        let start = std::time::Instant::now();
        let chain = icons.themes();
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(&chain[..2], ["meu", "pai"]);
        assert!(chain.len() <= MAX_THEMES + FALLBACK_THEMES.len());
        let unique: HashSet<&String> = chain.iter().collect();
        assert_eq!(unique.len(), chain.len(), "sem repetições");
    }

    #[test]
    fn index_values_out_of_range_drop_the_directory() {
        let text = "[Icon Theme]\nDirectories=a,b,c,d,e,f\n\
            [a]\nSize=4294967295\nType=Fixed\n\
            [b]\nSize=0\n\
            [c]\nSize=16\nScale=99999\n\
            [d]\nSize=16\nThreshold=-1\n\
            [e]\nSize=48\nMinSize=64\nMaxSize=32\nType=Scalable\n\
            [f]\nSize=1024\nScale=1024\nThreshold=1024\n";
        let index = parse_index(text);
        assert_eq!(index.dirs.len(), 1);
        assert_eq!(index.dirs[0].path, "f");
        // Sem pânico mesmo nos extremos, com `DirInfo` montado à mão.
        let extreme = DirInfo {
            size: u32::MAX,
            threshold: u32::MAX,
            scale: u32::MAX,
            ..index.dirs[0].clone()
        };
        let _ = extreme.distance(16);
        for kind in [DirKind::Fixed, DirKind::Scalable] {
            let d = DirInfo {
                kind,
                min: u32::MAX,
                max: u32::MAX,
                ..extreme.clone()
            };
            let _ = d.distance(u32::MAX);
        }
    }
}

#[cfg(test)]
mod glyph_tests {
    use super::*;
    use toolbox_core::{action::Action, menu::MenuItem};
    #[test]
    fn default_menu_resolves_every_action_and_folder() {
        let config = toolbox_core::config::Config::from_toml_str(include_str!(
            "../../../apps/toolboxd/src/default_config.toml"
        ))
        .expect("configuração padrão válida");
        fn check(items: &[MenuItem]) {
            for (index, item) in items.iter().enumerate() {
                if item.action.is_some() {
                    assert_ne!(
                        item.icon.as_deref().map(toolbox_radial::glyphs::alias),
                        Some("gaveta")
                    );
                }
                // Toda ação e gaveta com ícone segue o tema com desenho próprio; só abrir
                // aplicativo mantém o ícone do app.
                let resolved =
                    action_glyph(item, &toolbox_core::theme::Theme::toolbox(), 32, index);
                let expected =
                    !matches!(item.action, Some(Action::Launch { .. })) && item.icon.is_some();
                assert_eq!(
                    resolved.is_some(),
                    expected,
                    "{} ({:?})",
                    item.label,
                    item.icon
                );
                check(&item.items);
            }
        }
        check(&config.menu.items);
    }
    /// Na mesma gaveta, itens vizinhos não repetem o desenho; só famílias de variantes da mesma
    /// operação (algoritmos de hash, formatos de imagem, estilos de caixa) dividem um glifo.
    #[test]
    fn default_drawers_do_not_repeat_a_glyph_side_by_side() {
        const FAMILIES: &[&[&str]] = &[
            &["SHA-256", "SHA-1", "MD5"],
            &["Para PNG", "Para JPEG", "Para WebP"],
            &["MAIÚSCULAS", "minúsculas", "Título"],
            &[
                "camelCase",
                "PascalCase",
                "snake_case",
                "kebab-case",
                "CONSTANT_CASE",
            ],
        ];
        let config = toolbox_core::config::Config::from_toml_str(include_str!(
            "../../../apps/toolboxd/src/default_config.toml"
        ))
        .expect("configuração padrão válida");
        fn check(items: &[MenuItem], repeats: &mut Vec<String>) {
            for (i, a) in items.iter().enumerate() {
                for b in &items[..i] {
                    let glyph = |item: &MenuItem| {
                        item.icon
                            .as_deref()
                            .and_then(toolbox_radial::glyphs::find)
                            .map(|g| g.name)
                    };
                    let family = FAMILIES
                        .iter()
                        .any(|f| f.contains(&a.label.as_str()) && f.contains(&b.label.as_str()));
                    if glyph(a).is_some() && glyph(a) == glyph(b) && !family {
                        repeats.push(format!("{} = {} ({:?})", b.label, a.label, glyph(a)));
                    }
                }
                check(&a.items, repeats);
            }
        }
        let mut repeats = Vec::new();
        check(&config.menu.items, &mut repeats);
        assert!(
            repeats.is_empty(),
            "glifo repetido na mesma gaveta: {repeats:#?}"
        );
    }

    /// Ação com o ícone de pasta (o seletor oferece "folder") segue o tema com a pasta aberta,
    /// que não se confunde com a gaveta (o submenu).
    #[test]
    fn open_path_with_folder_icon_uses_the_open_folder_glyph() {
        let theme = toolbox_core::theme::Theme::toolbox();
        let mut item = MenuItem {
            label: "Downloads".into(),
            icon: Some("folder".into()),
            action: Some(Action::OpenPath {
                path: "~/Downloads".into(),
            }),
            items: vec![],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        let open = action_glyph(&item, &theme, 32, 0).expect("pasta segue o tema");
        let pasta = RadialIcon::glyph("pasta", &theme.icons, 32, theme.item.icon).expect("pasta");
        assert_eq!(open.rgba(), pasta.rgba());
        item.action = None;
        let drawer = action_glyph(&item, &theme, 32, 0).expect("gaveta");
        assert_ne!(drawer.rgba(), open.rgba());
    }

    #[test]
    fn keeps_app_icon_only_for_apps_and_window_lists() {
        let mut item = MenuItem {
            label: "Terminal".into(),
            icon: Some("utilities-terminal".into()),
            action: Some(Action::Launch {
                command: vec!["konsole".into()],
            }),
            items: vec![],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        assert!(keeps_app_icon(&item));
        item.action = Some(Action::FocusWindow { id: "1".into() });
        assert!(keeps_app_icon(&item));
        item.action = Some(Action::Repeat);
        assert!(!keeps_app_icon(&item));
        item.action = None;
        assert!(!keeps_app_icon(&item));
    }

    #[test]
    fn applications_and_unknown_names_keep_system_icons() {
        let mut item = MenuItem {
            label: "Teste".into(),
            icon: Some("ia".into()),
            action: Some(Action::Launch {
                command: vec!["app".into()],
            }),
            items: vec![],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        assert!(action_glyph(&item, &toolbox_core::theme::Theme::toolbox(), 32, 0).is_none());
        item.action = None;
        assert!(action_glyph(&item, &toolbox_core::theme::Theme::toolbox(), 32, 0).is_some());
        for name in [
            "firefox",
            "org.kde.dolphin",
            "x-office-spreadsheet",
            "system-unknown",
        ] {
            item.icon = Some(name.into());
            assert_eq!(toolbox_radial::glyphs::alias(name), name);
            assert!(action_glyph(&item, &toolbox_core::theme::Theme::toolbox(), 32, 0).is_none());
        }
        item.icon = Some("system-unknown".into());
        assert!(action_glyph(&item, &toolbox_core::theme::Theme::toolbox(), 32, 0).is_none());
        item.icon = None;
        assert!(action_glyph(&item, &toolbox_core::theme::Theme::toolbox(), 32, 0).is_none());
    }

    /// Galeria para conferir a olho: todos os glifos lado a lado, os aprovados na primeira
    /// linha e os novos depois, em quatro temas (claro, escuro, o padrão sem tingir e o pixel).
    /// Cada tema tem duas partes: 40 px e 16 px de verdade, ampliados 3× sem suavizar.
    /// O fundo é o do item (ou, se o item é transparente, a superfície do menu), com a cor
    /// do ícone em repouso; a última faixa repete o tema escuro com as cores do foco.
    /// `TOOLBOX_GALLERY_DIR=/tmp/x cargo test -p toolbox-linux glyph_gallery -- --ignored`
    #[test]
    #[ignore = "grava PNG; rodar à mão com TOOLBOX_GALLERY_DIR"]
    fn glyph_gallery_in_every_style() {
        use toolbox_radial::glyphs::{APPROVED, GLYPHS};
        let Some(dir) = std::env::var_os("TOOLBOX_GALLERY_DIR") else {
            return;
        };
        let approved: Vec<_> = GLYPHS
            .iter()
            .filter(|g| APPROVED.contains(&g.name))
            .collect();
        let new: Vec<_> = GLYPHS
            .iter()
            .filter(|g| !APPROVED.contains(&g.name))
            .collect();
        let (cell, cols) = (56_u32, 12_u32);
        let rows_of = |n: usize| (n as u32).div_ceil(cols);
        let part_rows = rows_of(approved.len()) + rows_of(new.len());
        let part = part_rows * cell + 12;
        let band = 2 * part + 12;
        let catalog = toolbox_radial::builtin_catalog();
        // (tema, foco?)
        let bands = [
            ("jellykit", false),
            ("noturno", false),
            ("toolbox", false),
            ("bege", false),
            ("noturno", true),
        ];
        let mut out =
            tiny_skia::Pixmap::new(cols * cell, band * bands.len() as u32).expect("pixmap");
        for (t, (name, focus)) in bands.iter().enumerate() {
            let theme = catalog.resolve(name).expect("tema");
            let (fill, color) = if *focus {
                (
                    theme.item_focus.fill.get(0).copied(),
                    theme
                        .item_focus
                        .icon
                        .get(0)
                        .copied()
                        .unwrap_or(theme.item.icon),
                )
            } else {
                (theme.item.fill.get(0).copied(), theme.item.icon)
            };
            let bg = fill
                .filter(|c| !c.is_transparent())
                .unwrap_or(theme.palette.surface);
            let top = t as u32 * band;
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(bg.r, bg.g, bg.b, 255);
            if let Some(r) =
                tiny_skia::Rect::from_xywh(0., top as f32, (cols * cell) as f32, band as f32)
            {
                out.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
            }
            for (p, (size, zoom)) in [(40_u32, 1_u32), (16, 3)].into_iter().enumerate() {
                let part_top = top + p as u32 * part;
                for (i, g) in approved.iter().chain(&new).enumerate() {
                    // Os novos começam numa linha própria, para comparar linha com linha.
                    let (slot, gap) = if i < approved.len() {
                        (i as u32, 0)
                    } else {
                        (
                            rows_of(approved.len()) * cols + (i - approved.len()) as u32,
                            12,
                        )
                    };
                    let pix =
                        toolbox_radial::glyphs::render(g.name, &theme, size, color).expect("glifo");
                    let pad = (cell - size * zoom) / 2;
                    out.draw_pixmap(
                        0,
                        0,
                        pix.as_ref(),
                        &tiny_skia::PixmapPaint {
                            quality: tiny_skia::FilterQuality::Nearest,
                            ..Default::default()
                        },
                        tiny_skia::Transform::from_scale(zoom as f32, zoom as f32).post_translate(
                            ((slot % cols) * cell + pad) as f32,
                            (part_top + (slot / cols) * cell + pad + gap) as f32,
                        ),
                        None,
                    );
                }
            }
        }
        out.save_png(std::path::Path::new(&dir).join("glifos.png"))
            .expect("png");
    }

    // Leva 3b, Task 12: apps do seletor radial conservam o ícone do sistema (freedesktop).
    #[test]
    fn window_switcher_apps_keep_system_icons_while_more_keeps_glyph() {
        let theme = toolbox_core::theme::Theme::toolbox();
        let leaf_app = MenuItem {
            label: "Konsole".into(),
            icon: Some("utilities-terminal".into()),
            action: Some(Action::FocusWindow { id: "{1}".into() }),
            items: vec![],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        assert!(action_glyph(&leaf_app, &theme, 32, 0).is_none());

        let multi_app = MenuItem {
            label: "Konsole".into(),
            icon: Some("utilities-terminal".into()),
            action: None,
            items: vec![leaf_app.clone()],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        assert!(action_glyph(&multi_app, &theme, 32, 0).is_none());

        let more = MenuItem {
            label: toolbox_core::window_switcher::MORE_LABEL.into(),
            icon: Some(toolbox_core::window_switcher::MORE_ICON.into()),
            action: None,
            items: vec![leaf_app],
            description: None,
            highlight: None,
            theme: None,
            key: None,
            pad_button: None,
        };
        assert!(action_glyph(&more, &theme, 32, 0).is_some());
    }
}
