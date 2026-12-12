//! Temas visuais: paleta, formas, tipografia, movimento e tokens por componente.
//!
//! Um tema é um arquivo TOML. Todo tema herda de outro (`base = "nome"`, padrão `toolbox`) e só
//! precisa declarar o que muda; a herança é feita sobre as tabelas TOML, antes da leitura
//! tipada, e por isso uma chave desconhecida em qualquer nível continua sendo erro. Cores são
//! `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent` ou uma referência à paleta (`@accent`), resolvida
//! depois da herança: mudar `palette.accent` num tema filho muda tudo o que aponta para ela.
//!
//! Nada aqui lê disco: quem integra (o daemon, a janela de configurações) entrega o texto dos
//! arquivos a [`ThemeCatalog`], que valida, resolve a herança e devolve [`Theme`] completo.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Nome do tema padrão (o visual original do ToolBox) e raiz de toda herança.
pub const DEFAULT_THEME: &str = "toolbox";

/// Profundidade máxima da cadeia de herança; além disso é quase certamente um engano.
pub const MAX_INHERITANCE: usize = 8;

/// Duração máxima da animação de abertura, em ms: o menu precisa responder ao gesto.
pub const MAX_ANIMATION_MS: u32 = 1500;

/// O tema padrão, com todos os tokens: as cores e medidas que o `toolbox-radial` e a janela do
/// histórico desenham hoje.
const TOOLBOX_THEME: &str = r##"
title = "ToolBox"

[palette]
background = "transparent"
surface = "#131823f5"
text = "#f5f5f5"
muted = "#96989e"
accent = "#1e72b7"
accent_text = "#ffffff"
border = "#484a50"

[font]
family = "Fira Sans"
weight = 400
size = 14.0

[backdrop]
color = "@background"
pattern = "none"
pattern_color = "transparent"

[ring]
style = "slices"
color = "@surface"
width = 0.0
inner_color = "transparent"
dash = []
inner_dash = []
offset = 0.0
focus = "#1e72b7f5"
radius = 0.0
border = "transparent"
border_width = 0.0
shade = "transparent"

[icons]
style = "stroke"
stroke_width = 1.8
cap = "round"
grid = 16
duotone_fill = "transparent"
shadow = { color = "transparent", x = 0.0, y = 0.0 }
glow = { color = "transparent", radius = 3.0 }
chromatic = { color = "transparent", x = 0.0, y = 0.0 }
volume = { color = "transparent", x = 0.0, y = 0.0 }
tile = { color = "transparent", radius = 4.0 }

[item]
shape = "none"
size = 60.0
radius = 0.0
fill = "@surface"
border = "transparent"
border_width = 0.0
tint_icons = false
icon = "@text"
icon_size = 28.0
shade = "transparent"
shadow = { color = "transparent", x = 0.0, y = 0.0 }
badge = { show = false, fill = "#2a2a2e", text = "#c7c7cc", size = 11.0 }

[item_focus]
fill = "#1e72b7f5"
border = "transparent"
border_width = 0.0
icon = "@accent_text"
scale = 1.0
lift = 0.0
shadow = { color = "transparent", x = 0.0, y = 0.0 }
halo = "transparent"
halo_width = 0.0

[label]
content = "name"
position = "below"
case = "as_is"
color = "@text"
focus_color = "@text"
size = 14.0

[center]
shape = "circle"
fill = "@surface"
border = "transparent"
border_width = 0.0
text = "#ebf0f8"
size = 14.0
tilt_deg = 0.0

[pill]
fill = "#131824eb"
border = "transparent"
border_width = 0.0
radius = 18.0
border_sides = "all"
text = "@text"
size = 14.0
accent = "#60acf0"
track = "#ffffff28"
indicator = "spinner"

[recording]
fill = "#16161aeb"
bars = "#f0f0f5"

[notice]
fill = "#2c1e0cf0"
text = "#ffd696"
accent = "#f5a623"

[info]
fill = "#131824eb"
text = "@text"
accent = "#60acf0"

[window]
background = "#202125"
border = "@border"
field = "#2e2f34"
text = "#ececee"
dim = "@muted"
highlight = "#3daee9"
star = "#f6be00"
radius = 12.0

[animation]
open = "pop"
duration_ms = 120
stagger_ms = 0

# Quatro versões do canvas aprovado (anim.py, V), na ordem A–D.
[motion]
pack = "d"

[[motion.variant]]
name = "Pop do cursor"
open = "pop"
close = "shrink"
focus = "grow"
select = "press"
burst = false
loop = "breathe"
pill = "rise"
bars = "bars"
duration_ms = 120
stagger_ms = 0

[[motion.variant]]
name = "Leque"
open = "fan"
close = "fanclose"
focus = "lift"
select = "press"
burst = true
loop = "orbit"
pill = "pop"
bars = "bars"
duration_ms = 300

[[motion.variant]]
name = "Ondulação"
open = "ripple"
close = "fadeout"
focus = "glow"
select = "flash"
burst = true
loop = "ripple"
pill = "rise"
bars = "dots"
duration_ms = 300

[[motion.variant]]
name = "Foco suave"
open = "spotlight"
close = "blurout"
focus = "breathe"
select = "flash"
burst = false
loop = "sweep"
pill = "fade"
bars = "wave"
duration_ms = 300
"##;

// ---------------------------------------------------------------------------------------------
// Cores

/// Cor RGBA de 8 bits por canal, sem pré-multiplicação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba::new(0, 0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Lê `#rgb`, `#rrggbb`, `#rrggbbaa` ou `transparent`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("transparent") {
            return Ok(Self::TRANSPARENT);
        }
        let invalid = || format!("cor `{s}` inválida: use #rgb, #rrggbb, #rrggbbaa ou transparent");
        let hex = s.strip_prefix('#').ok_or_else(invalid)?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|_| invalid());
        let nibble = |i: usize| {
            u8::from_str_radix(&hex[i..i + 1], 16)
                .map(|v| v * 17)
                .map_err(|_| invalid())
        };
        match hex.len() {
            3 => Ok(Self::new(nibble(0)?, nibble(1)?, nibble(2)?, 255)),
            6 => Ok(Self::new(byte(0)?, byte(2)?, byte(4)?, 255)),
            8 => Ok(Self::new(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => Err(invalid()),
        }
    }

    /// `[r, g, b]`, como o desenho usa hoje.
    pub fn rgb(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    pub fn rgba(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn is_transparent(self) -> bool {
        self.a == 0
    }
}

impl fmt::Display for Rgba {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)?;
        if self.a != 255 {
            write!(f, "{:02x}", self.a)?;
        }
        Ok(())
    }
}

impl std::str::FromStr for Rgba {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for Rgba {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// Um valor ou uma lista que se repete por item (`fill = ["#f00", "#00f"]` alterna as cores).
/// No TOML aceita o valor sozinho; a lista não pode ser vazia.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycle<T>(Vec<T>);

impl<T: Clone> Cycle<T> {
    pub fn one(value: T) -> Self {
        Self(vec![value])
    }

    /// Valor do item `index`, repetindo a lista. `None` só numa lista vazia (que a leitura recusa).
    pub fn get(&self, index: usize) -> Option<&T> {
        if self.0.is_empty() {
            None
        } else {
            self.0.get(index % self.0.len())
        }
    }

    pub fn values(&self) -> &[T] {
        &self.0
    }
}

impl<T: Serialize> Serialize for Cycle<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0.as_slice() {
            [one] => one.serialize(serializer),
            many => many.serialize(serializer),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Cycle<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany<T> {
            Many(Vec<T>),
            One(T),
        }
        match OneOrMany::deserialize(deserializer)? {
            OneOrMany::One(value) => Ok(Self(vec![value])),
            OneOrMany::Many(values) if values.is_empty() => Err(serde::de::Error::custom(
                "lista vazia: informe ao menos um valor",
            )),
            OneOrMany::Many(values) => Ok(Self(values)),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tokens

/// Tema completo, com a herança já resolvida.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    /// Identificador (nome do arquivo sem `.toml`); não vem do TOML.
    #[serde(skip)]
    pub name: String,
    /// Família: o primeiro tema embutido da cadeia `base` (o próprio nome, nos embutidos).
    /// Preenchida por [`ThemeCatalog::resolve`]; não vem do TOML.
    #[serde(skip)]
    pub family: String,
    /// Nome mostrado na janela de configurações.
    pub title: String,
    pub palette: Palette,
    pub font: Typography,
    /// O que fica atrás do menu (transparente no padrão).
    pub backdrop: Backdrop,
    pub ring: RingTokens,
    /// Tratamento dos ícones; as cores principais vêm de `item.icon` e `item_focus.icon`.
    pub icons: IconTokens,
    pub item: ItemTokens,
    pub item_focus: ItemFocusTokens,
    pub label: LabelTokens,
    /// Centro do menu: também o botão de voltar dos submenus.
    pub center: CenterTokens,
    /// Pílula de trabalho ("Reescrevendo ditado…").
    pub pill: PillTokens,
    /// Pílula de gravação (barras de áudio).
    pub recording: RecordingTokens,
    /// Aviso de problema.
    pub notice: MessageTokens,
    /// Aviso informativo.
    pub info: MessageTokens,
    /// Janela do histórico do clipboard (e futuras janelas).
    pub window: WindowTokens,
    /// Movimento legado (Fase 4): só a abertura. Continua sendo lido; sem `[[motion.variant]]`,
    /// vira a versão única do tema ([`MotionVariant::from_legacy`]).
    pub animation: Animation,
    /// Versões de animação (A–D) e quais estão escolhidas para cada momento.
    #[serde(default)]
    pub motion: ThemeMotion,
    /// Avisos (em português) da resolução: o tema vale, mas algo do arquivo foi ignorado. O
    /// daemon registra no log e a janela de configurações mostra. Não é lido nem gravado.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

/// Estilo dos ícones próprios do ToolBox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconStyle {
    Stroke,
    Duotone,
    Pixel,
}

/// Ponta e junção dos traços: arredondadas ou quadradas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconCap {
    Round,
    Square,
}

/// Cópia sólida deslocada. Em pixel, o deslocamento é medido em células;
/// nos demais estilos, em pixels de um ícone de 30 px. Limite: −8 a 8.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconOffset {
    pub color: Rgba,
    pub x: f32,
    pub y: f32,
}

/// Cor e raio: brilho em pixels do ícone de 30 px (0–8), ladrilho na grade 24 (0–12).
/// Cor transparente desativa o efeito.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconRadius {
    pub color: Rgba,
    pub radius: f32,
}

/// Tokens de `[icons]`, herdados chave a chave como `[item]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IconTokens {
    pub style: IconStyle,
    /// Espessura na grade vetorial 24: 0,5–6.
    pub stroke_width: f32,
    pub cap: IconCap,
    /// Grade pixel: 14, 16 ou 20; inclui os desenhos manuais de Texto com IA.
    pub grid: u32,
    /// Preenchimento das formas fechadas no estilo duotone.
    pub duotone_fill: Rgba,
    pub shadow: IconOffset,
    pub glow: IconRadius,
    pub chromatic: IconOffset,
    /// Cópia escura para dar relevo.
    pub volume: IconOffset,
    /// Ladrilho arredondado atrás do ícone.
    pub tile: IconRadius,
}

/// Cores de base, que os outros tokens citam como `@nome`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub background: Rgba,
    pub surface: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub border: Rgba,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Typography {
    /// Família pelo nome (por exemplo `"Inter"`); o renderer escolhe entre as embutidas.
    pub family: String,
    /// Peso CSS, de 100 a 900.
    pub weight: u16,
    /// Tamanho base em px, na escala 1.
    pub size: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backdrop {
    pub color: Rgba,
    pub pattern: BackdropPattern,
    pub pattern_color: Rgba,
    /// Sobrescreve `menu_backdrop` do `config.toml` para este tema
    /// ([`crate::Config::backdrop_mode`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<BackdropMode>,
    /// Versão escolhida do modo disco ([`Backdrop::letter`]); padrão A, o fundo de hoje.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disco: Option<VariantLetter>,
    /// Versão escolhida do modo anel; padrão A.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anel: Option<VariantLetter>,
    /// Versão escolhida do modo só pílulas; padrão A.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pilulas: Option<VariantLetter>,
}

impl Backdrop {
    /// Versão escolhida para `mode`; sem escolha no tema, A.
    pub fn letter(&self, mode: BackdropMode) -> VariantLetter {
        match mode {
            BackdropMode::Disco => self.disco,
            BackdropMode::Anel => self.anel,
            BackdropMode::Pilulas => self.pilulas,
        }
        .unwrap_or(VariantLetter::A)
    }
}

/// Quanto do fundo aparece atrás das pílulas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropMode {
    /// Disco completo (ou o painel, no tema com painel): o fundo de sempre.
    #[default]
    Disco,
    /// Só uma faixa em volta do círculo das pílulas; centro e borda transparentes.
    Anel,
    /// Sem fundo: só as pílulas. Grafado `pilulas`; `pílulas`, com acento, também vale.
    #[serde(alias = "pílulas")]
    Pilulas,
}

/// Textura atrás do menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropPattern {
    None,
    /// Linhas horizontais finas (monitor de fósforo).
    Scanlines,
    /// Grade quadriculada.
    Grid,
    /// Formas soltas (Memphis).
    Confetti,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RingTokens {
    pub style: RingStyle,
    pub color: Rgba,
    /// Espessura do traço (estilos `ring`, `dots`, `cross`).
    pub width: f32,
    /// Segundo anel, interno; transparente = sem.
    pub inner_color: Rgba,
    /// Tracejado do traço, em px (`[traço, vão, …]`); vazio = contínuo. Até 64 valores,
    /// cada um entre 0,5 e 200 px, para limitar o trabalho de subdivisão por quadro.
    pub dash: Vec<f32>,
    /// Tracejado do anel interno, como `dash`.
    pub inner_dash: Vec<f32>,
    /// Distância, em px na escala 1, de cada anel até o círculo dos itens: 0 põe o anel sob os
    /// itens; com `inner_color`, um anel fica `offset` para fora e o outro para dentro.
    pub offset: f32,
    /// Realce do setor em foco: fatia preenchida, arco sobre o anel ou setor entre os anéis.
    pub focus: Rgba,
    /// Raio dos cantos do estilo `panel`.
    pub radius: f32,
    /// Contorno do disco ou do painel (`disc`, `panel`).
    pub border: Rgba,
    pub border_width: f32,
    /// Faixa interna mais escura na base do disco ou do painel (relevo); transparente = sem.
    pub shade: Rgba,
}

/// Como o anel do menu é desenhado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RingStyle {
    /// Circunferência.
    Ring,
    /// Coroa dividida em fatias, uma por item, nas cores do item (visual original).
    Slices,
    /// Pontos ao longo da circunferência.
    Dots,
    /// Duas barras cruzadas pelo centro (Bauhaus).
    Cross,
    /// Disco cheio atrás dos itens.
    Disc,
    /// Painel quadrado de cantos arredondados atrás dos itens.
    Panel,
    None,
}

/// Forma do item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemShape {
    Circle,
    /// Quadrado de cantos arredondados (`item.radius`).
    Rounded,
    Square,
    Diamond,
    /// Forma orgânica irregular.
    Blob,
    /// Cantos cortados em diagonal (`item.radius` é o corte).
    CutCorners,
    /// Quadrado com borda em degraus.
    Pixel,
    /// Meio círculo sobre um retângulo.
    Arch,
    /// Arco deitado: retângulo com meio círculo à direita (o "D" do Bauhaus).
    ArchRight,
    /// Peça de montar, com pinos em cima.
    Brick,
    /// Sem forma própria: só ícone e rótulo (o fundo vem do anel).
    None,
}

/// Sombra sólida, sem desfoque, deslocada por `(x, y)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardShadow {
    pub color: Cycle<Rgba>,
    pub x: f32,
    pub y: f32,
}

impl HardShadow {
    pub fn is_visible(&self) -> bool {
        self.color.values().iter().any(|c| !c.is_transparent())
    }
}

/// Número do item num selo no canto (atalho de teclado).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Badge {
    pub show: bool,
    pub fill: Rgba,
    pub text: Rgba,
    /// Tamanho do número, em px na escala 1.
    pub size: f32,
    /// Família própria do selo; sem ela, `font.family`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemTokens {
    pub shape: Cycle<ItemShape>,
    /// Lado (ou diâmetro) do item em px, na escala 1.
    pub size: f32,
    /// Raio dos cantos (`rounded`) ou tamanho do corte (`cut_corners`).
    pub radius: f32,
    pub fill: Cycle<Rgba>,
    pub border: Cycle<Rgba>,
    pub border_width: f32,
    /// Ícones monocromáticos na cor `icon`; `false` mantém as cores do ícone.
    pub tint_icons: bool,
    pub icon: Rgba,
    pub icon_size: f32,
    /// Faixa interna mais escura na base (relevo); transparente = sem.
    pub shade: Rgba,
    pub shadow: HardShadow,
    pub badge: Badge,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemFocusTokens {
    pub fill: Cycle<Rgba>,
    pub border: Cycle<Rgba>,
    pub border_width: f32,
    /// Cor do ícone em foco; uma lista repete por item (Memphis pinta cada um com a cor do item).
    pub icon: Cycle<Rgba>,
    /// Fator de tamanho do item em foco.
    pub scale: f32,
    /// Deslocamento vertical em px (negativo sobe, positivo afunda).
    pub lift: f32,
    pub shadow: HardShadow,
    /// Anel de brilho em volta do item em foco; transparente = sem.
    pub halo: Rgba,
    pub halo_width: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelTokens {
    pub content: LabelContent,
    pub position: LabelPosition,
    pub case: LabelCase,
    pub color: Rgba,
    pub focus_color: Rgba,
    pub size: f32,
    /// Família própria dos rótulos; sem ela, `font.family`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelContent {
    /// O rótulo do item.
    Name,
    /// Só o número do item (`01`, `02`…).
    Number,
    /// Número e nome (`[1] copiar`).
    NumberedName,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelPosition {
    /// Abaixo do ícone.
    Below,
    /// Dentro do item, no lugar do ícone.
    Inside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelCase {
    AsIs,
    Upper,
    Lower,
}

impl LabelCase {
    pub fn apply(self, text: &str) -> String {
        match self {
            LabelCase::AsIs => text.to_owned(),
            LabelCase::Upper => text.to_uppercase(),
            LabelCase::Lower => text.to_lowercase(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CenterTokens {
    pub shape: ItemShape,
    pub fill: Rgba,
    pub border: Rgba,
    pub border_width: f32,
    /// Texto e seta de voltar.
    pub text: Rgba,
    pub size: f32,
    /// Inclinação em graus (Memphis inclina o centro).
    pub tilt_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PillTokens {
    pub fill: Rgba,
    pub border: Rgba,
    pub border_width: f32,
    /// Raio dos cantos; metade da altura ou mais dá a cápsula.
    pub radius: f32,
    /// Onde a borda aparece: em volta toda ou só à esquerda (faixa do Cyberpunk).
    pub border_sides: BorderSides,
    pub text: Rgba,
    /// Tamanho do texto, em px na escala 1.
    pub size: f32,
    /// Cor do indicador.
    pub accent: Rgba,
    /// Trilho do indicador (fundo do giro ou da barra).
    pub track: Rgba,
    pub indicator: PillIndicator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderSides {
    All,
    /// Só uma faixa à esquerda, da largura da borda.
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PillIndicator {
    Spinner,
    Dot,
    Wave,
    /// Barra de blocos (`[████░░░░]`).
    Progress,
    None,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingTokens {
    pub fill: Rgba,
    pub bars: Rgba,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageTokens {
    pub fill: Rgba,
    pub text: Rgba,
    /// Ícone do aviso.
    pub accent: Rgba,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowTokens {
    pub background: Rgba,
    pub border: Rgba,
    /// Campo de busca.
    pub field: Rgba,
    pub text: Rgba,
    /// Texto secundário.
    pub dim: Rgba,
    /// Item selecionado.
    pub highlight: Rgba,
    /// Estrela dos favoritos.
    pub star: Rgba,
    pub radius: f32,
    /// Largura da borda dos painéis e cartões (histórico, prévia, perguntar, imagem fixada).
    #[serde(default = "window_border_width")]
    pub border_width: f32,
    /// Opacidade do fundo dos painéis (1 = opaco).
    #[serde(default = "window_opacity")]
    pub opacity: f32,
    /// Sombra sólida dos painéis; transparente = sem.
    #[serde(default = "window_shadow")]
    pub shadow: HardShadow,
    /// Cor do que entra ou deu certo (diff, confirmações).
    #[serde(default = "window_ok")]
    pub ok: Rgba,
    /// Cor do que sai ou deu errado (diff, perigo).
    #[serde(default = "window_danger")]
    pub danger: Rgba,
}

fn window_border_width() -> f32 {
    1.0
}

fn window_opacity() -> f32 {
    0.97
}

fn window_shadow() -> HardShadow {
    HardShadow {
        color: Cycle::one(Rgba::new(0, 0, 0, 0)),
        x: 0.0,
        y: 0.0,
    }
}

/// Verde e vermelho de antes dos tokens: legíveis nos temas escuros.
fn window_ok() -> Rgba {
    Rgba::new(74, 222, 128, 255)
}

fn window_danger() -> Rgba {
    Rgba::new(240, 86, 92, 255)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Animation {
    pub open: OpenAnimation,
    pub duration_ms: u32,
    /// Atraso entre um item e o seguinte.
    pub stagger_ms: u32,
}

/// Animação de abertura do menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenAnimation {
    /// Cresce do centro (visual original).
    Pop,
    /// Cresce passando do tamanho e volta.
    Elastic,
    Fade,
    /// Cai de cima.
    Drop,
    /// Gira enquanto cresce.
    Spin,
    /// Aparece item a item, como digitado.
    Type,
    /// Tremida com deslocamentos bruscos.
    Glitch,
    /// Os itens orbitam até o lugar.
    Orbit,
}

// ---------------------------------------------------------------------------------------------
// Movimento por momento (Fase 5)
//
// Fonte da verdade: `docs/research/fase5-canvas/anim.py`. Cada tema traz até quatro versões
// (A–D) e cada versão diz que movimento usa em cada um dos seis momentos: abrir, fechar, foco,
// seleção, loop e pílula. O usuário escolhe um pacote (uma letra para tudo) e pode trocar
// momentos um a um, sempre entre as versões do próprio tema.

/// Número máximo de versões por tema (A–D).
pub const MAX_MOTION_VARIANTS: usize = 4;

/// Faixa aceita para o período dos momentos cíclicos (foco e loop), em ms.
pub const MIN_MOTION_PERIOD_MS: u32 = 100;
pub const MAX_MOTION_PERIOD_MS: u32 = 10_000;

/// Abertura do menu (`OPEN` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenMotion {
    /// Salta do cursor.
    Pop,
    /// Elástico.
    Elastic,
    /// Esmaece.
    Fade,
    /// Cai do alto.
    Drop,
    /// Aparece um por vez.
    Type,
    /// Falha.
    Glitch,
    /// Gira.
    Spin,
    /// Abre em leque.
    Fan,
    /// Onda a partir do topo.
    Ripple,
    /// Holofote.
    Spotlight,
    /// Gelatina.
    Squash,
    /// Bolhas sobem.
    Bubble,
    /// Gota que se espalha.
    Drip,
    /// Janela que desce.
    Slidedown,
    /// Teclas apertadas.
    Keycap,
    /// Liga o CRT.
    Crt,
    /// Varredura de cima.
    Scan,
    /// Chuva de caracteres.
    Rain,
    /// Desliza pelos eixos.
    Axis,
    /// Quartos de volta.
    Rot90,
    /// Cortina de cor.
    Wipe,
    /// Cresce em pixel.
    Pixelgrow,
    /// Insert coin.
    Coin,
    /// Sprites caindo.
    Sprite,
    /// Explosão de confete.
    Confetti,
    /// Rabisco.
    Wiggle,
    /// Ziguezague.
    Zigzag,
    /// Varredura holográfica.
    Holo,
    /// Separação RGB.
    Rgb,
    /// Decodifica.
    Decrypt,
    /// Empilha peça por peça.
    Brickstack,
    /// Encaixe.
    Snap,
    /// Cambalhota.
    Tumble,
    /// Zoom de janela.
    Zoomrects,
    /// Pontilhado.
    Dither,
    /// Disquete entrando.
    Disk,
    /// Sobe e foca.
    Softrise,
    /// O anel gira e assenta.
    Ringdraw,
    /// Acende em sequência.
    Glowseq,
    /// Os itens orbitam até o lugar (legado da Fase 4; não está em `anim.py`).
    Orbit,
}

impl OpenMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [OpenMotion; 40] = [
        OpenMotion::Pop,
        OpenMotion::Elastic,
        OpenMotion::Fade,
        OpenMotion::Drop,
        OpenMotion::Type,
        OpenMotion::Glitch,
        OpenMotion::Spin,
        OpenMotion::Fan,
        OpenMotion::Ripple,
        OpenMotion::Spotlight,
        OpenMotion::Squash,
        OpenMotion::Bubble,
        OpenMotion::Drip,
        OpenMotion::Slidedown,
        OpenMotion::Keycap,
        OpenMotion::Crt,
        OpenMotion::Scan,
        OpenMotion::Rain,
        OpenMotion::Axis,
        OpenMotion::Rot90,
        OpenMotion::Wipe,
        OpenMotion::Pixelgrow,
        OpenMotion::Coin,
        OpenMotion::Sprite,
        OpenMotion::Confetti,
        OpenMotion::Wiggle,
        OpenMotion::Zigzag,
        OpenMotion::Holo,
        OpenMotion::Rgb,
        OpenMotion::Decrypt,
        OpenMotion::Brickstack,
        OpenMotion::Snap,
        OpenMotion::Tumble,
        OpenMotion::Zoomrects,
        OpenMotion::Dither,
        OpenMotion::Disk,
        OpenMotion::Softrise,
        OpenMotion::Ringdraw,
        OpenMotion::Glowseq,
        OpenMotion::Orbit,
    ];

    /// Descrição curta, como no canvas.
    pub fn label(self) -> &'static str {
        match self {
            OpenMotion::Pop => "salta do cursor",
            OpenMotion::Elastic => "elástico",
            OpenMotion::Fade => "esmaece",
            OpenMotion::Drop => "cai do alto",
            OpenMotion::Type => "aparece um por vez",
            OpenMotion::Glitch => "falha",
            OpenMotion::Spin => "gira",
            OpenMotion::Fan => "abre em leque",
            OpenMotion::Ripple => "onda a partir do topo",
            OpenMotion::Spotlight => "holofote",
            OpenMotion::Squash => "gelatina",
            OpenMotion::Bubble => "bolhas sobem",
            OpenMotion::Drip => "gota que se espalha",
            OpenMotion::Slidedown => "janela que desce",
            OpenMotion::Keycap => "teclas apertadas",
            OpenMotion::Crt => "liga o CRT",
            OpenMotion::Scan => "varredura de cima",
            OpenMotion::Rain => "chuva de caracteres",
            OpenMotion::Axis => "desliza pelos eixos",
            OpenMotion::Rot90 => "quartos de volta",
            OpenMotion::Wipe => "cortina de cor",
            OpenMotion::Pixelgrow => "cresce em pixel",
            OpenMotion::Coin => "insert coin",
            OpenMotion::Sprite => "sprites caindo",
            OpenMotion::Confetti => "explosão de confete",
            OpenMotion::Wiggle => "rabisco",
            OpenMotion::Zigzag => "ziguezague",
            OpenMotion::Holo => "varredura holográfica",
            OpenMotion::Rgb => "separação RGB",
            OpenMotion::Decrypt => "decodifica",
            OpenMotion::Brickstack => "empilha peça por peça",
            OpenMotion::Snap => "encaixe",
            OpenMotion::Tumble => "cambalhota",
            OpenMotion::Zoomrects => "zoom de janela",
            OpenMotion::Dither => "pontilhado",
            OpenMotion::Disk => "disquete entrando",
            OpenMotion::Softrise => "sobe e foca",
            OpenMotion::Ringdraw => "o anel gira e assenta",
            OpenMotion::Glowseq => "acende em sequência",
            OpenMotion::Orbit => "orbita até o lugar",
        }
    }

    /// Atraso padrão entre um item e o seguinte, em ms (`st` em `anim.py`).
    pub fn default_stagger_ms(self) -> u32 {
        match self {
            OpenMotion::Pop => 40,
            OpenMotion::Elastic => 55,
            OpenMotion::Fade => 30,
            OpenMotion::Drop => 70,
            OpenMotion::Type => 110,
            OpenMotion::Glitch => 35,
            OpenMotion::Spin => 0,
            OpenMotion::Fan => 45,
            OpenMotion::Ripple => 70,
            OpenMotion::Spotlight => 0,
            OpenMotion::Squash => 50,
            OpenMotion::Bubble => 70,
            OpenMotion::Drip => 40,
            OpenMotion::Slidedown => 25,
            OpenMotion::Keycap => 45,
            OpenMotion::Crt => 0,
            OpenMotion::Scan => 0,
            OpenMotion::Rain => 90,
            OpenMotion::Axis => 50,
            OpenMotion::Rot90 => 0,
            OpenMotion::Wipe => 0,
            OpenMotion::Pixelgrow => 60,
            OpenMotion::Coin => 40,
            OpenMotion::Sprite => 80,
            OpenMotion::Confetti => 40,
            OpenMotion::Wiggle => 45,
            OpenMotion::Zigzag => 60,
            OpenMotion::Holo => 0,
            OpenMotion::Rgb => 40,
            OpenMotion::Decrypt => 70,
            OpenMotion::Brickstack => 120,
            OpenMotion::Snap => 50,
            OpenMotion::Tumble => 60,
            OpenMotion::Zoomrects => 0,
            OpenMotion::Dither => 0,
            OpenMotion::Disk => 0,
            OpenMotion::Softrise => 40,
            OpenMotion::Ringdraw => 70,
            OpenMotion::Glowseq => 90,
            OpenMotion::Orbit => 0,
        }
    }
}

/// Fechamento do menu (`CLOSE` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseMotion {
    /// Volta ao cursor.
    Shrink,
    /// Esmaece.
    Fadeout,
    /// Desfoca.
    Blurout,
    /// Cai.
    Dropout,
    /// Falha.
    Glitchout,
    /// Desliga o CRT.
    Crtoff,
    /// Some um por vez.
    Typeout,
    /// Varre para cima.
    Wipeup,
    /// Gira para fora.
    Spinout,
    /// Encolhe em pixel.
    Pixelout,
    /// Desmorona.
    Fallout,
    /// Íris fecha.
    Irisclose,
    /// Cortina sai.
    Wipeout,
    /// Estoura.
    Popout,
    /// Espalha.
    Scatter,
    /// Espreme e some.
    Squashout,
    /// Sobe e some.
    Slideup,
    /// Quartos de volta.
    Rot90out,
    /// Sai pelos eixos.
    Axisout,
    /// Escorre.
    Rainout,
    /// Pula e cai.
    Spriteout,
    /// Embaralha.
    Decryptout,
    /// Separa e some.
    Rgbout,
    /// Rola para baixo.
    Tumbleout,
    /// Zoom para dentro.
    Zoomout,
    /// Pontilha e some.
    Ditherout,
    /// Disquete sai.
    Diskout,
    /// Fecha o leque.
    Fanclose,
}

impl CloseMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [CloseMotion; 28] = [
        CloseMotion::Shrink,
        CloseMotion::Fadeout,
        CloseMotion::Blurout,
        CloseMotion::Dropout,
        CloseMotion::Glitchout,
        CloseMotion::Crtoff,
        CloseMotion::Typeout,
        CloseMotion::Wipeup,
        CloseMotion::Spinout,
        CloseMotion::Pixelout,
        CloseMotion::Fallout,
        CloseMotion::Irisclose,
        CloseMotion::Wipeout,
        CloseMotion::Popout,
        CloseMotion::Scatter,
        CloseMotion::Squashout,
        CloseMotion::Slideup,
        CloseMotion::Rot90out,
        CloseMotion::Axisout,
        CloseMotion::Rainout,
        CloseMotion::Spriteout,
        CloseMotion::Decryptout,
        CloseMotion::Rgbout,
        CloseMotion::Tumbleout,
        CloseMotion::Zoomout,
        CloseMotion::Ditherout,
        CloseMotion::Diskout,
        CloseMotion::Fanclose,
    ];

    /// Descrição curta, como no canvas.
    pub fn label(self) -> &'static str {
        match self {
            CloseMotion::Shrink => "volta ao cursor",
            CloseMotion::Fadeout => "esmaece",
            CloseMotion::Blurout => "desfoca",
            CloseMotion::Dropout => "cai",
            CloseMotion::Glitchout => "falha",
            CloseMotion::Crtoff => "desliga o CRT",
            CloseMotion::Typeout => "some um por vez",
            CloseMotion::Wipeup => "varre para cima",
            CloseMotion::Spinout => "gira para fora",
            CloseMotion::Pixelout => "encolhe em pixel",
            CloseMotion::Fallout => "desmorona",
            CloseMotion::Irisclose => "íris fecha",
            CloseMotion::Wipeout => "cortina sai",
            CloseMotion::Popout => "estoura",
            CloseMotion::Scatter => "espalha",
            CloseMotion::Squashout => "espreme e some",
            CloseMotion::Slideup => "sobe e some",
            CloseMotion::Rot90out => "quartos de volta",
            CloseMotion::Axisout => "sai pelos eixos",
            CloseMotion::Rainout => "escorre",
            CloseMotion::Spriteout => "pula e cai",
            CloseMotion::Decryptout => "embaralha",
            CloseMotion::Rgbout => "separa e some",
            CloseMotion::Tumbleout => "rola para baixo",
            CloseMotion::Zoomout => "zoom para dentro",
            CloseMotion::Ditherout => "pontilha e some",
            CloseMotion::Diskout => "disquete sai",
            CloseMotion::Fanclose => "fecha o leque",
        }
    }
}

/// Movimento do item em foco (`FOCUS` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FocusMotion {
    /// Cresce.
    Grow,
    /// Treme como gelatina.
    Jelly,
    /// Brilho pulsa.
    Glow,
    /// Flutua.
    Lift,
    /// Pisca.
    Blink,
    /// Inverte.
    Invert,
    /// Tremula.
    Flicker,
    /// Balança.
    Tilt,
    /// Cores tremem.
    Rgbjit,
    /// Sacode.
    Wiggle,
    /// Quica em pixel.
    Bounce,
    /// Respira.
    Breathe,
    /// Tecla afunda.
    Presslp,
}

impl FocusMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [FocusMotion; 13] = [
        FocusMotion::Grow,
        FocusMotion::Jelly,
        FocusMotion::Glow,
        FocusMotion::Lift,
        FocusMotion::Blink,
        FocusMotion::Invert,
        FocusMotion::Flicker,
        FocusMotion::Tilt,
        FocusMotion::Rgbjit,
        FocusMotion::Wiggle,
        FocusMotion::Bounce,
        FocusMotion::Breathe,
        FocusMotion::Presslp,
    ];

    /// Descrição curta, como no canvas.
    pub fn label(self) -> &'static str {
        match self {
            FocusMotion::Grow => "cresce",
            FocusMotion::Jelly => "treme como gelatina",
            FocusMotion::Glow => "brilho pulsa",
            FocusMotion::Lift => "flutua",
            FocusMotion::Blink => "pisca",
            FocusMotion::Invert => "inverte",
            FocusMotion::Flicker => "tremula",
            FocusMotion::Tilt => "balança",
            FocusMotion::Rgbjit => "cores tremem",
            FocusMotion::Wiggle => "sacode",
            FocusMotion::Bounce => "quica em pixel",
            FocusMotion::Breathe => "respira",
            FocusMotion::Presslp => "tecla afunda",
        }
    }
}

/// Movimento do item escolhido (`SELECT` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectMotion {
    /// Aperta.
    Press,
    /// Espreme.
    Squash,
    /// Clarão.
    Flash,
    /// Dá uma volta.
    Spin360,
    /// Pisca invertido.
    Invert,
    /// Pisca em pixel.
    Pixelblink,
}

impl SelectMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [SelectMotion; 6] = [
        SelectMotion::Press,
        SelectMotion::Squash,
        SelectMotion::Flash,
        SelectMotion::Spin360,
        SelectMotion::Invert,
        SelectMotion::Pixelblink,
    ];

    /// Descrição curta, como no canvas.
    pub fn label(self) -> &'static str {
        match self {
            SelectMotion::Press => "aperta",
            SelectMotion::Squash => "espreme",
            SelectMotion::Flash => "clarão",
            SelectMotion::Spin360 => "dá uma volta",
            SelectMotion::Invert => "pisca invertido",
            SelectMotion::Pixelblink => "pisca em pixel",
        }
    }
}

/// Loop com o menu aberto (`L()` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopMotion {
    /// Halo respira.
    Breathe,
    /// Ponto orbita o anel.
    Orbit,
    /// Ondas no anel.
    Ripple,
    /// Radar varre.
    Sweep,
    /// Bolhas sobem.
    Bubbles,
    /// Anel pontilhado gira.
    Wobblering,
    /// Luz corre no anel.
    Shimmer,
    /// Linhas de varredura.
    Scanlines,
    /// Faixa de luz desce.
    Roll,
    /// Chuva de caracteres.
    Rain,
    /// Quadrado gira.
    Rotsq,
    /// Formas correm nos eixos.
    Axislines,
    /// Blocos de cor saltam.
    Colorblock,
    /// Estrelas piscam.
    Stars,
    /// INSERT COIN pisca.
    Marquee,
    /// Formas flutuam.
    Shapes,
    /// Confete cai.
    Confetti,
    /// Rabisco corre.
    Squiggle,
    /// Ziguezague anda.
    Zigzag,
    /// Barras de falha.
    Glitchbars,
    /// Anel treme em RGB.
    Rgbsplit,
    /// Dados correm.
    Ticker,
    /// Brilho passa na base.
    Studs,
    /// Peças flutuam.
    Floatbrick,
    /// Pontilhado tremula.
    Ditherpat,
    /// Luz do drive pisca.
    Led,
    /// Pontos cintilam.
    Twinkle,
    /// Cursor pisca.
    Caret,
    /// Sem loop.
    None,
}

impl LoopMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [LoopMotion; 29] = [
        LoopMotion::Breathe,
        LoopMotion::Orbit,
        LoopMotion::Ripple,
        LoopMotion::Sweep,
        LoopMotion::Bubbles,
        LoopMotion::Wobblering,
        LoopMotion::Shimmer,
        LoopMotion::Scanlines,
        LoopMotion::Roll,
        LoopMotion::Rain,
        LoopMotion::Rotsq,
        LoopMotion::Axislines,
        LoopMotion::Colorblock,
        LoopMotion::Stars,
        LoopMotion::Marquee,
        LoopMotion::Shapes,
        LoopMotion::Confetti,
        LoopMotion::Squiggle,
        LoopMotion::Zigzag,
        LoopMotion::Glitchbars,
        LoopMotion::Rgbsplit,
        LoopMotion::Ticker,
        LoopMotion::Studs,
        LoopMotion::Floatbrick,
        LoopMotion::Ditherpat,
        LoopMotion::Led,
        LoopMotion::Twinkle,
        LoopMotion::Caret,
        LoopMotion::None,
    ];

    /// Descrição curta, como no canvas.
    pub fn label(self) -> &'static str {
        match self {
            LoopMotion::Breathe => "halo respira",
            LoopMotion::Orbit => "ponto orbita o anel",
            LoopMotion::Ripple => "ondas no anel",
            LoopMotion::Sweep => "radar varre",
            LoopMotion::Bubbles => "bolhas sobem",
            LoopMotion::Wobblering => "anel pontilhado gira",
            LoopMotion::Shimmer => "luz corre no anel",
            LoopMotion::Scanlines => "linhas de varredura",
            LoopMotion::Roll => "faixa de luz desce",
            LoopMotion::Rain => "chuva de caracteres",
            LoopMotion::Rotsq => "quadrado gira",
            LoopMotion::Axislines => "formas correm nos eixos",
            LoopMotion::Colorblock => "blocos de cor saltam",
            LoopMotion::Stars => "estrelas piscam",
            LoopMotion::Marquee => "INSERT COIN pisca",
            LoopMotion::Shapes => "formas flutuam",
            LoopMotion::Confetti => "confete cai",
            LoopMotion::Squiggle => "rabisco corre",
            LoopMotion::Zigzag => "ziguezague anda",
            LoopMotion::Glitchbars => "barras de falha",
            LoopMotion::Rgbsplit => "anel treme em RGB",
            LoopMotion::Ticker => "dados correm",
            LoopMotion::Studs => "brilho passa na base",
            LoopMotion::Floatbrick => "peças flutuam",
            LoopMotion::Ditherpat => "pontilhado tremula",
            LoopMotion::Led => "luz do drive pisca",
            LoopMotion::Twinkle => "pontos cintilam",
            LoopMotion::Caret => "cursor pisca",
            LoopMotion::None => "sem loop",
        }
    }
}

/// Entrada da pílula de ditado (`PILLIN` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PillMotion {
    /// Sobe.
    Rise,
    /// Salta.
    Pop,
    /// Esmaece.
    Fade,
    /// Cai do alto.
    Drop,
    /// Falha.
    Glitch,
    /// Aparece como digitada.
    Type,
    /// Desliza da esquerda.
    Slide,
    /// Espreme.
    Squash,
}

impl PillMotion {
    /// Todos, na ordem de `anim.py`.
    pub const ALL: [PillMotion; 8] = [
        PillMotion::Rise,
        PillMotion::Pop,
        PillMotion::Fade,
        PillMotion::Drop,
        PillMotion::Glitch,
        PillMotion::Type,
        PillMotion::Slide,
        PillMotion::Squash,
    ];
}

/// Estilo das barras de áudio na pílula (`bars()` em `anim.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarsStyle {
    /// Barras arredondadas.
    Bars,
    /// Blocos retos.
    Blocks,
    /// Três pontos.
    Dots,
    /// Onda de barras finas.
    Wave,
}

impl BarsStyle {
    pub const ALL: [BarsStyle; 4] = [
        BarsStyle::Bars,
        BarsStyle::Blocks,
        BarsStyle::Dots,
        BarsStyle::Wave,
    ];
}

/// Velocidades aceitas para a animação (1,0 = a de sempre).
pub const MOTION_SPEED_RANGE: std::ops::RangeInclusive<f32> = 0.25..=1.5;

/// Velocidade finita e dentro de [`MOTION_SPEED_RANGE`].
pub fn is_valid_motion_speed(speed: f32) -> bool {
    speed.is_finite() && MOTION_SPEED_RANGE.contains(&speed)
}

/// Letra de uma versão do tema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum VariantLetter {
    A,
    B,
    C,
    D,
}

impl VariantLetter {
    pub const ALL: [VariantLetter; MAX_MOTION_VARIANTS] = [
        VariantLetter::A,
        VariantLetter::B,
        VariantLetter::C,
        VariantLetter::D,
    ];

    /// Posição na lista de versões (A = 0).
    pub fn index(self) -> usize {
        self as usize
    }

    /// Letra minúscula, como no TOML.
    pub fn as_str(self) -> &'static str {
        match self {
            VariantLetter::A => "a",
            VariantLetter::B => "b",
            VariantLetter::C => "c",
            VariantLetter::D => "d",
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        Self::ALL.get(index).copied()
    }
}

impl fmt::Display for VariantLetter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for VariantLetter {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for VariantLetter {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        // Maiúscula também vale (`anel = "C"`, como na documentação); grava-se minúscula.
        Self::ALL
            .into_iter()
            .find(|letter| letter.as_str().eq_ignore_ascii_case(&s))
            .ok_or_else(|| {
                serde::de::Error::custom(format!("versão `{s}` inválida: use a, b, c ou d"))
            })
    }
}

/// Movimento que vale para um tema: tempo, amplitude e loop, já com tema vencendo o global
/// ([`crate::Config::motion_settings`]). O padrão é o movimento de antes da Fase 6.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSettings {
    /// Escala do tempo: multiplica durações e períodos (0: sem animação). Quem integra pode
    /// multiplicar pelo "Reduzir movimento" do sistema.
    pub time_scale: f32,
    /// Quanto o movimento se afasta do repouso ([`MotionIntensity::amplitude`]).
    pub amplitude: f32,
    /// Loop com o menu aberto.
    pub loop_on: bool,
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            time_scale: 1.0,
            amplitude: 1.0,
            loop_on: true,
        }
    }
}

/// Intensidade do movimento: escala a amplitude ([`MotionIntensity::amplitude`]); `Sem`
/// também para o tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionIntensity {
    /// Sem animação: tudo aparece no estado final.
    Sem,
    Sutil,
    /// Grafado `medio`; `médio`, com acento, também vale.
    #[default]
    #[serde(alias = "médio")]
    Medio,
    Exagerado,
}

impl MotionIntensity {
    /// Amplitude do movimento (quanto pula, gira, treme); o tempo vem da velocidade
    /// ([`crate::Config::time_scale`]). Médio (1,0) é o movimento de antes da Fase 6.
    pub fn amplitude(self) -> f32 {
        match self {
            MotionIntensity::Sem => 0.0,
            MotionIntensity::Sutil => 0.5,
            MotionIntensity::Medio => 1.0,
            MotionIntensity::Exagerado => 1.45,
        }
    }

    /// A intensidade que vale: a do tema, se ele declarar uma; senão, a global do
    /// `config.toml`.
    pub fn effective(global: MotionIntensity, theme: Option<MotionIntensity>) -> MotionIntensity {
        theme.unwrap_or(global)
    }
}

/// Uma versão de animação do tema: um movimento para cada momento.
///
/// A curva (easing) não é um campo: ela é parte de cada movimento, como em `anim.py` (`ease`
/// de cada entrada: `cubic-bezier(...)`, `ease-out`, `steps(n,end)` etc.), e o desenho a aplica
/// junto com o movimento (Task 3). Trocar a curva é trocar de movimento. O que a versão ajusta
/// por momento é o tempo: `open_ms`, `close_ms`, `close_stagger_ms`, `select_ms`, `pill_ms` e,
/// nos momentos cíclicos, o período (`focus_period_ms`, `loop_period_ms`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionVariant {
    /// Nome mostrado nas configurações ("Bolhas").
    pub name: String,
    pub open: OpenMotion,
    pub close: CloseMotion,
    pub focus: FocusMotion,
    pub select: SelectMotion,
    /// Onda que se espalha a partir do item escolhido.
    #[serde(default)]
    pub burst: bool,
    /// Loop com o menu aberto (`loop` no TOML).
    #[serde(rename = "loop")]
    pub ambient: LoopMotion,
    /// Entrada da pílula de ditado.
    pub pill: PillMotion,
    /// Barras de áudio na pílula; vão junto com a pílula.
    pub bars: BarsStyle,
    /// Duração comum da abertura e do fechamento, quando `open_ms`/`close_ms` faltam; sem
    /// ela, vale `animation.duration_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// Atraso entre itens na abertura; sem ele, vale o padrão do movimento em `anim.py`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stagger_ms: Option<u32>,
    /// Duração da abertura de cada item; vence `duration_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ms: Option<u32>,
    /// Duração do fechamento de cada item; vence `duration_ms`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_ms: Option<u32>,
    /// Atraso entre itens no fechamento; sem ele, vale o mesmo atraso da abertura (com a
    /// distância ao item 0 no `ripple`), como em `anim.py`, onde o `animation-delay` é um só.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_stagger_ms: Option<u32>,
    /// Duração da seleção; sem ela, o desenho usa o padrão do movimento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select_ms: Option<u32>,
    /// Duração da entrada da pílula; sem ela, o desenho usa o padrão do movimento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pill_ms: Option<u32>,
    /// Período de um ciclo do foco (cíclico); sem ele, o de `anim.py` (`FOCUS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_period_ms: Option<u32>,
    /// Período de um ciclo do loop (cíclico); sem ele, o padrão do movimento.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_period_ms: Option<u32>,
}

impl MotionVariant {
    /// A versão única de um tema que só tem o `[animation]` antigo: a mesma abertura, o
    /// fechamento correspondente e os outros momentos discretos, sem loop.
    pub fn from_legacy(animation: &Animation) -> Self {
        let (open, close) = match animation.open {
            OpenAnimation::Pop => (OpenMotion::Pop, CloseMotion::Shrink),
            OpenAnimation::Elastic => (OpenMotion::Elastic, CloseMotion::Shrink),
            OpenAnimation::Fade => (OpenMotion::Fade, CloseMotion::Fadeout),
            OpenAnimation::Drop => (OpenMotion::Drop, CloseMotion::Dropout),
            OpenAnimation::Spin => (OpenMotion::Spin, CloseMotion::Spinout),
            OpenAnimation::Type => (OpenMotion::Type, CloseMotion::Typeout),
            OpenAnimation::Glitch => (OpenMotion::Glitch, CloseMotion::Glitchout),
            OpenAnimation::Orbit => (OpenMotion::Orbit, CloseMotion::Spinout),
        };
        Self {
            name: "Padrão".into(),
            open,
            close,
            focus: FocusMotion::Grow,
            select: SelectMotion::Press,
            burst: false,
            ambient: LoopMotion::None,
            pill: PillMotion::Rise,
            bars: BarsStyle::Bars,
            // A duração já vem do `[animation]` como fallback; copiá-la repetiria o erro de
            // limite. O atraso precisa ir explícito (o padrão de `anim.py` seria outro), mas
            // limitado: um valor acima do teto já é apontado em `animation.stagger_ms`.
            duration_ms: None,
            stagger_ms: Some(animation.stagger_ms.min(MAX_ANIMATION_MS / 4)),
            open_ms: None,
            close_ms: None,
            close_stagger_ms: None,
            select_ms: None,
            pill_ms: None,
            focus_period_ms: None,
            loop_period_ms: None,
        }
    }
}

/// Tabela `[motion]` do tema: as versões e a escolha de cada momento.
///
/// `pack` escolhe a versão de todos os momentos; `open`, `close`, `focus`, `select`, `loop` e
/// `pill` trocam um momento só. Cada valor é a letra de uma versão do próprio tema.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeMotion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<VariantLetter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<VariantLetter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<VariantLetter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus: Option<VariantLetter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select: Option<VariantLetter>,
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub ambient: Option<VariantLetter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pill: Option<VariantLetter>,
    /// Sobrescreve `motion_intensity` do `config.toml` para este tema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intensity: Option<MotionIntensity>,
    /// Sobrescreve `motion_speed` do `config.toml` para este tema, em
    /// [`MOTION_SPEED_RANGE`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// Sobrescreve `motion_loop` do `config.toml` para este tema. A chave é `loop_on` porque
    /// `loop` já é a letra da versão do loop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_on: Option<bool>,
    /// As versões A–D, na ordem (`[[motion.variant]]`). Depois de [`ThemeCatalog::resolve`],
    /// nunca fica vazia.
    #[serde(default, rename = "variant", skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<MotionVariant>,
}

/// De que versão veio cada momento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionLetters {
    pub open: VariantLetter,
    pub close: VariantLetter,
    pub focus: VariantLetter,
    pub select: VariantLetter,
    /// Loop.
    pub ambient: VariantLetter,
    pub pill: VariantLetter,
}

impl MotionLetters {
    /// Todos os momentos da mesma versão.
    pub fn all(letter: VariantLetter) -> Self {
        Self {
            open: letter,
            close: letter,
            focus: letter,
            select: letter,
            ambient: letter,
            pill: letter,
        }
    }
}

/// Os seis momentos efetivos, depois do pacote e das sobrescritas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedMotion {
    pub letters: MotionLetters,
    pub open: OpenMotion,
    /// Duração da abertura de cada item, em ms.
    pub open_ms: u32,
    /// Atraso entre um item e o seguinte na abertura.
    pub stagger_ms: u32,
    pub close: CloseMotion,
    pub close_ms: u32,
    /// Atraso entre itens no fechamento, quando a versão o define; `None`: o mesmo atraso
    /// da abertura (`anim.py` usa um só `animation-delay` para abrir e fechar).
    pub close_stagger_ms: Option<u32>,
    pub focus: FocusMotion,
    /// Período do foco; `None`: o padrão do movimento em `anim.py`.
    pub focus_period_ms: Option<u32>,
    pub select: SelectMotion,
    /// Duração da seleção; `None`: o padrão do movimento.
    pub select_ms: Option<u32>,
    /// Onda na seleção.
    pub burst: bool,
    /// Loop com o menu aberto.
    pub ambient: LoopMotion,
    /// Período do loop; `None`: o padrão do movimento.
    pub loop_period_ms: Option<u32>,
    pub pill: PillMotion,
    /// Duração da entrada da pílula; `None`: o padrão do movimento.
    pub pill_ms: Option<u32>,
    pub bars: BarsStyle,
}

impl ThemeMotion {
    /// Letras efetivas: a sobrescrita do momento, senão o pacote, senão A.
    pub fn letters(&self) -> MotionLetters {
        let pack = self.pack.unwrap_or(VariantLetter::A);
        MotionLetters {
            open: self.open.unwrap_or(pack),
            close: self.close.unwrap_or(pack),
            focus: self.focus.unwrap_or(pack),
            select: self.select.unwrap_or(pack),
            ambient: self.ambient.unwrap_or(pack),
            pill: self.pill.unwrap_or(pack),
        }
    }

    /// Resolve os seis momentos. `fallback` dá a duração das versões que não a declaram.
    /// Erro (em português) quando uma letra aponta para uma versão que o tema não tem.
    pub fn resolve(&self, fallback: &Animation) -> Result<ResolvedMotion, Vec<String>> {
        let letters = self.letters();
        let mut errors = Vec::new();
        let mut pick = |field: &str, explicit: Option<VariantLetter>, letter: VariantLetter| {
            let found = self.variants.get(letter.index());
            if found.is_none() {
                // A letra que o usuário escreveu: a do momento ou, sem ela, a do pacote.
                let source = if explicit.is_some() { field } else { "pack" };
                let message = format!("motion.{source} = \"{letter}\": {}", self.available());
                // O pacote vale para vários momentos: a mesma mensagem só uma vez.
                if !errors.contains(&message) {
                    errors.push(message);
                }
            }
            found
        };
        let open = pick("open", self.open, letters.open);
        let close = pick("close", self.close, letters.close);
        let focus = pick("focus", self.focus, letters.focus);
        let select = pick("select", self.select, letters.select);
        let ambient = pick("loop", self.ambient, letters.ambient);
        let pill = pick("pill", self.pill, letters.pill);
        let (Some(open), Some(close), Some(focus), Some(select), Some(ambient), Some(pill)) =
            (open, close, focus, select, ambient, pill)
        else {
            return Err(errors);
        };
        Ok(ResolvedMotion {
            letters,
            open: open.open,
            open_ms: open
                .open_ms
                .or(open.duration_ms)
                .unwrap_or(fallback.duration_ms),
            stagger_ms: open
                .stagger_ms
                .unwrap_or_else(|| open.open.default_stagger_ms()),
            close: close.close,
            close_ms: close
                .close_ms
                .or(close.duration_ms)
                .unwrap_or(fallback.duration_ms),
            close_stagger_ms: close.close_stagger_ms,
            focus: focus.focus,
            focus_period_ms: focus.focus_period_ms,
            select: select.select,
            select_ms: select.select_ms,
            burst: select.burst,
            ambient: ambient.ambient,
            loop_period_ms: ambient.loop_period_ms,
            pill: pill.pill,
            pill_ms: pill.pill_ms,
            bars: pill.bars,
        })
    }

    /// "o tema só tem a versão A" / "o tema só tem as versões A–C".
    fn available(&self) -> String {
        match VariantLetter::from_index(self.variants.len().saturating_sub(1)) {
            None => "o tema não tem versões de animação".into(),
            Some(VariantLetter::A) => "o tema só tem a versão A".into(),
            Some(last) => format!(
                "o tema só tem as versões A–{}",
                last.as_str().to_uppercase()
            ),
        }
    }

    fn validate(&self, fallback: &Animation, errors: &mut Vec<String>) {
        if let Some(speed) = self.speed.filter(|v| !is_valid_motion_speed(*v)) {
            errors.push(format!(
                "motion.speed = {speed} fora de {}..={}",
                MOTION_SPEED_RANGE.start(),
                MOTION_SPEED_RANGE.end()
            ));
        }
        if self.variants.len() > MAX_MOTION_VARIANTS {
            errors.push(format!(
                "motion.variant: {} versões; no máximo {MAX_MOTION_VARIANTS} versões (A–D)",
                self.variants.len()
            ));
        }
        for (index, variant) in self.variants.iter().enumerate() {
            let field = format!("motion.variant[{index}]");
            if variant.name.trim().is_empty() {
                errors.push(format!("{field}.name vazio"));
            }
            let mut limit = |key: &str, value: Option<u32>, min: u32, max: u32| {
                if let Some(ms) = value.filter(|ms| !(min..=max).contains(ms)) {
                    errors.push(format!("{field}.{key} = {ms} fora de {min}..={max}"));
                }
            };
            limit("duration_ms", variant.duration_ms, 0, MAX_ANIMATION_MS);
            limit("open_ms", variant.open_ms, 0, MAX_ANIMATION_MS);
            limit("close_ms", variant.close_ms, 0, MAX_ANIMATION_MS);
            limit("select_ms", variant.select_ms, 0, MAX_ANIMATION_MS);
            limit("pill_ms", variant.pill_ms, 0, MAX_ANIMATION_MS);
            limit("stagger_ms", variant.stagger_ms, 0, MAX_ANIMATION_MS / 4);
            limit(
                "close_stagger_ms",
                variant.close_stagger_ms,
                0,
                MAX_ANIMATION_MS / 4,
            );
            // Período zero não forma um ciclo (e dividiria por zero no desenho).
            limit(
                "focus_period_ms",
                variant.focus_period_ms,
                MIN_MOTION_PERIOD_MS,
                MAX_MOTION_PERIOD_MS,
            );
            limit(
                "loop_period_ms",
                variant.loop_period_ms,
                MIN_MOTION_PERIOD_MS,
                MAX_MOTION_PERIOD_MS,
            );
        }
        if let Err(mut letters) = self.resolve(fallback) {
            errors.append(&mut letters);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Validação

impl Theme {
    /// O tema padrão.
    pub fn toolbox() -> Self {
        // O TOML embutido é coberto por `toolbox_theme_matches_current_look`; se falhar ao ler,
        // é erro de compilação do próprio ToolBox, não do usuário.
        match ThemeCatalog::new().resolve(DEFAULT_THEME) {
            Ok(theme) => theme,
            Err(e) => panic!("tema padrão embutido inválido: {e}"),
        }
    }

    /// Mensagens em português para cada token fora dos limites.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        let mut range = |field: &str, value: f32, min: f32, max: f32| {
            if !value.is_finite() || value < min || value > max {
                errors.push(format!("{field} = {value} fora de {min}..={max}"));
            }
        };
        range("icons.stroke_width", self.icons.stroke_width, 0.5, 6.0);
        range("icons.glow.radius", self.icons.glow.radius, 0.0, 8.0);
        range("icons.tile.radius", self.icons.tile.radius, 0.0, 12.0);
        for (name, effect) in [
            ("shadow", self.icons.shadow),
            ("chromatic", self.icons.chromatic),
            ("volume", self.icons.volume),
        ] {
            range(&format!("icons.{name}.x"), effect.x, -8.0, 8.0);
            range(&format!("icons.{name}.y"), effect.y, -8.0, 8.0);
        }
        range("font.size", self.font.size, 6.0, 72.0);
        range("ring.width", self.ring.width, 0.0, 32.0);
        range("ring.radius", self.ring.radius, 0.0, 200.0);
        range("ring.offset", self.ring.offset, 0.0, 120.0);
        range("ring.border_width", self.ring.border_width, 0.0, 16.0);
        range("item.badge.size", self.item.badge.size, 6.0, 32.0);
        range("pill.size", self.pill.size, 6.0, 32.0);
        range("item.size", self.item.size, 16.0, 160.0);
        range("item.radius", self.item.radius, 0.0, 80.0);
        range("item.border_width", self.item.border_width, 0.0, 16.0);
        range("item.icon_size", self.item.icon_size, 8.0, 96.0);
        range("item.shadow.x", self.item.shadow.x, -32.0, 32.0);
        range("item.shadow.y", self.item.shadow.y, -32.0, 32.0);
        range(
            "item_focus.border_width",
            self.item_focus.border_width,
            0.0,
            16.0,
        );
        range("item_focus.scale", self.item_focus.scale, 0.5, 2.0);
        range("item_focus.lift", self.item_focus.lift, -32.0, 32.0);
        range("item_focus.shadow.x", self.item_focus.shadow.x, -32.0, 32.0);
        range("item_focus.shadow.y", self.item_focus.shadow.y, -32.0, 32.0);
        range(
            "item_focus.halo_width",
            self.item_focus.halo_width,
            0.0,
            32.0,
        );
        range("label.size", self.label.size, 6.0, 48.0);
        range("center.border_width", self.center.border_width, 0.0, 16.0);
        range("center.size", self.center.size, 6.0, 48.0);
        range("center.tilt_deg", self.center.tilt_deg, -45.0, 45.0);
        range("pill.border_width", self.pill.border_width, 0.0, 16.0);
        range("pill.radius", self.pill.radius, 0.0, 100.0);
        range("window.radius", self.window.radius, 0.0, 48.0);
        range("window.border_width", self.window.border_width, 0.0, 8.0);
        range("window.opacity", self.window.opacity, 0.5, 1.0);
        range("window.shadow.x", self.window.shadow.x, -24.0, 24.0);
        range("window.shadow.y", self.window.shadow.y, -24.0, 24.0);
        if ![14, 16, 20].contains(&self.icons.grid) {
            errors.push("icons.grid precisa ser 14, 16 ou 20".into());
        }
        for (field, dashes) in [
            ("ring.dash", &self.ring.dash),
            ("ring.inner_dash", &self.ring.inner_dash),
        ] {
            // O limite da tiny-skia (um milhão de segmentos) ainda permite travar o quadro.
            // Limita também a cópia do padrão e sua busca inicial a cada desenho.
            if dashes.len() > 64 {
                errors.push(format!("{field} precisa ter até 64 valores"));
            }
            for (index, dash) in dashes.iter().enumerate() {
                if !dash.is_finite() || !(0.5..=200.0).contains(dash) {
                    errors.push(format!(
                        "{field}[{index}] = {dash} precisa ficar entre 0,5 e 200"
                    ));
                }
            }
            if !dashes.len().is_multiple_of(2) {
                errors.push(format!("{field} precisa de pares traço/vão"));
            }
        }
        if self.title.trim().is_empty() {
            errors.push("title vazio".into());
        }
        for (field, family) in [
            ("font.family", Some(&self.font.family)),
            ("label.font", self.label.font.as_ref()),
            ("center.font", self.center.font.as_ref()),
            ("pill.font", self.pill.font.as_ref()),
            ("item.badge.font", self.item.badge.font.as_ref()),
        ] {
            if family.is_some_and(|f| f.trim().is_empty()) {
                errors.push(format!("{field} vazio"));
            }
        }
        if !(100..=900).contains(&self.font.weight) || !self.font.weight.is_multiple_of(100) {
            errors.push(format!(
                "font.weight = {} inválido: use 100, 200, …, 900",
                self.font.weight
            ));
        }
        if self.animation.duration_ms > MAX_ANIMATION_MS {
            errors.push(format!(
                "animation.duration_ms = {} acima de {MAX_ANIMATION_MS}",
                self.animation.duration_ms
            ));
        }
        if self.animation.stagger_ms > MAX_ANIMATION_MS / 4 {
            errors.push(format!(
                "animation.stagger_ms = {} acima de {}",
                self.animation.stagger_ms,
                MAX_ANIMATION_MS / 4
            ));
        }
        self.motion.validate(&self.animation, &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Os seis momentos efetivos deste tema ([`ThemeMotion::resolve`]). Num tema vindo de
    /// [`ThemeCatalog::resolve`], que já validou as letras, não falha.
    pub fn resolved_motion(&self) -> Result<ResolvedMotion, Vec<String>> {
        self.motion.resolve(&self.animation)
    }
}

/// O tema de nome `name` entre o geral e os `others` em vigor; sem nome, ou com um que não está
/// em vigor (sumiu na recarga), o geral. As janelas do daemon guardam o nome do tema de quem
/// as abriu e o resolvem de novo na recarga do config.
pub fn resolve_named<'a>(general: &'a Theme, others: &'a [Theme], name: Option<&str>) -> &'a Theme {
    let Some(name) = name.filter(|n| *n != general.name) else {
        return general;
    };
    others.iter().find(|t| t.name == name).unwrap_or(general)
}

/// Nome de tema válido: minúsculas ASCII, dígitos, `-` e `_`, até 48 caracteres.
pub fn is_valid_theme_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

// ---------------------------------------------------------------------------------------------
// Catálogo e herança

#[derive(Debug, Clone, PartialEq)]
pub enum ThemeError {
    /// Nenhum tema com esse nome.
    Unknown(String),
    /// Nome fora de `[a-z0-9_-]`.
    BadName(String),
    /// Tema do usuário com o nome de um tema pronto.
    Shadows(String),
    /// TOML ilegível ou com chaves/valores inválidos.
    Parse { theme: String, message: String },
    /// Herança em ciclo ou longa demais.
    Inheritance { theme: String, chain: Vec<String> },
    /// `@nome` que não existe na paleta.
    PaletteRef { theme: String, reference: String },
    /// Valores fora dos limites.
    Invalid { theme: String, errors: Vec<String> },
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeError::Unknown(name) => write!(f, "tema `{name}` não existe"),
            ThemeError::BadName(name) => write!(
                f,
                "nome de tema `{name}` inválido: use letras minúsculas, dígitos, - e _"
            ),
            ThemeError::Shadows(name) => write!(
                f,
                "tema do usuário `{name}` tem o nome de um tema pronto; salve com outro nome"
            ),
            ThemeError::Parse { theme, message } => {
                write!(f, "tema `{theme}` inválido: {message}")
            }
            ThemeError::Inheritance { theme, chain } => write!(
                f,
                "tema `{theme}`: herança em ciclo ou com mais de {MAX_INHERITANCE} níveis ({})",
                chain.join(" → ")
            ),
            ThemeError::PaletteRef { theme, reference } => {
                write!(f, "tema `{theme}`: `@{reference}` não existe em [palette]")
            }
            ThemeError::Invalid { theme, errors } => {
                write!(f, "tema `{theme}` com {} problema(s): ", errors.len())?;
                f.write_str(&errors.join("; "))
            }
        }
    }
}

impl std::error::Error for ThemeError {}

fn own_variants(theme: String) -> ThemeError {
    ThemeError::Invalid {
        theme,
        errors: vec![
            "tema do usuário não pode declarar [[motion.variant]]: ele usa as versões \
             do tema de origem (`base`); escolha só as letras em [motion] (pack, open, \
             close, focus, select, loop, pill)"
                .into(),
        ],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeOrigin {
    /// Embutido no ToolBox.
    Builtin,
    /// Arquivo do usuário em `~/.config/toolbox/themes/`.
    User,
}

#[derive(Debug, Clone)]
struct Source {
    origin: ThemeOrigin,
    table: toml::Table,
    /// Só em tema pronto: o arquivo do usuário com o mesmo nome, aplicado por cima.
    overlay: Option<toml::Table>,
}

/// Temas disponíveis (prontos e do usuário), ainda como TOML; [`ThemeCatalog::resolve`] aplica
/// a herança, a paleta e a validação.
#[derive(Debug, Clone)]
pub struct ThemeCatalog {
    sources: BTreeMap<String, Source>,
}

impl Default for ThemeCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeCatalog {
    /// Catálogo só com o tema padrão.
    pub fn new() -> Self {
        let mut catalog = Self {
            sources: BTreeMap::new(),
        };
        // O TOML embutido é fixo e coberto por teste; sem ele o catálogo fica vazio e
        // `resolve` devolve `Unknown`, sem derrubar ninguém.
        if let Ok(table) = toml::from_str::<toml::Table>(TOOLBOX_THEME) {
            catalog.sources.insert(
                DEFAULT_THEME.into(),
                Source {
                    origin: ThemeOrigin::Builtin,
                    table,
                    overlay: None,
                },
            );
        }
        catalog
    }

    /// Acrescenta um tema pronto (Task 2 embute os 10 do canvas).
    pub fn add_builtin(&mut self, name: &str, source: &str) -> Result<(), ThemeError> {
        self.add(name, source, ThemeOrigin::Builtin)
    }

    /// Acrescenta um tema do usuário (`<name>.toml`). Não pode ter o nome de um tema pronto.
    pub fn add_user(&mut self, name: &str, source: &str) -> Result<(), ThemeError> {
        if self
            .sources
            .get(name)
            .is_some_and(|s| s.origin == ThemeOrigin::Builtin)
        {
            return Err(ThemeError::Shadows(name.into()));
        }
        self.add(name, source, ThemeOrigin::User)
    }

    /// O arquivo do usuário `<name>.toml` com o nome de um tema pronto: passa a valer por
    /// cima dele, com o mesmo nome. A origem continua [`ThemeOrigin::Builtin`] e o original
    /// fica guardado. `base`, se houver, é ignorado (a base é o próprio tema pronto).
    pub fn add_override(&mut self, name: &str, source: &str) -> Result<(), ThemeError> {
        let mut table = toml::from_str::<toml::Table>(source).map_err(|e| ThemeError::Parse {
            theme: name.into(),
            message: e.message().to_owned(),
        })?;
        table.remove("base");
        match self.sources.get_mut(name) {
            Some(builtin) if builtin.origin == ThemeOrigin::Builtin => {
                builtin.overlay = Some(table);
                Ok(())
            }
            _ => Err(ThemeError::Unknown(name.into())),
        }
    }

    /// As mudanças do usuário num tema pronto, se houver.
    pub fn override_of(&self, name: &str) -> Option<&toml::Table> {
        self.sources.get(name)?.overlay.as_ref()
    }

    /// Lê vários arquivos do usuário: os válidos entram, cada inválido vira um erro (o tema
    /// quebrado não impede os outros). `files` são pares (nome sem `.toml`, conteúdo). Um
    /// arquivo com o nome de um tema pronto o substitui ([`Self::add_override`]).
    pub fn add_user_files<'a>(
        &mut self,
        files: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Vec<ThemeError> {
        let mut errors = Vec::new();
        let mut added = Vec::new();
        for (name, source) in files {
            let builtin = self
                .sources
                .get(name)
                .is_some_and(|s| s.origin == ThemeOrigin::Builtin);
            let result = if builtin {
                self.add_override(name, source)
            } else {
                self.add_user(name, source)
            };
            match result {
                Ok(()) => added.push(name.to_owned()),
                Err(e) => errors.push(e),
            }
        }
        // Remove em rodadas: um filho pode validar antes de sua base inválida ser
        // removida. O catálogo final não deve guardar referências a bases ausentes.
        loop {
            let invalid: Vec<_> = added
                .iter()
                .filter_map(|name| self.resolve(name).err().map(|error| (name.clone(), error)))
                .collect();
            if invalid.is_empty() {
                break;
            }
            for (name, error) in invalid {
                match self.sources.get_mut(&name) {
                    // Sai só a alteração; o tema pronto fica.
                    Some(source) if source.origin == ThemeOrigin::Builtin => source.overlay = None,
                    _ => {
                        self.sources.remove(&name);
                    }
                }
                added.retain(|added_name| added_name != &name);
                errors.push(error);
            }
        }
        errors
    }

    fn add(&mut self, name: &str, source: &str, origin: ThemeOrigin) -> Result<(), ThemeError> {
        if !is_valid_theme_name(name) {
            return Err(ThemeError::BadName(name.into()));
        }
        let table = toml::from_str::<toml::Table>(source).map_err(|e| ThemeError::Parse {
            theme: name.into(),
            message: e.message().to_owned(),
        })?;
        if name == DEFAULT_THEME {
            return Err(ThemeError::Shadows(name.into()));
        }
        self.sources.insert(
            name.into(),
            Source {
                origin,
                table,
                overlay: None,
            },
        );
        Ok(())
    }

    /// Nomes em ordem alfabética, com a origem.
    pub fn names(&self) -> impl Iterator<Item = (&str, ThemeOrigin)> {
        self.sources.iter().map(|(n, s)| (n.as_str(), s.origin))
    }

    /// Base direta declarada, ou o tema padrão quando omitida.
    pub fn base_theme(&self, name: &str) -> Option<&str> {
        let source = self.sources.get(name)?;
        if name == DEFAULT_THEME {
            return None;
        }
        Some(
            source
                .table
                .get("base")
                .and_then(toml::Value::as_str)
                .unwrap_or(DEFAULT_THEME),
        )
    }

    pub fn contains(&self, name: &str) -> bool {
        self.sources.contains_key(name)
    }

    /// Tema completo: herança (`base`, padrão `toolbox`), paleta e validação.
    pub fn resolve(&self, name: &str) -> Result<Theme, ThemeError> {
        let mut chain = vec![name.to_owned()];
        let mut current = name.to_owned();
        let mut layers = Vec::new();
        // Camadas do usuário que mudam `[animation]`: (índice em `layers`, nome do tema).
        let mut user_animation = Vec::new();
        let mut chain_has_variants = false;
        let mut family = None;
        loop {
            let source = self
                .sources
                .get(&current)
                .ok_or_else(|| ThemeError::Unknown(current.clone()))?;
            if family.is_none() && source.origin == ThemeOrigin::Builtin {
                family = Some(current.clone());
            }
            let mut table = source.table.clone();
            if let Some(overlay) = &source.overlay {
                // As mudanças do usuário num tema pronto: uma camada de usuário logo acima.
                if declares_variants(overlay) {
                    return Err(own_variants(current));
                }
                if overlay.contains_key("animation") {
                    user_animation.push((layers.len(), current.clone()));
                }
                layers.push(overlay.clone());
            }
            if source.origin == ThemeOrigin::User && declares_variants(&table) {
                // Todo tema do usuário herda de outro (no mínimo do padrão), e as versões vêm
                // de lá: misturar movimentos de temas diferentes quebra a identidade do tema.
                return Err(own_variants(current));
            }
            chain_has_variants |= declares_variants(&table);
            if source.origin == ThemeOrigin::User && table.contains_key("animation") {
                user_animation.push((layers.len(), current.clone()));
            }
            let base = match table.remove("base") {
                Some(toml::Value::String(base)) => Some(base),
                Some(_) => {
                    return Err(ThemeError::Parse {
                        theme: current,
                        message: "`base` precisa ser o nome de um tema".into(),
                    });
                }
                None if current == DEFAULT_THEME => None,
                None => Some(DEFAULT_THEME.to_owned()),
            };
            layers.push(table);
            let Some(base) = base else { break };
            if chain.contains(&base) || chain.len() > MAX_INHERITANCE {
                chain.push(base);
                return Err(ThemeError::Inheritance {
                    theme: name.into(),
                    chain,
                });
            }
            chain.push(base.clone());
            current = base;
        }
        // O legado explícito do usuário substitui o movimento herdado. Com [motion]
        // próprio, a escolha de versões prevalece e o bloco antigo gera aviso.
        let mut warnings = Vec::new();
        let mut legacy_layers = Vec::new();
        if chain_has_variants {
            for (index, theme) in user_animation {
                if layers[index].contains_key("motion") {
                    layers[index].remove("animation");
                    warnings.push(format!(
                        "tema {theme}: [animation] ignorado, porque o tema declara [motion]; \
                         escolha a versão em [motion] (pack, open, close, focus, select, loop, pill)"
                    ));
                } else {
                    legacy_layers.push(index);
                }
            }
        }
        // Da raiz para o tema pedido: cada camada sobrepõe a anterior.
        let mut merged = toml::Table::new();
        for (index, layer) in layers.into_iter().enumerate().rev() {
            if legacy_layers.contains(&index) {
                merged.remove("motion");
            }
            merge(&mut merged, layer);
        }
        let palette = merged
            .get("palette")
            .and_then(toml::Value::as_table)
            .cloned()
            .unwrap_or_default();
        for (key, value) in merged.iter_mut() {
            if key != "palette" {
                substitute_palette(value, &palette).map_err(|reference| {
                    ThemeError::PaletteRef {
                        theme: name.into(),
                        reference,
                    }
                })?;
            }
        }
        let mut theme: Theme =
            toml::Value::Table(merged)
                .try_into()
                .map_err(|e: toml::de::Error| ThemeError::Parse {
                    theme: name.into(),
                    message: e.message().to_owned(),
                })?;
        theme.name = name.into();
        // A cadeia sempre termina no padrão, que é embutido; o `unwrap_or` só cobre um
        // catálogo montado sem ele.
        theme.family = family.unwrap_or_else(|| DEFAULT_THEME.to_owned());
        if theme.motion.variants.is_empty() {
            // Tema sem `[[motion.variant]]` em toda a cadeia: a versão única sai do
            // `[animation]` antigo, e os 11 temas de antes continuam valendo como eram.
            theme.motion.variants = vec![MotionVariant::from_legacy(&theme.animation)];
        }
        theme.validate().map_err(|errors| ThemeError::Invalid {
            theme: name.into(),
            errors,
        })?;
        theme.warnings = warnings;
        Ok(theme)
    }

    /// O tema pedido ou, se ele falhar, o padrão com o erro para o log. Nunca falha: o menu
    /// sempre tem como ser desenhado.
    pub fn resolve_or_default(&self, name: &str) -> (Theme, Option<ThemeError>) {
        match self.resolve(name) {
            Ok(theme) => (theme, None),
            Err(e) => (Theme::toolbox(), Some(e)),
        }
    }
}

/// A camada declara `[[motion.variant]]`.
fn declares_variants(table: &toml::Table) -> bool {
    table
        .get("motion")
        .and_then(toml::Value::as_table)
        .is_some_and(|motion| motion.contains_key("variant"))
}

/// Mescla `over` em `base`: tabelas se combinam chave a chave; qualquer outro valor (inclusive
/// listas) substitui o anterior.
fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(old)), toml::Value::Table(new)) => merge(old, new),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Troca `"@nome"` pela cor da paleta. Devolve o nome que não existe.
fn substitute_palette(value: &mut toml::Value, palette: &toml::Table) -> Result<(), String> {
    match value {
        toml::Value::String(s) => {
            if let Some(reference) = s.strip_prefix('@') {
                match palette.get(reference) {
                    Some(toml::Value::String(color)) if !color.starts_with('@') => {
                        *s = color.clone();
                    }
                    _ => return Err(reference.to_owned()),
                }
            }
            Ok(())
        }
        toml::Value::Array(values) => values
            .iter_mut()
            .try_for_each(|v| substitute_palette(v, palette)),
        toml::Value::Table(table) => table
            .iter_mut()
            .try_for_each(|(_, v)| substitute_palette(v, palette)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uma janela guarda o nome do tema de quem a abriu; na recarga ela volta a ele se ainda
    /// estiver em vigor, senão ao geral.
    #[test]
    fn resolve_named_finds_the_theme_or_falls_back_to_the_general() {
        let named = |name: &str| {
            let mut t = Theme::toolbox();
            t.name = name.to_owned();
            t
        };
        let general = named("geral");
        let others = [named("pixel"), named("memphis")];
        assert_eq!(resolve_named(&general, &others, None).name, "geral");
        assert_eq!(
            resolve_named(&general, &others, Some("geral")).name,
            "geral"
        );
        assert_eq!(
            resolve_named(&general, &others, Some("pixel")).name,
            "pixel"
        );
        assert_eq!(
            resolve_named(&general, &others, Some("memphis")).name,
            "memphis"
        );
        assert_eq!(
            resolve_named(&general, &others, Some("sumiu")).name,
            "geral"
        );
        assert_eq!(resolve_named(&general, &[], Some("pixel")).name, "geral");
    }

    fn catalog_with(themes: &[(&str, &str)]) -> ThemeCatalog {
        let mut catalog = ThemeCatalog::new();
        // Estes testes cobrem a herança legada, sem versões na raiz.
        catalog
            .sources
            .get_mut(DEFAULT_THEME)
            .expect("raiz")
            .table
            .remove("motion");
        for (name, source) in themes {
            catalog.add_user(name, source).expect("TOML legível");
        }
        catalog
    }

    #[test]
    fn icons_parse_defaults_inherit_and_resolve_palette() {
        let mut catalog = catalog_with(&[
            (
                "usuario",
                "base = \"fosforo\"\n[palette]\naccent = \"#123456\"\n[icons.glow]\nradius = 5.0\ncolor = \"@accent\"\n",
            ),
            ("simples", r#"title = "Simples""#),
        ]);
        catalog
            .add_builtin(
                "fosforo",
                include_str!("../../toolbox-radial/themes/fosforo.toml"),
            )
            .expect("tema pronto");
        let base = catalog.resolve("fosforo").expect("fósforo");
        let child = catalog.resolve("usuario").expect("herança");
        assert_eq!(child.icons.style, IconStyle::Pixel);
        assert_eq!(child.icons.grid, 14);
        assert_eq!(child.icons.glow.color, child.palette.accent);
        assert_ne!(child.icons.glow.color, base.icons.glow.color);
        assert_eq!(child.icons.glow.radius, 5.0);
        assert_eq!(child.icons.stroke_width, 2.2);
        assert_eq!(
            catalog.resolve("simples").unwrap().icons,
            Theme::toolbox().icons
        );
        let text = toml::to_string(&child).expect("serialização");
        let parsed: Theme = toml::from_str(&text).expect("parse completo");
        assert_eq!(parsed.icons, child.icons);
    }

    #[test]
    fn icons_reject_unknown_fields_enums_and_out_of_bounds_values() {
        for invalid in [
            "stroke_width = 0.49",
            "stroke_width = 6.1",
            "stroke_width = nan",
            "grid = 15",
            r#"style = "unknown""#,
            r#"cap = "unknown""#,
            r##"color = "#fff""##,
            "shadow = { x = 8.1 }",
            "chromatic = { y = -8.1 }",
            "volume = { x = inf }",
            "glow = { radius = 8.1 }",
            "tile = { radius = -0.1 }",
        ] {
            let source = format!("[icons]\n{invalid}");
            assert!(
                catalog_with(&[("invalido", &source)])
                    .resolve("invalido")
                    .is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn hex_colors_with_and_without_alpha() {
        assert_eq!(Rgba::parse("#fff"), Ok(Rgba::new(255, 255, 255, 255)));
        assert_eq!(Rgba::parse("#FF8FC7"), Ok(Rgba::new(255, 143, 199, 255)));
        assert_eq!(Rgba::parse("#ff636326"), Ok(Rgba::new(255, 99, 99, 0x26)));
        assert_eq!(Rgba::parse("transparent"), Ok(Rgba::TRANSPARENT));
        for bad in [
            "ff0000",
            "#ff00",
            "#gg0000",
            "#ff0000ff00",
            "#",
            "red",
            "#é00",
        ] {
            let err = Rgba::parse(bad).expect_err(bad);
            assert!(err.contains("inválida"), "{err}");
        }
        assert_eq!(Rgba::new(255, 99, 99, 255).to_string(), "#ff6363");
        assert_eq!(Rgba::new(255, 99, 99, 0x26).to_string(), "#ff636326");
    }

    #[test]
    fn toolbox_theme_matches_current_look() {
        let t = Theme::toolbox();
        assert_eq!(t.name, "toolbox");
        assert_eq!(t.ring.style, RingStyle::Slices);
        // Fatias: (0.075, 0.095, 0.14) e, em foco, (0.12, 0.45, 0.72), alfa 245.
        assert_eq!(t.item.fill.get(3), Some(&Rgba::new(19, 24, 35, 245)));
        assert_eq!(
            t.item_focus.fill.get(0),
            Some(&Rgba::new(30, 114, 183, 245))
        );
        assert_eq!(t.label.color.rgb(), [245; 3]);
        assert_eq!(t.center.text.rgb(), [235, 240, 248]);
        assert_eq!(t.pill.fill.rgba(), [19, 24, 36, 235]);
        assert_eq!(t.pill.accent.rgb(), [96, 172, 240]);
        assert_eq!(t.notice.fill.rgba(), [44, 30, 12, 240]);
        assert_eq!(t.notice.accent.rgb(), [245, 166, 35]);
        assert_eq!(t.notice.text.rgb(), [255, 214, 150]);
        assert_eq!(t.recording.fill.rgba(), [22, 22, 26, 235]);
        assert_eq!(t.recording.bars.rgb(), [240, 240, 245]);
        assert_eq!(t.window.background.rgb(), [32, 33, 37]);
        assert_eq!(t.window.border.rgb(), [72, 74, 80]);
        assert_eq!(t.window.highlight.rgb(), [61, 174, 233]);
        assert_eq!(t.window.star.rgb(), [246, 190, 0]);
        assert_eq!(t.animation.open, OpenAnimation::Pop);
        assert_eq!(t.animation.duration_ms, 120);
        assert!(!t.item.tint_icons, "ícones mantêm as cores, como hoje");
    }

    #[test]
    fn child_inherits_and_overrides_only_what_it_declares() {
        let catalog = catalog_with(&[(
            "rosa",
            r##"
                title = "Rosa"
                [palette]
                accent = "#ff8fc7"
                [item]
                shape = "blob"
                fill = ["#ffffff", "#ffe3f1"]
                [item_focus]
                fill = "@accent"
                [animation]
                open = "elastic"
                duration_ms = 380
            "##,
        )]);
        let t = catalog.resolve("rosa").expect("válido");
        let base = Theme::toolbox();
        assert_eq!(t.name, "rosa");
        assert_eq!(t.item.shape.get(5), Some(&ItemShape::Blob));
        assert_eq!(t.item.fill.get(1), Some(&Rgba::new(255, 227, 241, 255)));
        assert_eq!(t.item.fill.get(2), Some(&Rgba::new(255, 255, 255, 255)));
        assert_eq!(
            t.item_focus.fill.get(0),
            Some(&Rgba::new(255, 143, 199, 255))
        );
        // `@accent_text` do padrão segue a paleta herdada; o resto da tabela [item] também.
        assert_eq!(t.item_focus.icon, base.item_focus.icon);
        assert_eq!(t.item.icon_size, base.item.icon_size);
        assert_eq!(t.pill, base.pill);
        assert_eq!(t.animation.open, OpenAnimation::Elastic);
        assert_eq!(t.animation.stagger_ms, 0);
    }

    #[test]
    fn palette_change_reaches_every_reference_in_the_chain() {
        let catalog = catalog_with(&[
            ("claro", "[palette]\ntext = \"#111111\"\n"),
            (
                "neto",
                "base = \"claro\"\n[palette]\nborder = \"#00ff0080\"\n",
            ),
        ]);
        let t = catalog.resolve("neto").expect("válido");
        assert_eq!(t.label.color, Rgba::new(17, 17, 17, 255));
        assert_eq!(t.pill.text, Rgba::new(17, 17, 17, 255));
        assert_eq!(t.window.border, Rgba::new(0, 255, 0, 128));
    }

    #[test]
    fn invalid_themes_report_in_portuguese() {
        let typo = catalog_with(&[("x", "[item]\nfil = \"#fff\"\n")]);
        let err = typo.resolve("x").expect_err("chave desconhecida");
        assert!(matches!(err, ThemeError::Parse { .. }), "{err}");
        assert!(err.to_string().contains("tema `x` inválido"), "{err}");

        let shape = catalog_with(&[("x", "[item]\nshape = \"estrela\"\n")]);
        assert!(matches!(shape.resolve("x"), Err(ThemeError::Parse { .. })));

        let color = catalog_with(&[("x", "[pill]\nfill = \"#12345\"\n")]);
        let err = color.resolve("x").expect_err("cor ruim");
        assert!(err.to_string().contains("cor `#12345` inválida"), "{err}");

        let empty = catalog_with(&[("x", "[item]\nfill = []\n")]);
        assert!(empty.resolve("x").is_err());

        let palette = catalog_with(&[("x", "[pill]\nfill = \"@rosa\"\n")]);
        let err = palette.resolve("x").expect_err("referência inexistente");
        assert_eq!(err.to_string(), "tema `x`: `@rosa` não existe em [palette]");

        let limits = catalog_with(&[(
            "x",
            "[item]\nsize = 2.0\n[animation]\nduration_ms = 9000\n[ring]\ndash = [4.0]\n[font]\nweight = 450\n",
        )]);
        let Err(ThemeError::Invalid { errors, .. }) = limits.resolve("x") else {
            panic!("limites");
        };
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors.iter().any(|e| e.starts_with("item.size = 2 fora")));
        assert!(errors.iter().any(|e| e.contains("animation.duration_ms")));
        assert!(errors.iter().any(|e| e.contains("ring.dash")));
        assert!(errors.iter().any(|e| e.contains("font.weight")));

        let syntax = ThemeCatalog::new().add_user("x", "[item\n");
        assert!(matches!(syntax, Err(ThemeError::Parse { .. })));
    }

    #[test]
    fn inheritance_cycles_missing_base_and_names() {
        let cycle = catalog_with(&[("a", "base = \"b\"\n"), ("b", "base = \"a\"\n")]);
        let err = cycle.resolve("a").expect_err("ciclo");
        assert!(matches!(err, ThemeError::Inheritance { .. }), "{err}");
        assert!(err.to_string().contains("a → b → a"), "{err}");

        let missing = catalog_with(&[("a", "base = \"sumiu\"\n")]);
        assert_eq!(
            missing.resolve("a"),
            Err(ThemeError::Unknown("sumiu".into()))
        );
        assert_eq!(
            ThemeCatalog::new().resolve("nada"),
            Err(ThemeError::Unknown("nada".into()))
        );

        let mut catalog = ThemeCatalog::new();
        assert_eq!(
            catalog.add_user("Meu Tema", ""),
            Err(ThemeError::BadName("Meu Tema".into()))
        );
        assert_eq!(
            catalog.add_user("toolbox", ""),
            Err(ThemeError::Shadows("toolbox".into()))
        );
        catalog
            .add_builtin("jellykit", "title = \"Jellykit\"\n")
            .expect("pronto");
        assert_eq!(
            catalog.add_user("jellykit", ""),
            Err(ThemeError::Shadows("jellykit".into()))
        );
        let deep: Vec<(String, String)> = (0..=MAX_INHERITANCE + 1)
            .map(|i| (format!("t{i}"), format!("base = \"t{}\"\n", i + 1)))
            .collect();
        let mut deep_catalog = ThemeCatalog::new();
        deep_catalog
            .add_user(&format!("t{}", MAX_INHERITANCE + 2), "")
            .expect("raiz");
        for (name, source) in &deep {
            deep_catalog.add_user(name, source).expect("legível");
        }
        assert!(matches!(
            deep_catalog.resolve("t0"),
            Err(ThemeError::Inheritance { .. })
        ));
    }

    #[test]
    fn invalid_base_removal_does_not_leave_a_dangling_child() {
        for files in [
            vec![
                ("child", "base = \"parent\"\n[item]\nsize = 60.0\n"),
                ("parent", "[item]\nsize = -1.0\n"),
            ],
            vec![
                ("parent", "[item]\nsize = -1.0\n"),
                ("child", "base = \"parent\"\n[item]\nsize = 60.0\n"),
            ],
        ] {
            let mut catalog = ThemeCatalog::new();
            let errors = catalog.add_user_files(files);
            assert_eq!(errors.len(), 2);
            assert!(!catalog.contains("parent"));
            assert!(!catalog.contains("child"));
        }
    }

    #[test]
    fn user_files_keep_the_good_and_report_the_bad() {
        let mut catalog = ThemeCatalog::new();
        let errors = catalog.add_user_files([
            ("bom", "title = \"Bom\"\n"),
            ("ruim", "[item]\nsize = -1.0\n"),
            ("orfao", "base = \"ninguem\"\n"),
            ("Errado", ""),
        ]);
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(catalog.contains("bom"));
        assert!(!catalog.contains("ruim") && !catalog.contains("orfao"));
        let names: Vec<_> = catalog.names().collect();
        assert_eq!(
            names,
            vec![
                ("bom", ThemeOrigin::User),
                ("toolbox", ThemeOrigin::Builtin)
            ]
        );
        let (theme, err) = catalog.resolve_or_default("ruim");
        assert_eq!(theme.name, "toolbox");
        assert_eq!(err, Some(ThemeError::Unknown("ruim".into())));
    }

    /// Cada um dos 10 temas escolhidos no canvas cabe nos tokens (amostra dos traços que o
    /// distinguem); a tradução completa é a Task 2.
    #[test]
    fn tokens_cover_the_ten_canvas_themes() {
        let themes = [
            (
                "jellykit",
                r##"
                [ring]
                style = "dots"
                color = "#f4c6dd"
                width = 2.0
                [item]
                shape = "blob"
                size = 66.0
                fill = "#ffffff"
                border = "#f3cfe0"
                border_width = 2.0
                tint_icons = true
                shadow = { color = "#f6d7e6", x = 0.0, y = 6.0 }
                [item_focus]
                fill = "#ff8fc7"
                border = "#2a1830"
                shadow = { color = "#2a1830", x = 0.0, y = 6.0 }
                [label]
                content = "number"
                font = "DM Mono"
                [center]
                shape = "blob"
                [pill]
                indicator = "dot"
                [animation]
                open = "elastic"
                "##,
            ),
            (
                "comando",
                r##"
                [item]
                shape = "rounded"
                radius = 14.0
                badge = { show = true, fill = "#2a2a2e", text = "#c7c7cc" }
                [item_focus]
                border = "#ff6363"
                halo = "#ff636326"
                halo_width = 4.0
                [label]
                content = "none"
                [animation]
                open = "fade"
                "##,
            ),
            (
                "fosforo",
                r##"
                [backdrop]
                color = "#050a06"
                pattern = "scanlines"
                pattern_color = "#3dff7a0d"
                [ring]
                style = "ring"
                dash = [1.0, 6.0]
                [item]
                shape = "square"
                fill = "transparent"
                [label]
                content = "numbered_name"
                position = "inside"
                case = "lower"
                [pill]
                indicator = "progress"
                [animation]
                open = "type"
                "##,
            ),
            (
                "bauhaus",
                r##"
                [ring]
                style = "cross"
                width = 4.0
                [item]
                shape = ["circle", "square", "arch", "arch"]
                fill = ["#e63946", "#1d3557", "#f4a300", "#1d3557"]
                [item_focus]
                fill = "#141414"
                border = ["#e63946", "#1d3557", "#f4a300", "#1d3557"]
                border_width = 4.0
                scale = 1.26
                [center]
                fill = "#f4a300"
                [animation]
                open = "spin"
                "##,
            ),
            (
                "pixel",
                r##"
                [font]
                family = "Press Start 2P"
                [ring]
                style = "dots"
                [item]
                shape = "pixel"
                [item_focus]
                shadow = { color = "#000000", x = 8.0, y = 8.0 }
                [center]
                shape = "square"
                border_width = 4.0
                [pill]
                radius = 0.0
                indicator = "none"
                [animation]
                open = "type"
                "##,
            ),
            (
                "memphis",
                r##"
                [backdrop]
                pattern = "confetti"
                [item]
                shape = ["rounded", "circle"]
                fill = ["#ff6f91", "#00c2a8", "#ffc75f", "#845ec2"]
                border_width = 3.0
                [item_focus]
                shadow = { color = ["#ff6f91", "#00c2a8", "#ffc75f", "#845ec2"], x = 6.0, y = 6.0 }
                [center]
                tilt_deg = -4.0
                [animation]
                open = "elastic"
                "##,
            ),
            (
                "cyberpunk",
                r##"
                [ring]
                style = "ring"
                dash = [40.0, 8.0, 4.0, 8.0]
                inner_color = "#00f0ff"
                focus = "#fcee0a1f"
                [item]
                shape = "cut_corners"
                radius = 10.0
                [label]
                case = "upper"
                [pill]
                indicator = "wave"
                [animation]
                open = "glitch"
                "##,
            ),
            (
                "blocos",
                r##"
                [ring]
                style = "disc"
                color = "#8b8b8b"
                [item]
                shape = "brick"
                shade = "#00000040"
                [item_focus]
                border = "#ffffff"
                lift = -6.0
                [center]
                font = "Titan One"
                [animation]
                open = "drop"
                "##,
            ),
            (
                "bege",
                r##"
                [ring]
                style = "panel"
                radius = 24.0
                [item]
                shape = "rounded"
                radius = 4.0
                shadow = { color = "#b4ab94", x = 0.0, y = 4.0 }
                [item_focus]
                fill = "#f08a24"
                lift = 3.0
                [center]
                font = "VT323"
                [pill]
                font = "VT323"
                [animation]
                open = "type"
                "##,
            ),
            (
                "noturno",
                r##"
                [ring]
                style = "ring"
                color = "#1f2023"
                width = 1.0
                focus = "#5e6ad2"
                [item]
                shape = "rounded"
                size = 44.0
                fill = "transparent"
                icon_size = 20.0
                [pill]
                indicator = "dot"
                [animation]
                open = "fade"
                "##,
            ),
        ];
        let catalog = catalog_with(&themes);
        for (name, _) in themes {
            let theme = catalog.resolve(name).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(theme.name, name);
        }
        let memphis = catalog.resolve("memphis").expect("válido");
        assert_eq!(
            memphis.item_focus.shadow.color.get(5),
            Some(&Rgba::new(0, 194, 168, 255))
        );
        assert!(memphis.item_focus.shadow.is_visible());
        assert!(!Theme::toolbox().item.shadow.is_visible());
    }

    #[test]
    fn label_case_and_names() {
        assert_eq!(LabelCase::Upper.apply("ação"), "AÇÃO");
        assert_eq!(LabelCase::Lower.apply("Copiar"), "copiar");
        assert!(is_valid_theme_name("meu-tema_2"));
        assert!(!is_valid_theme_name(""));
        assert!(!is_valid_theme_name("../x"));
        assert!(!is_valid_theme_name(&"a".repeat(49)));
    }

    #[test]
    fn tracejados_hostis_sao_recusados_antes_do_desenho() {
        for field in ["dash", "inner_dash"] {
            for values in ["0.001, 0.001".to_owned(), vec!["1.0"; 66].join(", ")] {
                let source = format!("[ring]\n{field} = [{values}]\n");
                let catalog = catalog_with(&[("hostil", &source)]);
                assert!(
                    matches!(catalog.resolve("hostil"), Err(ThemeError::Invalid { .. })),
                    "ring.{field} aceitou tracejado excessivo"
                );
            }
        }
    }

    /// Tokens que fecham as lacunas da tradução do canvas (Task 3 da Fase 4).
    #[test]
    fn tokens_for_the_canvas_gaps() {
        let catalog = catalog_with(&[(
            "lacunas",
            r##"
                [ring]
                style = "ring"
                inner_color = "#00f0ff"
                dash = [40.0, 8.0, 4.0, 8.0]
                inner_dash = [2.0, 6.0]
                offset = 33.0
                border = "#b4ab94"
                border_width = 2.0
                shade = "#c9c1ab"
                [item]
                shape = ["circle", "square", "arch", "arch_right"]
                badge = { show = true, fill = "#2a2a2e", text = "#c7c7cc", size = 11.0, font = "JetBrains Mono" }
                [item_focus]
                icon = ["#ff6f91", "#00c2a8"]
                [pill]
                border_sides = "left"
                size = 20.0
            "##,
        )]);
        let t = catalog.resolve("lacunas").expect("válido");
        assert_eq!(t.item.shape.get(3), Some(&ItemShape::ArchRight));
        assert_eq!(t.ring.inner_dash, [2.0, 6.0]);
        assert_eq!(t.ring.offset, 33.0);
        assert_eq!(t.ring.border_width, 2.0);
        assert_eq!(t.ring.shade, Rgba::new(0xc9, 0xc1, 0xab, 255));
        assert_eq!(t.item.badge.font.as_deref(), Some("JetBrains Mono"));
        assert_eq!(
            t.item_focus.icon.get(1),
            Some(&Rgba::new(0, 0xc2, 0xa8, 255))
        );
        assert_eq!(
            t.item_focus.icon.get(2),
            Some(&Rgba::new(0xff, 0x6f, 0x91, 255))
        );
        assert_eq!(t.pill.border_sides, BorderSides::Left);
        assert_eq!(t.pill.size, 20.0);
        // O padrão continua sem nada disso.
        let base = Theme::toolbox();
        assert!(base.ring.inner_dash.is_empty() && base.ring.offset == 0.0);
        assert!(base.ring.border.is_transparent() && base.ring.shade.is_transparent());
        assert_eq!(base.pill.border_sides, BorderSides::All);
        assert_eq!(base.pill.size, 14.0);
        assert_eq!(base.item.badge.font, None);
        // Valores ruins são recusados, em português.
        let bad = catalog_with(&[(
            "ruim",
            "[ring]\ninner_dash = [3.0]\noffset = -1.0\n[pill]\nsize = 0.0\n[item]\nbadge = { show = true, fill = \"#000\", text = \"#fff\", size = 11.0, font = \" \" }\n",
        )]);
        let Err(ThemeError::Invalid { errors, .. }) = bad.resolve("ruim") else {
            panic!("tema inválido aceito");
        };
        let all = errors.join("; ");
        for needle in [
            "ring.inner_dash precisa de pares",
            "ring.offset",
            "pill.size",
            "item.badge.font vazio",
        ] {
            assert!(all.contains(needle), "{needle} em {all}");
        }
        let side = catalog_with(&[("lado", "[pill]\nborder_sides = \"top\"\n")]);
        assert!(matches!(
            side.resolve("lado"),
            Err(ThemeError::Parse { .. })
        ));
    }

    // -----------------------------------------------------------------------------------------
    // Movimento por momento (Fase 5)

    /// As quatro versões da Jellykit em `anim.py`, com a fábrica em C (Bolhas).
    const FOUR_VARIANTS: &str = r#"
        title = "Quatro"
        [motion]
        pack = "c"
        [[motion.variant]]
        name = "Elástico"
        open = "elastic"
        close = "shrink"
        focus = "jelly"
        select = "squash"
        loop = "bubbles"
        pill = "pop"
        bars = "bars"
        [[motion.variant]]
        name = "Gelatina"
        open = "squash"
        close = "squashout"
        focus = "jelly"
        select = "squash"
        loop = "wobblering"
        pill = "squash"
        bars = "bars"
        duration_ms = 400
        stagger_ms = 20
        [[motion.variant]]
        name = "Bolhas"
        open = "bubble"
        close = "popout"
        focus = "lift"
        select = "press"
        burst = true
        loop = "bubbles"
        pill = "rise"
        bars = "dots"
        [[motion.variant]]
        name = "Gota"
        open = "drip"
        close = "irisclose"
        focus = "glow"
        select = "press"
        loop = "breathe"
        pill = "drop"
        bars = "wave"
    "#;

    /// Catálogo cuja raiz (`toolbox`) é legada de propósito: sem `[motion]` e com um
    /// `[animation]` conhecido. Os testes de compatibilidade não dependem de o tema padrão de
    /// verdade ainda não ter versões.
    fn legacy_root() -> ThemeCatalog {
        let mut catalog = ThemeCatalog::new();
        let root = catalog
            .sources
            .get_mut(DEFAULT_THEME)
            .expect("o padrão está sempre no catálogo");
        root.table.remove("motion");
        root.table.insert(
            "animation".into(),
            toml::Value::Table(
                "open = \"pop\"\nduration_ms = 120\nstagger_ms = 25\n"
                    .parse()
                    .expect("TOML legível"),
            ),
        );
        catalog
    }

    fn four() -> ThemeCatalog {
        let mut catalog = legacy_root();
        catalog
            .add_builtin("quatro", FOUR_VARIANTS)
            .expect("TOML legível");
        catalog
    }

    #[test]
    fn theme_reads_four_variants_with_six_moments() {
        let t = four().resolve("quatro").expect("válido");
        let names: Vec<&str> = t.motion.variants.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Elástico", "Gelatina", "Bolhas", "Gota"]);
        let gota = &t.motion.variants[3];
        assert_eq!(gota.open, OpenMotion::Drip);
        assert_eq!(gota.close, CloseMotion::Irisclose);
        assert_eq!(gota.focus, FocusMotion::Glow);
        assert_eq!(gota.select, SelectMotion::Press);
        assert!(!gota.burst);
        assert_eq!(gota.ambient, LoopMotion::Breathe);
        assert_eq!(gota.pill, PillMotion::Drop);
        assert_eq!(gota.bars, BarsStyle::Wave);
        assert_eq!(t.motion.variants[1].duration_ms, Some(400));
    }

    #[test]
    fn pack_picks_every_moment_at_once() {
        let m = four().resolve("quatro").expect("válido").resolved_motion();
        let m = m.expect("letras válidas");
        assert_eq!(m.letters, MotionLetters::all(VariantLetter::C));
        assert_eq!(m.open, OpenMotion::Bubble);
        assert_eq!(m.close, CloseMotion::Popout);
        assert_eq!(m.focus, FocusMotion::Lift);
        assert_eq!((m.select, m.burst), (SelectMotion::Press, true));
        assert_eq!(m.ambient, LoopMotion::Bubbles);
        assert_eq!((m.pill, m.bars), (PillMotion::Rise, BarsStyle::Dots));
        // Sem parâmetros na versão: atraso de `anim.py` e duração do [animation] herdado.
        assert_eq!(m.stagger_ms, OpenMotion::Bubble.default_stagger_ms());
        // O fechamento usa o atraso da abertura, como no canvas.
        assert_eq!(m.close_stagger_ms, None);
        assert_eq!((m.open_ms, m.close_ms), (120, 120));
        let periods = (m.focus_period_ms, m.select_ms, m.loop_period_ms, m.pill_ms);
        assert_eq!(
            periods,
            (None, None, None, None),
            "o desenho usa os de `anim.py`"
        );
    }

    #[test]
    fn each_moment_can_come_from_another_variant_of_the_same_theme() {
        let mut catalog = four();
        catalog
            .add_user(
                "minha",
                "base = \"quatro\"\n[motion]\npack = \"d\"\nopen = \"b\"\nfocus = \"a\"\nselect = \"c\"\nloop = \"b\"\npill = \"a\"\n",
            )
            .expect("TOML legível");
        let m = catalog
            .resolve("minha")
            .expect("válido")
            .resolved_motion()
            .expect("letras válidas");
        let l = m.letters;
        assert_eq!(
            [l.open, l.close, l.focus, l.select, l.ambient, l.pill],
            [
                VariantLetter::B,
                VariantLetter::D,
                VariantLetter::A,
                VariantLetter::C,
                VariantLetter::B,
                VariantLetter::A
            ]
        );
        // A abertura leva os parâmetros da própria versão (B).
        assert_eq!(
            (m.open, m.open_ms, m.stagger_ms),
            (OpenMotion::Squash, 400, 20)
        );
        assert_eq!(m.close, CloseMotion::Irisclose);
        assert_eq!(m.focus, FocusMotion::Jelly);
        assert_eq!((m.select, m.burst), (SelectMotion::Press, true));
        assert_eq!(m.ambient, LoopMotion::Wobblering);
        assert_eq!((m.pill, m.bars), (PillMotion::Pop, BarsStyle::Bars));
    }

    #[test]
    fn letter_outside_the_theme_or_unknown_is_a_clear_error() {
        let mut catalog = four();
        catalog
            .add_user("antigo", "[motion]\nopen = \"b\"\n")
            .expect("TOML legível");
        let Err(ThemeError::Invalid { errors, .. }) = catalog.resolve("antigo") else {
            panic!("letra sem versão aceita");
        };
        assert!(
            errors
                .iter()
                .any(|e| e.contains("motion.open = \"b\"") && e.contains("só tem a versão A")),
            "{errors:?}"
        );
        catalog
            .add_user("letra", "base = \"quatro\"\n[motion]\npack = \"e\"\n")
            .expect("TOML legível");
        let Err(ThemeError::Parse { message, .. }) = catalog.resolve("letra") else {
            panic!("letra inexistente aceita");
        };
        assert!(message.contains("use a, b, c ou d"), "{message}");
    }

    #[test]
    fn user_theme_inherits_variants_and_cannot_bring_its_own() {
        let mut catalog = four();
        catalog
            .add_user("herdeiro", "base = \"quatro\"\ntitle = \"Herdeiro\"\n")
            .expect("TOML legível");
        let t = catalog.resolve("herdeiro").expect("válido");
        assert_eq!(t.motion.variants.len(), 4);
        assert_eq!(
            t.motion.pack,
            Some(VariantLetter::C),
            "o pacote também é herdado"
        );
        let own = FOUR_VARIANTS.replace("title = \"Quatro\"", "base = \"quatro\"");
        catalog.add_user("intruso", &own).expect("TOML legível");
        let Err(ThemeError::Invalid { theme, errors }) = catalog.resolve("intruso") else {
            panic!("tema do usuário com versões próprias aceito");
        };
        assert_eq!(theme, "intruso");
        assert!(errors[0].contains("[[motion.variant]]"), "{errors:?}");
        assert!(errors[0].contains("tema de origem"), "{errors:?}");
    }

    #[test]
    fn old_theme_without_motion_gets_one_variant_from_animation() {
        let mut catalog = legacy_root();
        catalog
            .add_user(
                "velho",
                "[animation]\nopen = \"glitch\"\nduration_ms = 260\nstagger_ms = 35\n",
            )
            .expect("TOML legível");
        let t = catalog.resolve("velho").expect("válido");
        assert!(
            t.warnings.is_empty(),
            "sem versões na cadeia, nada a avisar"
        );
        assert_eq!(t.motion.variants.len(), 1);
        let m = t.resolved_motion().expect("versão única");
        assert_eq!(m.letters, MotionLetters::all(VariantLetter::A));
        assert_eq!(
            (m.open, m.open_ms, m.stagger_ms),
            (OpenMotion::Glitch, 260, 35)
        );
        assert_eq!(m.close, CloseMotion::Glitchout);
        let base = catalog.resolve(DEFAULT_THEME).expect("raiz legada");
        let base = base.resolved_motion().expect("versão única");
        assert_eq!((base.open, base.open_ms), (OpenMotion::Pop, 120));
        assert_eq!(base.ambient, LoopMotion::None);
    }

    #[test]
    fn each_moment_has_its_own_timing() {
        let timed = FOUR_VARIANTS.replace(
            "name = \"Gelatina\"",
            "name = \"Gelatina\"\nopen_ms = 300\nclose_ms = 180\nclose_stagger_ms = 12\n\
             select_ms = 220\npill_ms = 260\nfocus_period_ms = 900\nloop_period_ms = 2400",
        );
        let mut catalog = legacy_root();
        catalog.add_builtin("tempos", &timed).expect("TOML legível");
        catalog
            .add_user("escolha", "base = \"tempos\"\n[motion]\npack = \"b\"\n")
            .expect("TOML legível");
        let m = catalog
            .resolve("escolha")
            .expect("válido")
            .resolved_motion()
            .expect("letras válidas");
        // `open_ms`/`close_ms` vencem o `duration_ms = 400` da mesma versão.
        assert_eq!((m.open_ms, m.stagger_ms), (300, 20));
        assert_eq!((m.close_ms, m.close_stagger_ms), (180, Some(12)));
        assert_eq!(m.select_ms, Some(220));
        assert_eq!(m.pill_ms, Some(260));
        assert_eq!(m.focus_period_ms, Some(900));
        assert_eq!(m.loop_period_ms, Some(2400));
        // Momento a momento: o fechamento de outra versão leva o tempo daquela versão.
        catalog
            .add_user(
                "misto",
                "base = \"tempos\"\n[motion]\npack = \"b\"\nclose = \"a\"\nloop = \"a\"\n",
            )
            .expect("TOML legível");
        let m = catalog
            .resolve("misto")
            .expect("válido")
            .resolved_motion()
            .expect("letras válidas");
        assert_eq!(m.open_ms, 300);
        assert_eq!((m.close_ms, m.close_stagger_ms), (120, None));
        assert_eq!(m.loop_period_ms, None);

        let bad = FOUR_VARIANTS.replace(
            "name = \"Gota\"",
            "name = \"Gota\"\nloop_period_ms = 0\nclose_stagger_ms = 999\nselect_ms = 5000",
        );
        let mut catalog = legacy_root();
        catalog.add_builtin("ruim", &bad).expect("TOML legível");
        let Err(ThemeError::Invalid { errors, .. }) = catalog.resolve("ruim") else {
            panic!("tempos fora da faixa aceitos");
        };
        let all = errors.join("; ");
        for needle in [
            "motion.variant[3].loop_period_ms = 0",
            "motion.variant[3].close_stagger_ms = 999",
            "motion.variant[3].select_ms = 5000",
        ] {
            assert!(all.contains(needle), "{needle} em {all}");
        }
    }

    #[test]
    fn user_legacy_animation_over_real_root_preserves_its_single_variant() {
        for base in ["", "base = \"toolbox\"\n"] {
            let mut catalog = ThemeCatalog::default();
            catalog
                .add_user(
                    "fase4",
                    &format!(
                        "{base}[animation]\nopen = \"type\"\nduration_ms = 40\nstagger_ms = 110\n"
                    ),
                )
                .expect("tema legado");
            let theme = catalog.resolve("fase4").expect("compatibilidade");
            assert!(theme.warnings.is_empty());
            assert_eq!(
                theme.motion.variants,
                vec![MotionVariant::from_legacy(&theme.animation)]
            );
            let motion = theme.resolved_motion().expect("versão única");
            assert_eq!(
                (motion.open, motion.open_ms, motion.stagger_ms),
                (OpenMotion::Type, 40, 110)
            );
            catalog
                .add_user("filho", "base = \"fase4\"\n")
                .expect("filho");
            assert_eq!(
                catalog
                    .resolve("filho")
                    .expect("herança")
                    .resolved_motion()
                    .expect("versão"),
                motion
            );
        }
    }

    #[test]
    fn user_animation_over_a_theme_with_variants_is_ignored_with_a_warning() {
        let mut catalog = ThemeCatalog::default();
        catalog
            .add_user(
                "fase4",
                "base = \"toolbox\"\ntitle = \"Da Fase 4\"\n\
                 [motion]\npack = \"d\"\n[animation]\nopen = \"glitch\"\nduration_ms = 900\n",
            )
            .expect("TOML legível");
        let t = catalog.resolve("fase4").expect("o tema continua valendo");
        assert_eq!(t.title, "Da Fase 4");
        assert_eq!(t.warnings.len(), 1, "{:?}", t.warnings);
        assert!(t.warnings[0].contains("tema fase4"), "{:?}", t.warnings);
        assert!(
            t.warnings[0].contains("[animation] ignorado"),
            "{:?}",
            t.warnings
        );
        assert!(t.warnings[0].contains("[motion]"), "{:?}", t.warnings);
        // Ignorado por inteiro: nem a abertura nem a duração do usuário valem.
        assert_eq!(t.animation.open, OpenAnimation::Pop);
        let m = t.resolved_motion().expect("letras válidas");
        assert_eq!((m.open, m.open_ms), (OpenMotion::Spotlight, 300));
        // O aviso acompanha quem herda do tema que trouxe o `[animation]`.
        catalog
            .add_user("neto", "base = \"fase4\"\n")
            .expect("TOML legível");
        let neto = catalog.resolve("neto").expect("válido");
        assert_eq!(neto.warnings.len(), 1);
        // Sem `[animation]` próprio, nada a avisar.
        let toolbox = catalog.resolve("toolbox").expect("válido");
        assert!(toolbox.warnings.is_empty());
    }

    #[test]
    fn user_motion_letters_override_animation_over_real_root() {
        let mut catalog = ThemeCatalog::default();
        catalog
            .add_user(
                "letras",
                "[motion]\nopen = \"a\"\n[animation]\nopen = \"glitch\"\nduration_ms = 900\n",
            )
            .expect("tema");
        let theme = catalog.resolve("letras").expect("letras válidas");
        assert_eq!(theme.warnings.len(), 1);
        assert!(theme.warnings[0].contains("[animation] ignorado"));
        assert_eq!(theme.motion.variants.len(), 4);
        let motion = theme.resolved_motion().expect("versão A na abertura");
        assert_eq!((motion.open, motion.open_ms), (OpenMotion::Pop, 120));
    }

    #[test]
    fn repeated_pack_error_appears_once() {
        let two = FOUR_VARIANTS
            .split("[[motion.variant]]")
            .take(3)
            .collect::<Vec<_>>()
            .join("[[motion.variant]]")
            .replace("pack = \"c\"", "pack = \"d\"\nselect = \"c\"");
        let mut catalog = legacy_root();
        catalog.add_builtin("dois", &two).expect("TOML legível");
        let Err(ThemeError::Invalid { errors, .. }) = catalog.resolve("dois") else {
            panic!("letras sem versão aceitas");
        };
        let pack = errors
            .iter()
            .filter(|e| e.starts_with("motion.pack = \"d\""))
            .count();
        assert_eq!(pack, 1, "{errors:?}");
        assert!(
            errors
                .iter()
                .any(|e| e.starts_with("motion.select = \"c\"") && e.contains("A–B")),
            "{errors:?}"
        );
    }

    #[test]
    fn variant_limits_are_checked() {
        let fifth = format!(
            "{FOUR_VARIANTS}\n[[motion.variant]]\nname = \" \"\nopen = \"fade\"\nclose = \"fadeout\"\nfocus = \"glow\"\nselect = \"flash\"\nloop = \"none\"\npill = \"fade\"\nbars = \"bars\"\nduration_ms = 9000\n"
        );
        let mut catalog = ThemeCatalog::new();
        catalog.add_builtin("cinco", &fifth).expect("TOML legível");
        let Err(ThemeError::Invalid { errors, .. }) = catalog.resolve("cinco") else {
            panic!("cinco versões aceitas");
        };
        let all = errors.join("; ");
        for needle in [
            "no máximo 4 versões",
            "motion.variant[4].name vazio",
            "motion.variant[4].duration_ms",
        ] {
            assert!(all.contains(needle), "{needle} em {all}");
        }
    }

    #[test]
    fn every_movement_of_anim_py_is_accepted() {
        // Nomes como em `anim.py`; o teste lê o TOML para conferir a grafia do serde.
        for open in OpenMotion::ALL {
            let name = toml::Value::try_from(open).expect("serializa");
            let back: OpenMotion = name.clone().try_into().expect("lê de volta");
            assert_eq!(back, open, "{name:?}");
        }
        assert_eq!(
            OpenMotion::ALL.len(),
            40,
            "39 de `anim.py` e `orbit` legado"
        );
        assert_eq!(CloseMotion::ALL.len(), 28);
        assert_eq!(FocusMotion::ALL.len(), 13);
        assert_eq!(SelectMotion::ALL.len(), 6);
        assert_eq!(LoopMotion::ALL.len(), 29);
        assert_eq!(PillMotion::ALL.len(), 8);
        assert_eq!(BarsStyle::ALL.len(), 4);
        let parse = |s: &str| toml::Value::String(s.into());
        let rot: OpenMotion = parse("rot90").try_into().expect("rot90");
        assert_eq!(rot, OpenMotion::Rot90);
        let spin: SelectMotion = parse("spin360").try_into().expect("spin360");
        assert_eq!(spin, SelectMotion::Spin360);
        let caret: LoopMotion = parse("caret").try_into().expect("caret");
        assert_eq!(caret, LoopMotion::Caret);
    }

    #[test]
    fn intensity_scales_and_theme_override() {
        assert_eq!(MotionIntensity::default(), MotionIntensity::Medio);
        for spelling in ["medio", "médio"] {
            let parsed: MotionIntensity = toml::Value::String(spelling.into())
                .try_into()
                .expect("as duas grafias");
            assert_eq!(parsed, MotionIntensity::Medio, "{spelling}");
        }
        let scales: Vec<f32> = [
            MotionIntensity::Sem,
            MotionIntensity::Sutil,
            MotionIntensity::Medio,
            MotionIntensity::Exagerado,
        ]
        .iter()
        .map(|i| i.amplitude())
        .collect();
        // Médio = 1,0: o movimento de antes da Fase 6, sem mudança para quem não mexeu.
        assert_eq!(scales, [0.0, 0.5, 1.0, 1.45]);
        let catalog = catalog_with(&[("calmo", "[motion]\nintensity = \"sutil\"\n")]);
        let t = catalog.resolve("calmo").expect("válido");
        assert_eq!(t.motion.intensity, Some(MotionIntensity::Sutil));
        assert_eq!(
            MotionIntensity::effective(MotionIntensity::Exagerado, t.motion.intensity),
            MotionIntensity::Sutil
        );
        assert_eq!(
            MotionIntensity::effective(MotionIntensity::Exagerado, None),
            MotionIntensity::Exagerado
        );
    }

    #[test]
    fn file_named_like_a_builtin_overrides_it_and_a_broken_one_is_dropped() {
        let mut catalog = ThemeCatalog::new();
        catalog
            .add_builtin("pixel", "title = \"Pixel\"\n")
            .expect("TOML legível");
        let errors = catalog.add_user_files([
            ("pixel", "base = \"pixel\"\ntitle = \"Meu jeito\"\n"),
            ("filho", "base = \"pixel\"\n"),
        ]);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(catalog.resolve("pixel").expect("válido").title, "Meu jeito");
        assert_eq!(catalog.resolve("filho").expect("válido").title, "Meu jeito");
        assert!(catalog.override_of("pixel").is_some());
        assert!(
            catalog
                .names()
                .any(|n| n == ("pixel", ThemeOrigin::Builtin))
        );

        for broken in ["???", "[font]\nsize = -5.0\n", "[[motion.variant]]\n"] {
            let mut catalog = ThemeCatalog::new();
            catalog
                .add_builtin("pixel", "title = \"Pixel\"\n")
                .expect("TOML legível");
            let errors = catalog.add_user_files([("pixel", broken)]);
            assert_eq!(errors.len(), 1, "{broken}: {errors:?}");
            assert_eq!(
                catalog.resolve("pixel").expect("o pronto fica").title,
                "Pixel"
            );
            assert!(catalog.override_of("pixel").is_none(), "{broken}");
        }
    }

    #[test]
    fn user_theme_family_is_builtin_root() {
        let mut catalog = ThemeCatalog::new();
        catalog
            .add_builtin("pixel", "title = \"Pixel\"\n")
            .expect("TOML legível");
        catalog
            .add_user("meu", "base = \"pixel\"\n")
            .expect("TOML legível");
        catalog
            .add_user("meu2", "base = \"meu\"\n")
            .expect("TOML legível");
        for name in ["meu", "meu2", "pixel"] {
            assert_eq!(
                catalog.resolve(name).expect("válido").family,
                "pixel",
                "{name}"
            );
        }
        assert_eq!(Theme::toolbox().family, DEFAULT_THEME);
        // Tema do usuário sem `base` herda do padrão: a família é `toolbox`.
        catalog
            .add_user("solto", "title = \"Solto\"\n")
            .expect("TOML legível");
        assert_eq!(
            catalog.resolve("solto").expect("válido").family,
            DEFAULT_THEME
        );
    }
}
