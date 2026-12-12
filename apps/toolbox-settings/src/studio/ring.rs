//! Geometria da sobreposição e animação das rodas do seletor.

use eframe::egui::{Color32, Rect, vec2};
use toolbox_core::studio::Category;

pub const SPIN_MS: f32 = 280.0;

/// Resolve a abscissa da Bézier (.22, 1, .36, 1) por bisseção.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t == 0.0 || t == 1.0 {
        return t;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..24 {
        let u = (low + high) * 0.5;
        let x = 3.0 * (1.0 - u) * (1.0 - u) * u * 0.22 + 3.0 * (1.0 - u) * u * u * 0.36 + u * u * u;
        if x < t {
            low = u;
        } else {
            high = u;
        }
    }
    1.0 - (1.0 - (low + high) * 0.5_f32).powi(3)
}

/// Uma única transição; novos eventos retomam seu valor atual, sem fila.
pub struct Spin {
    pub from: f32,
    pub to: f32,
    pub started: f64,
}

impl Spin {
    pub fn value(&self, now: f64) -> f32 {
        self.from
            + (self.to - self.from)
                * ease_out(((now - self.started) * 1000.0 / f64::from(SPIN_MS)) as f32)
    }

    pub fn done(&self, now: f64) -> bool {
        (now - self.started) * 1000.0 >= f64::from(SPIN_MS)
    }
}

/// Troca o destino de uma roda a partir da posição que ela está mostrando.
pub fn retarget(spin: &mut Option<Spin>, from: usize, to: usize, now: f64, animated: bool) {
    if from != to {
        *spin = animated.then(|| Spin {
            from: spin.as_ref().map_or(from as f32, |s| s.value(now)),
            to: to as f32,
            started: now,
        });
    }
}

/// Retângulos e divisórias da janela única em coordenadas de tela, já escalados.
pub struct Layout {
    pub scale: f32,
    pub window: Rect,
    pub top: Rect,
    pub bottom: Rect,
    pub input: Rect,
    pub flow: Rect,
    pub result: Rect,
    pub picker: Rect,
    pub picker_categories: Rect,
    pub picker_tools: Rect,
    pub dividers_x: [f32; 3],
}

/// Coordenadas da prancha AcabB, em uma base de 1440×900 centrada na tela.
pub fn layout(screen: Rect) -> Layout {
    let scale = (screen.width() / 1440.0)
        .min(screen.height() / 900.0)
        .clamp(0.75, 1.5);
    let point = |x: f32, y: f32| screen.center() + vec2(x - 720.0, y - 450.0) * scale;
    let rect = |x0, y0, x1, y1| Rect::from_min_max(point(x0, y0), point(x1, y1));
    Layout {
        scale,
        window: rect(40.0, 120.0, 1400.0, 780.0),
        top: rect(40.0, 120.0, 1400.0, 172.0),
        bottom: rect(40.0, 720.0, 1400.0, 780.0),
        input: rect(48.0, 172.0, 348.0, 720.0),
        flow: rect(356.0, 172.0, 684.0, 720.0),
        result: rect(692.0, 172.0, 996.0, 720.0),
        picker: rect(1004.0, 172.0, 1396.0, 720.0),
        // Dentro do seletor: cabeçalho de 36 px (y 172–208) e rodapé de 28 px (y 692–720).
        picker_categories: rect(1004.0, 208.0, 1116.0, 692.0),
        picker_tools: rect(1124.0, 208.0, 1396.0, 692.0),
        dividers_x: [
            point(352.0, 172.0).x,
            point(688.0, 172.0).x,
            point(1000.0, 172.0).x,
        ],
    }
}

/// Cor fixa das categorias da Leva 1 e das favoritas; demais usam o tema.
pub fn category_color(c: Option<Category>, accent: Color32) -> Color32 {
    match c {
        None => Color32::from_rgb(252, 211, 77),
        Some(Category::Text) => Color32::from_rgb(147, 197, 253),
        Some(Category::Dev) => Color32::from_rgb(196, 181, 253),
        Some(Category::Data) => Color32::from_rgb(94, 234, 212),
        Some(_) => accent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, Rect, pos2, vec2};

    #[test]
    fn ease_out_endpoints_and_monotonic() {
        assert_eq!(ease_out(-1.0), 0.0);
        assert_eq!(ease_out(2.0), 1.0);
        for i in 0..100 {
            assert!(ease_out(i as f32 / 100.0) <= ease_out((i + 1) as f32 / 100.0));
        }
        assert!((ease_out(0.3425) - 0.875).abs() < 0.001);
    }

    #[test]
    fn spin_value_reaches_target_after_duration() {
        let spin = Spin {
            from: -1.0,
            to: 1.0,
            started: 5.0,
        };
        assert_eq!(spin.value(5.0), -1.0);
        assert_eq!(spin.value(5.3), 1.0);
        assert!(spin.done(5.3));
        assert!(!spin.done(5.1));
    }

    #[test]
    fn retarget_mid_spin_starts_from_current_value() {
        let first = Spin {
            from: 0.0,
            to: 1.0,
            started: 0.0,
        };
        let next = Spin {
            from: first.value(0.1),
            to: first.to + 1.0,
            started: 0.1,
        };
        assert_eq!(next.value(0.1), first.value(0.1));
        assert_eq!(next.value(0.4), 2.0);
    }

    #[test]
    fn picker_does_not_overlap_cards() {
        for size in [vec2(1366.0, 768.0), vec2(3840.0, 2160.0)] {
            let screen = Rect::from_min_size(pos2(30.0, 50.0), size);
            let l = layout(screen);
            assert!(screen.contains_rect(l.window));
            assert!(l.window.contains_rect(l.top));
            assert!(l.window.contains_rect(l.bottom));
            let cols = [l.input, l.flow, l.result, l.picker];
            for (i, col) in cols.iter().enumerate() {
                assert!(l.window.contains_rect(*col));
                for other in &cols[..i] {
                    assert!(!col.intersects(*other));
                }
            }
            assert!(l.picker.contains_rect(l.picker_categories));
            assert!(l.picker.contains_rect(l.picker_tools));
            assert!(!l.picker_categories.intersects(l.picker_tools));
        }

        let l = layout(Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            vec2(1440.0, 900.0),
        ));
        assert_eq!(
            l.window,
            Rect::from_min_size(pos2(40.0, 120.0), vec2(1360.0, 660.0))
        );
        assert_eq!(l.top.top(), 120.0);
        assert_eq!(l.top.bottom(), 172.0);
        assert_eq!(l.bottom.top(), 720.0);
        assert_eq!(l.bottom.bottom(), 780.0);
        assert_eq!(l.input.left(), 48.0);
        assert_eq!(l.input.right(), 348.0);
        assert_eq!(l.flow.left(), 356.0);
        assert_eq!(l.flow.right(), 684.0);
        assert_eq!(l.result.left(), 692.0);
        assert_eq!(l.result.right(), 996.0);
        assert_eq!(l.picker.left(), 1004.0);
        assert_eq!(l.picker.right(), 1396.0);
        assert_eq!(l.dividers_x, [352.0, 688.0, 1000.0]);
        assert_eq!(l.picker_categories.width(), 112.0);
    }

    #[test]
    fn category_colors_match_spec() {
        let accent = Color32::RED;
        assert_eq!(
            category_color(None, accent),
            Color32::from_rgb(252, 211, 77)
        );
        assert_eq!(
            category_color(Some(Category::Text), accent),
            Color32::from_rgb(147, 197, 253)
        );
        assert_eq!(
            category_color(Some(Category::Dev), accent),
            Color32::from_rgb(196, 181, 253)
        );
        assert_eq!(
            category_color(Some(Category::Data), accent),
            Color32::from_rgb(94, 234, 212)
        );
        assert_eq!(category_color(Some(Category::Images), accent), accent);
    }
}
