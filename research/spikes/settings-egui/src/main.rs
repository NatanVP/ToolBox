//! Spike da Fase 4, Task 5: janela de configurações em egui/eframe.
//!
//! Lista de 10 temas, prévia do menu radial desenhada pelo `toolbox-radial` (tiny-skia)
//! num pixmap enviado como textura, e um seletor de cor. Mede o tempo até o primeiro
//! quadro (impresso no stderr) e sai sozinho após `SPIKE_EXIT_MS`, se definido.
//! Não é código de produto.
use std::time::Instant;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};

const THEMES: [(&str, [u8; 3]); 10] = [
    ("Grafite", [0x5b, 0x8d, 0xef]),
    ("Aurora", [0x3d, 0xd6, 0x8c]),
    ("Brasa", [0xef, 0x6b, 0x3a]),
    ("Lavanda", [0xa7, 0x8b, 0xfa]),
    ("Oceano", [0x22, 0x9e, 0xd9]),
    ("Areia", [0xd9, 0xb3, 0x6c]),
    ("Neon", [0xf0, 0x3c, 0xc8]),
    ("Floresta", [0x4c, 0x9a, 0x2a]),
    ("Cereja", [0xd6, 0x2f, 0x4d]),
    ("Alto contraste", [0xff, 0xff, 0x00]),
];
const LABELS: [&str; 6] = ["Copiar", "Colar", "Ditado", "Captura", "OCR", "Cor"];
const PREVIEW_PX: u32 = 320;

struct App {
    start: Instant,
    frames: u32,
    selected: usize,
    accent: Color32,
    name: String,
    preview: Option<TextureHandle>,
    preview_key: Option<(usize, Color32)>,
    exit_after_ms: Option<u128>,
}

impl App {
    fn new(start: Instant) -> Self {
        let [r, g, b] = THEMES[0].1;
        Self {
            start,
            frames: 0,
            selected: 0,
            accent: Color32::from_rgb(r, g, b),
            name: THEMES[0].0.to_owned(),
            preview: None,
            preview_key: None,
            exit_after_ms: std::env::var("SPIKE_EXIT_MS")
                .ok()
                .and_then(|v| v.parse().ok()),
        }
    }

    /// Desenha o anel com o renderizador real e tinge o RGBA pré-multiplicado com a cor
    /// de destaque. O tingimento simula o tema: o desenho ainda não recebe `Theme`.
    fn render_preview(&mut self, ctx: &egui::Context) {
        let key = (self.selected, self.accent);
        if self.preview_key == Some(key) {
            return;
        }
        let t0 = Instant::now();
        let mut data = vec![0u8; (PREVIEW_PX * PREVIEW_PX * 4) as usize];
        let Some(mut pix) = tiny_skia::PixmapMut::from_bytes(&mut data, PREVIEW_PX, PREVIEW_PX)
        else {
            return;
        };
        let layout = toolbox_radial::layout(LABELS.len(), 1.0);
        let mut layout = layout;
        layout.center = (PREVIEW_PX as f32 / 2.0, PREVIEW_PX as f32 / 2.0);
        toolbox_radial::render(
            &mut pix,
            &layout,
            &LABELS,
            Some(self.selected % LABELS.len()),
            1.0,
        );
        let [ar, ag, ab, _] = self.accent.to_array();
        for px in data.chunks_exact_mut(4) {
            px[0] = ((u16::from(px[0]) + u16::from(ar) * u16::from(px[3]) / 255) / 2) as u8;
            px[1] = ((u16::from(px[1]) + u16::from(ag) * u16::from(px[3]) / 255) / 2) as u8;
            px[2] = ((u16::from(px[2]) + u16::from(ab) * u16::from(px[3]) / 255) / 2) as u8;
        }
        let image = ColorImage::from_rgba_premultiplied([PREVIEW_PX as usize; 2], &data);
        match &mut self.preview {
            Some(tex) => tex.set(image, TextureOptions::LINEAR),
            None => self.preview = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
        }
        self.preview_key = Some(key);
        eprintln!(
            "spike: prévia em {:.2} ms",
            t0.elapsed().as_secs_f64() * 1e3
        );
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if self.frames <= 2 {
            // Quadro 1 = primeiro `ui`; o início do quadro 2 implica o 1 já apresentado.
            eprintln!(
                "spike: quadro {} em {:.1} ms",
                self.frames,
                self.start.elapsed().as_secs_f64() * 1e3
            );
        }
        if let Some(ms) = self.exit_after_ms {
            if self.start.elapsed().as_millis() >= ms {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(
                    (ms - self.start.elapsed().as_millis()) as u64,
                ));
            }
        }
        self.render_preview(&ctx);
        egui::Panel::left("themes").show(ui, |ui| {
            ui.heading("Temas");
            for (i, (name, rgb)) in THEMES.iter().enumerate() {
                if ui.selectable_label(self.selected == i, *name).clicked() {
                    self.selected = i;
                    self.accent = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    self.name = (*name).to_owned();
                }
            }
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("Nome do tema:");
                ui.text_edit_singleline(&mut self.name);
            });
            ui.horizontal(|ui| {
                ui.label("Destaque:");
                ui.color_edit_button_srgba(&mut self.accent);
            });
            if let Some(tex) = &self.preview {
                ui.image((tex.id(), egui::vec2(PREVIEW_PX as f32, PREVIEW_PX as f32)));
            }
        });
    }
}

fn main() -> eframe::Result {
    let start = Instant::now();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ToolBox — Configurações (spike)")
            .with_app_id("toolbox-settings-spike")
            .with_inner_size([720.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "toolbox-settings-spike",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(start)))),
    )
}
