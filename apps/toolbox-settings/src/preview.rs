//! Desenho dos temas na janela: a prévia grande animada da página Temas e as miniaturas da
//! galeria. Tudo sai do `toolbox-radial`, o mesmo desenho do menu de verdade.
//!
//! Desempenho: a prévia só desenha um quadro novo quando a página pede (`animate`: janela em
//! foco, página Temas à vista) e algo ainda muda no tempo (abertura, seleção, fechamento, foco
//! ou loop do tema, barras da pílula). A abertura para sozinha depois da entrada da pílula e de
//! uma volta das barras (cerca de 2 s). Ao vivo ([`Preview::set_live`]), a prévia então fecha
//! e abre de novo, sem parar, enquanto a página estiver à vista; sem movimento (intensidade
//! "Sem" ou o "Reduzir movimento" do KDE em 0) ela fica parada. Fora da tela, ou parada, não
//! pede repintura nenhuma: a última imagem fica na textura.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use tiny_skia::{Pixmap, PixmapPaint, Transform};
use toolbox_core::theme::{BackdropMode, VariantLetter};
use toolbox_core::{MenuItem, Theme};
use toolbox_radial::{MenuFrame, RadialIcon, RadialLayout, Skin};

/// Item com o foco na prévia (o segundo, como no protótipo).
const FOCUSED: usize = 1;
/// Espaço entre o menu e a pílula, em px lógicos.
const PILL_GAP: f32 = 14.0;
/// A pílula entra um pouco depois de a abertura terminar.
const PILL_DELAY_MS: f32 = 300.0;
/// Uma volta das barras de espera da pílula (a fase das barras anda 1 a cada 1600 ms).
const PILL_BARS_MS: f32 = 1600.0;
/// Pausa com o menu fechado antes de abrir de novo, depois da seleção ou do fechamento.
const REOPEN_PAUSE_MS: f32 = 700.0;
/// Itens de amostra quando o menu do usuário está vazio.
const SAMPLE: [(&str, &str); 8] = [
    ("Ditado", "ditado"),
    ("Editar", "gaveta"),
    ("Histórico", "historico"),
    ("Texto com IA", "ia"),
    ("Capturar região", "regiao"),
    ("Texto da tela", "ocr"),
    ("Conta-gotas", "contagotas"),
    ("Apps", "apps"),
];

/// Escala do tempo da prévia: a do tema com o "Reduzir movimento" do KDE (`kde`) aplicado
/// se a configuração o respeita, como o daemon faz com o menu. O KDE em 0 para tudo.
fn time_scale(config: &toolbox_core::Config, theme: &Theme, kde: Option<f32>) -> f32 {
    let factor = if config.respect_reduced_motion {
        kde.filter(|f| f.is_finite() && *f >= 0.0).unwrap_or(1.0)
    } else {
        1.0
    };
    config.time_scale(theme) * factor
}

/// Ponto único de adaptação para as APIs de movimento e fundo das Tasks 3 e 4.
/// Usa o movimento efetivo do tema em edição, como no overlay.
fn apply_motion_and_backdrop(
    skin: &mut Skin,
    config: &toolbox_core::Config,
    theme: &Theme,
    kde: Option<f32>,
) {
    let motion = config.motion_settings(theme);
    skin.set_motion(time_scale(config, theme, kde), motion.amplitude);
    skin.set_motion_loop(motion.loop_on);
    let mode = config.backdrop_mode(theme);
    skin.set_backdrop(mode, theme.backdrop.letter(mode));
}

/// O que a prévia está mostrando.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    /// Abrindo e, depois, aberto com o foco no segundo item.
    Open,
    /// O item em foco foi escolhido: seleção e fechamento.
    Select,
    /// Fechando sem escolha.
    Close,
}

/// Rótulos e nomes de ícone do menu mostrado nas prévias: o nível principal do menu do
/// usuário (no máximo 8 itens) ou a amostra do protótipo.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    labels: Vec<String>,
    /// Nome do ícone (para o tema do sistema) e o glyph próprio que o item mostra, o mesmo do
    /// overlay ([`toolbox_linux::icons::item_glyph`]); aplicativos não têm glyph.
    icons: Vec<(Option<String>, Option<&'static str>)>,
}

impl Sample {
    pub fn from_menu(items: &[MenuItem]) -> Self {
        let items: Vec<_> = items.iter().take(8).collect();
        if items.is_empty() {
            return Self {
                labels: SAMPLE.iter().map(|(l, _)| (*l).to_owned()).collect(),
                icons: SAMPLE
                    .iter()
                    .map(|(_, i)| {
                        let glyph = toolbox_radial::glyphs::find(i).map(|g| g.name);
                        (Some((*i).to_owned()), glyph)
                    })
                    .collect(),
            };
        }
        Self {
            labels: items.iter().map(|i| i.label.clone()).collect(),
            icons: items
                .iter()
                .map(|i| {
                    let glyph = toolbox_linux::icons::item_glyph(i).map(|g| g.name);
                    (i.icon.clone(), glyph)
                })
                .collect(),
        }
    }

    fn len(&self) -> usize {
        self.labels.len()
    }

    fn label_refs(&self) -> Vec<&str> {
        self.labels.iter().map(String::as_str).collect()
    }

    /// Ícones no tratamento do tema, como o overlay monta: glyph próprio (com a cor de foco do
    /// item) quando há; senão, se `system` vier, o ícone do sistema.
    fn icons(
        &self,
        theme: &Theme,
        px: u32,
        mut system: Option<&mut toolbox_linux::icons::Icons>,
    ) -> Vec<Option<Arc<RadialIcon>>> {
        self.icons
            .iter()
            .enumerate()
            .map(|(index, (name, glyph))| {
                let name = name.as_deref()?;
                let own = glyph.map(|glyph| {
                    let normal = RadialIcon::glyph(glyph, &theme.icons, px, theme.item.icon)?;
                    let color = theme
                        .item_focus
                        .icon
                        .get(index)
                        .copied()
                        .unwrap_or(theme.item.icon);
                    let focus = RadialIcon::glyph(glyph, &theme.icons, px, color)?;
                    Some(RadialIcon::with_focus(normal, focus))
                });
                own.flatten()
                    .or_else(|| system.as_deref_mut().and_then(|s| s.get(name, px)))
            })
            .collect()
    }
}

/// O menu parado, aberto, com o foco no segundo item: a miniatura de um tema na galeria.
/// `scale` em pixels físicos por px lógico do menu.
pub fn thumbnail(theme: &Theme, sample: &Sample, scale: f32) -> Option<ColorImage> {
    let skin = Skin::new(theme.clone());
    let layout = toolbox_radial::layout(sample.len(), scale);
    let side = (layout.center.0 * 2.0).ceil() as u32;
    let mut pixmap = Pixmap::new(side, side)?;
    pixmap.fill(color(theme.palette.background));
    let icons = sample.icons(theme, skin.icon_px(&layout), None);
    let refs: Vec<_> = icons.iter().map(Option::as_deref).collect();
    skin.render_menu(
        &mut pixmap.as_mut(),
        &layout,
        &sample.label_refs(),
        &refs,
        Some(FOCUSED.min(sample.len() - 1)),
        None,
        skin.open_animation_ms(sample.len()) + 1.0,
    );
    Some(ColorImage::from_rgba_premultiplied(
        [side as usize, side as usize],
        pixmap.data(),
    ))
}

/// Cor da "área de trabalho" atrás do menu na prévia e nas miniaturas de fundo: o
/// transparente do anel e das pílulas aparece sobre ela.
pub const DESK: Color32 = Color32::from_rgb(59, 70, 86);

/// Miniatura de uma versão do fundo: o menu parado do tema no modo `mode`, versão `letter`,
/// com o foco no segundo item (onde a versão segue o foco), sobre fundo transparente.
pub fn backdrop_thumbnail(
    theme: &Theme,
    sample: &Sample,
    mode: BackdropMode,
    letter: VariantLetter,
    scale: f32,
) -> Option<ColorImage> {
    let mut skin = Skin::new(theme.clone());
    skin.set_backdrop(mode, letter);
    let layout = toolbox_radial::layout(sample.len(), scale);
    let side = (layout.center.0 * 2.0).ceil() as u32;
    let mut pixmap = Pixmap::new(side, side)?;
    let icons = sample.icons(theme, skin.icon_px(&layout), None);
    let refs: Vec<_> = icons.iter().map(Option::as_deref).collect();
    skin.render_menu(
        &mut pixmap.as_mut(),
        &layout,
        &sample.label_refs(),
        &refs,
        Some(FOCUSED.min(sample.len().saturating_sub(1))),
        None,
        skin.open_animation_ms(sample.len()) + 1.0,
    );
    Some(ColorImage::from_rgba_premultiplied(
        [side as usize, side as usize],
        pixmap.data(),
    ))
}

fn color(rgba: toolbox_core::Rgba) -> tiny_skia::Color {
    let [r, g, b, a] = rgba.rgba();
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

/// Desenho preparado para um tema: o skin com a intensidade e o loop, os ícones e as
/// superfícies reaproveitadas de um quadro para o outro.
struct Stage {
    skin: Skin,
    layout: RadialLayout,
    icons: Vec<Option<Arc<RadialIcon>>>,
    /// Só o menu radial, do tamanho do layout.
    radial: Pixmap,
    /// Só a pílula de gravação.
    pill: Pixmap,
    /// O quadro inteiro (menu em cima, pílula embaixo), que vira a textura.
    menu: Pixmap,
    /// Tempo acima de zero: as barras da pílula também se mexem.
    animated: bool,
}

/// A prévia grande da página Temas.
pub struct Preview {
    stage: Option<Stage>,
    /// O que montou o `stage` (versão do rascunho, escala, intensidade e loop); outro valor
    /// pede um novo. A versão evita clonar e comparar o tema inteiro a cada quadro.
    key: Option<(u64, u32, u32, bool, u32, toolbox_core::theme::BackdropMode)>,
    sample: Sample,
    scene: Scene,
    started: Instant,
    texture: Option<TextureHandle>,
    /// Instante (ms na cena) do último quadro desenhado.
    drawn_ms: Option<f32>,
    /// O último quadro já é o final da cena: nada mais muda até outra cena ou outro tema.
    settled: bool,
    system_icons: Option<toolbox_linux::icons::Icons>,
    /// Ao vivo: depois de abrir e segurar, fecha e abre de novo, sem parar.
    live: bool,
    /// Voltas completas do loop ao vivo: as pares fecham sem escolha, as ímpares escolhendo.
    cycles: u32,
    /// `AnimationDurationFactor` do KDE, lido pela página.
    kde: Option<f32>,
}

impl Preview {
    pub fn new(sample: Sample) -> Self {
        Self {
            stage: None,
            key: None,
            sample,
            scene: Scene::Open,
            started: Instant::now(),
            texture: None,
            drawn_ms: None,
            settled: false,
            system_icons: None,
            live: false,
            cycles: 0,
            kde: None,
        }
    }

    /// Liga o loop ao vivo (abre, segura, fecha, abre de novo).
    pub fn set_live(&mut self, live: bool) {
        self.live = live;
    }

    /// O "Reduzir movimento" do KDE, aplicado se a configuração o respeita.
    pub fn set_kde_factor(&mut self, kde: Option<f32>) {
        self.kde = kde;
    }

    /// Troca o menu de amostra (o menu do usuário mudou).
    pub fn set_sample(&mut self, sample: Sample) {
        if sample != self.sample {
            self.sample = sample;
            self.key = None;
        }
    }

    /// Começa uma cena do início.
    pub fn play(&mut self, scene: Scene) {
        self.scene = scene;
        self.started = Instant::now();
        self.drawn_ms = None;
        self.settled = false;
    }

    /// Desenha a prévia no espaço `size` (px lógicos): um palco arredondado com o fundo do tema
    /// e o menu no meio. `version` muda sempre que `theme` muda (contador do rascunho).
    /// Movimento e fundo efetivos como no overlay; outro tema, velocidade, intensidade, loop ou
    /// fundo recomeça a abertura. `animate`: a janela está em foco e na página Temas; sem
    /// isso, ou com o palco fora da tela, nada de quadros novos nem de repintura.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        (theme, version): (&Theme, u64),
        config: &toolbox_core::Config,
        size: egui::Vec2,
        animate: bool,
    ) {
        let motion_scale = time_scale(config, theme, self.kde);
        let motion_loop = config.motion_loop_for(theme);
        let ppp = ui.ctx().pixels_per_point();
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let animate = animate && ui.is_rect_visible(rect);
        // O menu ocupa o palco: lado de 392 px lógicos na escala 1, mais a pílula embaixo.
        let pill_h = toolbox_radial::PILL_HEIGHT + PILL_GAP;
        let fit = ((size.y - pill_h - 24.0) / 392.0)
            .min((size.x - 16.0) / 392.0)
            .max(0.3);
        let scale = fit * ppp;
        let key = (
            version,
            scale.to_bits(),
            motion_scale.to_bits(),
            motion_loop,
            config.motion_amplitude(theme).to_bits(),
            config.backdrop_mode(theme),
        );
        if self.key.as_ref() != Some(&key) {
            self.stage = self.build(theme, scale, config);
            self.key = Some(key);
            self.cycles = 0;
            self.play(Scene::Open);
        }
        let painter = ui.painter_at(rect);
        let [r, g, b] = theme.palette.background.rgb();
        let window = crate::window_style::current();
        painter.rect(
            rect.shrink(1.0),
            12,
            Color32::from_rgb(r, g, b),
            egui::Stroke::new(2.0, window.border),
            egui::StrokeKind::Inside,
        );
        let elapsed = self.started.elapsed().as_secs_f32() * 1000.0;
        let ms = match self.drawn_ms {
            // Sem animar, ou com a cena já parada: o último quadro continua valendo.
            Some(last) if !animate || self.settled => last,
            // A abertura termina num quadro fixo, o mesmo em qualquer máquina.
            _ => match (&self.stage, self.scene) {
                (Some(stage), Scene::Open) => elapsed.min(settle_ms(stage, self.sample.len())),
                _ => elapsed,
            },
        };
        let mut still_moving = false;
        if let Some(stage) = self.stage.as_mut()
            && self.drawn_ms != Some(ms)
        {
            let (moving, reopen) = draw(stage, &self.sample, self.scene, ms);
            still_moving = moving;
            self.settled = !moving && !reopen;
            {
                let image = ColorImage::from_rgba_premultiplied(
                    [stage.menu.width() as usize, stage.menu.height() as usize],
                    stage.menu.data(),
                );
                match &mut self.texture {
                    Some(texture) => texture.set(image, TextureOptions::LINEAR),
                    None => {
                        self.texture = Some(ui.ctx().load_texture(
                            "theme-preview",
                            image,
                            TextureOptions::LINEAR,
                        ))
                    }
                }
                self.drawn_ms = Some(ms);
            }
            if reopen && animate {
                self.play(Scene::Open);
                still_moving = true;
            } else if self.live
                && animate
                && stage.animated
                && self.scene == Scene::Open
                && self.settled
            {
                // Abriu e segurou: fecha, uma volta sem escolha e outra escolhendo.
                self.cycles = self.cycles.wrapping_add(1);
                self.play(if self.cycles.is_multiple_of(2) {
                    Scene::Select
                } else {
                    Scene::Close
                });
                still_moving = true;
            }
        }
        if let Some(texture) = &self.texture {
            let image_size = texture.resolution_vec2() / ppp;
            let image_rect = egui::Rect::from_center_size(rect.center(), image_size);
            painter.image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        if animate && still_moving {
            // Um quadro por vez: a próxima chamada desenha o instante seguinte.
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }

    fn build(&mut self, theme: &Theme, scale: f32, config: &toolbox_core::Config) -> Option<Stage> {
        let mut skin = Skin::new(theme.clone());
        apply_motion_and_backdrop(&mut skin, config, theme, self.kde);
        let layout = toolbox_radial::layout(self.sample.len(), scale);
        let side = (layout.center.0 * 2.0).ceil() as u32;
        let (pw, ph) = skin.pill_recording_size();
        let pill = Pixmap::new(
            ((pw as f32) * scale).ceil() as u32,
            ((ph as f32) * scale).ceil() as u32,
        )?;
        let width = side.max(pill.width());
        let height = side + (PILL_GAP * scale).ceil() as u32 + pill.height();
        let system = self
            .system_icons
            .get_or_insert_with(toolbox_linux::icons::Icons::new);
        let icons = self
            .sample
            .icons(theme, skin.icon_px(&layout), Some(system));
        Some(Stage {
            skin,
            layout,
            icons,
            radial: Pixmap::new(side, side)?,
            pill,
            menu: Pixmap::new(width, height)?,
            animated: time_scale(config, theme, self.kde) > 0.0,
        })
    }
}

/// Instante da cena de abertura em que a prévia para: a pílula entrou e as barras deram uma
/// volta. Daí em diante nada mais é desenhado, nem o loop do tema.
fn settle_ms(stage: &Stage, n: usize) -> f32 {
    let skin = &stage.skin;
    skin.open_animation_ms(n) + PILL_DELAY_MS + skin.pill_entry_ms() + PILL_BARS_MS
}

/// Desenha o instante `ms` da cena em `stage.menu`. Devolve (algo ainda muda, a cena acabou e
/// o menu deve abrir de novo).
fn draw(stage: &mut Stage, sample: &Sample, scene: Scene, ms: f32) -> (bool, bool) {
    let n = sample.len();
    let skin = &stage.skin;
    let hovered = Some(FOCUSED.min(n - 1));
    let open_total = skin.open_animation_ms(n);
    let frame = match scene {
        // No instante 0 o desenho ainda não mostra nada; sem intensidade (abertura de 0 ms) a
        // prévia ficaria parada nesse quadro vazio.
        Scene::Open => MenuFrame {
            since_open_ms: ms.max(1.0),
            since_focus_ms: ms.max(1.0),
            closing_ms: None,
            chosen: false,
        },
        Scene::Select | Scene::Close => MenuFrame {
            since_open_ms: open_total + ms,
            since_focus_ms: open_total + ms,
            closing_ms: Some(ms),
            chosen: scene == Scene::Select,
        },
    };
    let refs: Vec<_> = stage.icons.iter().map(Option::as_deref).collect();
    let focus_icon = hovered.and_then(|h| refs.get(h).copied().flatten());
    stage.menu.fill(tiny_skia::Color::TRANSPARENT);
    stage.radial.fill(tiny_skia::Color::TRANSPARENT);
    skin.render_menu_frame(
        &mut stage.radial.as_mut(),
        &stage.layout,
        &sample.label_refs(),
        &refs,
        hovered,
        None,
        frame,
    );
    let side = stage.radial.height() as i32;
    stage.menu.draw_pixmap(
        (stage.menu.width() as i32 - side) / 2,
        0,
        stage.radial.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    let menu_moving = skin.menu_animating(n, hovered, focus_icon, &frame);
    // A pílula entra depois da abertura e fica com as barras de espera; sem intensidade,
    // aparece parada desde o começo.
    let pill_ms = match scene {
        Scene::Open => ms - open_total - PILL_DELAY_MS,
        Scene::Select | Scene::Close => skin.pill_entry_ms() + ms,
    };
    if pill_ms >= 0.0 || !stage.animated {
        let scale = stage.layout.scale;
        let phase = if stage.animated {
            pill_ms / 1600.0
        } else {
            0.0
        };
        skin.render_pill_recording(&mut stage.pill.as_mut(), scale, phase, None);
        if stage.animated {
            skin.pill_entry(&mut stage.pill.as_mut(), pill_ms, scale);
        }
        stage.menu.draw_pixmap(
            (stage.menu.width() as i32 - stage.pill.width() as i32) / 2,
            side + (PILL_GAP * scale).ceil() as i32,
            stage.pill.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    // Com intensidade, a pílula se mexe (entrada e barras de espera) até a abertura parar.
    let settled = scene == Scene::Open && ms >= settle_ms(stage, n);
    let pill_moving = stage.animated && !settled;
    let reopen = match scene {
        Scene::Open => false,
        Scene::Select | Scene::Close => {
            ms > skin.closing_ms(n, scene == Scene::Select) + REOPEN_PAUSE_MS
        }
    };
    let waiting = matches!(scene, Scene::Select | Scene::Close) && !reopen;
    let menu_moving = menu_moving && !settled;
    (menu_moving || pill_moving || waiting, reopen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_uses_theme_time_amplitude_and_loop() {
        // Velocidade 0,5, intensidade Sutil e loop ligado no global; o tema desliga o loop.
        let config = toolbox_core::Config::from_toml_str(
            "motion_speed = 0.5\nmotion_intensity = \"sutil\"\nmotion_loop = true\n",
        )
        .unwrap();
        let mut theme = toolbox_radial::builtin_catalog()
            .resolve("jellykit")
            .unwrap();
        theme.motion.loop_on = Some(false);
        let mut preview = Preview::new(Sample::from_menu(&[]));
        let stage = preview.build(&theme, 1.0, &config).unwrap();
        assert_eq!(stage.skin.time_scale(), 2.0);
        assert_eq!(stage.skin.amplitude(), 0.5);
        assert!(!stage.skin.motion_loop());
    }

    #[test]
    fn preview_inherits_global_ring_backdrop() {
        use toolbox_core::theme::{BackdropMode, VariantLetter};
        let config = toolbox_core::Config {
            menu_backdrop: BackdropMode::Anel,
            ..Default::default()
        };
        let mut theme = toolbox_radial::builtin_catalog()
            .resolve("toolbox")
            .unwrap();
        theme.backdrop.mode = None;
        let mut preview = Preview::new(Sample::from_menu(&[]));
        let mut stage = preview.build(&theme, 1.0, &config).unwrap();
        assert_eq!(
            stage.skin.backdrop(),
            (BackdropMode::Anel, VariantLetter::A)
        );
        draw(&mut stage, &preview.sample, Scene::Open, 60_000.0);
        // No furo do anel há transparência. A faixa começa 8 px antes do raio interno das
        // fatias (spec da Fase 6): o ponto fica 4 px para dentro disso.
        let center = stage.layout.center;
        let hole = stage.layout.inner_radius - 8.0 * stage.layout.scale - 4.0;
        assert_eq!(
            stage
                .radial
                .pixel((center.0 + hole) as u32, center.1 as u32)
                .unwrap()
                .alpha(),
            0
        );
    }

    #[test]
    fn preview_updates_when_draft_backdrop_version_changes() {
        use crate::theme_model::ThemeDraft;
        use toolbox_core::theme::{BackdropMode, VariantLetter};
        let catalog = toolbox_radial::builtin_catalog();
        let mut draft = ThemeDraft::new(&catalog, "toolbox").unwrap();
        let config = toolbox_core::Config::default();
        let mut preview = Preview::new(Sample::from_menu(&[]));
        let ctx = egui::Context::default();
        let mut show = |theme: &Theme, version| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                preview.ui(
                    ui,
                    (theme, version),
                    &config,
                    egui::vec2(400.0, 400.0),
                    false,
                );
            });
            assert!(
                !output.textures_delta.set.is_empty(),
                "a textura deve receber a nova prévia"
            );
            output.textures_delta.clear();
            let stage = preview.stage.as_mut().unwrap();
            draw(stage, &preview.sample, Scene::Open, 60_000.0);
            stage.skin.backdrop()
        };
        draft
            .set_backdrop(&catalog, Some(BackdropMode::Disco), Some(VariantLetter::A))
            .unwrap();
        let a = show(draft.theme(), 1);
        draft
            .set_backdrop(&catalog, Some(BackdropMode::Disco), Some(VariantLetter::B))
            .unwrap();
        let b = show(draft.theme(), 2);
        assert_eq!(a, (BackdropMode::Disco, VariantLetter::A));
        assert_eq!(b, (BackdropMode::Disco, VariantLetter::B));
    }

    fn motion_config(scale: f32, looping: bool) -> toolbox_core::Config {
        toolbox_core::Config {
            motion_intensity: if scale == 0.0 {
                toolbox_core::theme::MotionIntensity::Sem
            } else {
                toolbox_core::theme::MotionIntensity::Medio
            },
            motion_loop: looping,
            ..Default::default()
        }
    }

    #[test]
    fn sample_uses_the_menu_or_the_prototype_items() {
        let empty = Sample::from_menu(&[]);
        assert_eq!(empty.len(), 8);
        let menu = toolbox_core::Config::default().menu;
        let sample = Sample::from_menu(&menu.items);
        assert_eq!(sample.len(), menu.items.len().min(8));
        assert_eq!(sample.labels[0], menu.items[0].label);
    }

    #[test]
    fn thumbnails_are_real_drawings_and_differ_per_theme() {
        let catalog = toolbox_radial::builtin_catalog();
        let sample = Sample::from_menu(&[]);
        let a = thumbnail(&catalog.resolve("toolbox").unwrap(), &sample, 0.3).unwrap();
        let b = thumbnail(&catalog.resolve("jellykit").unwrap(), &sample, 0.3).unwrap();
        assert_eq!(a.resolution(), b.resolution());
        assert_ne!(a.pixels(), b.pixels());
        // Fundo do tema e algo desenhado por cima.
        let distinct: std::collections::HashSet<_> = a.pixels().iter().collect();
        assert!(distinct.len() > 8, "{} cores", distinct.len());
    }

    #[test]
    fn backdrop_thumbnails_are_real_and_differ_per_version() {
        // As quatro versões de um modo dão quatro desenhos diferentes, e o anel deixa o centro
        // transparente (a área de trabalho do cartão aparece nele).
        let catalog = toolbox_radial::builtin_catalog();
        let sample = Sample::from_menu(&[]);
        let theme = catalog.resolve("jellykit").unwrap();
        let images: Vec<_> = VariantLetter::ALL
            .into_iter()
            .map(|l| backdrop_thumbnail(&theme, &sample, BackdropMode::Anel, l, 0.3).unwrap())
            .collect();
        for (i, a) in images.iter().enumerate() {
            for b in &images[i + 1..] {
                assert_ne!(a.pixels(), b.pixels());
            }
        }
        let [w, h] = images[0].resolution();
        assert_eq!(
            images[0].pixels()[h / 2 * w + w / 2].a(),
            0,
            "centro do anel"
        );
    }

    #[test]
    fn still_preview_is_the_overlay_drawing_of_the_open_menu() {
        // Sem movimento, o quadro da prévia é o menu parado do overlay (`Skin::render_menu`
        // depois da abertura), com o foco no segundo item.
        for name in ["toolbox", "jellykit", "pixel"] {
            let theme = toolbox_radial::builtin_catalog().resolve(name).unwrap();
            let sample = Sample::from_menu(&[]);
            let mut preview = Preview::new(sample.clone());
            let mut stage = preview
                .build(&theme, 1.0, &motion_config(0.0, false))
                .unwrap();
            let (moving, _) = draw(&mut stage, &sample, Scene::Open, 0.0);
            assert!(!moving, "{name}");
            let mut skin = Skin::new(theme.clone());
            skin.set_motion(0.0, 1.0);
            skin.set_motion_loop(false);
            let layout = toolbox_radial::layout(sample.len(), 1.0);
            let icons = sample.icons(&theme, skin.icon_px(&layout), None);
            assert_eq!(icons, stage.icons, "{name}: ícones");
            let refs: Vec<_> = icons.iter().map(Option::as_deref).collect();
            let side = stage.radial.width();
            let mut expected = Pixmap::new(side, side).unwrap();
            skin.render_menu(
                &mut expected.as_mut(),
                &layout,
                &sample.label_refs(),
                &refs,
                Some(FOCUSED),
                None,
                skin.open_animation_ms(sample.len()) + 1.0,
            );
            assert_eq!(stage.radial.data(), expected.data(), "{name}");
        }
    }

    #[test]
    fn scenes_animate_then_settle_and_reopen() {
        let catalog = toolbox_radial::builtin_catalog();
        let theme = catalog.resolve("comando").unwrap();
        let sample = Sample::from_menu(&[]);
        let mut preview = Preview::new(sample.clone());
        let mut stage = preview
            .build(&theme, 1.0, &motion_config(1.0, false))
            .unwrap();
        // Abrindo: muda com o tempo e os quadros diferem.
        let (moving, reopen) = draw(&mut stage, &sample, Scene::Open, 10.0);
        assert!(moving && !reopen);
        let early = stage.menu.data().to_vec();
        draw(&mut stage, &sample, Scene::Open, 5000.0);
        assert_ne!(early, stage.menu.data());
        // Fechamento: termina, espera e pede para abrir de novo.
        let (_, reopen) = draw(&mut stage, &sample, Scene::Close, 10.0);
        assert!(!reopen);
        let (_, reopen) = draw(&mut stage, &sample, Scene::Close, 60_000.0);
        assert!(reopen);
        // Sem intensidade, o menu parado não anima.
        let mut still = preview
            .build(&theme, 1.0, &motion_config(0.0, false))
            .unwrap();
        let (moving, _) = draw(&mut still, &sample, Scene::Open, 60_000.0);
        assert!(!moving);
    }

    /// Um quadro da prévia ao vivo; devolve o atraso da próxima repintura pedida.
    fn live_frame(
        ctx: &egui::Context,
        preview: &mut Preview,
        theme: &Theme,
        config: &toolbox_core::Config,
        animate: bool,
    ) -> (Duration, Vec<egui::Shape>) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            preview.ui(ui, (theme, 1), config, egui::vec2(500.0, 480.0), animate);
        });
        output.textures_delta.clear();
        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        let shapes = output.shapes.into_iter().map(|c| c.shape).collect();
        (delay, shapes)
    }

    /// Contexto já aquecido: o egui pede repintura nos primeiros quadros de um contexto novo.
    fn warm_context() -> egui::Context {
        let ctx = egui::Context::default();
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .textures_delta
                .clear();
        }
        ctx
    }

    fn back_date(preview: &mut Preview, ms: u64) {
        preview.started = Instant::now() - Duration::from_millis(ms);
    }

    #[test]
    fn live_preview_loops_open_hold_close_and_reopen() {
        let theme = toolbox_radial::builtin_catalog()
            .resolve("comando")
            .unwrap();
        let config = motion_config(1.0, false);
        let mut preview = Preview::new(Sample::from_menu(&[]));
        preview.set_live(true);
        let ctx = egui::Context::default();
        let (delay, _) = live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(preview.scene, Scene::Open);
        assert!(delay < Duration::from_millis(100), "abrindo: {delay:?}");
        // Abriu e segurou: fecha sozinha, sem esperar clique.
        back_date(&mut preview, 60_000);
        let (delay, _) = live_frame(&ctx, &mut preview, &theme, &config, true);
        assert!(
            matches!(preview.scene, Scene::Close | Scene::Select),
            "{:?}",
            preview.scene
        );
        assert!(delay < Duration::from_millis(100), "fechando: {delay:?}");
        // Fechou e esperou: abre de novo.
        back_date(&mut preview, 60_000);
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(preview.scene, Scene::Open);
        // A volta seguinte também fecha: o loop não acaba.
        back_date(&mut preview, 60_000);
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_ne!(preview.scene, Scene::Open);
    }

    #[test]
    fn live_preview_never_repaints_off_screen_or_without_motion() {
        let theme = toolbox_radial::builtin_catalog()
            .resolve("comando")
            .unwrap();
        let ctx = warm_context();
        // Página fora da tela (ou janela sem foco): nenhuma repintura, nem no meio da abertura.
        let mut preview = Preview::new(Sample::from_menu(&[]));
        preview.set_live(true);
        let config = motion_config(1.0, true);
        for _ in 0..3 {
            let (delay, _) = live_frame(&ctx, &mut preview, &theme, &config, false);
            assert_eq!(delay, Duration::MAX);
        }
        // Sem intensidade: o menu fica parado e não pede quadro nenhum.
        let still = motion_config(0.0, true);
        let mut preview = Preview::new(Sample::from_menu(&[]));
        preview.set_live(true);
        for _ in 0..3 {
            let (delay, _) = live_frame(&ctx, &mut preview, &theme, &still, true);
            assert_eq!(delay, Duration::MAX);
        }
        back_date(&mut preview, 60_000);
        let (delay, _) = live_frame(&ctx, &mut preview, &theme, &still, true);
        assert_eq!((delay, preview.scene), (Duration::MAX, Scene::Open));
    }

    #[test]
    fn live_preview_restarts_when_speed_intensity_or_reduced_motion_change() {
        let theme = toolbox_radial::builtin_catalog()
            .resolve("comando")
            .unwrap();
        let ctx = egui::Context::default();
        let mut preview = Preview::new(Sample::from_menu(&[]));
        preview.set_live(true);
        let mut config = motion_config(1.0, false);
        live_frame(&ctx, &mut preview, &theme, &config, true);
        back_date(&mut preview, 60_000);
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_ne!(preview.scene, Scene::Open);
        // Outra velocidade: do começo da abertura.
        config.motion_speed = 0.5;
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(preview.scene, Scene::Open);
        assert!(preview.started.elapsed() < Duration::from_secs(5));
        // Outra intensidade também.
        back_date(&mut preview, 60_000);
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_ne!(preview.scene, Scene::Open);
        config.motion_intensity = toolbox_core::theme::MotionIntensity::Exagerado;
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(preview.scene, Scene::Open);
        // "Reduzir movimento" do KDE em 0, respeitado: a prévia para.
        config.respect_reduced_motion = true;
        preview.set_kde_factor(Some(0.0));
        let (delay, _) = live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(delay, Duration::MAX);
        let stage = preview.stage.as_ref().unwrap();
        assert_eq!(stage.skin.time_scale(), 0.0);
        // Sem respeitar, volta a andar no dobro do tempo (velocidade 0,5).
        config.respect_reduced_motion = false;
        live_frame(&ctx, &mut preview, &theme, &config, true);
        assert_eq!(preview.stage.as_ref().unwrap().skin.time_scale(), 2.0);
    }

    #[test]
    fn stage_is_a_rounded_rect_in_the_theme_background_without_disc_or_title() {
        let theme = toolbox_radial::builtin_catalog()
            .resolve("jellykit")
            .unwrap();
        let ctx = egui::Context::default();
        let mut preview = Preview::new(Sample::from_menu(&[]));
        let (_, shapes) = live_frame(
            &ctx,
            &mut preview,
            &theme,
            &motion_config(0.0, false),
            false,
        );
        fn flat(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, out)),
                other => out.push(other.clone()),
            }
        }
        let mut all = Vec::new();
        shapes.iter().for_each(|s| flat(s, &mut all));
        let [r, g, b] = theme.palette.background.rgb();
        let bg = Color32::from_rgb(r, g, b);
        assert!(
            all.iter().any(|s| matches!(s, egui::Shape::Rect(rect)
                if rect.fill == bg && rect.corner_radius.nw >= 8 && rect.rect.width() >= 490.0)),
            "palco com o fundo do tema"
        );
        assert!(
            !all.iter().any(|s| matches!(s, egui::Shape::Circle(_))),
            "sem o disco"
        );
        assert!(
            !all.iter().any(|s| matches!(s, egui::Shape::Text(_))),
            "sem o título pequeno"
        );
    }

    #[test]
    fn opening_settles_after_pill_entry_and_one_bar_cycle() {
        // Com intensidade e loop ligado, a abertura ainda para: entrada da pílula mais uma
        // volta das barras (cerca de 2 s depois de abrir) e nada mais se mexe.
        let catalog = toolbox_radial::builtin_catalog();
        let sample = Sample::from_menu(&[]);
        for name in ["comando", "jellykit", "toolbox"] {
            let theme = catalog.resolve(name).unwrap();
            let mut preview = Preview::new(sample.clone());
            let mut stage = preview
                .build(&theme, 1.0, &motion_config(1.0, true))
                .unwrap();
            let end = settle_ms(&stage, sample.len());
            assert!(end < 5_000.0, "{name}: {end} ms");
            let (moving, _) = draw(&mut stage, &sample, Scene::Open, end - 50.0);
            assert!(moving, "{name}: ainda anima antes do fim");
            for ms in [end, end + 1.0, 10_000.0, 600_000.0] {
                let (moving, reopen) = draw(&mut stage, &sample, Scene::Open, ms);
                assert!(!moving && !reopen, "{name}: parado em {ms} ms");
            }
        }
    }
}
