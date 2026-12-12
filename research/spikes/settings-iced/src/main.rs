//! Spike da Fase 4, Task 5: a mesma janela do spike egui, em iced com renderizador
//! tiny-skia (CPU). O iced não tem seletor de cor pronto: três deslizadores RGB fazem
//! esse papel. Imprime o tempo até o primeiro `view` e sai após `SPIKE_EXIT_MS`.
//! Não é código de produto.
use std::time::{Duration, Instant};

use iced::widget::{button, column, container, image, row, slider, text, text_input};
use iced::{Element, Length, Task};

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

#[derive(Debug, Clone)]
enum Msg {
    Select(usize),
    Channel(usize, u8),
    Name(String),
}

struct App {
    start: Instant,
    views: std::cell::Cell<u32>,
    selected: usize,
    accent: [u8; 3],
    name: String,
    preview: image::Handle,
}

fn render_preview(selected: usize, accent: [u8; 3]) -> image::Handle {
    let t0 = Instant::now();
    let mut data = vec![0u8; (PREVIEW_PX * PREVIEW_PX * 4) as usize];
    if let Some(mut pix) = tiny_skia::PixmapMut::from_bytes(&mut data, PREVIEW_PX, PREVIEW_PX) {
        let mut layout = toolbox_radial::layout(LABELS.len(), 1.0);
        layout.center = (PREVIEW_PX as f32 / 2.0, PREVIEW_PX as f32 / 2.0);
        toolbox_radial::render(
            &mut pix,
            &layout,
            &LABELS,
            Some(selected % LABELS.len()),
            1.0,
        );
    }
    for px in data.chunks_exact_mut(4) {
        for c in 0..3 {
            px[c] = ((u16::from(px[c]) + u16::from(accent[c]) * u16::from(px[3]) / 255) / 2) as u8;
        }
        // iced espera RGBA sem pré-multiplicação: desfaz a do tiny-skia.
        if px[3] > 0 && px[3] < 255 {
            for c in 0..3 {
                px[c] = (u16::from(px[c]) * 255 / u16::from(px[3])).min(255) as u8;
            }
        }
    }
    eprintln!(
        "spike: prévia em {:.2} ms",
        t0.elapsed().as_secs_f64() * 1e3
    );
    image::Handle::from_rgba(PREVIEW_PX, PREVIEW_PX, data)
}

impl App {
    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Select(i) => {
                self.selected = i;
                self.accent = THEMES[i].1;
                self.name = THEMES[i].0.to_owned();
            }
            Msg::Channel(c, v) => self.accent[c] = v,
            Msg::Name(n) => self.name = n,
        }
        self.preview = render_preview(self.selected, self.accent);
        Task::none()
    }

    fn view(&self) -> Element<'_, Msg> {
        let n = self.views.get() + 1;
        self.views.set(n);
        if n <= 2 {
            eprintln!(
                "spike: quadro {n} em {:.1} ms",
                self.start.elapsed().as_secs_f64() * 1e3
            );
        }
        let list = THEMES.iter().enumerate().fold(
            column![text("Temas").size(22)].spacing(4),
            |col, (i, (name, _))| {
                let label = if i == self.selected {
                    format!("▶ {name}")
                } else {
                    (*name).to_owned()
                };
                col.push(
                    button(text(label))
                        .width(Length::Fill)
                        .on_press(Msg::Select(i)),
                )
            },
        );
        let sliders = (0..3).fold(column![].spacing(4), |col, c| {
            let ch = ["R", "G", "B"][c];
            col.push(row![
                text(ch).width(20),
                slider(0..=255u8, self.accent[c], move |v| Msg::Channel(c, v))
            ])
        });
        let right = column![
            row![
                text("Nome do tema:"),
                text_input("nome", &self.name).on_input(Msg::Name)
            ]
            .spacing(8),
            sliders,
            image(self.preview.clone())
                .width(PREVIEW_PX as f32)
                .height(PREVIEW_PX as f32),
        ]
        .spacing(10);
        container(row![container(list).width(200), right].spacing(16))
            .padding(12)
            .into()
    }
}

fn main() -> iced::Result {
    let start = Instant::now();
    // Prazo de medida: sem `time::every` (exige tokio/smol), uma thread encerra o processo.
    if let Some(ms) = std::env::var("SPIKE_EXIT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            std::process::exit(0);
        });
    }
    iced::application(
        move || App {
            start,
            views: std::cell::Cell::new(0),
            selected: 0,
            accent: THEMES[0].1,
            name: THEMES[0].0.to_owned(),
            preview: render_preview(0, THEMES[0].1),
        },
        App::update,
        App::view,
    )
    .title("ToolBox — Configurações (spike iced)")
    .window_size((720.0, 460.0))
    .run()
}
