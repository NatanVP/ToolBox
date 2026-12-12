//! Geometria lógica adaptativa da página de miniaturas, compartilhada pelo desenho,
//! pelo ponteiro e pela resolução de captura.

use std::{
    cell::Cell,
    f32::consts::{FRAC_PI_2, SQRT_2, TAU},
};
use tiny_skia::Rect;

/// Máximo de janelas exibidas numa única página antes de paginar pela roda do mouse.
pub const THUMBNAILS_PER_PAGE: usize = 20;

/// Proporção 16:10 adotada para todos os cartões de miniatura.
pub const CARD_ASPECT: f32 = 1.6;

/// Crescimento alvo (~15%) do cartão apontado em relação ao cartão normal.
pub const FOCUS_SCALE: f32 = 1.15;

const MAX_GRID_SIDE: usize = 8;

#[derive(Debug, Clone, Copy)]
enum SplitMode {
    EvenBoth,
    SplitY,
    SplitX,
    Hollow,
    SplitYOdd,
}

#[derive(Debug, Clone, Copy)]
struct LayoutParams {
    gap: f32,
    margin: f32,
    margin_bottom: f32,
    center_r: f32,
}

impl LayoutParams {
    fn for_screen(width: f32, height: f32) -> Self {
        let min_side = width.min(height);
        if min_side >= 480.0 {
            let gap = (min_side * 0.013).clamp(12.0, 16.0);
            let margin = (min_side * 0.016).clamp(14.0, 28.0);
            let margin_bottom = (min_side * 0.032).clamp(34.0, 42.0).max(margin);
            let center_r = (min_side * 0.025).clamp(22.0, 36.0);
            Self {
                gap,
                margin,
                margin_bottom,
                center_r,
            }
        } else {
            let gap = (min_side * 0.02).max(1.0);
            let margin = (min_side * 0.025).max(1.0);
            let margin_bottom = (min_side * 0.06).max(margin);
            let center_r = (min_side * 0.04).max(1.0);
            Self {
                gap,
                margin,
                margin_bottom,
                center_r,
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThumbnailLayout {
    width: f32,
    height: f32,
    count: usize,
    unit: f32,
    card_w: f32,
    card_h: f32,
    margin_bottom: f32,
    center_r: f32,
    centers: [(f32, f32); THUMBNAILS_PER_PAGE],
}

/// Guarda o último [`ThumbnailLayout`] calculado. O layout só depende do tamanho lógico da
/// saída e do número de cartões da página: o movimento do mouse (que só troca o cartão
/// destacado) reaproveita o resultado e não refaz a geometria. A escala não entra na conta,
/// porque o layout é em pixels lógicos.
#[derive(Debug, Clone, Default)]
pub struct ThumbnailLayoutCache {
    entry: Cell<Option<(CacheKey, ThumbnailLayout)>>,
    computed: Cell<usize>,
}

/// Largura, altura e número de cartões; os floats entram pelos bits para a comparação ser exata.
type CacheKey = (u32, u32, usize);

impl ThumbnailLayoutCache {
    /// Layout para a saída `width`×`height` com `count` cartões; recalcula só se algum mudou.
    pub fn get(&self, width: f32, height: f32, count: usize) -> ThumbnailLayout {
        let key = (width.to_bits(), height.to_bits(), count);
        if let Some((cached, layout)) = self.entry.get()
            && cached == key
        {
            return layout;
        }
        let layout = ThumbnailLayout::new(width, height, count);
        self.entry.set(Some((key, layout)));
        self.computed.set(self.computed.get() + 1);
        layout
    }

    /// Quantas vezes o layout foi de fato calculado (para os testes).
    pub fn computed(&self) -> usize {
        self.computed.get()
    }
}

impl ThumbnailLayout {
    pub fn new(width: f32, height: f32, count: usize) -> Self {
        let width = if width.is_finite() {
            width.clamp(1.0, 16384.0)
        } else {
            1920.0
        };
        let height = if height.is_finite() {
            height.clamp(1.0, 16384.0)
        } else {
            1080.0
        };
        let count = count.min(THUMBNAILS_PER_PAGE);
        let unit = (width / 1300.0).min(height / 780.0).clamp(0.4, 2.0);
        let params = LayoutParams::for_screen(width, height);
        let (card_w, card_h, centers) = solve_positions(width, height, count, params);

        Self {
            width,
            height,
            count,
            unit,
            card_w,
            card_h,
            margin_bottom: params.margin_bottom,
            center_r: params.center_r,
            centers,
        }
    }

    pub fn count(self) -> usize {
        self.count
    }

    pub fn unit(self) -> f32 {
        self.unit
    }

    pub fn midpoint(self) -> (f32, f32) {
        (self.width / 2.0, self.height / 2.0)
    }

    /// Largura e altura lógicas do cartão normal (proporção 16:10).
    pub fn card_size(self) -> (f32, f32) {
        (self.card_w, self.card_h)
    }

    /// Maior largura e altura lógicas que um cartão focado atinge nesta página.
    pub fn max_focused_card_size(self) -> (f32, f32) {
        let mut max_w = self.card_w;
        let mut max_h = self.card_h;
        for i in 0..self.count {
            let rect = self.card(i, true);
            max_w = max_w.max(rect.width());
            max_h = max_h.max(rect.height());
        }
        (max_w, max_h)
    }

    /// Margem interna lógica entre a borda do cartão e a imagem/título.
    pub fn card_inset(self) -> f32 {
        card_inset_for(self.card_w)
    }

    /// Tamanho lógico da fonte do título no rodapé do cartão.
    pub fn card_title_size(self, focused: bool) -> f32 {
        let base = title_size_for(self.card_h);
        if focused {
            (base * 1.18).min(22.0)
        } else {
            base
        }
    }

    /// Altura lógica reservada para o rodapé de título do cartão.
    pub fn card_footer_height(self, focused: bool) -> f32 {
        let base = footer_height_for(self.card_h);
        if focused { base + 5.0 } else { base }
    }

    /// Posição vertical lógica (linha de base) da legenda discreta no rodapé da tela.
    pub fn hint_baseline_y(self) -> f32 {
        (self.height - (self.margin_bottom * 0.34).max(8.0)).clamp(12.0, self.height - 4.0)
    }

    pub fn center(self, index: usize) -> (f32, f32) {
        if index < self.count {
            self.centers[index]
        } else {
            self.midpoint()
        }
    }

    /// Retângulo lógico do cartão `index` (normal ou expandido em foco).
    pub fn card(self, index: usize, focused: bool) -> Rect {
        let (cx, cy) = self.center(index);
        if !focused || index >= self.count {
            return make_rect(
                cx - self.card_w / 2.0,
                cy - self.card_h / 2.0,
                self.card_w,
                self.card_h,
            );
        }
        self.focused_card(index)
    }

    /// Área lógica onde o texto do título do cartão normal `index` é desenhado.
    pub fn title_rect(self, index: usize) -> Rect {
        let normal = self.card(index, false);
        let inset = self.card_inset().min(normal.width() * 0.25);
        let footer = footer_height_for(normal.height()).min(normal.height() * 0.5);
        let width = (normal.width() - 2.0 * inset).max(0.5);
        let height = footer.max(0.5);
        make_rect(
            normal.left() + inset,
            normal.bottom() - height,
            width,
            height,
        )
    }

    pub fn pointed(self, (x, y): (f32, f32)) -> Option<usize> {
        (0..self.count).find(|&i| contains(self.card(i, false), (x, y)))
    }

    pub fn retains_focus(self, index: usize, point: (f32, f32)) -> bool {
        index < self.count && contains(self.card(index, true), point)
    }

    fn focused_card(self, index: usize) -> Rect {
        let (x, y) = self.centers[index];
        let w = self.card_w;
        let h = self.card_h;
        let normal_l = x - w / 2.0;
        let normal_r = x + w / 2.0;
        let normal_t = y - h / 2.0;
        let normal_b = y + h / 2.0;

        let edge = (self.width.min(self.height) * 0.005)
            .clamp(2.0, 6.0)
            .min(normal_l.min(normal_t).max(0.0));
        let mut min_l = edge.min(normal_l);
        let mut max_r = (self.width - edge).max(normal_r);
        let mut min_t = edge.min(normal_t);
        let mut max_b = (self.height - edge).max(normal_b);

        let footer = footer_height_for(h).min(h * 0.5);
        let inset = card_inset_for(w).min(w * 0.25);
        let pad = 1.0;

        // Mantém a zona central livre para cancelar mesmo com o cartão expandido em foco.
        let (mid_x, mid_y) = self.midpoint();
        let cancel_r = (self.center_r * 0.65).clamp(2.0, 18.0);
        let sep_x = ((x - mid_x).abs() - w / 2.0).max(0.0);
        let sep_y = ((y - mid_y).abs() - h / 2.0).max(0.0);
        if sep_x >= sep_y && sep_x > 0.0 {
            let keep = cancel_r.min(sep_x);
            if normal_l >= mid_x {
                min_l = min_l.max(mid_x + keep);
            } else if normal_r <= mid_x {
                max_r = max_r.min(mid_x - keep);
            }
        } else if sep_y > 0.0 {
            let keep = cancel_r.min(sep_y);
            if normal_t >= mid_y {
                min_t = min_t.max(mid_y + keep);
            } else if normal_b <= mid_y {
                max_b = max_b.min(mid_y - keep);
            }
        }

        // Impede que o cartão focado invada (ou encoste na) faixa de título de qualquer vizinho.
        for (j, &(ox, oy)) in self.centers.iter().enumerate().take(self.count) {
            if j == index {
                continue;
            }
            let ol = ox - w / 2.0;
            let or = ox + w / 2.0;
            let ot = oy - h / 2.0;
            let ob = oy + h / 2.0;

            if ob <= normal_t + 1.0 && (ox - x).abs() < w * FOCUS_SCALE {
                min_t = min_t.max(ob + pad);
            }
            if ot >= normal_b - 1.0 && (ox - x).abs() < w * FOCUS_SCALE {
                max_b = max_b.min(ob - footer - pad);
            }
            if (oy - y).abs() < h * 0.9 {
                if ox > x {
                    max_r = max_r.min(ol + inset - pad);
                } else if ox < x {
                    min_l = min_l.max(or - inset + pad);
                }
            }
        }

        min_l = min_l.min(normal_l);
        max_r = max_r.max(normal_r);
        min_t = min_t.min(normal_t);
        max_b = max_b.max(normal_b);

        let avail_w = (max_r - min_l).max(w);
        let avail_h = (max_b - min_t).max(h);
        let scale = FOCUS_SCALE.min(avail_w / w).min(avail_h / h).max(1.0);
        let fw = w * scale;
        let fh = h * scale;

        // Mantém o cartão normal inteiramente contido dentro do focado e dentro da janela livre.
        let fl_min = min_l.max(normal_r - fw);
        let fl_max = (max_r - fw).min(normal_l);
        let fl = if fl_min <= fl_max {
            (x - fw / 2.0).clamp(fl_min, fl_max)
        } else {
            min_l.min(normal_l)
        };

        let ft_min = min_t.max(normal_b - fh);
        let ft_max = (max_b - fh).min(normal_t);
        let ft = if ft_min <= ft_max {
            (y - fh / 2.0).clamp(ft_min, ft_max)
        } else {
            min_t.min(normal_t)
        };

        make_rect(fl, ft, fw, fh)
    }
}

fn title_size_for(card_h: f32) -> f32 {
    (card_h * 0.065).clamp(10.0, 18.0)
}

fn footer_height_for(card_h: f32) -> f32 {
    title_size_for(card_h) + 12.0
}

fn card_inset_for(card_w: f32) -> f32 {
    (card_w * 0.025).clamp(6.0, 14.0)
}

fn make_rect(left: f32, top: f32, width: f32, height: f32) -> Rect {
    let w = if width.is_finite() {
        width.max(0.5)
    } else {
        1.0
    };
    let h = if height.is_finite() {
        height.max(0.5)
    } else {
        1.0
    };
    let l = if left.is_finite() { left } else { 0.0 };
    let t = if top.is_finite() { top } else { 0.0 };
    // `w` e `h` são positivos e finitos; `l` e `t` são finitos.
    Rect::from_xywh(l, t, w, h).expect("retângulo com dimensões positivas e finitas")
}

fn contains(rect: Rect, (x, y): (f32, f32)) -> bool {
    x >= rect.left() && x <= rect.right() && y >= rect.top() && y <= rect.bottom()
}

/// Distribui `total` cartões em `rows` linhas formando uma elipse preenchida
/// (mais larga no centro e mais estreita nas bordas superior/inferior).
fn distribute_rows(
    total: usize,
    rows: usize,
    cols: usize,
    hollow_mid: bool,
    keep_center_even: bool,
) -> Option<[usize; MAX_GRID_SIDE]> {
    let mut counts = [0usize; MAX_GRID_SIDE];
    let mut sum = 0usize;
    for (r, slot) in counts.iter_mut().take(rows).enumerate() {
        let cap = if hollow_mid && r == rows / 2 {
            cols.saturating_sub(1)
        } else {
            cols
        };
        *slot = cap;
        sum += cap;
    }
    if sum < total {
        return None;
    }
    let mut excess = sum - total;

    // Remove o excesso das linhas mais externas primeiro (topo/base alternando).
    let mut order = [0usize; MAX_GRID_SIDE];
    let mut order_len = 0usize;
    let mut lo = 0usize;
    let mut hi = rows - 1;
    while lo <= hi {
        if lo == hi {
            order[order_len] = lo;
            order_len += 1;
        } else {
            order[order_len] = hi;
            order_len += 1;
            order[order_len] = lo;
            order_len += 1;
        }
        if hi == 0 {
            break;
        }
        lo += 1;
        hi -= 1;
    }

    let is_center_even_row = |r: usize| -> bool {
        if hollow_mid && r == rows / 2 {
            return true;
        }
        if keep_center_even {
            if rows % 2 == 1 {
                return r == rows / 2;
            }
            return r == rows / 2 - 1 || r == rows / 2;
        }
        false
    };

    while excess > 0 {
        let mut changed = false;
        for &r in &order[..order_len] {
            if excess == 0 {
                break;
            }
            let must_even = is_center_even_row(r);
            let min_in_row = if must_even { 2 } else { 1 };
            let step = if must_even { 2 } else { 1 };
            if counts[r] >= min_in_row + step && excess >= step {
                counts[r] -= step;
                excess -= step;
                changed = true;
            }
        }
        if !changed {
            return None;
        }
    }

    if counts[..rows].contains(&0) {
        return None;
    }
    Some(counts)
}

fn solve_positions(
    width: f32,
    height: f32,
    count: usize,
    params: LayoutParams,
) -> (f32, f32, [(f32, f32); THUMBNAILS_PER_PAGE]) {
    let cx = width / 2.0;
    let cy = height / 2.0;
    let mut centers = [(cx, cy); THUMBNAILS_PER_PAGE];
    if count == 0 {
        return (1.0, 1.0, centers);
    }

    let half_w = (cx - params.margin).max(1.0);
    let half_h = (cy - params.margin)
        .min(height - params.margin_bottom - cy)
        .max(1.0);
    let avail_w = 2.0 * half_w;
    let avail_h = 2.0 * half_h;

    if count == 1 {
        let h_top = (half_h - params.center_r).max(0.5);
        let w = (avail_w * 0.92).min(h_top * CARD_ASPECT).max(0.5);
        let h = (w / CARD_ASPECT).max(0.5);
        centers[0] = (cx, (cy - params.center_r - h / 2.0).max(h / 2.0));
        return (w, h, centers);
    }

    let mut best_w = 0.0f32;
    let mut best_avg_dist = f32::INFINITY;
    let mut best_centers = centers;

    let max_side = count.min(MAX_GRID_SIDE);
    for rows in 1..=max_side {
        for cols in 1..=max_side {
            if rows * cols < count {
                continue;
            }
            let modes = [
                (rows % 2 == 0 && cols % 2 == 0).then_some(SplitMode::EvenBoth),
                (rows % 2 == 0).then_some(SplitMode::SplitY),
                (cols % 2 == 0).then_some(SplitMode::SplitX),
                (rows % 2 == 1 && cols % 2 == 1 && rows * cols > count)
                    .then_some(SplitMode::Hollow),
                (rows % 2 == 1 && rows >= 3 && cols == 1).then_some(SplitMode::SplitYOdd),
            ];

            for mode in modes.into_iter().flatten() {
                let hollow = matches!(mode, SplitMode::Hollow);
                let keep_even = matches!(mode, SplitMode::SplitX | SplitMode::EvenBoth);
                let Some(counts) = distribute_rows(count, rows, cols, hollow, keep_even) else {
                    continue;
                };

                let (c_gap_x, c_gap_y) = match mode {
                    SplitMode::EvenBoth => {
                        let cg = params.gap.max((params.center_r * SQRT_2).ceil());
                        (cg, cg)
                    }
                    SplitMode::SplitY | SplitMode::SplitYOdd => {
                        (params.gap, params.gap.max(2.0 * params.center_r))
                    }
                    SplitMode::SplitX | SplitMode::Hollow => {
                        (params.gap.max(2.0 * params.center_r), params.gap)
                    }
                };

                let mut w_limit = avail_w;
                let mut max_in_row = 0usize;
                for (r, &c) in counts[..rows].iter().enumerate() {
                    max_in_row = max_in_row.max(c);
                    let extra = if (hollow && r == rows / 2)
                        || (matches!(mode, SplitMode::SplitX | SplitMode::EvenBoth)
                            && c % 2 == 0
                            && c >= 2)
                    {
                        (c - 2) as f32 * params.gap + c_gap_x
                    } else {
                        (c - 1) as f32 * params.gap
                    };
                    w_limit = w_limit.min((avail_w - extra) / c as f32);
                }
                // Com uma única coluna (ex.: retrato n=2), reserva pequena folga lateral para o foco.
                if max_in_row == 1 {
                    w_limit = w_limit.min(avail_w * 0.92);
                }

                let h_limit = match mode {
                    SplitMode::SplitYOdd => {
                        let top_rows = rows / 2 + 1;
                        (half_h - params.center_r - (top_rows - 1) as f32 * params.gap)
                            / top_rows as f32
                    }
                    SplitMode::SplitY | SplitMode::EvenBoth => {
                        let y_extra = (rows - 2) as f32 * params.gap + c_gap_y;
                        (avail_h - y_extra) / rows as f32
                    }
                    SplitMode::SplitX | SplitMode::Hollow => {
                        let y_extra = (rows - 1) as f32 * params.gap;
                        (avail_h - y_extra) / rows as f32
                    }
                };

                let w = w_limit.min(h_limit * CARD_ASPECT);
                if w <= 0.5 || w + 0.5 < best_w {
                    continue;
                }
                let h = w / CARD_ASPECT;

                let mut row_ys = [0.0f32; MAX_GRID_SIDE];
                match mode {
                    SplitMode::SplitYOdd => {
                        let top_rows = rows / 2 + 1;
                        for (r, ry) in row_ys[..rows].iter_mut().enumerate() {
                            *ry = if r < top_rows {
                                let d = (top_rows - 1 - r) as f32;
                                cy - c_gap_y / 2.0 - h / 2.0 - d * (h + params.gap)
                            } else {
                                let d = (r - top_rows) as f32;
                                cy + c_gap_y / 2.0 + h / 2.0 + d * (h + params.gap)
                            };
                        }
                    }
                    SplitMode::SplitY | SplitMode::EvenBoth => {
                        let half = rows / 2;
                        for (r, ry) in row_ys[..rows].iter_mut().enumerate() {
                            *ry = if r < half {
                                let d = (half - 1 - r) as f32;
                                cy - c_gap_y / 2.0 - h / 2.0 - d * (h + params.gap)
                            } else {
                                let d = (r - half) as f32;
                                cy + c_gap_y / 2.0 + h / 2.0 + d * (h + params.gap)
                            };
                        }
                    }
                    SplitMode::SplitX | SplitMode::Hollow => {
                        let total_h = rows as f32 * h + (rows - 1) as f32 * params.gap;
                        let top = cy - total_h / 2.0;
                        for (r, ry) in row_ys[..rows].iter_mut().enumerate() {
                            *ry = top + h / 2.0 + r as f32 * (h + params.gap);
                        }
                    }
                }

                let mut candidate = [(cx, cy); THUMBNAILS_PER_PAGE];
                let mut idx = 0usize;
                for (r, &c) in counts[..rows].iter().enumerate() {
                    let y = row_ys[r];
                    let split_row = (hollow && r == rows / 2)
                        || (matches!(mode, SplitMode::SplitX | SplitMode::EvenBoth)
                            && c % 2 == 0
                            && c >= 2);
                    if split_row {
                        let half = c / 2;
                        for i in 0..c {
                            let x = if i < half {
                                let d = (half - 1 - i) as f32;
                                cx - c_gap_x / 2.0 - w / 2.0 - d * (w + params.gap)
                            } else {
                                let d = (i - half) as f32;
                                cx + c_gap_x / 2.0 + w / 2.0 + d * (w + params.gap)
                            };
                            candidate[idx] = (x, y);
                            idx += 1;
                        }
                    } else {
                        let total_w = c as f32 * w + (c - 1) as f32 * params.gap;
                        let left = cx - total_w / 2.0;
                        for i in 0..c {
                            candidate[idx] = (left + w / 2.0 + i as f32 * (w + params.gap), y);
                            idx += 1;
                        }
                    }
                }

                if !validate_candidate(&candidate[..count], w, h, width, height, params) {
                    continue;
                }

                let avg_dist = candidate[..count]
                    .iter()
                    .map(|&(x, y)| (x - cx).hypot(y - cy))
                    .sum::<f32>()
                    / count as f32;

                if w > best_w + 0.5 || ((w - best_w).abs() <= 0.5 && avg_dist < best_avg_dist) {
                    best_w = w;
                    best_avg_dist = avg_dist;
                    best_centers = candidate;
                }
            }
        }
    }

    if best_w <= 0.5 {
        return fallback_positions(width, height, count);
    }

    sort_radially(&mut best_centers[..count], cx, cy);
    (best_w, best_w / CARD_ASPECT, best_centers)
}

fn validate_candidate(
    positions: &[(f32, f32)],
    w: f32,
    h: f32,
    width: f32,
    height: f32,
    params: LayoutParams,
) -> bool {
    let cx = width / 2.0;
    let cy = height / 2.0;
    let hw = w / 2.0;
    let hh = h / 2.0;
    let eps = 0.05;

    for &(x, y) in positions {
        if x - hw < params.margin - eps
            || x + hw > width - params.margin + eps
            || y - hh < params.margin - eps
            || y + hh > height - params.margin_bottom + eps
        {
            return false;
        }
        let dx = ((x - cx).abs() - hw).max(0.0);
        let dy = ((y - cy).abs() - hh).max(0.0);
        if dx.hypot(dy) < params.center_r - eps {
            return false;
        }
    }

    for i in 0..positions.len() {
        let (x1, y1) = positions[i];
        for &(x2, y2) in &positions[i + 1..] {
            if (x1 - x2).abs() < w + params.gap - eps && (y1 - y2).abs() < h + params.gap - eps {
                return false;
            }
        }
    }
    true
}

/// Começa pelo cartão no eixo superior, quando houver, e segue em camadas concêntricas
/// do centro para fora, em sentido horário a partir do topo de cada camada.
fn sort_radially(positions: &mut [(f32, f32)], cx: f32, cy: f32) {
    let n = positions.len();
    if n <= 1 {
        return;
    }
    let max_dx = positions
        .iter()
        .map(|&(x, _)| (x - cx).abs())
        .fold(0.0f32, f32::max)
        .max(1.0);
    let max_dy = positions
        .iter()
        .map(|&(_, y)| (y - cy).abs())
        .fold(0.0f32, f32::max)
        .max(1.0);

    positions.sort_by(|&(ax, ay), &(bx, by)| {
        let ring = |x: f32, y: f32| -> u8 {
            if n <= 8 {
                return 0;
            }
            let r_norm = ((x - cx) / max_dx).hypot((y - cy) / max_dy);
            u8::from(r_norm >= 0.72)
        };
        let angle =
            |x: f32, y: f32| -> f32 { ((y - cy).atan2(x - cx) + FRAC_PI_2).rem_euclid(TAU) };
        ring(ax, ay)
            .cmp(&ring(bx, by))
            .then_with(|| angle(ax, ay).total_cmp(&angle(bx, by)))
    });

    // A pequena tolerância absorve o arredondamento das coordenadas da grade no eixo.
    // O cartão no topo vem primeiro mesmo se estiver no anel externo, sem reordenar os demais.
    let axis_tolerance = 2.0 * cx * f32::EPSILON;
    let top = positions
        .iter()
        .enumerate()
        .filter(|&(_, &(x, y))| y < cy && (x - cx).abs() <= axis_tolerance)
        .max_by(|&(_, &(_, ay)), &(_, &(_, by))| ay.total_cmp(&by))
        .map(|(index, _)| index);
    if let Some(index) = top {
        positions[..=index].rotate_right(1);
    }
}

/// Fallback garantido para telas degeneradas (menores que ~100 px), mantendo dimensões válidas.
fn fallback_positions(
    width: f32,
    height: f32,
    count: usize,
) -> (f32, f32, [(f32, f32); THUMBNAILS_PER_PAGE]) {
    let cx = width / 2.0;
    let cy = height / 2.0;
    let mut centers = [(cx, cy); THUMBNAILS_PER_PAGE];
    let cols = (count as f32).sqrt().ceil().max(1.0) as usize;
    let rows = count.div_ceil(cols).max(1);
    let cell_w = width / cols as f32;
    let cell_h = height / rows as f32;
    let w = (cell_w * 0.85).min(cell_h * 0.85 * CARD_ASPECT).max(0.5);
    let h = (w / CARD_ASPECT).max(0.5);
    for (i, slot) in centers[..count].iter_mut().enumerate() {
        let r = i / cols;
        let c = i % cols;
        *slot = ((c as f32 + 0.5) * cell_w, (r as f32 + 0.5) * cell_h);
    }
    (w, h, centers)
}

#[cfg(test)]
mod tests {
    use super::{ThumbnailLayout, ThumbnailLayoutCache};

    #[test]
    fn layout_cache_only_recomputes_when_count_or_output_change() {
        let cache = ThumbnailLayoutCache::default();
        let first = cache.get(1920.0, 1080.0, 8);
        assert_eq!(cache.computed(), 1);
        // Centenas de movimentos do mouse: mesma página, mesma saída.
        for _ in 0..500 {
            let again = cache.get(1920.0, 1080.0, 8);
            assert_eq!(again.center(3), first.center(3));
        }
        assert_eq!(cache.computed(), 1, "movimento não recalcula o layout");
        cache.get(1920.0, 1080.0, 7);
        assert_eq!(cache.computed(), 2, "mudou o número de janelas");
        cache.get(2560.0, 1440.0, 7);
        assert_eq!(cache.computed(), 3, "mudou a saída");
        cache.get(2560.0, 1440.0, 7);
        assert_eq!(cache.computed(), 3);
    }

    #[test]
    fn cached_layout_matches_a_fresh_one() {
        let cache = ThumbnailLayoutCache::default();
        for count in 1..=20 {
            let cached = cache.get(1366.0, 768.0, count);
            let fresh = ThumbnailLayout::new(1366.0, 768.0, count);
            for i in 0..count {
                assert_eq!(cached.center(i), fresh.center(i));
                assert_eq!(cached.card(i, true), fresh.card(i, true));
            }
        }
    }

    #[test]
    fn newest_thumbnail_starts_at_the_top() {
        let resolutions = [
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
            (1366.0, 768.0),
            (1280.0, 1024.0),
        ];

        let mut failures = Vec::new();
        for (width, height) in resolutions {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                for count in 1..=20 {
                    let layout = ThumbnailLayout::new(width / scale, height / scale, count);
                    let (cx, cy) = layout.midpoint();
                    // Procura o primeiro cartão tocado pelo eixo que sai do centro para cima.
                    let top = (0..count)
                        .map(|index| layout.center(index).1)
                        .filter(|&y| y < cy && layout.pointed((cx, y)).is_some())
                        .max_by(f32::total_cmp)
                        .map_or_else(|| clockwise_start(layout), |y| (cx, y));
                    let pointed = layout.pointed(top);
                    if pointed != Some(0) {
                        failures.push(format!(
                            "{width}×{height}, escala {scale}, {count} janelas: o topo em {top:?} seleciona {pointed:?}; cartão 0 em {:?}",
                            layout.center(0)
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    // Sem cartão no eixo superior, o início continua no primeiro anel, em sentido horário.
    fn clockwise_start(layout: ThumbnailLayout) -> (f32, f32) {
        let (cx, cy) = layout.midpoint();
        let centers: Vec<_> = (0..layout.count())
            .map(|index| layout.center(index))
            .collect();
        let (max_x, max_y) = centers.iter().fold((1.0f64, 1.0f64), |(mx, my), &(x, y)| {
            (
                mx.max(f64::from(x - cx).abs()),
                my.max(f64::from(y - cy).abs()),
            )
        });
        let key = |(x, y): (f32, f32)| {
            let dx = f64::from(x - cx);
            let up = f64::from(cy - y);
            let outer = layout.count() > 8 && (dx / max_x).hypot(up / max_y) >= 0.72;
            let angle = dx.atan2(up).rem_euclid(std::f64::consts::TAU);
            (outer, angle)
        };
        centers
            .into_iter()
            .min_by(|&a, &b| key(a).partial_cmp(&key(b)).unwrap())
            .unwrap()
    }
}
