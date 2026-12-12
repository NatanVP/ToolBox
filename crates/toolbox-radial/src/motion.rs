//! Linha do tempo das aberturas e dos fechamentos do menu (Fase 5).
//!
//! Fonte da verdade: `docs/research/fase5-canvas/anim.py`. As tabelas [`open_spec`] e
//! [`close_spec`] copiam `OPEN` e `CLOSE` quase ao pé da letra, com os quadros-chave no mesmo
//! texto CSS, lidos uma vez quando o [`crate::Skin`] é montado. Cada movimento dá quadros por
//! alvo:
//!
//! - `menu`: o menu inteiro (origem no centro);
//! - `ring`: o anel e o fundo (origem no centro);
//! - `outer`: cada item girando em volta do centro;
//! - `inner`: cada item no próprio lugar (origem no item).
//!
//! O centro (botão de voltar) segue o padrão de `variant_css`: esmaece e cresce de 0,85 na
//! abertura, esmaece e encolhe para 0,9 no fechamento. O anel sem quadros próprios esmaece.
//!
//! Como em `kf` de `anim.py`: alvo que só aparece no fechamento entra esmaecendo na abertura;
//! alvo que só aparece na abertura sai esmaecendo no fechamento; o fechamento parte do último
//! quadro da abertura somado ao `init` do movimento de fechar. A curva vale para cada trecho
//! entre dois quadros (o `animation-timing-function` do CSS) e cada propriedade interpola entre
//! os quadros que a declaram. Diferença deliberada: abertura e fechamento são fases
//! independentes; propriedade ausente no começo da fase parte do valor neutro (no canvas,
//! o ciclo de 6,4 s às vezes a puxava desde o 0% do ciclo, um efeito do quadro em laço).
//!
//! `--dx`/`--dy` é o vetor do item até o centro. Medidas em px são do quadro do canvas
//! (`R = 106`) e são multiplicadas por [`ANIM_K`] e pela escala da tela.

use toolbox_core::theme::{
    BarsStyle, CloseMotion, FocusMotion, LoopMotion, OpenMotion, PillMotion, ResolvedMotion,
    SelectMotion,
};

use crate::skin::ITEM_RADIUS;

/// Fator das medidas de `anim.py` (quadro com raio de 106 px) para o menu.
pub(crate) const ANIM_K: f32 = ITEM_RADIUS / 106.0;
/// Separação RGB: as cores das cópias deslocadas (`drop-shadow` de `anim.py`).
pub(crate) const SPLIT_LEFT: [u8; 3] = [0x00, 0xf0, 0xff];
pub(crate) const SPLIT_RIGHT: [u8; 3] = [0xff, 0x2a, 0x6d];

// --------------------------------------------------------------------------------- curvas

/// Curva de um trecho (`animation-timing-function`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Ease {
    Linear,
    /// `cubic-bezier(x1, y1, x2, y2)`; `ease`, `ease-in` e `ease-out` também viram isto.
    Bezier(f32, f32, f32, f32),
    /// `steps(n, end)`: `n` saltos, o valor muda no fim de cada degrau.
    Steps(u32),
}

impl Ease {
    pub(crate) fn parse(text: &str) -> Option<Ease> {
        let text = text.trim();
        match text {
            "linear" => return Some(Ease::Linear),
            "ease" => return Some(Ease::Bezier(0.25, 0.1, 0.25, 1.0)),
            "ease-in" => return Some(Ease::Bezier(0.42, 0.0, 1.0, 1.0)),
            "ease-out" => return Some(Ease::Bezier(0.0, 0.0, 0.58, 1.0)),
            "ease-in-out" => return Some(Ease::Bezier(0.42, 0.0, 0.58, 1.0)),
            _ => {}
        }
        if let Some(args) = call_args(text, "cubic-bezier") {
            let v: Vec<f32> = args
                .split(',')
                .map(|a| a.trim().parse::<f32>().ok())
                .collect::<Option<_>>()?;
            return match v.as_slice() {
                [x1, y1, x2, y2] if (0.0..=1.0).contains(x1) && (0.0..=1.0).contains(x2) => {
                    Some(Ease::Bezier(*x1, *y1, *x2, *y2))
                }
                _ => None,
            };
        }
        if let Some(args) = call_args(text, "steps") {
            let mut parts = args.split(',').map(str::trim);
            let n = parts.next()?.parse::<u32>().ok().filter(|n| *n > 0)?;
            // Só `end` (o único usado em `anim.py`).
            return match parts.next() {
                None | Some("end") | Some("jump-end") => Some(Ease::Steps(n)),
                _ => None,
            };
        }
        None
    }

    /// Progresso do trecho depois da curva; `t` fora de 0..1 é limitado. Bezier pode passar
    /// de 1 (o "passa do ponto" de `cubic-bezier(.2,.9,.3,1.15)`).
    pub(crate) fn apply(self, t: f32) -> f32 {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self {
            Ease::Linear => t,
            Ease::Steps(n) => {
                if t >= 1.0 {
                    1.0
                } else {
                    (t * n as f32).floor() / n as f32
                }
            }
            Ease::Bezier(x1, y1, x2, y2) => {
                if t <= 0.0 || t >= 1.0 {
                    return t;
                }
                let s = bezier_param(t, x1, x2);
                bezier(s, y1, y2)
            }
        }
    }
}

/// Coordenada de uma bezier cúbica com pontos 0, `p1`, `p2`, 1, no parâmetro `s`.
fn bezier(s: f32, p1: f32, p2: f32) -> f32 {
    let u = 1.0 - s;
    3.0 * u * u * s * p1 + 3.0 * u * s * s * p2 + s * s * s
}

/// Parâmetro `s` em que o x da curva vale `x` (Newton, com bisseção de reserva).
fn bezier_param(x: f32, x1: f32, x2: f32) -> f32 {
    let mut s = x;
    for _ in 0..8 {
        let err = bezier(s, x1, x2) - x;
        if err.abs() < 1e-5 {
            return s;
        }
        let u = 1.0 - s;
        let d = 3.0 * u * u * x1 + 6.0 * u * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
        if d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    s = x;
    for _ in 0..30 {
        let v = bezier(s, x1, x2);
        if (v - x).abs() < 1e-5 {
            break;
        }
        if v < x {
            lo = s;
        } else {
            hi = s;
        }
        s = (lo + hi) / 2.0;
    }
    s
}

// --------------------------------------------------------------------------------- valores

/// Transformação canônica: translada, gira e escala (nessa ordem), em torno da origem do alvo.
/// `kx`/`ky` multiplicam `--dx`/`--dy`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Xf {
    pub tx: f32,
    pub ty: f32,
    pub kx: f32,
    pub ky: f32,
    pub sx: f32,
    pub sy: f32,
    /// Graus.
    pub rot: f32,
}

impl Xf {
    pub(crate) const IDENTITY: Xf = Xf {
        tx: 0.0,
        ty: 0.0,
        kx: 0.0,
        ky: 0.0,
        sx: 1.0,
        sy: 1.0,
        rot: 0.0,
    };

    /// Aproxima do neutro na proporção `amplitude` (1: igual; 0: identidade): translada e gira
    /// para 0, escala para 1. A escala nunca passa de 0 para o avesso (Exagerado em
    /// `scale(.2)` para em 0).
    fn amplified(self, amplitude: f32) -> Xf {
        let toward = |v: f32, neutral: f32| neutral + (v - neutral) * amplitude;
        Xf {
            tx: toward(self.tx, 0.0),
            ty: toward(self.ty, 0.0),
            kx: toward(self.kx, 0.0),
            ky: toward(self.ky, 0.0),
            sx: toward(self.sx, 1.0).max(0.0),
            sy: toward(self.sy, 1.0).max(0.0),
            rot: toward(self.rot, 0.0),
        }
    }

    fn mix(a: Xf, b: Xf, t: f32) -> Xf {
        Xf {
            tx: mix(a.tx, b.tx, t),
            ty: mix(a.ty, b.ty, t),
            kx: mix(a.kx, b.kx, t),
            ky: mix(a.ky, b.ky, t),
            sx: mix(a.sx, b.sx, t),
            sy: mix(a.sy, b.sy, t),
            rot: mix(a.rot, b.rot, t),
        }
    }
}

/// Filtros. A separação RGB (`drop-shadow` rosa e ciano) é a distância das cópias em px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Filter {
    pub brightness: f32,
    /// Desvio do `blur`, em px do canvas.
    pub blur: f32,
    /// Graus de `hue-rotate`.
    pub hue: f32,
    pub split: f32,
    /// `invert(k)`: 0 normal, 1 cores invertidas.
    pub invert: f32,
    /// Brilho em volta (`drop-shadow(0 0 Npx var(--acc))` do foco `glow`): raio em px do
    /// canvas. Escrito `glow(Npx)` nas tabelas daqui, porque a cor vem do tema.
    pub glow: f32,
}

impl Filter {
    pub(crate) const NONE: Filter = Filter {
        brightness: 1.0,
        blur: 0.0,
        hue: 0.0,
        split: 0.0,
        invert: 0.0,
        glow: 0.0,
    };

    fn mix(a: Filter, b: Filter, t: f32) -> Filter {
        Filter {
            brightness: mix(a.brightness, b.brightness, t),
            blur: mix(a.blur, b.blur, t).max(0.0),
            hue: mix(a.hue, b.hue, t),
            split: mix(a.split, b.split, t),
            invert: mix(a.invert, b.invert, t).clamp(0.0, 1.0),
            glow: mix(a.glow, b.glow, t).max(0.0),
        }
    }

    pub(crate) fn is_none(&self) -> bool {
        (self.brightness - 1.0).abs() < 1e-3
            && self.blur < 0.05
            && self.hue.abs() < 0.05
            && self.split.abs() < 0.05
            && self.invert < 1e-3
            && self.glow < 0.05
    }

    /// Os dois filtros aplicados um depois do outro (o do item e o do foco ou da seleção).
    pub(crate) fn then(self, b: Filter) -> Filter {
        Filter {
            brightness: self.brightness * b.brightness,
            blur: self.blur + b.blur,
            hue: self.hue + b.hue,
            split: self.split + b.split,
            invert: (self.invert + b.invert).min(1.0),
            glow: self.glow.max(b.glow),
        }
    }
}

/// Recorte (`clip-path`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Clip {
    /// Círculo no centro do menu, raio em px do canvas.
    Circle(f32),
    /// `inset(cima direita baixo esquerda)`, em % da caixa do menu.
    Inset([f32; 4]),
}

impl Clip {
    fn mix(a: Clip, b: Clip, t: f32) -> Clip {
        match (a, b) {
            (Clip::Circle(r0), Clip::Circle(r1)) => Clip::Circle(mix(r0, r1, t).max(0.0)),
            (Clip::Inset(i0), Clip::Inset(i1)) => {
                let mut out = [0.0; 4];
                for (k, o) in out.iter_mut().enumerate() {
                    *o = mix(i0[k], i1[k], t).clamp(0.0, 100.0);
                }
                Clip::Inset(out)
            }
            // Formas diferentes não interpolam (como no CSS): troca no meio.
            _ => {
                if t < 0.5 {
                    a
                } else {
                    b
                }
            }
        }
    }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Um quadro-chave: só as propriedades declaradas.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct State {
    pub opacity: Option<f32>,
    pub xf: Option<Xf>,
    pub filter: Option<Filter>,
    pub clip: Option<Clip>,
}

impl State {
    /// `over` vence onde declara.
    fn merge(self, over: State) -> State {
        State {
            opacity: over.opacity.or(self.opacity),
            xf: over.xf.or(self.xf),
            filter: over.filter.or(self.filter),
            clip: over.clip.or(self.clip),
        }
    }

    /// Lê o texto de um quadro de `anim.py` (`opacity:0;transform:scale(.2)`).
    pub(crate) fn parse(text: &str) -> Option<State> {
        let mut state = State::default();
        for decl in text.split(';').map(str::trim).filter(|d| !d.is_empty()) {
            let (key, value) = decl.split_once(':')?;
            let value = value.trim();
            match key.trim() {
                "opacity" => state.opacity = Some(value.parse().ok()?),
                "transform" => state.xf = Some(parse_transform(value)?),
                "filter" => state.filter = Some(parse_filter(value)?),
                "clip-path" => state.clip = Some(parse_clip(value)?),
                _ => return None,
            }
        }
        Some(state)
    }
}

/// O que um alvo mostra num instante, já com os neutros no lugar do que falta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Look {
    pub opacity: f32,
    pub xf: Xf,
    pub filter: Filter,
    pub clip: Option<Clip>,
}

impl Look {
    pub(crate) const STILL: Look = Look {
        opacity: 1.0,
        xf: Xf::IDENTITY,
        filter: Filter::NONE,
        clip: None,
    };
}

/// Argumentos de `name(...)` em `text` (o texto inteiro precisa ser a chamada).
fn call_args<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?
        .strip_suffix(')')
}

/// Separa `a(b) c(d(e))` em chamadas de topo: `[("a", "b"), ("c", "d(e)")]`.
fn calls(text: &str) -> Option<Vec<(&str, &str)>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let open = rest.find('(')?;
        let name = rest[..open].trim();
        let mut depth = 0;
        let mut close = None;
        for (i, c) in rest[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let close = close?;
        out.push((name, &rest[open + 1..close]));
        rest = rest[close + 1..].trim_start();
    }
    Some(out)
}

/// Divide nos `,` de topo (fora de parênteses).
fn top_commas(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(text[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim());
    out
}

/// Número com unidade opcional (`px`, `deg`, `%`).
fn number(text: &str, unit: &str) -> Option<f32> {
    let text = text.trim();
    let text = text.strip_suffix(unit).unwrap_or(text);
    text.parse().ok()
}

/// Comprimento: px, `var(--dx)` ou `calc(var(--dx) * k)`. Devolve (px, k).
fn length(text: &str) -> Option<(f32, f32)> {
    let text = text.trim();
    if text.starts_with("var(") {
        return Some((0.0, 1.0));
    }
    if let Some(inner) = call_args(text, "calc") {
        let (var, k) = inner.split_once('*')?;
        if !var.trim().starts_with("var(") {
            return None;
        }
        return Some((0.0, k.trim().parse().ok()?));
    }
    Some((number(text, "px")?, 0.0))
}

fn parse_transform(text: &str) -> Option<Xf> {
    let mut xf = Xf::IDENTITY;
    if text.trim() == "none" {
        return Some(xf);
    }
    for (name, args) in calls(text)? {
        let a = top_commas(args);
        match (name, a.as_slice()) {
            ("translate", [x, y]) => {
                let (px, kx) = length(x)?;
                let (py, ky) = length(y)?;
                xf.tx += px;
                xf.kx += kx;
                xf.ty += py;
                xf.ky += ky;
            }
            ("translate", [x]) | ("translateX", [x]) => {
                let (px, kx) = length(x)?;
                xf.tx += px;
                xf.kx += kx;
            }
            ("translateY", [y]) => {
                let (py, ky) = length(y)?;
                xf.ty += py;
                xf.ky += ky;
            }
            ("scale", [s]) => {
                let s: f32 = s.parse().ok()?;
                xf.sx *= s;
                xf.sy *= s;
            }
            ("scale", [x, y]) => {
                xf.sx *= x.parse::<f32>().ok()?;
                xf.sy *= y.parse::<f32>().ok()?;
            }
            ("rotate", [r]) => xf.rot += number(r, "deg")?,
            _ => return None,
        }
    }
    Some(xf)
}

fn parse_filter(text: &str) -> Option<Filter> {
    let mut f = Filter::NONE;
    let mut shadows = 0;
    for (name, args) in calls(text)? {
        match name {
            "blur" => f.blur = number(args, "px")?,
            "brightness" => f.brightness = args.trim().parse().ok()?,
            "hue-rotate" => f.hue = number(args, "deg")?,
            "invert" => f.invert = args.trim().parse().ok()?,
            "glow" => f.glow = number(args, "px")?,
            "drop-shadow" => {
                // `Npx 0 0 #cor`: só o deslocamento x importa; as cores são fixas
                // (`SPLIT_LEFT`/`SPLIT_RIGHT`), as mesmas dos dois movimentos.
                let x = number(args.split_whitespace().next()?, "px")?;
                if shadows == 0 {
                    f.split = x;
                }
                shadows += 1;
            }
            _ => return None,
        }
    }
    Some(f)
}

fn parse_clip(text: &str) -> Option<Clip> {
    let (name, args) = *calls(text)?.first()?;
    match name {
        // O centro (`at 170px 158px`) é o do menu no canvas.
        "circle" => Some(Clip::Circle(number(args.split(" at ").next()?, "px")?)),
        "inset" => {
            let v: Vec<f32> = args
                .split_whitespace()
                .map(|a| number(a, "%"))
                .collect::<Option<_>>()?;
            match v.as_slice() {
                [t, r, b, l] => Some(Clip::Inset([*t, *r, *b, *l])),
                _ => None,
            }
        }
        _ => None,
    }
}

// --------------------------------------------------------------------------------- trilhas

/// Quadros de um alvo numa fase, com a curva.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Track {
    pub frames: Vec<(f32, State)>,
    pub ease: Ease,
}

impl Track {
    fn parse(frames: &[(f32, &str)], ease: Ease) -> Option<Track> {
        let frames = frames
            .iter()
            .map(|(t, text)| Some((*t, State::parse(text)?)))
            .collect::<Option<Vec<_>>>()?;
        Some(Track { frames, ease })
    }

    /// Os quadros com a transformação levada ao neutro pela `amplitude` (a intensidade do
    /// movimento); opacidade, filtros e recorte ficam intactos. Amplitude 1 (ou inválida)
    /// devolve os quadros como estão.
    pub(crate) fn amplified(&self, amplitude: f32) -> Track {
        if amplitude == 1.0 || !amplitude.is_finite() || amplitude < 0.0 {
            return self.clone();
        }
        Track {
            frames: self
                .frames
                .iter()
                .map(|(at, state)| {
                    let xf = state.xf.map(|xf| xf.amplified(amplitude));
                    (*at, State { xf, ..*state })
                })
                .collect(),
            ease: self.ease,
        }
    }

    /// O alvo no instante `t` (0..1) da fase.
    pub(crate) fn eval(&self, t: f32) -> Look {
        Look {
            opacity: self.sample(t, |s| s.opacity, 1.0, mix).clamp(0.0, 1.0),
            xf: self.sample(t, |s| s.xf, Xf::IDENTITY, Xf::mix),
            filter: self.sample(t, |s| s.filter, Filter::NONE, Filter::mix),
            clip: self.sample_clip(t),
        }
    }

    /// Interpola uma propriedade entre os quadros que a declaram. Antes do primeiro: do neutro
    /// (no 0) até ele; depois do último: parada.
    fn sample<T: Copy>(
        &self,
        t: f32,
        get: impl Fn(&State) -> Option<T>,
        neutral: T,
        blend: impl Fn(T, T, f32) -> T,
    ) -> T {
        let mut prev = (0.0, neutral);
        let mut first = true;
        for (at, state) in &self.frames {
            let Some(value) = get(state) else {
                continue;
            };
            if t < *at {
                if first && *at <= 0.0 {
                    return value;
                }
                let span = at - prev.0;
                let local = if span > 0.0 { (t - prev.0) / span } else { 1.0 };
                return blend(prev.1, value, self.ease.apply(local));
            }
            prev = (*at, value);
            first = false;
        }
        prev.1
    }

    fn sample_clip(&self, t: f32) -> Option<Clip> {
        let mut prev: Option<(f32, Clip)> = None;
        for (at, state) in &self.frames {
            let Some(value) = state.clip else {
                continue;
            };
            if t < *at {
                // Antes do primeiro recorte declarado, ele já vale (o neutro `none` não
                // interpola com um círculo).
                let Some((p, pv)) = prev else {
                    return Some(value);
                };
                let span = at - p;
                let local = if span > 0.0 { (t - p) / span } else { 1.0 };
                return Some(Clip::mix(pv, value, self.ease.apply(local)));
            }
            prev = Some((*at, value));
        }
        prev.map(|(_, c)| c)
    }
}

type Frames = &'static [(f32, &'static str)];

/// Um movimento de `anim.py`: quadros por alvo, curva, `init` (fechamento) e `dist` (atraso
/// pela distância ao item 0). O atraso entre itens (`st`) vem do tema
/// ([`toolbox_core::theme::ResolvedMotion`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Spec {
    pub menu: Frames,
    pub ring: Frames,
    pub outer: Frames,
    pub inner: Frames,
    pub ease: &'static str,
    pub init: &'static str,
    pub dist: bool,
}

const EMPTY: Spec = Spec {
    menu: &[],
    ring: &[],
    outer: &[],
    inner: &[],
    ease: "linear",
    init: "",
    dist: false,
};

const ID: &str = "opacity:1;transform:none";

/// `OPEN` de `anim.py`. `orbit` (do `[animation]` antigo, fora do canvas) gira o anel e os
/// itens uma volta inteira, como antes.
pub(crate) fn open_spec(m: OpenMotion) -> Spec {
    use OpenMotion as O;
    match m {
        O::Pop => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)",
                ),
                (1.0, ID),
            ],
            ease: "cubic-bezier(.2,.9,.3,1.15)",
            ..EMPTY
        },
        O::Elastic => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)",
                ),
                (0.55, "opacity:1;transform:scale(1.18)"),
                (0.78, "transform:scale(.94)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Fade => Spec {
            inner: &[(0.0, "opacity:0"), (1.0, "opacity:1")],
            ease: "ease-out",
            ..EMPTY
        },
        O::Drop => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(-110px)"),
                (0.6, "opacity:1;transform:translateY(8px)"),
                (0.8, "transform:translateY(-4px)"),
                (1.0, ID),
            ],
            ease: "ease-in",
            ..EMPTY
        },
        O::Type => Spec {
            inner: &[(0.0, "opacity:0"), (0.98, "opacity:0"), (1.0, "opacity:1")],
            ease: "linear",
            ..EMPTY
        },
        O::Glitch => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translate(14px,0)"),
                (0.25, "opacity:1;transform:translate(-10px,2px)"),
                (0.5, "opacity:.2;transform:translate(6px,-2px)"),
                (0.75, "opacity:1;transform:translate(-3px,0)"),
                (1.0, ID),
            ],
            ease: "steps(1,end)",
            ..EMPTY
        },
        O::Spin => Spec {
            outer: &[
                (0.0, "opacity:0;transform:rotate(-140deg) scale(.6)"),
                (1.0, ID),
            ],
            ring: &[
                (0.0, "opacity:0;transform:rotate(-140deg) scale(.6)"),
                (1.0, ID),
            ],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Fan => Spec {
            outer: &[(0.0, "opacity:0;transform:rotate(-70deg)"), (1.0, ID)],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Ripple => Spec {
            inner: &[
                (0.0, "opacity:0;transform:scale(0)"),
                (0.6, "opacity:1;transform:scale(1.14)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            dist: true,
            ..EMPTY
        },
        O::Spotlight => Spec {
            menu: &[
                (0.0, "opacity:0;transform:scale(.93);filter:blur(8px)"),
                (1.0, "opacity:1;transform:none;filter:blur(0px)"),
            ],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Squash => Spec {
            inner: &[
                (0.0, "opacity:0;transform:scale(.2,.2)"),
                (0.45, "opacity:1;transform:scale(1.25,.78)"),
                (0.65, "transform:scale(.88,1.14)"),
                (0.82, "transform:scale(1.05,.96)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Bubble => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(60px) scale(.4)"),
                (0.7, "opacity:1;transform:translateY(-8px) scale(1.06)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Drip => Spec {
            menu: &[
                (0.0, "clip-path:circle(0px at 170px 158px)"),
                (1.0, "clip-path:circle(260px at 170px 158px)"),
            ],
            inner: &[
                (0.0, "opacity:0;transform:scale(.3)"),
                (0.6, "opacity:1;transform:scale(1.15)"),
                (1.0, ID),
            ],
            ease: "cubic-bezier(.3,1.2,.5,1)",
            ..EMPTY
        },
        O::Slidedown => Spec {
            menu: &[(0.0, "opacity:0;transform:translateY(-36px)"), (1.0, ID)],
            inner: &[(0.0, "opacity:0"), (1.0, "opacity:1")],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Keycap => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(-10px)"),
                (0.6, "opacity:1;transform:translateY(3px) scale(.94)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Crt => Spec {
            menu: &[
                (0.0, "transform:scale(0,.006);filter:brightness(3)"),
                (0.35, "transform:scale(1,.006);filter:brightness(3)"),
                (0.75, "transform:scale(1,1.04);filter:brightness(1.6)"),
                (1.0, "transform:none;filter:brightness(1)"),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Scan => Spec {
            menu: &[
                (0.0, "clip-path:inset(0 0 100% 0)"),
                (1.0, "clip-path:inset(0 0 0% 0)"),
            ],
            ease: "linear",
            ..EMPTY
        },
        O::Rain => Spec {
            inner: &[(0.0, "opacity:0;transform:translateY(-150px)"), (1.0, ID)],
            ease: "steps(6,end)",
            ..EMPTY
        },
        O::Axis => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;transform:translate(calc(var(--dx) * -1.3),calc(var(--dy) * -1.3))",
                ),
                (1.0, ID),
            ],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Rot90 => Spec {
            outer: &[
                (0.0, "opacity:0;transform:rotate(-90deg) scale(.7)"),
                (1.0, ID),
            ],
            ring: &[(0.0, "opacity:0;transform:rotate(-90deg)"), (1.0, ID)],
            ease: "steps(3,end)",
            ..EMPTY
        },
        O::Wipe => Spec {
            menu: &[
                (0.0, "clip-path:inset(0 100% 0 0)"),
                (1.0, "clip-path:inset(0 0% 0 0)"),
            ],
            ease: "cubic-bezier(.7,0,.2,1)",
            ..EMPTY
        },
        O::Pixelgrow => Spec {
            inner: &[
                (0.0, "opacity:0;transform:scale(0)"),
                (0.01, "opacity:1;transform:scale(0)"),
                (1.0, ID),
            ],
            ease: "steps(4,end)",
            ..EMPTY
        },
        O::Coin => Spec {
            inner: &[
                (0.0, "opacity:0"),
                (0.2, "opacity:1"),
                (0.35, "opacity:0"),
                (0.5, "opacity:1;transform:translateY(-14px)"),
                (0.75, "transform:none"),
                (0.88, "transform:translateY(-5px)"),
                (1.0, ID),
            ],
            ease: "steps(2,end)",
            ..EMPTY
        },
        O::Sprite => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(-140px)"),
                (0.01, "opacity:1;transform:translateY(-140px)"),
                (0.7, "transform:translateY(0)"),
                (0.85, "transform:translateY(-10px)"),
                (1.0, ID),
            ],
            ease: "steps(5,end)",
            ..EMPTY
        },
        O::Confetti => Spec {
            menu: &[
                (0.0, "opacity:0;transform:scale(.3) rotate(-25deg)"),
                (0.6, "opacity:1;transform:scale(1.08) rotate(4deg)"),
                (1.0, ID),
            ],
            inner: &[
                (0.0, "opacity:0;transform:scale(.2)"),
                (0.7, "opacity:1;transform:scale(1.2)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Wiggle => Spec {
            inner: &[
                (0.0, "opacity:0;transform:rotate(-30deg) scale(.4)"),
                (0.5, "opacity:1;transform:rotate(14deg) scale(1.08)"),
                (0.75, "transform:rotate(-7deg)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Zigzag => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;transform:translate(var(--dx),var(--dy)) scale(.3)",
                ),
                (0.5, "opacity:1;transform:translateY(-22px)"),
                (0.75, "transform:translateY(6px)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Holo => Spec {
            menu: &[
                (
                    0.0,
                    "clip-path:inset(0 0 100% 0);filter:hue-rotate(90deg) brightness(1.8)",
                ),
                (
                    0.8,
                    "clip-path:inset(0 0 0% 0);filter:hue-rotate(0deg) brightness(1.3)",
                ),
                (
                    1.0,
                    "clip-path:inset(0 0 0% 0);filter:hue-rotate(0deg) brightness(1)",
                ),
            ],
            ease: "linear",
            ..EMPTY
        },
        O::Rgb => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;filter:drop-shadow(12px 0 0 #ff2a6d) drop-shadow(-12px 0 0 #00f0ff)",
                ),
                (
                    1.0,
                    "opacity:1;filter:drop-shadow(0px 0 0 #ff2a6d) drop-shadow(0px 0 0 #00f0ff)",
                ),
            ],
            ease: "steps(4,end)",
            ..EMPTY
        },
        O::Decrypt => Spec {
            inner: &[
                (0.0, "opacity:0"),
                (0.15, "opacity:1"),
                (0.3, "opacity:0"),
                (0.45, "opacity:.8"),
                (0.6, "opacity:.1"),
                (0.75, "opacity:1"),
                (0.85, "opacity:.4"),
                (1.0, "opacity:1"),
            ],
            ease: "steps(1,end)",
            ..EMPTY
        },
        O::Brickstack => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(-200px)"),
                (0.7, "opacity:1;transform:translateY(0)"),
                (0.85, "transform:translateY(-12px)"),
                (1.0, ID),
            ],
            ease: "ease-in",
            ..EMPTY
        },
        O::Snap => Spec {
            inner: &[
                (0.0, "opacity:0;transform:scale(1.7)"),
                (0.6, "opacity:1;transform:scale(.9)"),
                (1.0, ID),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Tumble => Spec {
            inner: &[
                (
                    0.0,
                    "opacity:0;transform:translateY(-120px) rotate(-200deg)",
                ),
                (1.0, ID),
            ],
            ease: "cubic-bezier(.3,1.3,.5,1)",
            ..EMPTY
        },
        O::Zoomrects => Spec {
            menu: &[
                (0.0, "opacity:0;transform:scale(.1)"),
                (0.01, "opacity:1;transform:scale(.1)"),
                (1.0, ID),
            ],
            ease: "steps(5,end)",
            ..EMPTY
        },
        O::Dither => Spec {
            menu: &[(0.0, "opacity:0"), (1.0, "opacity:1")],
            ease: "steps(4,end)",
            ..EMPTY
        },
        O::Disk => Spec {
            menu: &[(0.0, "opacity:0;transform:translateX(-70px)"), (1.0, ID)],
            ease: "steps(6,end)",
            ..EMPTY
        },
        O::Softrise => Spec {
            inner: &[
                (0.0, "opacity:0;transform:translateY(14px);filter:blur(4px)"),
                (1.0, "opacity:1;transform:none;filter:blur(0px)"),
            ],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Ringdraw => Spec {
            ring: &[
                (0.0, "opacity:0;transform:rotate(-120deg) scale(1.15)"),
                (1.0, ID),
            ],
            inner: &[(0.0, "opacity:0"), (1.0, "opacity:1")],
            ease: "cubic-bezier(.2,.8,.2,1)",
            ..EMPTY
        },
        O::Glowseq => Spec {
            inner: &[
                (0.0, "opacity:0;filter:brightness(3)"),
                (0.5, "opacity:1;filter:brightness(2.2)"),
                (1.0, "opacity:1;filter:brightness(1)"),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        O::Orbit => Spec {
            outer: &[
                (0.0, "opacity:0;transform:rotate(-360deg) scale(.3)"),
                (1.0, ID),
            ],
            ring: &[
                (0.0, "opacity:0;transform:rotate(-360deg) scale(.3)"),
                (1.0, ID),
            ],
            // A `ease_out_cubic` do desenho antigo.
            ease: "cubic-bezier(.33,1,.68,1)",
            ..EMPTY
        },
    }
}

/// `CLOSE` de `anim.py`.
pub(crate) fn close_spec(m: CloseMotion) -> Spec {
    use CloseMotion as C;
    match m {
        C::Shrink => Spec {
            inner: &[(
                1.0,
                "opacity:0;transform:translate(var(--dx),var(--dy)) scale(.2)",
            )],
            ease: "ease-in",
            ..EMPTY
        },
        C::Fadeout => Spec {
            inner: &[(1.0, "opacity:0")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Blurout => Spec {
            menu: &[(1.0, "opacity:0;transform:scale(.96);filter:blur(8px)")],
            init: "filter:blur(0px)",
            ease: "ease-in",
            ..EMPTY
        },
        C::Dropout => Spec {
            inner: &[(1.0, "opacity:0;transform:translateY(60px)")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Glitchout => Spec {
            inner: &[
                (0.25, "opacity:.3;transform:translate(-8px,0)"),
                (0.5, "opacity:1;transform:translate(6px,1px)"),
                (0.75, "opacity:.2;transform:translate(-3px,0)"),
                (1.0, "opacity:0;transform:translate(12px,0)"),
            ],
            ease: "steps(1,end)",
            ..EMPTY
        },
        C::Crtoff => Spec {
            menu: &[
                (0.5, "transform:scale(1,.006);filter:brightness(3)"),
                (0.85, "transform:scale(0,.006);filter:brightness(3)"),
                (1.0, "opacity:0;transform:scale(0,0)"),
            ],
            init: "filter:brightness(1)",
            ease: "ease-in",
            ..EMPTY
        },
        C::Typeout => Spec {
            inner: &[(0.02, "opacity:0"), (1.0, "opacity:0")],
            ease: "linear",
            ..EMPTY
        },
        C::Wipeup => Spec {
            menu: &[(1.0, "clip-path:inset(0 0 100% 0)")],
            init: "clip-path:inset(0 0 0% 0)",
            ease: "linear",
            ..EMPTY
        },
        C::Spinout => Spec {
            outer: &[(1.0, "opacity:0;transform:rotate(60deg) scale(.6)")],
            ring: &[(1.0, "opacity:0;transform:rotate(60deg) scale(.6)")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Pixelout => Spec {
            inner: &[(1.0, "opacity:0;transform:scale(0)")],
            ease: "steps(4,end)",
            ..EMPTY
        },
        C::Fallout => Spec {
            inner: &[(1.0, "opacity:0;transform:translateY(150px) rotate(40deg)")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Irisclose => Spec {
            menu: &[(1.0, "clip-path:circle(0px at 170px 158px)")],
            init: "clip-path:circle(260px at 170px 158px)",
            ease: "ease-in",
            ..EMPTY
        },
        C::Wipeout => Spec {
            menu: &[(1.0, "clip-path:inset(0 0 0 100%)")],
            init: "clip-path:inset(0 0% 0 0)",
            ease: "cubic-bezier(.7,0,.2,1)",
            ..EMPTY
        },
        C::Popout => Spec {
            inner: &[
                (0.4, "opacity:1;transform:scale(1.25)"),
                (1.0, "opacity:0;transform:scale(1.5)"),
            ],
            ease: "ease-out",
            ..EMPTY
        },
        C::Scatter => Spec {
            inner: &[(
                1.0,
                "opacity:0;transform:translate(calc(var(--dx) * -1.2),calc(var(--dy) * -1.2)) rotate(40deg)",
            )],
            ease: "ease-in",
            ..EMPTY
        },
        C::Squashout => Spec {
            inner: &[
                (0.4, "transform:scale(1.2,.8)"),
                (1.0, "opacity:0;transform:scale(.1,1.4)"),
            ],
            ease: "ease-in",
            ..EMPTY
        },
        C::Slideup => Spec {
            menu: &[(1.0, "opacity:0;transform:translateY(-30px)")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Rot90out => Spec {
            outer: &[(1.0, "opacity:0;transform:rotate(90deg) scale(.7)")],
            ease: "steps(3,end)",
            ..EMPTY
        },
        C::Axisout => Spec {
            inner: &[(
                1.0,
                "opacity:0;transform:translate(calc(var(--dx) * -1.3),calc(var(--dy) * -1.3))",
            )],
            ease: "ease-in",
            ..EMPTY
        },
        C::Rainout => Spec {
            inner: &[(1.0, "opacity:0;transform:translateY(150px)")],
            ease: "steps(6,end)",
            ..EMPTY
        },
        C::Spriteout => Spec {
            inner: &[
                (0.3, "transform:translateY(-14px)"),
                (1.0, "opacity:0;transform:translateY(160px)"),
            ],
            ease: "steps(5,end)",
            ..EMPTY
        },
        C::Decryptout => Spec {
            inner: &[
                (0.2, "opacity:.2"),
                (0.4, "opacity:1"),
                (0.6, "opacity:0"),
                (0.8, "opacity:.6"),
                (1.0, "opacity:0"),
            ],
            ease: "steps(1,end)",
            ..EMPTY
        },
        C::Rgbout => Spec {
            inner: &[(
                1.0,
                "opacity:0;filter:drop-shadow(12px 0 0 #ff2a6d) drop-shadow(-12px 0 0 #00f0ff)",
            )],
            init: "filter:drop-shadow(0px 0 0 #ff2a6d) drop-shadow(0px 0 0 #00f0ff)",
            ease: "steps(4,end)",
            ..EMPTY
        },
        C::Tumbleout => Spec {
            inner: &[(1.0, "opacity:0;transform:translateY(140px) rotate(160deg)")],
            ease: "ease-in",
            ..EMPTY
        },
        C::Zoomout => Spec {
            menu: &[(1.0, "opacity:0;transform:scale(.1)")],
            ease: "steps(5,end)",
            ..EMPTY
        },
        C::Ditherout => Spec {
            menu: &[(1.0, "opacity:0")],
            ease: "steps(4,end)",
            ..EMPTY
        },
        C::Diskout => Spec {
            menu: &[(1.0, "opacity:0;transform:translateX(70px)")],
            ease: "steps(6,end)",
            ..EMPTY
        },
        C::Fanclose => Spec {
            outer: &[(1.0, "opacity:0;transform:rotate(70deg)")],
            ease: "ease-in",
            ..EMPTY
        },
    }
}

// --------------------------------------------------------------------------------- fases

/// Trilhas de uma fase (abrir ou fechar). Alvo sem trilha fica parado.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Phase {
    pub menu: Option<Track>,
    pub ring: Option<Track>,
    pub outer: Option<Track>,
    pub inner: Option<Track>,
    pub center: Track,
}

impl Phase {
    /// A fase com a transformação de cada trilha na `amplitude` ([`Track::amplified`]).
    pub(crate) fn amplified(&self, amplitude: f32) -> Phase {
        let each = |t: &Option<Track>| t.as_ref().map(|t| t.amplified(amplitude));
        Phase {
            menu: each(&self.menu),
            ring: each(&self.ring),
            outer: each(&self.outer),
            inner: each(&self.inner),
            center: self.center.amplified(amplitude),
        }
    }

    /// Fase sem movimento algum (reserva, se uma tabela não puder ser lida).
    pub(crate) fn still() -> Phase {
        Phase {
            menu: None,
            ring: None,
            outer: None,
            inner: None,
            center: Track {
                frames: Vec::new(),
                ease: Ease::Linear,
            },
        }
    }
}

/// Janela da abertura em `anim.py` (2%–16% do ciclo): o anel padrão acende nos 6% primeiros
/// e o centro começa 4% depois.
const OPEN_SPAN: f32 = 14.0;

/// Abertura e fechamento montados a partir de `anim.py`, como `kf` faz por alvo. `None` se
/// algum quadro não puder ser lido (as tabelas são constantes: os testes garantem que todas
/// são lidas).
pub(crate) fn phases(open: &Spec, close: &Spec) -> Option<(Phase, Phase)> {
    let open_ease = Ease::parse(open.ease)?;
    let close_ease = Ease::parse(close.ease)?;
    let init = State::parse(close.init)?;
    let fade_in: Frames = &[(0.0, "opacity:0"), (1.0, "opacity:1")];
    let fade_out: Frames = &[(1.0, "opacity:0")];
    let target = |o: Frames, c: Frames| -> Option<(Option<Track>, Option<Track>)> {
        if o.is_empty() && c.is_empty() {
            return Some((None, None));
        }
        let open_track = Track::parse(if o.is_empty() { fade_in } else { o }, open_ease)?;
        let idle = open_track
            .frames
            .last()
            .map(|(_, s)| *s)
            .unwrap_or_default();
        let start = if c.is_empty() { idle } else { idle.merge(init) };
        let mut close_track = Track::parse(if c.is_empty() { fade_out } else { c }, close_ease)?;
        close_track.frames.insert(0, (0.0, start));
        Some((Some(open_track), Some(close_track)))
    };
    let (menu_o, menu_c) = target(open.menu, close.menu)?;
    let (mut ring_o, mut ring_c) = target(open.ring, close.ring)?;
    let (outer_o, outer_c) = target(open.outer, close.outer)?;
    let (inner_o, inner_c) = target(open.inner, close.inner)?;
    if ring_o.is_none() {
        // Anel sem quadros próprios: acende nos 6% primeiros da janela e apaga no fechamento.
        ring_o = Track::parse(
            &[(0.0, "opacity:0"), (6.0 / OPEN_SPAN, "opacity:1")],
            Ease::Linear,
        );
        ring_c = Track::parse(&[(0.0, "opacity:1"), (1.0, "opacity:0")], Ease::Linear);
    }
    let center_o = Track::parse(
        &[
            (0.0, "opacity:0;transform:scale(.85)"),
            (4.0 / OPEN_SPAN, "opacity:0;transform:scale(.85)"),
            (1.0, ID),
        ],
        Ease::parse("ease-out")?,
    )?;
    // `C[1] - 3` numa janela de 10%: some aos 70% do fechamento.
    let center_c = Track::parse(
        &[(0.0, ID), (0.7, "opacity:0;transform:scale(.9)")],
        Ease::parse("ease-out")?,
    )?;
    Some((
        Phase {
            menu: menu_o,
            ring: ring_o,
            outer: outer_o,
            inner: inner_o,
            center: center_o,
        },
        Phase {
            menu: menu_c,
            ring: ring_c,
            outer: outer_c,
            inner: inner_c,
            center: center_c,
        },
    ))
}

/// Instante do menu: tantos ms depois de abrir ou depois de começar a fechar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Moment {
    Open(f32),
    Close(f32),
}

/// Como cada alvo está num instante.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Looks {
    pub menu: Look,
    pub ring: Look,
    pub center: Look,
    /// (em volta do centro, no lugar) de cada item.
    pub items: Vec<(Look, Look)>,
    /// Tudo parado: o desenho pula os efeitos.
    pub still: bool,
}

impl Looks {
    pub(crate) fn still(n: usize) -> Looks {
        Looks {
            menu: Look::STILL,
            ring: Look::STILL,
            center: Look::STILL,
            items: vec![(Look::STILL, Look::STILL); n],
            still: true,
        }
    }
}

/// Linha do tempo do tema: as duas fases já na amplitude e os tempos já multiplicados pela
/// escala do tempo (a velocidade).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Timeline {
    pub open: Phase,
    pub close: Phase,
    pub open_ms: f32,
    pub stagger_ms: f32,
    pub close_ms: f32,
    /// Atraso entre itens no fechamento, se a versão o define; `None`: o da abertura.
    pub close_stagger_ms: Option<f32>,
    /// Atraso pela distância ao item 0 (`ripple`).
    pub dist: bool,
}

impl Timeline {
    /// Atraso do item `i` de `n` na fase. Como em `anim.py` (`stagger(v, i)`), o atraso é um
    /// só para abrir e fechar: o passo da abertura e, no `ripple`, a distância ao item 0. Só
    /// um `close_stagger_ms` explícito da versão troca o passo do fechamento.
    fn delay(&self, close: bool, i: usize, n: usize) -> f32 {
        let step = match (close, self.close_stagger_ms) {
            (true, Some(ms)) => ms,
            _ => self.stagger_ms,
        };
        if self.dist {
            i.min(n.saturating_sub(i)) as f32 * step
        } else {
            i as f32 * step
        }
    }

    /// Maior atraso entre os itens. Fase sem movimento por item (só o menu, como `crtoff`):
    /// o atraso não tem efeito e não alonga a fase.
    fn max_delay(&self, close: bool, n: usize) -> f32 {
        let phase = if close { &self.close } else { &self.open };
        if phase.outer.is_none() && phase.inner.is_none() {
            return 0.0;
        }
        (0..n).map(|i| self.delay(close, i, n)).fold(0.0, f32::max)
    }

    /// Duração total da abertura (o último item incluído).
    pub(crate) fn open_total(&self, n: usize) -> f32 {
        self.open_ms + self.max_delay(false, n)
    }

    /// Duração total do fechamento; depois dele, nada aparece.
    pub(crate) fn close_total(&self, n: usize) -> f32 {
        self.close_ms + self.max_delay(true, n)
    }

    /// Os alvos no instante `moment`, com `n` itens.
    pub(crate) fn looks(&self, moment: Moment, n: usize) -> Looks {
        let (phase, ms, dur, close) = match moment {
            Moment::Open(ms) => {
                if ms >= self.open_total(n) {
                    return Looks::still(n);
                }
                (&self.open, ms, self.open_ms, false)
            }
            Moment::Close(ms) => (&self.close, ms, self.close_ms, true),
        };
        let progress = |delay: f32| {
            let local = ms - delay;
            if dur > 0.0 {
                local / dur
            } else if local >= 0.0 {
                1.0
            } else {
                0.0
            }
        };
        let eval =
            |track: &Option<Track>, t: f32| track.as_ref().map_or(Look::STILL, |k| k.eval(t));
        let base = progress(0.0);
        Looks {
            menu: eval(&phase.menu, base),
            ring: eval(&phase.ring, base),
            center: phase.center.eval(base),
            items: (0..n)
                .map(|i| {
                    let t = progress(self.delay(close, i, n));
                    (eval(&phase.outer, t), eval(&phase.inner, t))
                })
                .collect(),
            still: false,
        }
    }
}

// --------------------------------------------------------------------------------- foco, seleção e pílula
//
// `FOCUS`, `SELECT` e `PILLIN` de `anim.py`, com os quadros de `COMMON` (`fGrow`, `fJelly` …).
// Onde o CSS omite o 100%, ele volta ao valor do elemento (o neutro): o quadro aparece aqui
// explícito. As janelas do ciclo de 6,4 s viram tempos: seleção 6% (`SEL`, 384 ms), onda 8%
// (`burst`, 512 ms) e entrada da pílula 5% (`PIL`, 320 ms).

/// Seleção: `SEL` de `anim.py` (52%–58% de 6,4 s).
pub(crate) const SELECT_MS: f32 = 384.0;
/// Onda da seleção: `burst` (52%–60% de 6,4 s).
pub(crate) const BURST_MS: f32 = 512.0;
/// Entrada da pílula: 5% de 6,4 s.
pub(crate) const PILL_MS: f32 = 320.0;

/// Quadros, curva e período (ms) do foco cíclico.
pub(crate) fn focus_spec(m: FocusMotion) -> (Frames, &'static str, f32) {
    use FocusMotion as F;
    match m {
        F::Grow => (
            &[
                (0.0, "transform:scale(1.04)"),
                (0.5, "transform:scale(1.1)"),
                (1.0, "transform:scale(1.04)"),
            ],
            "ease-in-out",
            1400.0,
        ),
        F::Jelly => (
            &[
                (0.0, "transform:scale(1,1)"),
                (0.25, "transform:scale(1.12,.9)"),
                (0.5, "transform:scale(.94,1.08)"),
                (0.75, "transform:scale(1.04,.97)"),
                (1.0, "transform:scale(1,1)"),
            ],
            "ease-in-out",
            1100.0,
        ),
        F::Glow => (
            &[
                (0.0, "filter:glow(0px)"),
                (0.5, "filter:glow(10px)"),
                (1.0, "filter:glow(0px)"),
            ],
            "ease-in-out",
            1300.0,
        ),
        F::Lift => (
            &[
                (0.0, "transform:translateY(-1px)"),
                (0.5, "transform:translateY(-5px)"),
                (1.0, "transform:translateY(-1px)"),
            ],
            "ease-in-out",
            1200.0,
        ),
        F::Blink => (
            &[(0.0, "opacity:1"), (0.5, "opacity:.35"), (1.0, "opacity:1")],
            "steps(1,end)",
            800.0,
        ),
        F::Invert => (
            &[
                (0.0, "filter:invert(0)"),
                (0.5, "filter:invert(1)"),
                (1.0, "filter:invert(0)"),
            ],
            "steps(1,end)",
            900.0,
        ),
        F::Flicker => (
            &[
                (0.0, "opacity:1"),
                (0.2, "opacity:.4"),
                (0.4, "opacity:1"),
                (0.7, "opacity:.75"),
                (1.0, "opacity:1"),
            ],
            "steps(1,end)",
            700.0,
        ),
        F::Tilt => (
            &[
                (0.0, "transform:rotate(-6deg)"),
                (0.5, "transform:rotate(6deg)"),
                (1.0, "transform:rotate(-6deg)"),
            ],
            "ease-in-out",
            1200.0,
        ),
        F::Rgbjit => (
            &[
                (
                    0.0,
                    "filter:drop-shadow(2px 0 0 #ff2a6d) drop-shadow(-2px 0 0 #00f0ff)",
                ),
                (
                    0.5,
                    "filter:drop-shadow(-2px 0 0 #ff2a6d) drop-shadow(2px 0 0 #00f0ff)",
                ),
                (
                    1.0,
                    "filter:drop-shadow(0px 0 0 #ff2a6d) drop-shadow(0px 0 0 #00f0ff)",
                ),
            ],
            "steps(2,end)",
            500.0,
        ),
        F::Wiggle => (
            &[
                (0.0, "transform:rotate(-8deg)"),
                (0.5, "transform:rotate(8deg)"),
                (1.0, "transform:rotate(-8deg)"),
            ],
            "ease-in-out",
            500.0,
        ),
        F::Bounce => (
            &[
                (0.0, "transform:none"),
                (0.5, "transform:translateY(-6px)"),
                (1.0, "transform:none"),
            ],
            "steps(2,end)",
            600.0,
        ),
        F::Breathe => (
            &[
                (0.0, "opacity:1;transform:scale(1)"),
                (0.5, "opacity:.85;transform:scale(1.06)"),
                (1.0, "opacity:1;transform:scale(1)"),
            ],
            "ease-in-out",
            2000.0,
        ),
        F::Presslp => (
            &[
                (0.0, "transform:none"),
                (0.5, "transform:translateY(3px)"),
                (1.0, "transform:none"),
            ],
            "ease-in-out",
            1000.0,
        ),
    }
}

/// Quadros e curva da seleção.
pub(crate) fn select_spec(m: SelectMotion) -> (Frames, &'static str) {
    use SelectMotion as S;
    match m {
        S::Press => (
            &[
                (0.35, "transform:scale(.84)"),
                (0.7, "transform:scale(1.12)"),
                (1.0, "transform:none"),
            ],
            "ease-out",
        ),
        S::Squash => (
            &[
                (0.3, "transform:scale(1.3,.7)"),
                (0.6, "transform:scale(.85,1.2)"),
                (1.0, "transform:none"),
            ],
            "ease-out",
        ),
        S::Flash => (
            &[
                (0.2, "filter:brightness(2.6)"),
                (1.0, "filter:brightness(1)"),
            ],
            "ease-out",
        ),
        S::Spin360 => (
            &[(1.0, "transform:rotate(360deg)")],
            "cubic-bezier(.3,.7,.3,1)",
        ),
        S::Invert => (
            &[
                (0.1, "filter:invert(1)"),
                (0.4, "filter:invert(0)"),
                (0.6, "filter:invert(1)"),
                (1.0, "filter:invert(0)"),
            ],
            "steps(1,end)",
        ),
        S::Pixelblink => (
            &[
                (0.2, "opacity:0"),
                (0.4, "opacity:1"),
                (0.6, "opacity:0"),
                (0.8, "opacity:1"),
            ],
            "steps(1,end)",
        ),
    }
}

/// Quadros e curva da entrada da pílula (`PILLIN` e `PILL_EASE`).
pub(crate) fn pill_spec(m: PillMotion) -> (Frames, &'static str) {
    use PillMotion as P;
    match m {
        P::Rise => (
            &[(0.0, "opacity:0;transform:translateY(18px)"), (1.0, ID)],
            "ease-out",
        ),
        P::Pop => (
            &[
                (0.0, "opacity:0;transform:scale(.4)"),
                (0.7, "opacity:1;transform:scale(1.08)"),
                (1.0, ID),
            ],
            "ease-out",
        ),
        P::Fade => (&[(0.0, "opacity:0"), (1.0, "opacity:1")], "ease-out"),
        P::Drop => (
            &[
                (0.0, "opacity:0;transform:translateY(-30px)"),
                (0.7, "opacity:1;transform:translateY(4px)"),
                (1.0, ID),
            ],
            "ease-out",
        ),
        P::Glitch => (
            &[
                (0.0, "opacity:0;transform:translateX(12px)"),
                (0.3, "opacity:1;transform:translateX(-8px)"),
                (0.6, "opacity:.3;transform:translateX(4px)"),
                (1.0, ID),
            ],
            "steps(1,end)",
        ),
        P::Type => (
            &[
                (0.0, "clip-path:inset(0 100% 0 0)"),
                (1.0, "clip-path:inset(0 0% 0 0)"),
            ],
            "steps(8,end)",
        ),
        P::Slide => (
            &[(0.0, "opacity:0;transform:translateX(-40px)"), (1.0, ID)],
            "ease-out",
        ),
        P::Squash => (
            &[
                (0.0, "opacity:0;transform:scale(.2,.2)"),
                (0.5, "opacity:1;transform:scale(1.2,.8)"),
                (0.8, "transform:scale(.95,1.05)"),
                (1.0, ID),
            ],
            "ease-out",
        ),
    }
}

/// Período padrão de um ciclo do loop, em ms (o da animação mais longa do `L()`; as outras
/// partes do mesmo loop guardam a proporção).
pub(crate) fn loop_period_ms(m: LoopMotion) -> f32 {
    use LoopMotion as L;
    match m {
        L::Breathe | L::Ripple | L::Rain => 2400.0,
        L::Orbit => 4000.0,
        L::Sweep | L::Shimmer | L::Roll => 3000.0,
        L::Bubbles => 2800.0,
        L::Wobblering | L::Rotsq => 8000.0,
        L::Scanlines => 400.0,
        L::Axislines => 3200.0,
        L::Colorblock => 1500.0,
        L::Stars | L::Twinkle => 1600.0,
        L::Marquee | L::Led | L::Caret | L::Squiggle | L::Zigzag => 1000.0,
        L::Shapes | L::Floatbrick => 2800.0,
        L::Confetti | L::Studs => 2600.0,
        L::Glitchbars => 1200.0,
        L::Rgbsplit => 350.0,
        L::Ticker => 6000.0,
        L::Ditherpat => 900.0,
        L::None => 0.0,
    }
}

/// Uma animação cíclica: quadros e período.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cyclic {
    pub track: Track,
    pub period_ms: f32,
}

impl Cyclic {
    pub(crate) fn eval(&self, ms: f32) -> Look {
        if self.period_ms.is_nan() || self.period_ms <= 0.0 || !ms.is_finite() {
            return self.track.eval(0.0);
        }
        self.track.eval((ms / self.period_ms).rem_euclid(1.0))
    }
}

/// Foco, seleção, loop e pílula da versão do tema, já na intensidade escolhida. Cada parte é
/// `None` quando não anima (intensidade 0, "Reduzir movimento" ou loop desligado): nesse caso
/// o desenho não muda com o tempo e quem integra não pede quadros por ela.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ambient {
    pub focus: Option<Cyclic>,
    pub select: Option<Track>,
    pub select_ms: f32,
    /// Onda da seleção (`burst`), com a duração.
    pub burst_ms: Option<f32>,
    /// Loop com o menu aberto e o fator do período (1: o de `anim.py`; 2: duas vezes mais
    /// lento).
    pub ambient: Option<(LoopMotion, f32)>,
    pub pill: Option<Track>,
    pub pill_ms: f32,
    /// Estilo das barras da pílula de gravação (vale mesmo sem animação: é forma, não tempo).
    pub bars: BarsStyle,
}

impl Ambient {
    /// Nada anima.
    pub(crate) fn still(bars: BarsStyle) -> Ambient {
        Ambient {
            focus: None,
            select: None,
            select_ms: 0.0,
            burst_ms: None,
            ambient: None,
            pill: None,
            pill_ms: 0.0,
            bars,
        }
    }

    /// Monta a partir da versão resolvida. `scale` (o tempo) multiplica as durações da seleção
    /// e da entrada da pílula e também o período dos momentos cíclicos (foco e loop): com o
    /// KDE em 0,5 ou a velocidade 2×, tudo anda no mesmo ritmo. `scale` 0 desliga tudo.
    /// `amplitude` leva os quadros do foco, da seleção e da pílula ao neutro
    /// ([`Track::amplified`]). `ambient_on`: o loop com o menu aberto.
    pub(crate) fn new(m: &ResolvedMotion, scale: f32, amplitude: f32, ambient_on: bool) -> Ambient {
        if scale.is_nan() || scale <= 0.0 || !scale.is_finite() {
            return Ambient::still(m.bars);
        }
        let focus = {
            let (frames, ease, period) = focus_spec(m.focus);
            Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .map(|track| Cyclic {
                    track: track.amplified(amplitude),
                    period_ms: m.focus_period_ms.map_or(period, |p| p as f32) * scale,
                })
        };
        let select = {
            let (frames, ease) = select_spec(m.select);
            Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .map(|t| t.amplified(amplitude))
        };
        let pill = {
            let (frames, ease) = pill_spec(m.pill);
            Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .map(|t| t.amplified(amplitude))
        };
        let ambient = (ambient_on && m.ambient != LoopMotion::None).then(|| {
            let base = loop_period_ms(m.ambient);
            let k = match m.loop_period_ms {
                Some(p) if base > 0.0 && p > 0 => p as f32 / base,
                _ => 1.0,
            };
            (m.ambient, k * scale)
        });
        Ambient {
            focus,
            select,
            select_ms: m.select_ms.map_or(SELECT_MS, |v| v as f32) * scale,
            burst_ms: m.burst.then_some(BURST_MS * scale),
            ambient,
            pill,
            pill_ms: m.pill_ms.map_or(PILL_MS, |v| v as f32) * scale,
            bars: m.bars,
        }
    }

    /// Tempo total da seleção (com a onda, se houver).
    pub(crate) fn select_total(&self) -> f32 {
        let select = if self.select.is_some() {
            self.select_ms
        } else {
            0.0
        };
        select.max(self.burst_ms.unwrap_or(0.0))
    }

    /// Como o item escolhido está `ms` depois da escolha (`None`: a seleção já acabou).
    pub(crate) fn select_look(&self, ms: f32) -> Option<Look> {
        let track = self.select.as_ref()?;
        (ms.is_finite() && ms >= 0.0 && ms < self.select_ms)
            .then(|| track.eval(ms / self.select_ms))
    }

    /// Onda `ms` depois da escolha: (escala, opacidade) do círculo; `None` fora dela.
    pub(crate) fn burst(&self, ms: f32) -> Option<(f32, f32)> {
        let total = self.burst_ms?;
        if !ms.is_finite() || ms < 0.0 || ms >= total || total <= 0.0 {
            return None;
        }
        let t = Ease::Bezier(0.0, 0.0, 0.58, 1.0).apply(ms / total);
        Some((mix(0.5, 2.2, t), 1.0 - t))
    }

    /// Como a pílula está `ms` depois de aparecer (`None`: já entrou).
    pub(crate) fn pill_look(&self, ms: f32) -> Option<Look> {
        let track = self.pill.as_ref()?;
        if !ms.is_finite() || ms >= self.pill_ms {
            return None;
        }
        Some(track.eval(ms.max(0.0) / self.pill_ms))
    }
}

// --------------------------------------------------------------------------------- efeitos
//
// Pós-processo em RGBA pré-multiplicado (o formato do tiny-skia), só enquanto o movimento
// pede: com o menu parado nenhum destes roda.

/// Retângulo de pixels `[x0, x1) × [y0, y1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Region {
    pub(crate) fn full(w: u32, h: u32) -> Region {
        Region {
            x0: 0,
            y0: 0,
            x1: w as usize,
            y1: h as usize,
        }
    }

    /// Caixa de meia largura `hw` e meia altura `hh` em volta de `c`, cortada no quadro.
    /// `None` se ficar vazia.
    pub(crate) fn around(w: u32, h: u32, c: (f32, f32), hw: f32, hh: f32) -> Option<Region> {
        if !(c.0.is_finite() && c.1.is_finite() && hw.is_finite() && hh.is_finite()) {
            return None;
        }
        let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as usize;
        let r = Region {
            x0: clamp((c.0 - hw).floor(), w),
            y0: clamp((c.1 - hh).floor(), h),
            x1: clamp((c.0 + hw).ceil(), w),
            y1: clamp((c.1 + hh).ceil(), h),
        };
        (r.x0 < r.x1 && r.y0 < r.y1).then_some(r)
    }
}

/// `brightness(b)`: multiplica a cor, sem passar da opacidade (pré-multiplicado).
#[cfg(test)]
pub(crate) fn brighten(data: &mut [u8], width: usize, r: Region, b: f32) {
    color_matrix(data, width, r, 0.0, b);
}

/// `hue-rotate(deg)` com a matriz da especificação de filtros.
#[cfg(test)]
pub(crate) fn hue_rotate(data: &mut [u8], width: usize, r: Region, deg: f32) {
    color_matrix(data, width, r, deg, 1.0);
}

/// `hue-rotate(deg) brightness(b)` numa passada só (as duas são lineares: valem no
/// pré-multiplicado). A cor não passa da opacidade.
pub(crate) fn color_matrix(data: &mut [u8], width: usize, r: Region, deg: f32, b: f32) {
    let deg = if deg.is_finite() { deg } else { 0.0 };
    let b = if b.is_finite() { b.max(0.0) } else { 1.0 };
    if deg.abs() < 0.05 && (b - 1.0).abs() < 1e-3 {
        return;
    }
    let (sin, cos) = deg.to_radians().sin_cos();
    let m = [
        [
            0.213 + cos * 0.787 - sin * 0.213,
            0.715 - cos * 0.715 - sin * 0.715,
            0.072 - cos * 0.072 + sin * 0.928,
        ],
        [
            0.213 - cos * 0.213 + sin * 0.143,
            0.715 + cos * 0.285 + sin * 0.140,
            0.072 - cos * 0.072 - sin * 0.283,
        ],
        [
            0.213 - cos * 0.213 - sin * 0.787,
            0.715 - cos * 0.715 + sin * 0.715,
            0.072 + cos * 0.928 + sin * 0.072,
        ],
    ]
    .map(|row| row.map(|v| v * b));
    for y in r.y0..r.y1 {
        let row = &mut data[(y * width + r.x0) * 4..(y * width + r.x1) * 4];
        for px in row.as_chunks_mut::<4>().0.iter_mut() {
            if px[3] == 0 {
                continue;
            }
            let a = f32::from(px[3]);
            let c = [f32::from(px[0]), f32::from(px[1]), f32::from(px[2])];
            for (k, out) in px[..3].iter_mut().enumerate() {
                let v = m[k][0] * c[0] + m[k][1] * c[1] + m[k][2] * c[2];
                *out = v.clamp(0.0, a) as u8;
            }
        }
    }
}

/// Desfoque aproximado: uma caixa de raio `radius` na horizontal e outra na vertical (o
/// `blur(σ)` do CSS é gaussiano; a caixa de largura 2·√3·σ tem o mesmo espalhamento). Custa o
/// mesmo para qualquer raio (somas deslizantes) e as duas passadas andam linha a linha. Fora
/// da região conta como transparente.
pub(crate) fn box_blur(data: &mut [u8], width: usize, r: Region, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
    let window = (2 * radius + 1) as u64;
    // Divisão por multiplicação: `(soma · inv) >> 32` ≈ `soma / janela`.
    let inv = (1u64 << 32) / window;
    let div = |sum: u32| ((u64::from(sum) * inv) >> 32) as u8;
    // Horizontal, linha por linha, numa cópia da linha.
    let mut line = vec![0u8; w * 4];
    for y in r.y0..r.y1 {
        let row = &mut data[(y * width + r.x0) * 4..(y * width + r.x1) * 4];
        line.copy_from_slice(row);
        let mut sum = [0u32; 4];
        for k in 0..radius.min(w) {
            for c in 0..4 {
                sum[c] += u32::from(line[k * 4 + c]);
            }
        }
        for k in 0..w {
            if k + radius < w {
                for c in 0..4 {
                    sum[c] += u32::from(line[(k + radius) * 4 + c]);
                }
            }
            if k > radius {
                for c in 0..4 {
                    sum[c] -= u32::from(line[(k - radius - 1) * 4 + c]);
                }
            }
            for c in 0..4 {
                row[k * 4 + c] = div(sum[c]);
            }
        }
    }
    // Vertical: somas por coluna, deslizando de linha em linha sobre uma cópia da região.
    let stride = w * 4;
    let mut src = vec![0u8; stride * h];
    for (k, y) in (r.y0..r.y1).enumerate() {
        src[k * stride..(k + 1) * stride]
            .copy_from_slice(&data[(y * width + r.x0) * 4..(y * width + r.x1) * 4]);
    }
    let mut sums = vec![0u32; stride];
    for k in 0..radius.min(h) {
        for (s, v) in sums.iter_mut().zip(&src[k * stride..(k + 1) * stride]) {
            *s += u32::from(*v);
        }
    }
    for k in 0..h {
        if k + radius < h {
            let add = &src[(k + radius) * stride..(k + radius + 1) * stride];
            for (s, v) in sums.iter_mut().zip(add) {
                *s += u32::from(*v);
            }
        }
        if k > radius {
            let sub = &src[(k - radius - 1) * stride..(k - radius) * stride];
            for (s, v) in sums.iter_mut().zip(sub) {
                *s -= u32::from(*v);
            }
        }
        let y = r.y0 + k;
        let out = &mut data[(y * width + r.x0) * 4..(y * width + r.x1) * 4];
        for (o, s) in out.iter_mut().zip(&sums) {
            *o = div(*s);
        }
    }
}

/// Desfoque para raios grandes: reduz a região à metade (média de 2×2), desfoca com metade do
/// raio e amplia de volta. Sob um desfoque desse tamanho a perda de resolução não aparece e o
/// custo cai a cerca de um quarto. Raio pequeno: [`box_blur`] direto.
pub(crate) fn blur(data: &mut [u8], width: usize, r: Region, radius: usize) {
    const HALF_FROM: usize = 6;
    if radius < HALF_FROM {
        box_blur(data, width, r, radius);
        return;
    }
    let (w, h) = ((r.x1 - r.x0).div_ceil(2), (r.y1 - r.y0).div_ceil(2));
    let mut small = vec![0u8; w * h * 4];
    for sy in 0..h {
        for sx in 0..w {
            let mut acc = [0u32; 4];
            let mut n = 0;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (x, y) = (r.x0 + 2 * sx + dx, r.y0 + 2 * sy + dy);
                if x < r.x1 && y < r.y1 {
                    let i = (y * width + x) * 4;
                    for c in 0..4 {
                        acc[c] += u32::from(data[i + c]);
                    }
                    n += 1;
                }
            }
            let o = (sy * w + sx) * 4;
            for c in 0..4 {
                small[o + c] = (acc[c] / n.max(1)) as u8;
            }
        }
    }
    box_blur(&mut small, w, Region::full(w as u32, h as u32), radius / 2);
    for y in r.y0..r.y1 {
        let sy = (y - r.y0) / 2;
        for x in r.x0..r.x1 {
            let o = (sy * w + (x - r.x0) / 2) * 4;
            let i = (y * width + x) * 4;
            data[i..i + 4].copy_from_slice(&small[o..o + 4]);
        }
    }
}

/// Apaga o que fica fora do recorte. `Circle` já em px, em volta de `center`; `Inset` em %
/// do quadro.
pub(crate) fn clip(data: &mut [u8], width: usize, height: usize, clip: Clip, center: (f32, f32)) {
    for y in 0..height {
        let (keep0, keep1) = match clip {
            Clip::Circle(radius) => {
                let dy = y as f32 + 0.5 - center.1;
                let half = (radius * radius - dy * dy).max(0.0).sqrt();
                if half <= 0.0 {
                    (0, 0)
                } else {
                    let x0 = (center.0 - half).round().clamp(0.0, width as f32) as usize;
                    let x1 = (center.0 + half).round().clamp(0.0, width as f32) as usize;
                    (x0, x1)
                }
            }
            Clip::Inset([top, right, bottom, left]) => {
                let (w, h) = (width as f32, height as f32);
                let row = y as f32 + 0.5;
                if row < top / 100.0 * h || row > h - bottom / 100.0 * h {
                    (0, 0)
                } else {
                    let x0 = (left / 100.0 * w).round().clamp(0.0, w) as usize;
                    let x1 = (w - right / 100.0 * w).round().clamp(0.0, w) as usize;
                    (x0, x1.max(x0))
                }
            }
        };
        let row = &mut data[y * width * 4..(y + 1) * width * 4];
        if keep0 >= keep1 {
            row.fill(0);
            continue;
        }
        row[..keep0 * 4].fill(0);
        row[keep1 * 4..].fill(0);
    }
}

/// `invert(k)`: cada cor vai na direção do seu oposto (pré-multiplicado: `a − c`).
pub(crate) fn invert(data: &mut [u8], width: usize, r: Region, k: f32) {
    if k.is_nan() || k < 1e-3 {
        return;
    }
    let k = k.min(1.0);
    for y in r.y0..r.y1 {
        let row = &mut data[(y * width + r.x0) * 4..(y * width + r.x1) * 4];
        for px in row.as_chunks_mut::<4>().0.iter_mut() {
            let a = f32::from(px[3]);
            if a == 0.0 {
                continue;
            }
            for c in &mut px[..3] {
                let v = f32::from(*c);
                *c = (v + (a - 2.0 * v) * k).clamp(0.0, a) as u8;
            }
        }
    }
}

/// Brilho em volta (`drop-shadow(0 0 r cor)`): a silhueta de `src` na região, tingida de
/// `rgb`, desfocada com `radius` e posta sobre `dst` (o item vem por cima depois).
pub(crate) fn glow(
    dst: &mut [u8],
    src: &[u8],
    width: usize,
    r: Region,
    rgb: [u8; 3],
    radius: usize,
) {
    if radius == 0 {
        return;
    }
    let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
    let mut halo = vec![0u8; w * h * 4];
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let a = src[(y * width + x) * 4 + 3];
            if a > 0 {
                let o = ((y - r.y0) * w + (x - r.x0)) * 4;
                halo[o..o + 4].copy_from_slice(&tinted(rgb, a));
            }
        }
    }
    blur(&mut halo, w, Region::full(w as u32, h as u32), radius);
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let o = ((y - r.y0) * w + (x - r.x0)) * 4;
            let s = [halo[o], halo[o + 1], halo[o + 2], halo[o + 3]];
            if s[3] > 0 {
                let i = (y * width + x) * 4;
                over(&mut dst[i..i + 4], s);
            }
        }
    }
}

/// `src` sobre `dst` (pré-multiplicado).
pub(crate) fn over(dst: &mut [u8], src: [u8; 4]) {
    let inv = 255 - u32::from(src[3]);
    for c in 0..4 {
        dst[c] = (u32::from(src[c]) + (u32::from(dst[c]) * inv + 127) / 255).min(255) as u8;
    }
}

/// [`over`] numa faixa: `src` sobre `dst` (do mesmo tamanho), com a opacidade `a` (0 a 255)
/// aplicada a `src` como `(c × a + 127) / 255`. Pixel a pixel o mesmo resultado, sem desvio
/// por pixel, para o compilador vetorizar: alfa 0 deixa o destino e 255 copia, como num
/// atalho.
pub(crate) fn over_span(dst: &mut [u8], src: &[u8], a: u32) {
    let pixels = dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0);
    if a >= 255 {
        for (d, s) in pixels {
            let inv = 255 - u32::from(s[3]);
            for k in 0..4 {
                d[k] = (u32::from(s[k]) + (u32::from(d[k]) * inv + 127) / 255).min(255) as u8;
            }
        }
        return;
    }
    for (d, s) in pixels {
        let s = s.map(|c| (u32::from(c) * a + 127) / 255);
        let inv = 255 - s[3];
        for k in 0..4 {
            d[k] = (s[k] + (u32::from(d[k]) * inv + 127) / 255).min(255) as u8;
        }
    }
}

/// Cópia de `rgb` com a opacidade `a`, pré-multiplicada.
fn tinted(rgb: [u8; 3], a: u8) -> [u8; 4] {
    let k = u32::from(a);
    [
        ((u32::from(rgb[0]) * k + 127) / 255) as u8,
        ((u32::from(rgb[1]) * k + 127) / 255) as u8,
        ((u32::from(rgb[2]) * k + 127) / 255) as u8,
        a,
    ]
}

/// Compõe a camada `src` sobre `dst` na região. Com `split`, antes vão as cópias tingidas da
/// separação RGB: a ciano deslocada `split` px para a esquerda e a rosa para a direita, por
/// baixo do item (as duas `drop-shadow` de `anim.py`).
pub(crate) fn composite(dst: &mut [u8], src: &[u8], width: usize, r: Region, split: i32) {
    let alpha_at = |x: i64, y: usize| -> u8 {
        if x < r.x0 as i64 || x >= r.x1 as i64 {
            0
        } else {
            src[(y * width + x as usize) * 4 + 3]
        }
    };
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let i = (y * width + x) * 4;
            let px = &mut dst[i..i + 4];
            if split != 0 {
                let left = alpha_at(x as i64 + i64::from(split), y);
                if left > 0 {
                    over(px, tinted(SPLIT_LEFT, left));
                }
                let right = alpha_at(x as i64 - i64::from(split), y);
                if right > 0 {
                    over(px, tinted(SPLIT_RIGHT, right));
                }
            }
            let s = [src[i], src[i + 1], src[i + 2], src[i + 3]];
            if s[3] > 0 {
                over(px, s);
            }
        }
    }
}

/// Zera a região (a camada volta limpa para o próximo item).
pub(crate) fn clear(data: &mut [u8], width: usize, r: Region) {
    for y in r.y0..r.y1 {
        data[(y * width + r.x0) * 4..(y * width + r.x1) * 4].fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todas_as_aberturas_e_fechamentos_de_anim_py_sao_lidos() {
        for open in OpenMotion::ALL {
            for close in CloseMotion::ALL {
                assert!(
                    phases(&open_spec(open), &close_spec(close)).is_some(),
                    "{open:?} + {close:?}"
                );
            }
        }
    }

    #[test]
    fn curvas_do_css() {
        let ease_out = Ease::parse("ease-out").expect("curva");
        assert_eq!(ease_out.apply(0.0), 0.0);
        assert_eq!(ease_out.apply(1.0), 1.0);
        assert!(ease_out.apply(0.5) > 0.5);
        let ease_in = Ease::parse("ease-in").expect("curva");
        assert!(ease_in.apply(0.5) < 0.5);
        // `cubic-bezier(.2,.9,.3,1.15)` passa de 1 antes do fim.
        let over = Ease::parse("cubic-bezier(.2,.9,.3,1.15)").expect("curva");
        assert!((0..100).any(|k| over.apply(k as f32 / 100.0) > 1.0));
        assert!(Ease::parse("cubic-bezier(2,0,0,1)").is_none());
        assert!(Ease::parse("steps(0,end)").is_none());
        assert!(Ease::parse("bounce").is_none());
    }

    #[test]
    fn steps_da_valores_discretos() {
        let steps = Ease::parse("steps(4,end)").expect("curva");
        for k in 0..=200 {
            let v = steps.apply(k as f32 / 200.0);
            assert!(
                [0.0, 0.25, 0.5, 0.75, 1.0].contains(&v),
                "steps(4): {v} em {k}"
            );
        }
        // `rain`: 6 degraus entre -150 px e o lugar; nunca um valor intermediário.
        let (open, _) = phases(
            &open_spec(OpenMotion::Rain),
            &close_spec(CloseMotion::Rainout),
        )
        .expect("rain");
        let inner = open.inner.expect("trilha do item");
        let mut seen: Vec<f32> = (0..=300)
            .map(|k| inner.eval(k as f32 / 300.0).xf.ty)
            .collect();
        seen.sort_by(f32::total_cmp);
        seen.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        assert_eq!(seen.len(), 7, "{seen:?}");
        for v in seen {
            let step = (v + 150.0) / 25.0;
            assert!((step - step.round()).abs() < 1e-3, "{v}");
        }
        // `glitch` (`steps(1,end)`): fica no valor do quadro até o próximo.
        let (open, _) = phases(
            &open_spec(OpenMotion::Glitch),
            &close_spec(CloseMotion::Glitchout),
        )
        .expect("glitch");
        let inner = open.inner.expect("trilha do item");
        assert_eq!(inner.eval(0.1).xf.tx, 14.0);
        assert_eq!(inner.eval(0.3).xf.tx, -10.0);
        assert_eq!(inner.eval(0.6).opacity, 0.2);
    }

    #[test]
    fn quadros_lidos_como_no_css() {
        let s = State::parse(
            "opacity:0;transform:translate(calc(var(--dx) * -1.3),calc(var(--dy) * -1.3))",
        )
        .expect("quadro");
        let xf = s.xf.expect("transform");
        assert_eq!((xf.kx, xf.ky, xf.tx), (-1.3, -1.3, 0.0));
        let s = State::parse("transform:translateY(-120px) rotate(-200deg)").expect("quadro");
        let xf = s.xf.expect("transform");
        assert_eq!((xf.ty, xf.rot), (-120.0, -200.0));
        let s =
            State::parse("clip-path:inset(0 0 100% 0);filter:hue-rotate(90deg) brightness(1.8)")
                .expect("quadro");
        assert_eq!(s.clip, Some(Clip::Inset([0.0, 0.0, 100.0, 0.0])));
        let f = s.filter.expect("filtro");
        assert_eq!((f.hue, f.brightness), (90.0, 1.8));
        let s = State::parse("clip-path:circle(260px at 170px 158px)").expect("quadro");
        assert_eq!(s.clip, Some(Clip::Circle(260.0)));
        assert!(State::parse("color:red").is_none());
        assert!(State::parse("transform:skew(3deg)").is_none());
    }

    #[test]
    fn fechamento_parte_do_fim_da_abertura_com_o_init() {
        let (open, close) = phases(
            &open_spec(OpenMotion::Crt),
            &close_spec(CloseMotion::Crtoff),
        )
        .expect("crt");
        let menu_open = open.menu.expect("menu");
        let menu_close = close.menu.expect("menu");
        assert_eq!(menu_open.eval(1.0), Look::STILL);
        assert_eq!(menu_close.eval(0.0), Look::STILL);
        let end = menu_close.eval(1.0);
        assert_eq!(end.opacity, 0.0);
        // Alvo só da abertura sai esmaecendo; alvo só do fechamento entra esmaecendo.
        let (open, close) = phases(
            &open_spec(OpenMotion::Pop),
            &close_spec(CloseMotion::Blurout),
        )
        .expect("par");
        assert_eq!(close.inner.expect("item").eval(1.0).opacity, 0.0);
        assert_eq!(open.menu.expect("menu").eval(0.0).opacity, 0.0);
    }

    #[test]
    fn atraso_por_distancia_e_duracao_total() {
        let (open, close) = phases(
            &open_spec(OpenMotion::Ripple),
            &close_spec(CloseMotion::Fadeout),
        )
        .expect("par");
        let tl = Timeline {
            open,
            close,
            open_ms: 300.0,
            stagger_ms: 70.0,
            close_ms: 200.0,
            close_stagger_ms: Some(15.0),
            dist: true,
        };
        assert_eq!(tl.delay(false, 0, 8), 0.0);
        assert_eq!(tl.delay(false, 7, 8), 70.0);
        assert_eq!(tl.delay(false, 4, 8), 280.0);
        assert_eq!(tl.open_total(8), 580.0);
        // Um `close_stagger_ms` explícito troca só o passo; a distância continua valendo.
        assert_eq!(tl.delay(true, 4, 8), 60.0);
        assert_eq!(tl.close_total(8), 200.0 + 4.0 * 15.0);
        // Sem ele, como em `anim.py`: o mesmo atraso da abertura.
        let canvas = Timeline {
            close_stagger_ms: None,
            ..tl.clone()
        };
        for i in 0..8 {
            assert_eq!(canvas.delay(true, i, 8), canvas.delay(false, i, 8));
        }
        assert_eq!(canvas.close_total(8), 200.0 + 280.0);
        assert!(tl.looks(Moment::Open(580.0), 8).still);
        assert!(!tl.looks(Moment::Open(100.0), 8).still);
    }

    #[test]
    fn separacao_rgb_desenha_copias_tingidas_dos_lados() {
        // Um pixel branco opaco no meio de uma linha de 9.
        let width = 9;
        let mut src = vec![0u8; width * 4];
        src[4 * 4..4 * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
        let mut dst = vec![0u8; width * 4];
        let r = Region {
            x0: 0,
            y0: 0,
            x1: width,
            y1: 1,
        };
        composite(&mut dst, &src, width, r, 2);
        let px = |x: usize| [dst[x * 4], dst[x * 4 + 1], dst[x * 4 + 2], dst[x * 4 + 3]];
        assert_eq!(px(4), [255, 255, 255, 255]);
        // Ciano 2 px à esquerda, rosa 2 px à direita, nada no resto.
        assert_eq!(px(2), [SPLIT_LEFT[0], SPLIT_LEFT[1], SPLIT_LEFT[2], 255]);
        assert_eq!(px(6), [SPLIT_RIGHT[0], SPLIT_RIGHT[1], SPLIT_RIGHT[2], 255]);
        for x in [0, 1, 3, 5, 7, 8] {
            assert_eq!(px(x)[3], 0, "x = {x}");
        }
    }

    #[test]
    fn brilho_matiz_desfoque_e_recorte() {
        let width = 4;
        let r = Region::full(4, 4);
        // Brilho: dobra a cor sem passar da opacidade.
        let mut d = [100u8, 40, 10, 128].repeat(16);
        brighten(&mut d, width, r, 2.0);
        assert_eq!(&d[..4], &[128, 80, 20, 128]);
        // Matiz de 0°: nada muda; de 180°, o vermelho perde para o verde e o azul.
        let mut d = [200u8, 0, 0, 255].repeat(16);
        hue_rotate(&mut d, width, r, 0.0);
        assert_eq!(&d[..4], &[200, 0, 0, 255]);
        hue_rotate(&mut d, width, r, 180.0);
        assert!(d[0] < d[1] && d[0] < d[2]);
        // Desfoque: um ponto se espalha e a soma quase se mantém.
        let mut d = vec![0u8; 16 * 4];
        d[(5 * 4)..(5 * 4) + 4].copy_from_slice(&[255, 255, 255, 255]);
        box_blur(&mut d, width, r, 1);
        assert!(d[5 * 4 + 3] < 255 && d[4 * 4 + 3] > 0 && d[6 * 4 + 3] > 0);
        // Raio grande (meia resolução): um bloco opaco espalha para fora, conserva o meio
        // opaco e a soma fica perto da original.
        let (bw, bh) = (40usize, 40usize);
        let mut d = vec![0u8; bw * bh * 4];
        for y in 10..30 {
            for x in 10..30 {
                d[(y * bw + x) * 4..(y * bw + x) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let before: u64 = d.iter().skip(3).step_by(4).map(|a| u64::from(*a)).sum();
        blur(&mut d, bw, Region::full(bw as u32, bh as u32), 6);
        let after: u64 = d.iter().skip(3).step_by(4).map(|a| u64::from(*a)).sum();
        assert!(d[(20 * bw + 20) * 4 + 3] > 240);
        assert!(d[(20 * bw + 7) * 4 + 3] > 0 && d[(20 * bw + 7) * 4 + 3] < 128);
        assert!(after.abs_diff(before) * 20 < before, "{before} → {after}");
        // Recorte: inset de 50% embaixo apaga as duas últimas linhas.
        let mut d = [9u8, 9, 9, 9].repeat(16);
        clip(
            &mut d,
            width,
            4,
            Clip::Inset([0.0, 0.0, 50.0, 0.0]),
            (2.0, 2.0),
        );
        assert!(d[..32].iter().all(|v| *v == 9) && d[32..].iter().all(|v| *v == 0));
        let mut d = [9u8, 9, 9, 9].repeat(16);
        clip(&mut d, width, 4, Clip::Circle(0.0), (2.0, 2.0));
        assert!(d.iter().all(|v| *v == 0));
    }

    #[test]
    fn foco_selecao_e_pilula_de_anim_py_sao_lidos_e_o_foco_e_ciclico() {
        for m in FocusMotion::ALL {
            let (frames, ease, period) = focus_spec(m);
            let track = Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .unwrap_or_else(|| panic!("{m:?}"));
            assert!(period > 0.0);
            // O ciclo fecha: o fim é igual ao começo. Exceto `rgbjit`: o `fRgb` do canvas não
            // tem 100% e volta ao neutro antes de recomeçar, um salto que também está lá.
            if m != FocusMotion::Rgbjit {
                assert_eq!(track.eval(0.0), track.eval(1.0), "{m:?}");
            }
        }
        for m in SelectMotion::ALL {
            let (frames, ease) = select_spec(m);
            let track = Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .unwrap_or_else(|| panic!("{m:?}"));
            // A seleção termina no item parado.
            let end = track.eval(1.0);
            assert_eq!(end.opacity, 1.0, "{m:?}");
            assert!(end.filter.is_none(), "{m:?}");
        }
        for m in PillMotion::ALL {
            let (frames, ease) = pill_spec(m);
            let track = Ease::parse(ease)
                .and_then(|e| Track::parse(frames, e))
                .unwrap_or_else(|| panic!("{m:?}"));
            assert_eq!(track.eval(1.0).xf, Xf::IDENTITY, "{m:?}");
        }
        for m in LoopMotion::ALL {
            assert_eq!(loop_period_ms(m) > 0.0, m != LoopMotion::None, "{m:?}");
        }
    }

    #[test]
    fn amplitude_leva_o_quadro_ao_neutro_sem_mexer_em_opacidade_e_desfoque() {
        let track = Track::parse(
            &[(
                0.0,
                "opacity:.3;transform:translate(10px,-4px) rotate(20deg) scale(.6,1.4);filter:blur(4px)",
            )],
            Ease::Linear,
        )
        .expect("quadro");
        let half = track.amplified(0.5).eval(0.0);
        assert_eq!(half.opacity, 0.3);
        assert_eq!(half.filter.blur, 4.0);
        let xf = half.xf;
        assert!(
            (xf.tx - 5.0).abs() < 1e-4 && (xf.ty + 2.0).abs() < 1e-4,
            "{xf:?}"
        );
        assert!((xf.rot - 10.0).abs() < 1e-4, "{xf:?}");
        assert!(
            (xf.sx - 0.8).abs() < 1e-4 && (xf.sy - 1.2).abs() < 1e-4,
            "{xf:?}"
        );
        // Amplitude 1 não muda nada; 0 deixa só o neutro.
        assert_eq!(track.amplified(1.0), track);
        assert_eq!(track.amplified(0.0).eval(0.0).xf, Xf::IDENTITY);
        // Exagerado não vira a escala do avesso: `scale(.2)` a 1,45 para em 0.
        let tiny = Track::parse(&[(0.0, "transform:scale(.2)")], Ease::Linear).expect("quadro");
        let big = tiny.amplified(1.45).eval(0.0).xf;
        assert_eq!((big.sx, big.sy), (0.0, 0.0));
    }

    #[test]
    fn invert_e_brilho_em_volta() {
        let mut px = vec![200, 100, 0, 200];
        invert(&mut px, 1, Region::full(1, 1), 1.0);
        assert_eq!(px, vec![0, 100, 200, 200]);
        // Um ponto opaco no meio: o brilho em volta pinta os vizinhos na cor dada.
        let mut src = vec![0u8; 9 * 9 * 4];
        src[(4 * 9 + 4) * 4..(4 * 9 + 4) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
        let mut dst = vec![0u8; 9 * 9 * 4];
        glow(&mut dst, &src, 9, Region::full(9, 9), [0, 0, 255], 2);
        let at = |x: usize, y: usize| &dst[(y * 9 + x) * 4..(y * 9 + x) * 4 + 4];
        assert!(at(5, 4)[2] > 0 && at(5, 4)[0] == 0);
        assert_eq!(at(0, 0)[3], 0);
    }
}
