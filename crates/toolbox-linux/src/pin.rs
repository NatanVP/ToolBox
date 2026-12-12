//! Imagens fixadas na tela: surfaces layer-shell na camada `Overlay`, sem foco de teclado.
//!
//! Limitações conhecidas:
//! - Multi-monitor: cada surface `wlr-layer-shell` fica vinculada ao monitor em que foi criada;
//!   arrastar mantém a imagem dentro desse monitor (não transfere entre monitores).
//! - Empilhamento (z-order): não há "trazer para frente"; a ordem entre imagens fixadas segue a
//!   ordem de criação.
//!
//! Teste manual no KDE Plasma Wayland (sem tocar em `~/.config/toolbox/config.toml` nem no
//! serviço instalado; encerra sozinho ao fechar todas as imagens ou em 60 s):
//! ```bash
//! cargo run -p toolboxd -- pin-check
//! # ou com um PNG próprio:
//! cargo run -p toolboxd -- pin-check /caminho/para/imagem.png
//! ```
//! Autoteste de protocolo no compositor Wayland ativo (abre, move inclusive margem negativa,
//! dá zoom, muda opacidade, abre/fecha menu, testa limite de 8, teto SHM e encerramento):
//! ```bash
//! cargo test -p toolbox-linux live_wayland_probe_pin -- --ignored --nocapture
//! ```
//! Confira na tela:
//! - a imagem abre centrada em escala 1:1 com a escala da tela, com borda fina e sombra no tema;
//! - arrastar com o botão esquerdo move a surface e soltar encerra o arraste (mesmo saindo dela);
//! - a roda vertical muda o tamanho (25 %–400 %); roda horizontal (quando eixo dominante) ou
//!   botão do meio + roda muda a opacidade (20 %–100 %);
//! - clique direito abre o menu (Copiar imagem, Salvar como PNG em `<pasta de imagens>/ToolBox/`,
//!   Opacidade N% — roda vertical em cima ajusta em passos de 10 % e clique alterna 100 % ↔ último
//!   valor —, Fechar, Fechar todas; fecha ao clicar fora, rolar fora ou após 10 s ocioso); duplo
//!   clique fecha;
//! - digitar continua indo para a janela de baixo (sem foco de teclado nem `wl_keyboard`).

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_pointer, delegate_registry,
    delegate_relative_pointer, delegate_seat, delegate_shm,
    output::{OutputHandler, OutputState},
    reexports::protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_v1,
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        pointer::{
            BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, PointerEvent, PointerEventKind, PointerHandler,
        },
        relative_pointer::{RelativeMotionEvent, RelativePointerHandler, RelativePointerState},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use tiny_skia::{
    FillRule, FilterQuality, IntSize, Pixmap, PixmapPaint, PremultipliedColorU8, Transform,
};
use toolbox_core::DaemonEvent;
use toolbox_core::theme::{Rgba, Theme};
use toolbox_radial::Skin;
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_callback, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1 as fmanager, wp_fractional_scale_v1 as fscale,
    },
    viewporter::client::{wp_viewport, wp_viewporter},
};

use crate::clip_widgets::{
    Palette, fill_rect, fill_round, over, paint, rounded, stroke_round, text as label_text,
};

/// Limite de imagens fixadas ao mesmo tempo; a 9ª fecha a mais antiga com aviso.
pub const MAX_PINS: usize = 8;
/// Menor e maior zoom permitido na roda do mouse (25 %–400 %).
pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 4.0;
/// Passo multiplicativo de zoom por clique da roda.
pub const ZOOM_STEP: f32 = 1.1;
/// Menor e maior opacidade permitida (20 %–100 %).
pub const MIN_OPACITY: f32 = 0.20;
pub const MAX_OPACITY: f32 = 1.0;
/// Passo de opacidade por clique no menu ou passo da roda.
pub const OPACITY_STEP: f32 = 0.10;
/// Margem lógica reservada em volta da imagem para a borda fina e a sombra.
pub const PIN_SHADOW_PAD: f32 = 12.0;
/// Maior lado físico absoluto de um buffer (cobre 4K 1:1 com sombra/borda = 3888 px).
pub const MAX_BUFFER_SIDE: u32 = 4096;
/// Teto de um buffer SHM individual (40 MiB: cobre 4K 1:1 com sombra sem reamostrar e limita 400 %).
pub const MAX_SINGLE_BUFFER_BYTES: usize = 40 * 1024 * 1024;
/// Teto total de buffers SHM ativos somados (280 MiB: comporta 8 recortes 4K 1:1 sem expulsão).
pub const MAX_TOTAL_PIN_SHM_BYTES: usize = 280 * 1024 * 1024;
/// Lado mínimo visível da imagem em pixels lógicos.
const MIN_IMAGE_SIDE: f32 = 16.0;
/// Faixa mínima (px lógicos) que sempre fica visível na tela ao mover ou redimensionar.
pub const MIN_VISIBLE_HANDLE: f32 = 32.0;
/// Intervalo máximo e distância máxima de um duplo clique para fechar.
pub const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);
pub const DOUBLE_CLICK_DIST: f64 = 6.0;
/// Movimento mínimo (px lógicos) para um pressionamento contar como arraste em vez de clique.
pub const DRAG_THRESHOLD: f64 = 3.0;
/// Unidades Wayland acumuladas em `axis.absolute` (touchpad) por passo discreto.
pub const WHEEL_STEP_UNITS: f64 = 15.0;
/// Tempo sem interação até o menu de clique direito fechar sozinho (sem timer quando fechado).
pub const MENU_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Deslocamento quando uma nova imagem cairia exatamente em cima de outra.
const CASCADE_STEP: i32 = 24;
/// Tamanho padrão de saída antes de o compositor anunciar o monitor real.
const DEFAULT_OUTPUT: (i32, i32) = (1920, 1080);

/// Medidas lógicas do menu contextual (clique direito).
const MENU_W: f32 = 212.0;
const MENU_PAD_Y: f32 = 6.0;
const MENU_ITEM_H: f32 = 32.0;
const MENU_SEP_H: f32 = 9.0;
const MENU_EDGE_MARGIN: f32 = 8.0;
const MENU_TEXT_SIZE: f32 = 13.0;

/// Limite de memória de trabalho do decodificador PNG (160 MiB: cobre 40 MP RGBA).
const PNG_DECODER_LIMIT: usize = 160 * 1024 * 1024;

/// Opções do menu de clique direito sobre uma imagem fixada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    CopyImage,
    SavePng,
    Opacity,
    Close,
    CloseAll,
}

impl MenuAction {
    pub const ALL: [MenuAction; 5] = [
        MenuAction::CopyImage,
        MenuAction::SavePng,
        MenuAction::Opacity,
        MenuAction::Close,
        MenuAction::CloseAll,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MenuAction::CopyImage => "Copiar imagem",
            MenuAction::SavePng => "Salvar como PNG",
            MenuAction::Opacity => "Opacidade",
            MenuAction::Close => "Fechar",
            MenuAction::CloseAll => "Fechar todas",
        }
    }

    /// Texto exibido na linha do menu; a opção de opacidade inclui o percentual atual.
    pub fn display_label(self, opacity_pct: u8) -> Cow<'static, str> {
        match self {
            MenuAction::Opacity => Cow::Owned(format!("Opacidade {}%", opacity_pct.clamp(20, 100))),
            other => Cow::Borrowed(other.label()),
        }
    }

    /// Opacidade mantém o menu aberto para ajustes com a roda ou alternância por clique.
    pub fn closes_menu(self) -> bool {
        !matches!(self, MenuAction::Opacity)
    }
}

/// Estado puro de geometria e aparência de uma imagem fixada (sem Wayland).
#[derive(Debug, Clone, PartialEq)]
pub struct PinState {
    pub id: u64,
    pub image_px: (u32, u32),
    pub screen_scale: f32,
    pub zoom: f32,
    pub opacity: f32,
    /// Última opacidade abaixo de 100 %, para alternância 100 % ↔ último valor ao clicar no menu.
    pub last_dimmed_opacity: Option<f32>,
    pub x: i32,
    pub y: i32,
    pub output_size: (i32, i32),
    pub user_moved: bool,
}

impl PinState {
    /// Cria o estado inicial centrado em `output_size` em escala 1:1 com `screen_scale`,
    /// deslocando em cascata só se já houver outra imagem exatamente na mesma origem.
    pub fn centered(
        id: u64,
        image_px: (u32, u32),
        screen_scale: f32,
        output_size: (i32, i32),
        existing_origins: &[(i32, i32)],
    ) -> Self {
        let mut state = Self {
            id,
            image_px: (image_px.0.max(1), image_px.1.max(1)),
            screen_scale: sanitize_scale(screen_scale),
            zoom: 1.0,
            opacity: MAX_OPACITY,
            last_dimmed_opacity: None,
            x: 0,
            y: 0,
            output_size: (output_size.0.max(1), output_size.1.max(1)),
            user_moved: false,
        };
        state.center_on_output(existing_origins);
        state
    }

    /// Centraliza na saída atual, evitando sobreposição exata com `existing_origins`.
    pub fn center_on_output(&mut self, existing_origins: &[(i32, i32)]) {
        let (sw, sh) = self.surface_logical_size();
        let base_x = (self.output_size.0 - sw as i32) / 2;
        let base_y = (self.output_size.1 - sh as i32) / 2;
        let mut x = base_x;
        let mut y = base_y;
        for step in 0..=MAX_PINS as i32 {
            let candidate = (base_x + step * CASCADE_STEP, base_y + step * CASCADE_STEP);
            if !existing_origins.contains(&candidate) {
                (x, y) = candidate;
                break;
            }
        }
        self.x = x;
        self.y = y;
        self.clamp_position();
    }

    /// Maior lado físico permitido para este pin: a 100 % ou menos preserva até [`MAX_BUFFER_SIDE`]
    /// (mantendo um recorte 4K exatamente 1:1); acima de 100 % limita a 2× o maior lado da saída
    /// (ou o tamanho base a 100 %, o que for maior) e no máximo [`MAX_BUFFER_SIDE`].
    pub fn max_buffer_side(&self) -> u32 {
        let scale = sanitize_scale(self.screen_scale);
        if self.zoom <= 1.0 + 1e-4 {
            return MAX_BUFFER_SIDE;
        }
        let out_max = self.output_size.0.max(self.output_size.1).max(1) as f32;
        let twice_out = (out_max * scale * 2.0).ceil() as u32;
        let pad_px = (2.0 * PIN_SHADOW_PAD * scale).ceil() as u32;
        let base_side = self.image_px.0.max(self.image_px.1).saturating_add(pad_px);
        twice_out.max(base_side).clamp(128, MAX_BUFFER_SIDE)
    }

    /// Tamanho lógico da imagem (sem a margem de sombra/borda), preservando 1:1 a 100 % (inclusive
    /// em recortes 4K) e aplicando os tetos de lado/buffer acima de 100 %.
    pub fn image_logical_size(&self) -> (f32, f32) {
        let scale = sanitize_scale(self.screen_scale);
        let raw_w = (self.image_px.0 as f32 / scale) * self.zoom;
        let raw_h = (self.image_px.1 as f32 / scale) * self.zoom;
        let side_cap = self.max_buffer_side() as f32;
        let max_logical = (side_cap / scale - 2.0 * PIN_SHADOW_PAD).max(64.0);
        let max_dim = raw_w.max(raw_h);
        let mut factor = if max_dim > max_logical {
            max_logical / max_dim
        } else {
            1.0
        };
        let bw = (raw_w * factor + 2.0 * PIN_SHADOW_PAD) * scale;
        let bh = (raw_h * factor + 2.0 * PIN_SHADOW_PAD) * scale;
        let max_pixels = (MAX_SINGLE_BUFFER_BYTES / 4) as f32;
        if bw * bh > max_pixels && bw > 0.0 && bh > 0.0 {
            factor *= (max_pixels / (bw * bh)).sqrt();
        }
        (
            (raw_w * factor).max(MIN_IMAGE_SIDE),
            (raw_h * factor).max(MIN_IMAGE_SIDE),
        )
    }

    /// Tamanho lógico total da surface (imagem + margem da borda e sombra).
    pub fn surface_logical_size(&self) -> (u32, u32) {
        let (iw, ih) = self.image_logical_size();
        (
            (iw + 2.0 * PIN_SHADOW_PAD).ceil().max(1.0) as u32,
            (ih + 2.0 * PIN_SHADOW_PAD).ceil().max(1.0) as u32,
        )
    }

    /// Dimensões do buffer físico em pixels para a escala atual da tela.
    pub fn buffer_pixel_size(&self) -> (u32, u32) {
        let (sw, sh) = self.surface_logical_size();
        let scale = sanitize_scale(self.screen_scale);
        let cap = self.max_buffer_side();
        (
            ((sw as f32 * scale).ceil() as u32).clamp(1, cap),
            ((sh as f32 * scale).ceil() as u32).clamp(1, cap),
        )
    }

    /// Memória ocupada por `shm_buffers` buffers SHM ARGB8888 nas dimensões atuais.
    pub fn buffer_bytes(&self, shm_buffers: usize) -> usize {
        let (bw, bh) = self.buffer_pixel_size();
        (bw as usize)
            .saturating_mul(bh as usize)
            .saturating_mul(4)
            .saturating_mul(shm_buffers)
    }

    /// Estimativa de memória total deste pin (PNG + pixmap decodificado + buffers SHM).
    pub fn estimated_memory_bytes(&self, png_len: usize, shm_buffers: usize) -> usize {
        let decoded = (self.image_px.0 as usize)
            .saturating_mul(self.image_px.1 as usize)
            .saturating_mul(4);
        png_len
            .saturating_add(decoded)
            .saturating_add(self.buffer_bytes(shm_buffers))
    }

    /// Aceita o tamanho real da saída apenas no primeiro `surface_enter`; entradas em monitores
    /// vizinhos durante o arraste são ignoradas para não deslocar nem cancelar o arraste.
    pub fn accept_initial_output(
        &mut self,
        already_bound: bool,
        new_output: (i32, i32),
        existing_origins: &[(i32, i32)],
    ) -> bool {
        if already_bound || new_output.0 <= 0 || new_output.1 <= 0 || new_output == self.output_size
        {
            return false;
        }
        self.output_size = new_output;
        if !self.user_moved {
            self.center_on_output(existing_origins);
        } else {
            self.clamp_position();
        }
        true
    }

    /// Região lógica clicável: a imagem e 2 px de folga para a borda (a sombra deixa cliques
    /// passarem para a janela de baixo).
    pub fn input_rect(&self) -> (i32, i32, i32, i32) {
        let (iw, ih) = self.image_logical_size();
        let x = (PIN_SHADOW_PAD - 2.0).floor().max(0.0) as i32;
        let y = (PIN_SHADOW_PAD - 2.0).floor().max(0.0) as i32;
        let w = (iw + 4.0).ceil().max(1.0) as i32;
        let h = (ih + 4.0).ceil().max(1.0) as i32;
        (x, y, w, h)
    }

    /// Ajusta o zoom por `up_steps` (+1 aumenta, -1 reduz), mantendo o ponto sob o ponteiro
    /// (ou o centro, se `None`) parado na tela.
    pub fn apply_zoom(&mut self, up_steps: i32, anchor_local: Option<(f64, f64)>) -> bool {
        self.apply_zoom_with_budget(up_steps, anchor_local, MAX_SINGLE_BUFFER_BYTES)
    }

    /// Como [`Self::apply_zoom`], mas recusa aumento que ultrapasse `max_buffer_bytes` (redução
    /// continua sempre permitida).
    pub fn apply_zoom_with_budget(
        &mut self,
        up_steps: i32,
        anchor_local: Option<(f64, f64)>,
        max_buffer_bytes: usize,
    ) -> bool {
        if up_steps == 0 {
            return false;
        }
        let target = (self.zoom * ZOOM_STEP.powi(up_steps)).clamp(MIN_ZOOM, MAX_ZOOM);
        let snapped = if (target - 1.0).abs() < 0.01 {
            1.0
        } else {
            target
        };
        if (snapped - self.zoom).abs() < 1e-5 {
            return false;
        }
        let old_buf = self.buffer_bytes(1);
        let (old_w, old_h) = self.image_logical_size();
        let mut candidate = self.clone();
        candidate.zoom = snapped;
        let new_buf = candidate.buffer_bytes(1);
        if up_steps > 0 && new_buf > max_buffer_bytes && new_buf > old_buf {
            return false;
        }
        let (rx, ry) = match anchor_local {
            Some((ax, ay)) => (
                ((ax as f32 - PIN_SHADOW_PAD) / old_w).clamp(0.0, 1.0),
                ((ay as f32 - PIN_SHADOW_PAD) / old_h).clamp(0.0, 1.0),
            ),
            None => (0.5, 0.5),
        };
        self.zoom = snapped;
        let (new_w, new_h) = self.image_logical_size();
        self.x += ((old_w - new_w) * rx).round() as i32;
        self.y += ((old_h - new_h) * ry).round() as i32;
        self.clamp_position();
        true
    }

    /// Opacidade atual em percentual inteiro (20–100).
    pub fn opacity_pct(&self) -> u8 {
        (self.opacity * 100.0).round().clamp(20.0, 100.0) as u8
    }

    /// Ajusta a opacidade em passos de 10 % entre 20 % e 100 %.
    pub fn apply_opacity(&mut self, up_steps: i32) -> bool {
        if up_steps == 0 {
            return false;
        }
        let raw = self.opacity + up_steps as f32 * OPACITY_STEP;
        // Arredonda para centésimos para evitar acúmulo de erro de ponto flutuante.
        let next = ((raw * 100.0).round() / 100.0).clamp(MIN_OPACITY, MAX_OPACITY);
        if (next - self.opacity).abs() < 1e-4 {
            return false;
        }
        self.opacity = next;
        if next < MAX_OPACITY - 1e-4 {
            self.last_dimmed_opacity = Some(next);
        }
        true
    }

    /// Alterna entre 100 % e o último valor de opacidade menor que 100 % (sem efeito se ainda não
    /// houve redução).
    pub fn toggle_opacity(&mut self) -> bool {
        if self.opacity < MAX_OPACITY - 1e-4 {
            self.last_dimmed_opacity = Some(self.opacity);
            self.opacity = MAX_OPACITY;
            return true;
        }
        if let Some(prev) = self.last_dimmed_opacity {
            let target = ((prev * 100.0).round() / 100.0).clamp(MIN_OPACITY, MAX_OPACITY);
            if target < MAX_OPACITY - 1e-4 {
                self.opacity = target;
                return true;
            }
        }
        false
    }

    /// Atualiza a escala da tela preservando o centro visual da imagem.
    pub fn set_screen_scale(&mut self, new_scale: f32) -> bool {
        let next = sanitize_scale(new_scale);
        if (next - self.screen_scale).abs() < 1e-4 {
            return false;
        }
        let (old_sw, old_sh) = self.surface_logical_size();
        self.screen_scale = next;
        let (new_sw, new_sh) = self.surface_logical_size();
        self.x += (old_sw as i32 - new_sw as i32) / 2;
        self.y += (old_sh as i32 - new_sh as i32) / 2;
        self.clamp_position();
        true
    }

    /// Garante que pelo menos [`MIN_VISIBLE_HANDLE`] px da imagem continuem acessíveis na tela.
    pub fn clamp_position(&mut self) {
        let (x, y) = self.clamp_coords(self.x, self.y);
        self.x = x;
        self.y = y;
    }

    /// Versão pura de [`Self::clamp_position`] para limitar destinos durante o arraste.
    pub fn clamp_coords(&self, x: i32, y: i32) -> (i32, i32) {
        let (sw, sh) = self.surface_logical_size();
        let pad = PIN_SHADOW_PAD.round() as i32;
        let handle = MIN_VISIBLE_HANDLE.round() as i32;
        let min_x = handle - (sw as i32 - pad);
        let max_x = self.output_size.0 - pad - handle;
        let min_y = handle - (sh as i32 - pad);
        let max_y = self.output_size.1 - pad - handle;
        (
            x.clamp(min_x.min(max_x), min_x.max(max_x)),
            y.clamp(min_y.min(max_y), min_y.max(max_y)),
        )
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.1 {
        scale.clamp(0.5, 8.0)
    } else {
        1.0
    }
}

/// Escala efetiva a partir do protocolo `wp_fractional_scale` (em 1/120): fracionária com
/// `wp_viewport`, ou teto inteiro sem ele (exigido por `wl_surface::set_buffer_scale`).
pub fn effective_pin_scale(scale120: u32, has_viewport: bool) -> f32 {
    let s120 = scale120.max(1);
    if has_viewport {
        sanitize_scale(s120 as f32 / 120.0)
    } else {
        sanitize_scale(s120.div_ceil(120).max(1) as f32)
    }
}

/// Margem confirmada para envio ao compositor junto com o número de sequência da barreira `sync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragCommit {
    pub origin: (i32, i32),
    pub seq: u64,
}

/// Modo de origem dos movimentos durante o arraste.
#[derive(Debug, Clone, PartialEq)]
enum DragMode {
    /// Preferido (`zwp_relative_pointer_v1`): soma deltas relativos puros sobre `start_origin`,
    /// independente do atraso com que o compositor rearranja a layer-shell.
    Relative {
        start_origin: (i32, i32),
        accumulated: (f64, f64),
    },
    /// Fallback quando o compositor não expõe `zwp_relative_pointer_v1`: usa coordenadas locais
    /// com barreira `wl_display.sync`.
    Local {
        grab_local: (f64, f64),
        acked_origin: (i32, i32),
    },
}

/// Estado puro do arraste: usa deltas relativos (`zwp_relative_pointer_v1`) quando disponíveis
/// — acompanhando o cursor com exatidão sob qualquer atraso do compositor — e cai para
/// coordenadas locais com barreira `sync` quando o protocolo não existe.
#[derive(Debug, Clone, PartialEq)]
pub struct DragState {
    pub pin_id: u64,
    mode: DragMode,
    pub committed_origin: (i32, i32),
    pending_sync: Option<u64>,
    next_seq: u64,
    pub pending_origin: Option<(i32, i32)>,
    pub moved: bool,
}

impl DragState {
    /// Inicia arraste em modo relativo (`zwp_relative_pointer_v1`).
    pub fn start_relative(pin_id: u64, origin: (i32, i32)) -> Self {
        Self {
            pin_id,
            mode: DragMode::Relative {
                start_origin: origin,
                accumulated: (0.0, 0.0),
            },
            committed_origin: origin,
            pending_sync: None,
            next_seq: 1,
            pending_origin: None,
            moved: false,
        }
    }

    /// Inicia arraste em modo fallback local (sem `zwp_relative_pointer_v1`).
    pub fn start(pin_id: u64, origin: (i32, i32), grab_local: (f64, f64)) -> Self {
        Self {
            pin_id,
            mode: DragMode::Local {
                grab_local,
                acked_origin: origin,
            },
            committed_origin: origin,
            pending_sync: None,
            next_seq: 1,
            pending_origin: None,
            moved: false,
        }
    }

    pub fn is_relative(&self) -> bool {
        matches!(self.mode, DragMode::Relative { .. })
    }

    pub fn sync_pending(&self) -> bool {
        self.pending_sync.is_some()
    }

    fn commit(&mut self, origin: (i32, i32)) -> DragCommit {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.committed_origin = origin;
        self.pending_sync = Some(seq);
        DragCommit { origin, seq }
    }

    fn schedule_target(&mut self, target: (i32, i32)) -> Option<DragCommit> {
        if self.pending_sync.is_some() {
            self.pending_origin = Some(target);
            None
        } else if target != self.committed_origin {
            Some(self.commit(target))
        } else {
            None
        }
    }

    /// Processa um delta relativo (`zwp_relative_pointer_v1`): soma sobre `start_origin` e usa
    /// `sync` apenas para limitar a cadência de commits ao compositor.
    pub fn on_relative_motion<F>(&mut self, delta: (f64, f64), clamp: F) -> Option<DragCommit>
    where
        F: Fn(i32, i32) -> (i32, i32),
    {
        if !delta.0.is_finite() || !delta.1.is_finite() {
            return None;
        }
        let DragMode::Relative {
            start_origin,
            accumulated,
        } = &mut self.mode
        else {
            return None;
        };
        accumulated.0 += delta.0;
        accumulated.1 += delta.1;
        if !self.moved && accumulated.0.hypot(accumulated.1) < DRAG_THRESHOLD {
            return None;
        }
        self.moved = true;
        let target = clamp(
            start_origin.0 + accumulated.0.round() as i32,
            start_origin.1 + accumulated.1.round() as i32,
        );
        self.schedule_target(target)
    }

    /// Processa movimento nas coordenadas locais da surface (fallback sem `zwp_relative_pointer_v1`).
    pub fn on_motion<F>(&mut self, local: (f64, f64), clamp: F) -> Option<DragCommit>
    where
        F: Fn(i32, i32) -> (i32, i32),
    {
        let DragMode::Local {
            grab_local,
            acked_origin,
        } = self.mode
        else {
            return None;
        };
        let dx = local.0 - grab_local.0;
        let dy = local.1 - grab_local.1;
        if !self.moved && dx.hypot(dy) < DRAG_THRESHOLD {
            return None;
        }
        self.moved = true;
        let target = clamp(
            acked_origin.0 + dx.round() as i32,
            acked_origin.1 + dy.round() as i32,
        );
        self.schedule_target(target)
    }

    /// Chamado quando o `wl_display.sync` da sequência `seq` retorna: ignora callbacks atrasados;
    /// na sequência esperada, libera o próximo commit pendente (e no fallback avança `acked_origin`).
    pub fn on_sync_done(&mut self, seq: u64) -> Option<DragCommit> {
        if self.pending_sync != Some(seq) {
            return None;
        }
        if let DragMode::Local { acked_origin, .. } = &mut self.mode {
            *acked_origin = self.committed_origin;
        }
        self.pending_sync = None;
        if let Some(next) = self.pending_origin.take()
            && next != self.committed_origin
        {
            return Some(self.commit(next));
        }
        None
    }

    /// Ao soltar o botão esquerdo, devolve o último destino pendente (se ainda não foi enviado).
    pub fn finish(mut self) -> Option<(i32, i32)> {
        self.pending_origin
            .take()
            .filter(|&next| next != self.committed_origin)
    }
}

/// Coleção ordenada de imagens fixadas com teto [`MAX_PINS`].
#[derive(Debug)]
pub struct PinBoard<T> {
    items: Vec<(u64, T)>,
}

impl<T> Default for PinBoard<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<T> PinBoard<T> {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Insere um item; se já houver [`MAX_PINS`], remove e devolve o mais antigo (índice 0).
    pub fn insert(&mut self, id: u64, item: T) -> Option<(u64, T)> {
        let evicted = if self.items.len() >= MAX_PINS {
            self.pop_oldest()
        } else {
            None
        };
        self.items.push((id, item));
        evicted
    }

    pub fn pop_oldest(&mut self) -> Option<(u64, T)> {
        if self.items.is_empty() {
            None
        } else {
            Some(self.items.remove(0))
        }
    }

    pub fn remove(&mut self, id: u64) -> Option<T> {
        let idx = self.items.iter().position(|(k, _)| *k == id)?;
        let (_, item) = self.items.remove(idx);
        if self.items.is_empty() {
            self.items.shrink_to_fit();
        }
        Some(item)
    }

    pub fn clear(&mut self) -> Vec<T> {
        let drained: Vec<T> = self.items.drain(..).map(|(_, v)| v).collect();
        self.items.shrink_to_fit();
        drained
    }

    pub fn iter(&self) -> impl Iterator<Item = &(u64, T)> {
        self.items.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut (u64, T)> {
        self.items.iter_mut()
    }

    pub fn get(&self, id: u64) -> Option<&T> {
        self.items.iter().find(|(k, _)| *k == id).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut T> {
        self.items
            .iter_mut()
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v)
    }
}

/// Detector puro de duplo clique para fechar uma imagem fixada.
#[derive(Debug, Default)]
pub struct ClickTracker {
    last: Option<(u64, (f64, f64), Instant)>,
}

impl ClickTracker {
    pub fn register(&mut self, pin_id: u64, pos: (f64, f64), now: Instant) -> bool {
        let is_double = self.last.is_some_and(|(last_id, last_pos, at)| {
            last_id == pin_id
                && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
                && (pos.0 - last_pos.0).hypot(pos.1 - last_pos.1) <= DOUBLE_CLICK_DIST
        });
        if is_double {
            self.last = None;
            true
        } else {
            self.last = Some((pin_id, pos, now));
            false
        }
    }

    pub fn clear(&mut self) {
        self.last = None;
    }
}

/// Posição e área de clique do menu contextual (clique direito).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenuLayout {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ContextMenuLayout {
    pub fn place(click: (f32, f32), output: (f32, f32)) -> Self {
        let w = MENU_W;
        let h = 2.0 * MENU_PAD_Y + 5.0 * MENU_ITEM_H + 2.0 * MENU_SEP_H;
        let max_x = (output.0 - w - MENU_EDGE_MARGIN).max(0.0);
        let max_y = (output.1 - h - MENU_EDGE_MARGIN).max(0.0);
        let x = if click.0 + w + MENU_EDGE_MARGIN <= output.0 {
            click.0.max(MENU_EDGE_MARGIN).min(max_x)
        } else {
            (click.0 - w).clamp(0.0, max_x)
        };
        let y = if click.1 + h + MENU_EDGE_MARGIN <= output.1 {
            click.1.max(MENU_EDGE_MARGIN).min(max_y)
        } else {
            (click.1 - h).clamp(0.0, max_y)
        };
        Self {
            x: x.round(),
            y: y.round(),
            w,
            h,
        }
    }

    fn item_y_bounds(&self, action: MenuAction) -> (f32, f32) {
        let top = match action {
            MenuAction::CopyImage => MENU_PAD_Y,
            MenuAction::SavePng => MENU_PAD_Y + MENU_ITEM_H,
            MenuAction::Opacity => MENU_PAD_Y + 2.0 * MENU_ITEM_H + MENU_SEP_H,
            MenuAction::Close => MENU_PAD_Y + 3.0 * MENU_ITEM_H + 2.0 * MENU_SEP_H,
            MenuAction::CloseAll => MENU_PAD_Y + 4.0 * MENU_ITEM_H + 2.0 * MENU_SEP_H,
        };
        (top, top + MENU_ITEM_H)
    }

    fn separator_ys(&self) -> [f32; 2] {
        [
            MENU_PAD_Y + 2.0 * MENU_ITEM_H + MENU_SEP_H / 2.0,
            MENU_PAD_Y + 3.0 * MENU_ITEM_H + MENU_SEP_H + MENU_SEP_H / 2.0,
        ]
    }

    /// Indica se `(x, y)` cai dentro do cartão do menu (inclusive margens internas e divisórias).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        let lx = x - self.x;
        let ly = y - self.y;
        lx >= 0.0 && ly >= 0.0 && lx < self.w && ly < self.h
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<MenuAction> {
        if !self.contains(x, y) {
            return None;
        }
        let ly = y - self.y;
        for action in MenuAction::ALL {
            let (y0, y1) = self.item_y_bounds(action);
            if ly >= y0 && ly < y1 {
                return Some(action);
            }
        }
        None
    }
}

/// Prazo em ms para `poll(2)` enquanto o menu contextual está aberto; `None` quando fechado
/// (garante zero timers periódicos com o menu fechado).
pub fn menu_poll_timeout_ms(deadline: Option<Instant>, now: Instant) -> Option<i32> {
    deadline.map(|at| {
        at.saturating_duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32
    })
}

/// Resultado de um evento de roda/touchpad enquanto o menu contextual está aberto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAxisOutcome {
    /// Rolagem fora do cartão: fechar o menu.
    CloseMenu,
    /// Rolagem sobre o cartão (ou acúmulo parcial no touchpad sobre Opacidade): manter aberto e
    /// reiniciar o prazo de ociosidade.
    KeepOpen,
    /// Roda vertical sobre a linha de opacidade produziu `steps` passos (+ aumenta, - reduz).
    ChangeOpacity(i32),
    /// Evento sem rolagem relevante (ex.: ruído mínimo fora do cartão).
    Ignore,
}

/// Resolve um evento `wl_pointer.axis` sobre a surface do menu contextual.
pub fn resolve_menu_axis(
    layout: &ContextMenuLayout,
    pos: (f32, f32),
    vertical: (i32, f64),
    horizontal: (i32, f64),
    wheel_v: &mut WheelAccumulator,
) -> MenuAxisOutcome {
    let any_motion = vertical.0 != 0
        || horizontal.0 != 0
        || (vertical.1.is_finite() && vertical.1 != 0.0)
        || (horizontal.1.is_finite() && horizontal.1 != 0.0);
    if !layout.contains(pos.0, pos.1) {
        wheel_v.reset();
        let has_scroll = vertical.0 != 0
            || horizontal.0 != 0
            || (vertical.1.is_finite() && vertical.1.abs() >= 1.0)
            || (horizontal.1.is_finite() && horizontal.1.abs() >= 1.0);
        return if has_scroll {
            MenuAxisOutcome::CloseMenu
        } else {
            MenuAxisOutcome::Ignore
        };
    }
    if layout.hit(pos.0, pos.1) == Some(MenuAction::Opacity) {
        let steps = wheel_v.push(vertical.0, vertical.1);
        if steps != 0 {
            return MenuAxisOutcome::ChangeOpacity(steps);
        }
        return if any_motion {
            MenuAxisOutcome::KeepOpen
        } else {
            MenuAxisOutcome::Ignore
        };
    }
    wheel_v.reset();
    if any_motion {
        MenuAxisOutcome::KeepOpen
    } else {
        MenuAxisOutcome::Ignore
    }
}

/// Efeito aplicado ao estado do pin e do menu após um evento de roda no menu contextual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuAxisEffect {
    pub close_menu: bool,
    pub pin_dirty: bool,
    pub menu_dirty: bool,
}

/// Aplica o efeito completo de um evento de roda sobre o menu contextual no estado da imagem e do
/// menu (opacidade, prazo de 10 s e flags de redesenho).
#[allow(clippy::too_many_arguments)] // estado puro desacoplado das surfaces Wayland para teste
pub fn apply_menu_axis_effect(
    pin: &mut PinState,
    menu_opacity_pct: &mut u8,
    menu_deadline: &mut Instant,
    menu_wheel_v: &mut WheelAccumulator,
    layout: &ContextMenuLayout,
    pos: (f32, f32),
    vertical: (i32, f64),
    horizontal: (i32, f64),
    now: Instant,
) -> MenuAxisEffect {
    match resolve_menu_axis(layout, pos, vertical, horizontal, menu_wheel_v) {
        MenuAxisOutcome::CloseMenu => MenuAxisEffect {
            close_menu: true,
            pin_dirty: false,
            menu_dirty: false,
        },
        MenuAxisOutcome::KeepOpen => {
            *menu_deadline = now + MENU_IDLE_TIMEOUT;
            MenuAxisEffect {
                close_menu: false,
                pin_dirty: false,
                menu_dirty: false,
            }
        }
        MenuAxisOutcome::ChangeOpacity(steps) => {
            *menu_deadline = now + MENU_IDLE_TIMEOUT;
            let pin_dirty = pin.apply_opacity(steps);
            let pct = pin.opacity_pct();
            let menu_dirty = pin_dirty || *menu_opacity_pct != pct;
            *menu_opacity_pct = pct;
            MenuAxisEffect {
                close_menu: false,
                pin_dirty,
                menu_dirty,
            }
        }
        MenuAxisOutcome::Ignore => MenuAxisEffect {
            close_menu: false,
            pin_dirty: false,
            menu_dirty: false,
        },
    }
}

/// Acumulador de eventos de roda Wayland: converte `discrete` direto em passos e acumula
/// `absolute` (touchpad) até [`WHEEL_STEP_UNITS`] por passo, zerando ao inverter a direção.
#[derive(Debug, Default, Clone, Copy)]
pub struct WheelAccumulator {
    remainder: f64,
}

impl WheelAccumulator {
    /// Devolve passos positivos para o sentido negativo do eixo (ex.: roda vertical para cima)
    /// e negativos para o sentido positivo.
    pub fn push(&mut self, discrete: i32, absolute: f64) -> i32 {
        if discrete != 0 {
            self.remainder = 0.0;
            return discrete.saturating_neg();
        }
        if !absolute.is_finite() || absolute == 0.0 {
            return 0;
        }
        if self.remainder != 0.0 && self.remainder.signum() != absolute.signum() {
            self.remainder = 0.0;
        }
        self.remainder += absolute;
        let down = (self.remainder / WHEEL_STEP_UNITS).trunc() as i32;
        if down != 0 {
            self.remainder -= f64::from(down) * WHEEL_STEP_UNITS;
        }
        down.saturating_neg()
    }

    pub fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

/// Ação escolhida a partir de um evento `wl_pointer.axis` sobre uma imagem fixada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisIntent {
    Zoom(i32),
    Opacity(i32),
}

/// Resolve um evento de roda/touchpad escolhendo o eixo dominante para que rolagem diagonal no
/// touchpad não vaze do eixo vertical para opacidade (ou vice-versa).
pub fn resolve_pin_axis(
    vertical: (i32, f64),
    horizontal: (i32, f64),
    middle_held: bool,
    wheel_v: &mut WheelAccumulator,
    wheel_h: &mut WheelAccumulator,
) -> Option<AxisIntent> {
    let mag = |(discrete, absolute): (i32, f64)| -> f64 {
        if discrete != 0 {
            f64::from(discrete.abs()) * WHEEL_STEP_UNITS
        } else if absolute.is_finite() {
            absolute.abs()
        } else {
            0.0
        }
    };
    let v_mag = mag(vertical);
    let h_mag = mag(horizontal);
    if v_mag == 0.0 && h_mag == 0.0 {
        return None;
    }
    if middle_held {
        if v_mag > 0.0 {
            let up = wheel_v.push(vertical.0, vertical.1);
            if up != 0 {
                return Some(AxisIntent::Opacity(up));
            }
        }
        return None;
    }
    if v_mag >= h_mag {
        if h_mag > 0.0 {
            wheel_h.reset();
        }
        let up = wheel_v.push(vertical.0, vertical.1);
        (up != 0).then_some(AxisIntent::Zoom(up))
    } else {
        if v_mag > 0.0 {
            wheel_v.reset();
        }
        // Roda horizontal: direita (+discrete/+absolute) aumenta opacidade; esquerda reduz.
        let up = wheel_h.push(horizontal.0, horizontal.1).saturating_neg();
        (up != 0).then_some(AxisIntent::Opacity(up))
    }
}

/// Decodifica PNG validado ([`crate::capture::validate_png`]) para `Pixmap` RGBA pré-multiplicado.
pub fn decode_png(bytes: &[u8]) -> Result<Pixmap, String> {
    crate::capture::validate_png(bytes).map_err(|e| e.message().to_owned())?;
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    decoder.set_limits(png::Limits {
        bytes: PNG_DECODER_LIMIT,
    });
    let mut reader = decoder
        .read_info()
        .map_err(|_| "falha ao ler cabeçalho PNG".to_owned())?;
    let (color, depth) = reader.output_color_type();
    if depth != png::BitDepth::Eight {
        return Err("profundidade de cor PNG não suportada".into());
    }
    let buf_size = reader.output_buffer_size();
    if buf_size == 0 || buf_size > PNG_DECODER_LIMIT {
        return Err("imagem PNG excede o limite de memória".into());
    }
    let mut raw = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|_| "falha ao decodificar pixels PNG".to_owned())?;
    let w = info.width;
    let h = info.height;
    let size = IntSize::from_wh(w, h).ok_or_else(|| "dimensões PNG inválidas".to_owned())?;
    let pixel_count = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| "dimensões PNG excedem limite".to_owned())?;
    let mut premul = Vec::with_capacity(pixel_count * 4);
    let src = &raw[..info.buffer_size()];
    match color {
        png::ColorType::Rgba => {
            for px in src.as_chunks::<4>().0.iter().take(pixel_count) {
                push_premul(&mut premul, px[0], px[1], px[2], px[3]);
            }
        }
        png::ColorType::Rgb => {
            for px in src.as_chunks::<3>().0.iter().take(pixel_count) {
                push_premul(&mut premul, px[0], px[1], px[2], 255);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in src.as_chunks::<2>().0.iter().take(pixel_count) {
                push_premul(&mut premul, px[0], px[0], px[0], px[1]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in src.iter().take(pixel_count) {
                push_premul(&mut premul, g, g, g, 255);
            }
        }
        png::ColorType::Indexed => return Err("formato PNG indexado não expandido".into()),
    }
    Pixmap::from_vec(premul, size).ok_or_else(|| "falha ao montar pixmap da imagem".into())
}

fn push_premul(out: &mut Vec<u8>, r: u8, g: u8, b: u8, a: u8) {
    let c = PremultipliedColorU8::from_rgba(
        ((u16::from(r) * u16::from(a) + 127) / 255) as u8,
        ((u16::from(g) * u16::from(a) + 127) / 255) as u8,
        ((u16::from(b) * u16::from(a) + 127) / 255) as u8,
        a,
    )
    .unwrap_or(PremultipliedColorU8::TRANSPARENT);
    out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
}

/// Renderiza a imagem fixada (sombra suave, borda fina do tema e imagem escalada com opacidade).
pub fn render_pin(image: &Pixmap, state: &PinState, skin: &Skin) -> Option<Pixmap> {
    let (bw, bh) = state.buffer_pixel_size();
    let mut pix = Pixmap::new(bw, bh)?;
    let scale = sanitize_scale(state.screen_scale);
    let (iw, ih) = state.image_logical_size();
    let opacity = state.opacity.clamp(MIN_OPACITY, MAX_OPACITY);
    let tokens = &skin.theme().window;
    let pad = PIN_SHADOW_PAD;

    // Sombra em camadas suaves só FORA da imagem: com opacidade < 100 % (ou PNG transparente),
    // a sombra atrás da imagem não pode vazar nem escurecer o conteúdo.
    let black = Rgba::new(0, 0, 0, 255);
    let outside = tiny_skia::Mask::new(bw, bh).and_then(|mut mask| {
        let rect = tiny_skia::Rect::from_xywh(pad * scale, pad * scale, iw * scale, ih * scale)?;
        let path = tiny_skia::PathBuilder::from_rect(rect);
        mask.fill_path(&path, FillRule::Winding, false, Transform::identity());
        mask.invert();
        Some(mask)
    });
    let hard = &tokens.shadow;
    if hard.is_visible() {
        // Sombra dura do tema (Memphis, Pixel, Bauhaus…), limitada ao espaço da moldura.
        let (dx, dy) = (
            hard.x.clamp(-(pad - 2.0), pad - 2.0),
            hard.y.clamp(-(pad - 2.0), pad - 2.0),
        );
        let color = hard.color.get(0).copied().unwrap_or(black);
        if let Some(path) = rounded(
            (pad + dx) * scale,
            (pad + dy) * scale,
            iw * scale,
            ih * scale,
            (tokens.radius.min(8.0)) * scale,
        ) {
            pix.fill_path(
                &path,
                &paint(color, opacity),
                FillRule::Winding,
                Transform::identity(),
                outside.as_ref(),
            );
        }
    } else {
        for (spread, dy, alpha) in [
            (6.0, 4.0, 0.08),
            (4.0, 3.0, 0.12),
            (2.0, 2.0, 0.16),
            (0.5, 1.0, 0.18),
        ] {
            if let Some(path) = rounded(
                (pad - spread) * scale,
                (pad - spread + dy) * scale,
                (iw + 2.0 * spread) * scale,
                (ih + 2.0 * spread) * scale,
                (spread + 2.0).min(8.0) * scale,
            ) {
                pix.fill_path(
                    &path,
                    &paint(black, alpha * opacity),
                    FillRule::Winding,
                    Transform::identity(),
                    outside.as_ref(),
                );
            }
        }
    }

    // Imagem escalada dentro da moldura (sem cortar nenhum pixel do recorte).
    let sx = (iw * scale) / image.width() as f32;
    let sy = (ih * scale) / image.height() as f32;
    let quality = if (sx - 1.0).abs() < 1e-3 && (sy - 1.0).abs() < 1e-3 {
        FilterQuality::Nearest
    } else {
        FilterQuality::Bilinear
    };
    let transform = Transform::from_scale(sx, sy).post_translate(pad * scale, pad * scale);
    let pix_paint = PixmapPaint {
        opacity,
        quality,
        ..PixmapPaint::default()
    };
    pix.draw_pixmap(0, 0, image.as_ref(), &pix_paint, transform, None);

    // Borda na largura do tema, envolvendo a imagem pelo lado de fora.
    let bw = tokens.border_width.clamp(1.0, pad / 2.0);
    stroke_round(
        &mut pix,
        (pad - bw / 2.0, pad - bw / 2.0, iw + bw, ih + bw),
        2.0,
        tokens.border,
        opacity,
        bw,
        scale,
    );
    Some(pix)
}

/// Renderiza o menu contextual (clique direito) no tema atual.
pub fn render_context_menu(
    layout: &ContextMenuLayout,
    hover: Option<MenuAction>,
    opacity_pct: u8,
    scale: f32,
    skin: &Skin,
) -> Option<Pixmap> {
    let s = sanitize_scale(scale);
    let pw = (layout.w * s).ceil().max(1.0) as u32;
    let ph = (layout.h * s).ceil().max(1.0) as u32;
    let mut pix = Pixmap::new(pw, ph)?;
    let tokens = &skin.theme().window;
    let p = Palette::new(tokens);
    let radius = tokens.radius.clamp(6.0, 12.0);

    // Fundo e borda do cartão do menu.
    crate::clip_widgets::panel(&mut pix, layout.w, layout.h, tokens, radius, s);

    // Divisórias entre ações da imagem, opacidade e ações de fechar.
    for sep_y in layout.separator_ys() {
        fill_rect(&mut pix, (8.0, sep_y, layout.w - 16.0, 1.0), p.line, 1.0, s);
    }

    for action in MenuAction::ALL {
        let (y0, _) = layout.item_y_bounds(action);
        let is_hover = hover == Some(action);
        if is_hover {
            fill_round(
                &mut pix,
                (5.0, y0 + 2.0, layout.w - 10.0, MENU_ITEM_H - 4.0),
                (radius - 2.0).max(4.0),
                tokens.highlight,
                0.18,
                s,
            );
        }
        let fg = if is_hover {
            let back = over(tokens.highlight, p.bg, 0.18);
            crate::clip_widgets::legible(tokens.text, back)
        } else {
            p.text
        };
        let label = action.display_label(opacity_pct);
        label_text(
            &mut pix,
            skin,
            &label,
            (14.0, y0 + MENU_ITEM_H / 2.0 + 4.5),
            MENU_TEXT_SIZE,
            fg,
            1.0,
            layout.w - 28.0,
            s,
        );
    }
    Some(pix)
}

// ------------------------------------------------------------------------------ runtime Wayland

/// Motivo pelo qual uma imagem antiga foi fechada ao fixar uma nova.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinEviction {
    None,
    /// Já havia [`MAX_PINS`] (8) imagens abertas.
    LimitReached,
    /// O teto de buffers SHM ativos ([`MAX_TOTAL_PIN_SHM_BYTES`]) foi atingido.
    MemoryBudget,
}

/// Resultado da criação de uma imagem fixada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinAdded {
    pub id: u64,
    pub eviction: PinEviction,
}

impl PinAdded {
    pub fn evicted_oldest(&self) -> bool {
        self.eviction != PinEviction::None
    }
}

/// Erro ao abrir uma imagem fixada (distingue imagem inválida de serviço/prazo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    InvalidImage(String),
    Unavailable,
    Timeout,
}

impl std::fmt::Display for PinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidImage(msg) => f.write_str(msg),
            Self::Unavailable => f.write_str("serviço de imagens fixadas indisponível"),
            Self::Timeout => f.write_str("tempo esgotado ao abrir imagem fixada"),
        }
    }
}

impl std::error::Error for PinError {}

/// Retornos de integração das ações do menu de clique direito (execução fora da thread Wayland).
pub struct PinCallbacks {
    pub copy_png: Arc<dyn Fn(Vec<u8>) -> io::Result<()> + Send + Sync>,
    pub save_png:
        Arc<dyn Fn(Vec<u8>) -> Result<String, crate::capture::CaptureError> + Send + Sync>,
    /// `Ok(msg)` = aviso informativo na pílula; `Err(msg)` = aviso de falha.
    pub on_notice: Arc<dyn Fn(Result<String, String>) + Send + Sync>,
    /// Canal de eventos do daemon para reportar [`DaemonEvent::IntegrationError`] sem derrubá-lo.
    pub events: Option<Sender<DaemonEvent>>,
    /// Opcional: disparado quando a última imagem fixada é fechada (usado pelo `pin-check`).
    pub on_empty: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Pedido do modo mouse do controle: pegado ao fixar a primeira imagem e solto quando a
    /// última some (ou a thread acaba).
    pub hold: Option<crate::capture::Progress>,
}

/// Registra erro de integração das imagens fixadas, notifica o daemon via
/// [`DaemonEvent::IntegrationError`] e mostra o aviso ao usuário sem derrubar o serviço.
pub fn report_pin_error(
    events: Option<&Sender<DaemonEvent>>,
    on_notice: &Arc<dyn Fn(Result<String, String>) + Send + Sync>,
    message: &str,
) {
    tracing::warn!(source = "pin", %message, "erro de integração das imagens fixadas");
    if let Some(tx) = events {
        let _ = tx.send(DaemonEvent::IntegrationError {
            source: "pin",
            message: message.to_owned(),
        });
    }
    on_notice(Err(format!("Imagens fixadas: {message}")));
}

impl std::fmt::Debug for PinCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinCallbacks").finish_non_exhaustive()
    }
}

enum PinCommand {
    Add {
        png: Vec<u8>,
        /// Tema desta imagem (o de quem a fixou); `None` = o da thread.
        theme: Option<Box<Theme>>,
        /// Nome do tema de quem a fixou (`None`: o geral), resolvido de novo na recarga.
        origin: Option<Arc<str>>,
        reply: mpsc::SyncSender<Result<PinAdded, PinError>>,
    },
    /// Recarga do config: o tema geral e os outros em vigor. Cada imagem volta ao tema da
    /// origem dela ([`skin_for_origin`]).
    SetThemes {
        general: Box<Theme>,
        others: Arc<[Theme]>,
    },
    CloseAll,
    Shutdown,
}

/// Dono da thread Wayland das imagens fixadas. `Drop` fecha todas as surfaces e encerra a thread.
#[derive(Debug)]
pub struct PinHandle {
    commands: Sender<PinCommand>,
    wake: UnixStream,
    worker: Option<JoinHandle<()>>,
    running: Arc<AtomicBool>,
}

impl PinHandle {
    pub fn spawn(theme: Theme, callbacks: PinCallbacks) -> io::Result<Self> {
        let (wake, read) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        read.set_nonblocking(true)?;
        let (commands, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let running = Arc::new(AtomicBool::new(true));
        let alive = Arc::clone(&running);
        let err_events = callbacks.events.clone();
        let err_notice = Arc::clone(&callbacks.on_notice);
        let worker = thread::Builder::new()
            .name("toolbox-pin".into())
            .spawn(move || match PinRuntime::connect(theme, callbacks) {
                Ok(runtime) => {
                    if ready_tx.send(Ok(())).is_ok() {
                        if let Err(error) = runtime.run(rx, read) {
                            report_pin_error(err_events.as_ref(), &err_notice, &error.to_string());
                        }
                        alive.store(false, Ordering::Release);
                    }
                }
                Err(error) => {
                    alive.store(false, Ordering::Release);
                    report_pin_error(err_events.as_ref(), &err_notice, &error.to_string());
                    let _ = ready_tx.send(Err(error.to_string()));
                }
            })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                commands,
                wake,
                worker: Some(worker),
                running,
            }),
            other => {
                let _ = worker.join();
                Err(io::Error::other(match other {
                    Ok(Err(msg)) => msg,
                    _ => "thread de imagens fixadas terminou antes de iniciar".into(),
                }))
            }
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Fixa um PNG na tela. Valida e decodifica na thread das surfaces; devolve o id e se a mais
    /// antiga foi fechada por atingir o limite de 8.
    pub fn pin_png(&self, png: Vec<u8>) -> Result<PinAdded, PinError> {
        self.add(png, None, None)
    }

    /// Fixa a imagem no tema `theme`, o de quem a fixou; `origin` é o nome desse tema
    /// (`None`: o geral), que a recarga resolve de novo. As outras imagens não mudam.
    pub fn pin_png_themed(
        &self,
        png: Vec<u8>,
        theme: &Theme,
        origin: Option<Arc<str>>,
    ) -> Result<PinAdded, PinError> {
        self.add(png, Some(Box::new(theme.clone())), origin)
    }

    fn add(
        &self,
        png: Vec<u8>,
        theme: Option<Box<Theme>>,
        origin: Option<Arc<str>>,
    ) -> Result<PinAdded, PinError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        if !self.send(PinCommand::Add {
            png,
            theme,
            origin,
            reply: reply_tx,
        }) {
            return Err(PinError::Unavailable);
        }
        reply_rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => PinError::Timeout,
                mpsc::RecvTimeoutError::Disconnected => PinError::Unavailable,
            })?
    }

    /// Só o tema geral: todas as imagens passam a ele.
    pub fn set_theme(&self, theme: &Theme) {
        self.set_themes(theme, &Arc::from([]));
    }

    /// Temas em vigor (recarga do config): o geral para as próximas imagens sem tema próprio, e
    /// cada imagem já fixada no tema de quem a fixou, resolvido nestes temas.
    pub fn set_themes(&self, general: &Theme, others: &Arc<[Theme]>) {
        self.send(PinCommand::SetThemes {
            general: Box::new(general.clone()),
            others: Arc::clone(others),
        });
    }

    pub fn close_all(&self) {
        self.send(PinCommand::CloseAll);
    }

    fn send(&self, cmd: PinCommand) -> bool {
        if self.commands.send(cmd).is_err() {
            return false;
        }
        let mut wake = &self.wake;
        let _ = wake.write_all(&[1]);
        true
    }
}

impl Drop for PinHandle {
    fn drop(&mut self) {
        self.send(PinCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Tag de user-data para `wl_display.sync` da barreira de arraste (sem colidir com `WlSurface`).
#[derive(Debug, Clone, Copy)]
struct SyncTag {
    pin_id: u64,
    drag_id: u64,
    seq: u64,
}

struct PinEntry {
    /// Tema desta imagem (o de quem a fixou), também no menu de contexto dela.
    skin: Rc<Skin>,
    /// Nome do tema de quem a fixou (`None`: o geral), para a recarga.
    origin: Option<Arc<str>>,
    state: PinState,
    image: Pixmap,
    png: Vec<u8>,
    layer: LayerSurface,
    fs: Option<fscale::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    output: Option<wl_output::WlOutput>,
    pool: Option<SlotPool>,
    bufs: Vec<Buffer>,
    buf_dims: (i32, i32),
    cur: usize,
    configured: bool,
    dirty: bool,
    last_drawn_logical: (u32, u32),
}

impl PinEntry {
    fn destroy(mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(f) = self.fs.take() {
            f.destroy();
        }
        // Libera buffers shm, pool mmap, pixmap decodificado e bytes PNG imediatamente.
        self.bufs.clear();
        self.pool = None;
        drop(self.layer);
        drop(self.image);
        drop(self.png);
    }

    /// Prepara o `SlotPool` com **apenas 1 buffer** inicialmente; o 2º só é alocado sob demanda
    /// em [`Self::acquire_slot`] caso o compositor ainda segure o 1º durante redesenhos rápidos.
    fn ensure_buffers(&mut self, shm: &Shm, w: i32, h: i32) -> io::Result<()> {
        if self.buf_dims == (w, h) && !self.bufs.is_empty() {
            return Ok(());
        }
        self.bufs.clear();
        self.pool = None;
        let stride = w * 4;
        let mut pool = SlotPool::new(stride as usize * h as usize, shm).map_err(io_error)?;
        let (buffer, _) = pool
            .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
            .map_err(io_error)?;
        self.bufs.push(buffer);
        self.pool = Some(pool);
        self.buf_dims = (w, h);
        self.cur = 0;
        Ok(())
    }

    fn acquire_slot(
        &mut self,
        shm: &Shm,
        w: i32,
        h: i32,
        fill: impl FnOnce(&mut [u8]),
    ) -> io::Result<Option<usize>> {
        self.ensure_buffers(shm, w, h)?;
        let n = self.bufs.len();
        let Some(pool) = self.pool.as_mut() else {
            return Ok(None);
        };
        for k in 0..n {
            let i = (self.cur + 1 + k) % n;
            if let Some(canvas) = self.bufs[i].canvas(pool) {
                fill(canvas);
                self.cur = i;
                return Ok(Some(i));
            }
        }
        // 1º buffer ocupado pelo compositor: aloca o 2º sob demanda no mesmo pool.
        if self.bufs.len() < 2 {
            let stride = w * 4;
            let (buffer, canvas) = pool
                .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
                .map_err(io_error)?;
            fill(canvas);
            self.bufs.push(buffer);
            let i = self.bufs.len() - 1;
            self.cur = i;
            return Ok(Some(i));
        }
        Ok(None)
    }

    /// Memória ocupada pelos buffers SHM ativos deste pin (1 inicial; 2 só sob demanda).
    fn shm_bytes(&self) -> usize {
        self.state.buffer_bytes(self.bufs.len().max(1))
    }
}

struct ContextMenuSurface {
    pin_id: u64,
    click_screen: (f32, f32),
    layout: ContextMenuLayout,
    hover: Option<MenuAction>,
    opacity_pct: u8,
    wheel_v: WheelAccumulator,
    deadline: Instant,
    layer: LayerSurface,
    fs: Option<fscale::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    pool: Option<SlotPool>,
    bufs: Vec<Buffer>,
    buf_dims: (i32, i32),
    cur: usize,
    width: u32,
    height: u32,
    scale120: u32,
    configured: bool,
    dirty: bool,
}

impl ContextMenuSurface {
    fn destroy(mut self) {
        if let Some(v) = self.viewport.take() {
            v.destroy();
        }
        if let Some(f) = self.fs.take() {
            f.destroy();
        }
        self.bufs.clear();
        self.pool = None;
        drop(self.layer);
    }

    fn scale(&self) -> f32 {
        if self.viewport.is_some() {
            self.scale120 as f32 / 120.0
        } else {
            self.scale120.div_ceil(120) as f32
        }
    }

    fn ensure_buffers(&mut self, shm: &Shm, w: i32, h: i32) -> io::Result<()> {
        if self.buf_dims == (w, h) && !self.bufs.is_empty() {
            return Ok(());
        }
        self.bufs.clear();
        self.pool = None;
        let stride = w * 4;
        let mut pool = SlotPool::new(stride as usize * h as usize, shm).map_err(io_error)?;
        let (buffer, _) = pool
            .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
            .map_err(io_error)?;
        self.bufs.push(buffer);
        self.pool = Some(pool);
        self.buf_dims = (w, h);
        self.cur = 0;
        Ok(())
    }

    fn acquire_slot(
        &mut self,
        shm: &Shm,
        w: i32,
        h: i32,
        fill: impl FnOnce(&mut [u8]),
    ) -> io::Result<Option<usize>> {
        self.ensure_buffers(shm, w, h)?;
        let n = self.bufs.len();
        let Some(pool) = self.pool.as_mut() else {
            return Ok(None);
        };
        for k in 0..n {
            let i = (self.cur + 1 + k) % n;
            if let Some(canvas) = self.bufs[i].canvas(pool) {
                fill(canvas);
                self.cur = i;
                return Ok(Some(i));
            }
        }
        if self.bufs.len() < 2 {
            let stride = w * 4;
            let (buffer, canvas) = pool
                .create_buffer(w, h, stride, wl_shm::Format::Argb8888)
                .map_err(io_error)?;
            fill(canvas);
            self.bufs.push(buffer);
            let i = self.bufs.len() - 1;
            self.cur = i;
            return Ok(Some(i));
        }
        Ok(None)
    }
}

/// O tema de uma imagem nova: o pedido, ou o da thread (`current`). O mesmo tema reaproveita o
/// `Skin` (e as fontes dele) em vez de montar outro.
/// O tema de uma imagem já fixada na recarga: o da origem dela nos temas novos (`general` e
/// `others`), senão o geral, reaproveitando o `Skin` dele.
fn skin_for_origin(general: &Rc<Skin>, others: &[Theme], origin: Option<&str>) -> Rc<Skin> {
    let theme = toolbox_core::theme::resolve_named(general.theme(), others, origin);
    skin_for(general, Some(Box::new(theme.clone())))
}

fn skin_for(current: &Rc<Skin>, theme: Option<Box<Theme>>) -> Rc<Skin> {
    match theme {
        Some(theme) if *theme != *current.theme() => Rc::new(Skin::new(*theme)),
        _ => Rc::clone(current),
    }
}

struct PinRuntime {
    connection: Connection,
    queue: wayland_client::EventQueue<PinApp>,
    app: PinApp,
}

struct PinApp {
    /// Tema das imagens fixadas sem tema próprio ([`PinHandle::pin_png`]).
    skin: Rc<Skin>,
    callbacks: PinCallbacks,
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shell: LayerShell,
    shm: Shm,
    relative_pointer_state: RelativePointerState,
    pointer: Option<wl_pointer::WlPointer>,
    relative_pointer: Option<zwp_relative_pointer_v1::ZwpRelativePointerV1>,
    fm: Option<fmanager::WpFractionalScaleManagerV1>,
    vm: Option<wp_viewporter::WpViewporter>,
    pins: PinBoard<PinEntry>,
    next_id: u64,
    next_drag_id: u64,
    drag: Option<(u64, DragState)>,
    middle_held: bool,
    wheel_pin: Option<u64>,
    wheel_v: WheelAccumulator,
    wheel_h: WheelAccumulator,
    clicks: ClickTracker,
    menu: Option<ContextMenuSurface>,
    draw_error_reported: bool,
    /// Guarda do modo mouse do controle: vive enquanto houver imagem fixada.
    pad_hold: Option<Box<dyn Send>>,
}

impl PinRuntime {
    fn connect(theme: Theme, callbacks: PinCallbacks) -> io::Result<Self> {
        let connection = Connection::connect_to_env().map_err(io_error)?;
        let (globals, queue) = registry_queue_init(&connection).map_err(io_error)?;
        let qh = queue.handle();
        let app = PinApp {
            skin: Rc::new(Skin::new(theme)),
            callbacks,
            registry_state: RegistryState::new(&globals),
            seat_state: SeatState::new(&globals, &qh),
            output_state: OutputState::new(&globals, &qh),
            compositor: CompositorState::bind(&globals, &qh).map_err(io_error)?,
            shell: LayerShell::bind(&globals, &qh).map_err(io_error)?,
            shm: Shm::bind(&globals, &qh).map_err(io_error)?,
            relative_pointer_state: RelativePointerState::bind(&globals, &qh),
            pointer: None,
            relative_pointer: None,
            fm: globals.bind(&qh, 1..=1, ()).ok(),
            vm: globals.bind(&qh, 1..=1, ()).ok(),
            pins: PinBoard::default(),
            next_id: 1,
            next_drag_id: 1,
            drag: None,
            middle_held: false,
            wheel_pin: None,
            wheel_v: WheelAccumulator::default(),
            wheel_h: WheelAccumulator::default(),
            clicks: ClickTracker::default(),
            menu: None,
            draw_error_reported: false,
            pad_hold: None,
        };
        let mut runtime = Self {
            connection,
            queue,
            app,
        };
        runtime
            .queue
            .roundtrip(&mut runtime.app)
            .map_err(io_error)?;
        Ok(runtime)
    }

    fn run(mut self, commands: Receiver<PinCommand>, mut wake: UnixStream) -> io::Result<()> {
        let result = (|| {
            loop {
                self.queue
                    .dispatch_pending(&mut self.app)
                    .map_err(io_error)?;
                let qh = self.queue.handle();
                for cmd in commands.try_iter() {
                    match cmd {
                        PinCommand::Add {
                            png,
                            theme,
                            origin,
                            reply,
                        } => {
                            let skin = skin_for(&self.app.skin, theme);
                            let _ = reply.send(self.app.add_pin(png, skin, origin, &qh));
                        }
                        PinCommand::SetThemes { general, others } => {
                            self.app.skin = Rc::new(Skin::new(*general));
                            for (_, pin) in self.app.pins.iter_mut() {
                                pin.skin =
                                    skin_for_origin(&self.app.skin, &others, pin.origin.as_deref());
                                pin.dirty = true;
                            }
                            if let Some(menu) = self.app.menu.as_mut() {
                                menu.dirty = true;
                            }
                        }
                        PinCommand::CloseAll => self.app.close_all(),
                        PinCommand::Shutdown => return Ok(()),
                    }
                }
                if self
                    .app
                    .menu
                    .as_ref()
                    .is_some_and(|m| Instant::now() >= m.deadline)
                {
                    self.app.close_menu();
                }
                match self.app.draw_dirty() {
                    Ok(()) => self.app.draw_error_reported = false,
                    Err(error) => {
                        if !self.app.draw_error_reported {
                            self.app.draw_error_reported = true;
                            report_pin_error(
                                self.app.callbacks.events.as_ref(),
                                &self.app.callbacks.on_notice,
                                &error.to_string(),
                            );
                        } else {
                            tracing::warn!(source = "pin", %error, "falha ao desenhar imagem fixada");
                        }
                    }
                }
                let flush_blocked = match self.connection.flush() {
                    Ok(()) => false,
                    Err(wayland_client::backend::WaylandError::Io(e))
                        if e.kind() == io::ErrorKind::WouldBlock =>
                    {
                        true
                    }
                    Err(e) => return Err(io_error(e)),
                };
                let Some(guard) = self.queue.prepare_read() else {
                    continue;
                };
                let mut fds = [
                    libc::pollfd {
                        fd: self.connection.as_fd().as_raw_fd(),
                        events: libc::POLLIN | if flush_blocked { libc::POLLOUT } else { 0 },
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // Sem timers periódicos: dorme indefinidamente quando o menu contextual está fechado,
                // e usa apenas o prazo de ociosidade enquanto o menu contextual estiver aberto.
                let timeout = menu_poll_timeout_ms(
                    self.app.menu.as_ref().map(|m| m.deadline),
                    Instant::now(),
                )
                .map(|ms| Duration::from_millis(ms.max(0) as u64));
                crate::sys::poll(&mut fds, timeout)?;
                if fds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    drop(guard);
                    return Err(io::Error::other("conexão Wayland encerrada"));
                }
                if fds[0].revents & libc::POLLIN != 0 {
                    guard.read().map_err(io_error)?;
                } else {
                    drop(guard);
                }
                if fds[1].revents & libc::POLLIN != 0 {
                    let mut bytes = [0; 128];
                    loop {
                        match wake.read(&mut bytes) {
                            Ok(0) => return Ok(()),
                            Ok(_) => {}
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e),
                        }
                    }
                }
            }
        })();
        self.app.close_all();
        let _ = self.connection.flush();
        result
    }
}

impl PinApp {
    fn default_output_metrics(&self) -> ((i32, i32), f32) {
        for output in self.output_state.outputs() {
            if let Some(info) = self.output_state.info(&output) {
                let scale = info.scale_factor.max(1) as f32;
                let size = output_logical_size(&info).unwrap_or(DEFAULT_OUTPUT);
                return (size, scale);
            }
        }
        (DEFAULT_OUTPUT, 1.0)
    }

    fn existing_origins(
        &self,
        exclude: Option<u64>,
        output: Option<&wl_output::WlOutput>,
    ) -> Vec<(i32, i32)> {
        self.pins
            .iter()
            .filter(|(id, p)| {
                Some(*id) != exclude
                    && match output {
                        Some(out) => p.output.as_ref().is_none_or(|o| o == out),
                        None => true,
                    }
            })
            .map(|(_, p)| (p.state.x, p.state.y))
            .collect()
    }

    fn apply_input_region(&self, surface: &wl_surface::WlSurface, state: &PinState) {
        if let Ok(region) = Region::new(&self.compositor) {
            let (rx, ry, rw, rh) = state.input_rect();
            region.add(rx, ry, rw, rh);
            surface.set_input_region(Some(region.wl_region()));
        }
    }

    fn total_shm_bytes(&self) -> usize {
        self.pins
            .iter()
            .fold(0usize, |acc, (_, p)| acc.saturating_add(p.shm_bytes()))
    }

    fn zoom_buffer_budget_for(&self, id: u64) -> usize {
        let others: usize = self
            .pins
            .iter()
            .filter(|(k, _)| *k != id)
            .fold(0usize, |acc, (_, p)| acc.saturating_add(p.shm_bytes()));
        MAX_TOTAL_PIN_SHM_BYTES
            .saturating_sub(others)
            .min(MAX_SINGLE_BUFFER_BYTES)
    }

    fn evict_oldest_pin(&mut self) -> bool {
        if let Some((old_id, old)) = self.pins.pop_oldest() {
            if self.drag.as_ref().is_some_and(|(_, d)| d.pin_id == old_id) {
                self.drag = None;
            }
            old.destroy();
            // Se o orçamento despejou tudo e a adição falhar depois, o guarda não pode ficar.
            self.sync_pad_hold();
            true
        } else {
            false
        }
    }

    fn add_pin(
        &mut self,
        png: Vec<u8>,
        skin: Rc<Skin>,
        origin: Option<Arc<str>>,
        qh: &QueueHandle<Self>,
    ) -> Result<PinAdded, PinError> {
        let image = decode_png(&png).map_err(PinError::InvalidImage)?;
        self.close_menu();
        let (out_size, init_scale) = self.default_output_metrics();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let existing = self.existing_origins(None, None);
        let state = PinState::centered(
            id,
            (image.width(), image.height()),
            init_scale,
            out_size,
            &existing,
        );
        let new_shm = state.buffer_bytes(1);
        let mut eviction = PinEviction::None;
        while self.pins.len() >= MAX_PINS {
            if !self.evict_oldest_pin() {
                break;
            }
            eviction = PinEviction::LimitReached;
        }
        while !self.pins.is_empty()
            && self.total_shm_bytes().saturating_add(new_shm) > MAX_TOTAL_PIN_SHM_BYTES
        {
            if !self.evict_oldest_pin() {
                break;
            }
            eviction = PinEviction::MemoryBudget;
        }
        let (sw, sh) = state.surface_logical_size();
        let s = self.compositor.create_surface(qh);
        let fs = self.fm.as_ref().map(|m| m.get_fractional_scale(&s, qh, ()));
        let viewport = self.vm.as_ref().map(|m| m.get_viewport(&s, qh, ()));
        let layer =
            self.shell
                .create_layer_surface(qh, s, Layer::Overlay, Some("toolbox-pin"), None);
        layer.set_anchor(Anchor::TOP | Anchor::LEFT);
        layer.set_size(sw, sh);
        layer.set_margin(state.y, 0, 0, state.x);
        layer.set_exclusive_zone(-1);
        // Sem foco de teclado, nunca.
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        self.apply_input_region(layer.wl_surface(), &state);
        layer.commit();

        let entry = PinEntry {
            skin,
            origin,
            state,
            image,
            png,
            layer,
            fs,
            viewport,
            output: None,
            pool: None,
            bufs: Vec::new(),
            buf_dims: (0, 0),
            cur: 0,
            configured: false,
            dirty: false,
            last_drawn_logical: (0, 0),
        };
        if let Some((old_id, old)) = self.pins.insert(id, entry) {
            if self.drag.as_ref().is_some_and(|(_, d)| d.pin_id == old_id) {
                self.drag = None;
            }
            old.destroy();
            if eviction == PinEviction::None {
                eviction = PinEviction::LimitReached;
            }
        }
        tracing::info!(
            id,
            total = self.pins.len(),
            ?eviction,
            "imagem fixada aberta"
        );
        self.sync_pad_hold();
        Ok(PinAdded { id, eviction })
    }

    /// A guarda do modo mouse vale só enquanto houver imagem fixada.
    fn sync_pad_hold(&mut self) {
        if self.pins.is_empty() {
            self.pad_hold = None;
        } else if self.pad_hold.is_none()
            && let Some(hold) = &self.callbacks.hold
        {
            self.pad_hold = Some(hold());
        }
    }

    fn close_pin(&mut self, id: u64) {
        if self.menu.as_ref().is_some_and(|m| m.pin_id == id) {
            self.close_menu();
        }
        if self.drag.as_ref().is_some_and(|(_, d)| d.pin_id == id) {
            self.drag = None;
        }
        if let Some(pin) = self.pins.remove(id) {
            pin.destroy();
            tracing::info!(id, restam = self.pins.len(), "imagem fixada fechada");
            self.sync_pad_hold();
            if self.pins.is_empty()
                && let Some(on_empty) = &self.callbacks.on_empty
            {
                on_empty();
            }
        }
    }

    fn close_all(&mut self) {
        self.close_menu();
        self.drag = None;
        self.clicks.clear();
        let had = !self.pins.is_empty();
        for pin in self.pins.clear() {
            pin.destroy();
        }
        self.sync_pad_hold();
        if had {
            tracing::info!("todas as imagens fixadas fechadas");
            if let Some(on_empty) = &self.callbacks.on_empty {
                on_empty();
            }
        }
    }

    fn close_menu(&mut self) {
        if let Some(menu) = self.menu.take() {
            menu.destroy();
        }
    }

    fn open_menu(&mut self, pin_id: u64, local_pos: (f64, f64), qh: &QueueHandle<Self>) {
        self.close_menu();
        self.drag = None;
        self.clicks.clear();
        let Some(pin) = self.pins.get(pin_id) else {
            return;
        };
        let click_screen = (
            pin.state.x as f32 + local_pos.0 as f32,
            pin.state.y as f32 + local_pos.1 as f32,
        );
        let out_size = (
            pin.state.output_size.0 as f32,
            pin.state.output_size.1 as f32,
        );
        let output = pin.output.clone();
        let init_scale120 = (pin.state.screen_scale * 120.0).round().max(120.0) as u32;
        let opacity_pct = pin.state.opacity_pct();

        let s = self.compositor.create_surface(qh);
        let fs = self.fm.as_ref().map(|m| m.get_fractional_scale(&s, qh, ()));
        let viewport = self.vm.as_ref().map(|m| m.get_viewport(&s, qh, ()));
        let layer = self.shell.create_layer_surface(
            qh,
            s,
            Layer::Overlay,
            Some("toolbox-pin-menu"),
            output.as_ref(),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0);
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.commit();

        self.menu = Some(ContextMenuSurface {
            pin_id,
            click_screen,
            layout: ContextMenuLayout::place(click_screen, out_size),
            hover: None,
            opacity_pct,
            wheel_v: WheelAccumulator::default(),
            deadline: Instant::now() + MENU_IDLE_TIMEOUT,
            layer,
            fs,
            viewport,
            pool: None,
            bufs: Vec::new(),
            buf_dims: (0, 0),
            cur: 0,
            width: 0,
            height: 0,
            scale120: init_scale120,
            configured: false,
            dirty: false,
        });
    }

    fn execute_menu_action(&mut self, pin_id: u64, action: MenuAction) {
        match action {
            MenuAction::Opacity => {
                if let Some(pin) = self.pins.get_mut(pin_id) {
                    let changed = pin.state.toggle_opacity();
                    if changed {
                        pin.dirty = true;
                    }
                    let pct = pin.state.opacity_pct();
                    if let Some(menu) = self.menu.as_mut() {
                        menu.deadline = Instant::now() + MENU_IDLE_TIMEOUT;
                        if changed || menu.opacity_pct != pct {
                            menu.opacity_pct = pct;
                            menu.dirty = true;
                        }
                    }
                }
            }
            MenuAction::Close => self.close_pin(pin_id),
            MenuAction::CloseAll => self.close_all(),
            MenuAction::CopyImage => {
                let Some(png) = self.pins.get(pin_id).map(|p| p.png.clone()) else {
                    return;
                };
                let copy = Arc::clone(&self.callbacks.copy_png);
                let notice = Arc::clone(&self.callbacks.on_notice);
                let _ = thread::Builder::new()
                    .name("toolbox-pin-copy".into())
                    .spawn(move || match copy(png) {
                        Ok(()) => notice(Ok("Imagem copiada".into())),
                        Err(_) => notice(Err("Não foi possível copiar a imagem".into())),
                    });
            }
            MenuAction::SavePng => {
                let Some(png) = self.pins.get(pin_id).map(|p| p.png.clone()) else {
                    return;
                };
                let save = Arc::clone(&self.callbacks.save_png);
                let notice = Arc::clone(&self.callbacks.on_notice);
                let _ = thread::Builder::new()
                    .name("toolbox-pin-save".into())
                    .spawn(move || match save(png) {
                        Ok(dir) => notice(Ok(format!("Imagem salva em {dir}"))),
                        Err(e) => notice(Err(format!("Salvar imagem: {}", e.message()))),
                    });
            }
        }
    }

    fn find_pin_id(&self, surface: &wl_surface::WlSurface) -> Option<u64> {
        self.pins
            .iter()
            .find(|(_, p)| p.layer.wl_surface() == surface)
            .map(|(id, _)| *id)
    }

    fn is_menu_surface(&self, surface: &wl_surface::WlSurface) -> bool {
        self.menu
            .as_ref()
            .is_some_and(|m| m.layer.wl_surface() == surface)
    }

    fn draw_dirty(&mut self) -> io::Result<()> {
        let ids: Vec<u64> = self
            .pins
            .iter()
            .filter(|(_, p)| p.configured && p.dirty)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.draw_pin(id)?;
        }
        if self.menu.as_ref().is_some_and(|m| m.configured && m.dirty) {
            self.draw_menu()?;
        }
        Ok(())
    }

    fn draw_pin(&mut self, id: u64) -> io::Result<()> {
        let Some(pin) = self.pins.get_mut(id) else {
            return Ok(());
        };
        if !pin.configured || !pin.dirty {
            return Ok(());
        }
        let (sw, sh) = pin.state.surface_logical_size();
        let Some(rendered) = render_pin(&pin.image, &pin.state, &pin.skin) else {
            return Err(io::Error::other("falha ao alocar buffer da imagem fixada"));
        };
        let bw = rendered.width() as i32;
        let bh = rendered.height() as i32;
        let s = pin.layer.wl_surface().clone();
        if let Some(v) = &pin.viewport {
            s.set_buffer_scale(1);
            v.set_destination(sw as i32, sh as i32);
        } else {
            s.set_buffer_scale(pin.state.screen_scale.ceil().max(1.0) as i32);
        }
        let Some(i) = pin.acquire_slot(&self.shm, bw, bh, |canvas| {
            blit_rgba_to_bgra(rendered.data(), canvas);
        })?
        else {
            // Nenhum buffer livre: `dirty` continua true e tenta de novo ao chegar `release`.
            return Ok(());
        };
        s.damage_buffer(0, 0, bw, bh);
        pin.bufs[i].attach_to(&s).map_err(io_error)?;
        s.commit();
        pin.last_drawn_logical = (sw, sh);
        pin.dirty = false;
        Ok(())
    }

    fn draw_menu(&mut self) -> io::Result<()> {
        // O menu de contexto no tema da imagem em que ele abriu.
        let skin = self
            .menu
            .as_ref()
            .and_then(|m| self.pins.get(m.pin_id))
            .map_or_else(|| Rc::clone(&self.skin), |pin| Rc::clone(&pin.skin));
        let Some(menu) = self.menu.as_mut() else {
            return Ok(());
        };
        if !menu.configured || !menu.dirty {
            return Ok(());
        }
        let scale = menu.scale();
        let w = (menu.width as f32 * scale).ceil() as i32;
        let h = (menu.height as f32 * scale).ceil() as i32;
        if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
            return Err(io::Error::other("dimensões do menu contextual inválidas"));
        }
        let Some(card) =
            render_context_menu(&menu.layout, menu.hover, menu.opacity_pct, scale, &skin)
        else {
            return Err(io::Error::other("falha ao desenhar menu contextual"));
        };
        let s = menu.layer.wl_surface().clone();
        if let Some(v) = &menu.viewport {
            s.set_buffer_scale(1);
            v.set_destination(menu.width as i32, menu.height as i32);
        } else {
            s.set_buffer_scale(scale.ceil().max(1.0) as i32);
        }
        let origin = (
            (menu.layout.x * scale).round() as i32,
            (menu.layout.y * scale).round() as i32,
        );
        let Some(i) = menu.acquire_slot(&self.shm, w, h, |canvas| {
            canvas.fill(0);
            blit_at(&card, origin, canvas, w, h);
        })?
        else {
            return Ok(());
        };
        s.damage_buffer(0, 0, w, h);
        menu.bufs[i].attach_to(&s).map_err(io_error)?;
        s.commit();
        menu.dirty = false;
        Ok(())
    }

    fn apply_pin_geometry(&mut self, id: u64) {
        if self.drag.as_ref().is_some_and(|(_, d)| d.pin_id == id) {
            self.drag = None;
        }
        let Some(pin) = self.pins.get_mut(id) else {
            return;
        };
        let (sw, sh) = pin.state.surface_logical_size();
        let state_copy = pin.state.clone();
        let wl = pin.layer.wl_surface().clone();
        let configured = pin.configured;
        pin.layer.set_size(sw, sh);
        pin.layer.set_margin(state_copy.y, 0, 0, state_copy.x);
        pin.dirty = true;
        self.apply_input_region(&wl, &state_copy);
        // Antes do primeiro `configure`, envia `commit()` sem buffer para o compositor conhecer
        // a escala/saída atualizadas; depois de configurado, `draw_dirty` faz o commit atômico.
        if !configured {
            wl.commit();
        }
    }

    fn handle_pointer_event(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        event: &PointerEvent,
    ) {
        // Segurança inegociável: soltar botão esquerdo ou do meio sempre encerra o estado,
        // independente da surface; se houver destino pendente do arraste rápido, aplica-o agora.
        if matches!(
            event.kind,
            PointerEventKind::Release {
                button: BTN_MIDDLE,
                ..
            }
        ) {
            self.middle_held = false;
            return;
        }
        if matches!(
            event.kind,
            PointerEventKind::Release {
                button: BTN_LEFT,
                ..
            }
        ) && let Some((_, drag)) = self.drag.take()
        {
            let pin_id = drag.pin_id;
            let moved = drag.moved;
            if let Some((nx, ny)) = drag.finish()
                && let Some(pin) = self.pins.get_mut(pin_id)
            {
                pin.state.x = nx;
                pin.state.y = ny;
                pin.state.user_moved = true;
                pin.layer.set_margin(ny, 0, 0, nx);
                pin.layer.commit();
            }
            if moved {
                self.clicks.clear();
            }
            return;
        }

        if self.is_menu_surface(&event.surface) {
            self.handle_menu_pointer(event);
            return;
        }

        let Some(id) = self.find_pin_id(&event.surface) else {
            return;
        };

        match event.kind {
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => {
                self.close_menu();
                if self.clicks.register(id, event.position, Instant::now()) {
                    self.close_pin(id);
                    return;
                }
                if let Some(pin) = self.pins.get(id) {
                    let drag_id = self.next_drag_id;
                    self.next_drag_id = self.next_drag_id.wrapping_add(1).max(1);
                    let drag = if self.relative_pointer.is_some() {
                        DragState::start_relative(id, (pin.state.x, pin.state.y))
                    } else {
                        DragState::start(id, (pin.state.x, pin.state.y), event.position)
                    };
                    self.drag = Some((drag_id, drag));
                }
            }
            PointerEventKind::Press {
                button: BTN_MIDDLE, ..
            } => {
                self.middle_held = true;
                self.close_menu();
            }
            PointerEventKind::Motion { .. } => {
                // Com `zwp_relative_pointer_v1`, o arraste é guiado por `relative_pointer_motion`.
                let target = if let Some((drag_id, drag)) = self.drag.as_mut()
                    && !drag.is_relative()
                    && drag.pin_id == id
                    && let Some(pin) = self.pins.get(id)
                {
                    let state = pin.state.clone();
                    drag.on_motion(event.position, |x, y| state.clamp_coords(x, y))
                        .map(|commit| (*drag_id, commit))
                } else {
                    None
                };
                if let Some((drag_id, commit)) = target {
                    self.commit_drag_margin(conn, qh, id, drag_id, commit);
                }
            }
            PointerEventKind::Leave { .. } => {
                // Se o compositor quebrar o grab implícito ao sair da surface, encerra o arraste.
                if let Some((_, drag)) = self.drag.take_if(|(_, d)| d.pin_id == id) {
                    if let Some((nx, ny)) = drag.finish()
                        && let Some(pin) = self.pins.get_mut(id)
                    {
                        pin.state.x = nx;
                        pin.state.y = ny;
                        pin.state.user_moved = true;
                        pin.layer.set_margin(ny, 0, 0, nx);
                        pin.layer.commit();
                    }
                    self.clicks.clear();
                }
                self.middle_held = false;
                if self.wheel_pin == Some(id) {
                    self.wheel_v.reset();
                    self.wheel_h.reset();
                    self.wheel_pin = None;
                }
            }
            PointerEventKind::Press {
                button: BTN_RIGHT, ..
            } => {
                self.open_menu(id, event.position, qh);
            }
            PointerEventKind::Axis {
                vertical,
                horizontal,
                ..
            } => {
                if self.wheel_pin != Some(id) {
                    self.wheel_v.reset();
                    self.wheel_h.reset();
                    self.wheel_pin = Some(id);
                }
                let Some(intent) = resolve_pin_axis(
                    (vertical.discrete, vertical.absolute),
                    (horizontal.discrete, horizontal.absolute),
                    self.middle_held,
                    &mut self.wheel_v,
                    &mut self.wheel_h,
                ) else {
                    return;
                };
                self.close_menu();
                self.clicks.clear();
                match intent {
                    AxisIntent::Opacity(steps) => {
                        if let Some(pin) = self.pins.get_mut(id)
                            && pin.state.apply_opacity(steps)
                        {
                            pin.dirty = true;
                        }
                    }
                    AxisIntent::Zoom(steps) => {
                        let budget = self.zoom_buffer_budget_for(id);
                        if let Some(pin) = self.pins.get_mut(id)
                            && pin
                                .state
                                .apply_zoom_with_budget(steps, Some(event.position), budget)
                        {
                            self.apply_pin_geometry(id);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_menu_pointer(&mut self, event: &PointerEvent) {
        match event.kind {
            PointerEventKind::Motion { .. } | PointerEventKind::Enter { .. } => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.deadline = Instant::now() + MENU_IDLE_TIMEOUT;
                    let next = menu
                        .layout
                        .hit(event.position.0 as f32, event.position.1 as f32);
                    if next != menu.hover {
                        if next != Some(MenuAction::Opacity) {
                            menu.wheel_v.reset();
                        }
                        menu.hover = next;
                        menu.dirty = true;
                    }
                }
            }
            PointerEventKind::Leave { .. } => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.wheel_v.reset();
                    if menu.hover.take().is_some() {
                        menu.dirty = true;
                    }
                }
            }
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => {
                let choice = self.menu.as_ref().and_then(|menu| {
                    menu.layout
                        .hit(event.position.0 as f32, event.position.1 as f32)
                        .map(|action| (menu.pin_id, action))
                });
                match choice {
                    Some((pin_id, action)) => {
                        if action.closes_menu() {
                            self.close_menu();
                        }
                        self.execute_menu_action(pin_id, action);
                    }
                    None => self.close_menu(),
                }
            }
            PointerEventKind::Press {
                button: BTN_RIGHT, ..
            } => {
                self.close_menu();
            }
            PointerEventKind::Axis {
                vertical,
                horizontal,
                ..
            } => {
                let Some(menu) = self.menu.as_mut() else {
                    return;
                };
                let pin_id = menu.pin_id;
                let Some(pin) = self.pins.get_mut(pin_id) else {
                    self.close_menu();
                    return;
                };
                let effect = apply_menu_axis_effect(
                    &mut pin.state,
                    &mut menu.opacity_pct,
                    &mut menu.deadline,
                    &mut menu.wheel_v,
                    &menu.layout,
                    (event.position.0 as f32, event.position.1 as f32),
                    (vertical.discrete, vertical.absolute),
                    (horizontal.discrete, horizontal.absolute),
                    Instant::now(),
                );
                if effect.pin_dirty {
                    pin.dirty = true;
                }
                if effect.menu_dirty {
                    menu.dirty = true;
                }
                if effect.close_menu {
                    self.close_menu();
                }
            }
            _ => {}
        }
    }

    fn commit_drag_margin(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        pin_id: u64,
        drag_id: u64,
        commit: DragCommit,
    ) {
        if let Some(pin) = self.pins.get_mut(pin_id) {
            let (nx, ny) = commit.origin;
            pin.state.x = nx;
            pin.state.y = ny;
            pin.state.user_moved = true;
            pin.layer.set_margin(ny, 0, 0, nx);
            pin.layer.commit();
            conn.display().sync(
                qh,
                SyncTag {
                    pin_id,
                    drag_id,
                    seq: commit.seq,
                },
            );
        }
    }
}

fn output_logical_size(info: &smithay_client_toolkit::output::OutputInfo) -> Option<(i32, i32)> {
    if let Some((w, h)) = info.logical_size
        && w > 0
        && h > 0
    {
        return Some((w, h));
    }
    let scale = info.scale_factor.max(1);
    info.modes
        .iter()
        .find(|m| m.current)
        .or_else(|| info.modes.first())
        .map(|m| {
            (
                (m.dimensions.0 / scale).max(1),
                (m.dimensions.1 / scale).max(1),
            )
        })
}

/// Copia RGBA pré-multiplicado para ARGB8888 (BGRA em memória), de mesmo tamanho.
fn blit_rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    let (to, _) = dst.as_chunks_mut::<4>();
    let (from, _) = src.as_chunks::<4>();
    for (d, s) in to.iter_mut().zip(from) {
        *d = [s[2], s[1], s[0], s[3]];
    }
}

/// Copia `card` RGBA pré-multiplicado em `origin` dentro do canvas ARGB8888 `w`×`h`.
fn blit_at(card: &Pixmap, origin: (i32, i32), canvas: &mut [u8], w: i32, h: i32) {
    let (pw, ph) = (card.width() as i32, card.height() as i32);
    let x0 = origin.0.max(0);
    let x1 = (origin.0 + pw).min(w);
    if x1 <= x0 {
        return;
    }
    for y in origin.1.max(0)..(origin.1 + ph).min(h) {
        let src = (((y - origin.1) * pw + (x0 - origin.0)) * 4) as usize;
        let dst = ((y * w + x0) * 4) as usize;
        let n = (x1 - x0) as usize * 4;
        let (Some(from), Some(to)) = (card.data().get(src..src + n), canvas.get_mut(dst..dst + n))
        else {
            continue;
        };
        blit_rgba_to_bgra(from, to);
    }
}

fn io_error(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

// ------------------------------------------------------------------------------ handlers Wayland

impl CompositorHandler for PinApp {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        n: i32,
    ) {
        if self.is_menu_surface(surface) {
            if let Some(menu) = self.menu.as_mut()
                && (self.fm.is_none() || menu.viewport.is_none())
            {
                menu.scale120 = n.max(1) as u32 * 120;
                menu.dirty = true;
            }
            return;
        }
        if let Some(id) = self.find_pin_id(surface) {
            let use_int =
                self.fm.is_none() || self.pins.get(id).is_some_and(|p| p.viewport.is_none());
            if use_int
                && let Some(pin) = self.pins.get_mut(id)
                && pin.state.set_screen_scale(n.max(1) as f32)
            {
                self.apply_pin_geometry(id);
            }
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        output: &wl_output::WlOutput,
    ) {
        let Some(id) = self.find_pin_id(surface) else {
            return;
        };
        // Aceita apenas a saída inicial em que a surface foi criada; `surface_enter` de monitor
        // vizinho ao arrastar até a borda é ignorado (não reclampa nem cancela o arraste).
        if self.pins.get(id).is_some_and(|p| p.output.is_some()) {
            return;
        }
        let info = self.output_state.info(output);
        let new_out = info.as_ref().and_then(output_logical_size);
        let existing = self.existing_origins(Some(id), Some(output));
        let mut geom_changed = false;
        if let Some(pin) = self.pins.get_mut(id) {
            pin.output = Some(output.clone());
            if let Some(size) = new_out {
                geom_changed = pin.state.accept_initial_output(false, size, &existing);
            }
        }
        if geom_changed {
            self.apply_pin_geometry(id);
        }
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for PinApp {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if self.is_menu_surface(layer.wl_surface()) {
            self.close_menu();
            return;
        }
        if let Some(id) = self.find_pin_id(layer.wl_surface()) {
            self.close_pin(id);
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        c: LayerSurfaceConfigure,
        _: u32,
    ) {
        if self.is_menu_surface(layer.wl_surface()) {
            if let Some(menu) = self.menu.as_mut() {
                let (w, h) = c.new_size;
                if w == 0 || h == 0 || w > 16384 || h > 16384 {
                    self.close_menu();
                    return;
                }
                menu.width = w;
                menu.height = h;
                menu.layout = ContextMenuLayout::place(menu.click_screen, (w as f32, h as f32));
                menu.configured = true;
                menu.dirty = true;
            }
            return;
        }
        if let Some(id) = self.find_pin_id(layer.wl_surface())
            && let Some(pin) = self.pins.get_mut(id)
        {
            let first = !pin.configured;
            pin.configured = true;
            let expected = pin.state.surface_logical_size();
            if first || pin.last_drawn_logical != expected {
                pin.dirty = true;
            } else {
                // Confirma o `ack_configure` que o SCTK acabou de enfileirar, sem redesenhar.
                pin.layer.wl_surface().commit();
            }
        }
    }
}

impl PointerHandler for PinApp {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            self.handle_pointer_event(conn, qh, event);
        }
    }
}

impl RelativePointerHandler for PinApp {
    fn relative_pointer_motion(
        &mut self,
        conn: &Connection,
        qh: &QueueHandle<Self>,
        _: &zwp_relative_pointer_v1::ZwpRelativePointerV1,
        _: &wl_pointer::WlPointer,
        event: RelativeMotionEvent,
    ) {
        let target = if let Some((drag_id, drag)) = self.drag.as_mut()
            && drag.is_relative()
            && let Some(pin) = self.pins.get(drag.pin_id)
        {
            let pin_id = drag.pin_id;
            let state = pin.state.clone();
            drag.on_relative_motion(event.delta, |x, y| state.clamp_coords(x, y))
                .map(|commit| (pin_id, *drag_id, commit))
        } else {
            None
        };
        if let Some((pin_id, drag_id, commit)) = target {
            self.commit_drag_margin(conn, qh, pin_id, drag_id, commit);
        }
    }
}

impl ShmHandler for PinApp {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl OutputHandler for PinApp {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        let gone: Vec<u64> = self
            .pins
            .iter()
            .filter(|(_, p)| p.output.as_ref() == Some(&output))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            self.close_pin(id);
        }
    }
}

impl SeatHandler for PinApp {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        c: Capability,
    ) {
        // Nunca abre `wl_keyboard`: as surfaces fixadas nunca pedem nem recebem foco de teclado.
        if c == Capability::Pointer
            && self.pointer.is_none()
            && let Ok(p) = self.seat_state.get_pointer(qh, &seat)
        {
            if let Ok(rp) = self.relative_pointer_state.get_relative_pointer(&p, qh) {
                self.relative_pointer = Some(rp);
            }
            self.pointer = Some(p);
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        c: Capability,
    ) {
        if c == Capability::Pointer {
            if let Some(rp) = self.relative_pointer.take() {
                rp.destroy();
            }
            if let Some(p) = self.pointer.take() {
                p.release();
            }
            self.drag = None;
            self.middle_held = false;
            self.wheel_v.reset();
            self.wheel_h.reset();
            self.wheel_pin = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl Dispatch<fmanager::WpFractionalScaleManagerV1, ()> for PinApp {
    fn event(
        _: &mut Self,
        _: &fmanager::WpFractionalScaleManagerV1,
        _: fmanager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<fscale::WpFractionalScaleV1, ()> for PinApp {
    fn event(
        state: &mut Self,
        proxy: &fscale::WpFractionalScaleV1,
        event: fscale::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let fscale::Event::PreferredScale { scale } = event else {
            return;
        };
        if let Some(menu) = state.menu.as_mut()
            && menu.fs.as_ref() == Some(proxy)
        {
            menu.scale120 = scale.max(1);
            menu.dirty = true;
            return;
        }
        let target = state
            .pins
            .iter()
            .find(|(_, p)| p.fs.as_ref() == Some(proxy))
            .map(|(id, _)| *id);
        if let Some(id) = target {
            let changed = state.pins.get_mut(id).is_some_and(|pin| {
                let new_scale = effective_pin_scale(scale, pin.viewport.is_some());
                pin.state.set_screen_scale(new_scale)
            });
            if changed {
                state.apply_pin_geometry(id);
            }
        }
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for PinApp {
    fn event(
        _: &mut Self,
        _: &wp_viewporter::WpViewporter,
        _: wp_viewporter::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, ()> for PinApp {
    fn event(
        _: &mut Self,
        _: &wp_viewport::WpViewport,
        _: wp_viewport::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_callback::WlCallback, SyncTag> for PinApp {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        tag: &SyncTag,
        conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if !matches!(event, wl_callback::Event::Done { .. }) {
            return;
        }
        let next = if let Some((drag_id, drag)) = state.drag.as_mut()
            && *drag_id == tag.drag_id
            && drag.pin_id == tag.pin_id
        {
            drag.on_sync_done(tag.seq)
        } else {
            None
        };
        if let Some(commit) = next
            && let Some(pin) = state.pins.get_mut(tag.pin_id)
        {
            let (nx, ny) = commit.origin;
            pin.state.x = nx;
            pin.state.y = ny;
            pin.state.user_moved = true;
            pin.layer.set_margin(ny, 0, 0, nx);
            pin.layer.commit();
            conn.display().sync(
                qh,
                SyncTag {
                    pin_id: tag.pin_id,
                    drag_id: tag.drag_id,
                    seq: commit.seq,
                },
            );
        }
    }
}

delegate_compositor!(PinApp);
delegate_output!(PinApp);
delegate_shm!(PinApp);
delegate_seat!(PinApp);
delegate_pointer!(PinApp);
delegate_relative_pointer!(PinApp);
delegate_layer!(PinApp);
delegate_registry!(PinApp);

impl ProvidesRegistryState for PinApp {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

// ------------------------------------------------------------------------------ teste manual

/// Abre uma imagem fixada de verificação (PNG fornecido ou imagem sintética 360×220) por até
/// 60 s ou até todas as imagens serem fechadas, sem tocar na configuração nem no serviço.
pub fn manual_pin_check(png_path: Option<&Path>) -> io::Result<()> {
    let png = match png_path {
        Some(path) => {
            let bytes = std::fs::read(path)?;
            crate::capture::validate_png(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.message()))?;
            bytes
        }
        None => sample_check_png(),
    };
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
    let clipboard = crate::capture::CaptureTools::default();
    let callbacks = PinCallbacks {
        copy_png: Arc::new(move |bytes| {
            clipboard.offer(crate::clipboard::SelectionContent::image(
                "image/png",
                Arc::from(bytes),
            ))
        }),
        save_png: Arc::new(|bytes| crate::capture::save_pin_png(&bytes)),
        on_notice: Arc::new(|res| match res {
            Ok(msg) => eprintln!("[pin-check] {msg}"),
            Err(msg) => eprintln!("[pin-check] erro: {msg}"),
        }),
        events: None,
        on_empty: Some(Arc::new(move || {
            let _ = done_tx.try_send(());
        })),
        hold: None,
    };
    let handle = PinHandle::spawn(Theme::toolbox(), callbacks)?;
    handle.pin_png(png).map_err(io::Error::other)?;
    eprintln!(
        "Imagem fixada aberta (máx. 60 s). Teste: arrastar, roda vertical (zoom), \
         roda horizontal ou botão do meio + roda (opacidade), clique direito \
         (menu: roda sobre Opacidade ajusta, clique alterna) e duplo clique (fechar)."
    );
    let _ = done_rx.recv_timeout(Duration::from_secs(60));
    drop(handle);
    Ok(())
}

/// Gera um PNG 360×220 de alto contraste (grade + moldura) para conferência visual de 1:1.
fn sample_check_png() -> Vec<u8> {
    let (w, h) = (360u32, 220u32);
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let border = x < 4 || y < 4 || x + 4 >= w || y + 4 >= h;
            let checker = ((x / 20) + (y / 20)).is_multiple_of(2);
            let px = if border {
                [0x9A, 0xA2, 0xFF, 0xFF]
            } else if checker {
                [0x1E, 0x24, 0x33, 0xFF]
            } else {
                [0x2A, 0x33, 0x48, 0xFF]
            };
            data.extend_from_slice(&px);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&data);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cada imagem fixada fica no tema de quem a fixou: um tema diferente monta outro `Skin`;
    /// o mesmo (ou nenhum pedido) reaproveita o da thread.
    #[test]
    fn each_pin_keeps_the_theme_of_who_pinned_it() {
        let current = Rc::new(Skin::toolbox());
        assert!(Rc::ptr_eq(&skin_for(&current, None), &current));
        let same = Box::new(current.theme().clone());
        assert!(Rc::ptr_eq(&skin_for(&current, Some(same)), &current));
        let mut other = current.theme().clone();
        other.name = "pixel".into();
        other.window.radius = 0.0;
        let pinned = skin_for(&current, Some(Box::new(other.clone())));
        assert!(!Rc::ptr_eq(&pinned, &current));
        assert_eq!(*pinned.theme(), other);
        // A imagem já fixada não muda quando a próxima pede outro tema.
        let next = skin_for(&current, None);
        assert_eq!(pinned.theme().name, "pixel");
        assert_eq!(next.theme().name, current.theme().name);
    }

    /// Na recarga cada imagem volta ao tema de quem a fixou (resolvido nos temas novos), e
    /// não ao da última ação: uma fixada pela gaveta "pixel" e outra pela "memphis" continuam
    /// cada uma no seu.
    #[test]
    fn reload_keeps_each_pin_in_the_theme_of_who_pinned_it() {
        let named = |name: &str| {
            let mut t = Theme::toolbox();
            t.name = name.to_owned();
            t
        };
        let general = Rc::new(Skin::new(named("novo")));
        let others = [named("pixel"), named("memphis")];
        assert_eq!(
            skin_for_origin(&general, &others, Some("pixel"))
                .theme()
                .name,
            "pixel"
        );
        assert_eq!(
            skin_for_origin(&general, &others, Some("memphis"))
                .theme()
                .name,
            "memphis"
        );
        // Sem origem (bandeja, ctl), com o nome do geral ou com um tema que sumiu: o geral,
        // reaproveitando o `Skin` dele.
        for origin in [None, Some("novo"), Some("sumiu")] {
            assert!(
                Rc::ptr_eq(&skin_for_origin(&general, &others, origin), &general),
                "{origin:?}"
            );
        }
    }

    fn solid_png(w: u32, h: u32, color: png::ColorType, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, w, h);
            encoder.set_color(color);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("cabeçalho PNG");
            let data: Vec<u8> = match color {
                png::ColorType::Rgba => rgba
                    .into_iter()
                    .cycle()
                    .take((w * h * 4) as usize)
                    .collect(),
                png::ColorType::Rgb => [rgba[0], rgba[1], rgba[2]]
                    .into_iter()
                    .cycle()
                    .take((w * h * 3) as usize)
                    .collect(),
                png::ColorType::Grayscale => vec![rgba[0]; (w * h) as usize],
                png::ColorType::GrayscaleAlpha => [rgba[0], rgba[3]]
                    .into_iter()
                    .cycle()
                    .take((w * h * 2) as usize)
                    .collect(),
                png::ColorType::Indexed => unreachable!(),
            };
            writer.write_image_data(&data).expect("pixels PNG");
        }
        out
    }

    fn solid_pixmap(w: u32, h: u32, r: u8, g: u8, b: u8, a: u8) -> Pixmap {
        let mut pix = Pixmap::new(w, h).expect("pixmap");
        let c = PremultipliedColorU8::from_rgba(r, g, b, a).expect("cor");
        pix.pixels_mut().fill(c);
        pix
    }

    #[test]
    fn centered_uses_one_to_one_scale_with_screen_and_cascades_exact_overlap() {
        // PNG de 600×300 numa tela 1.5x (1920×1080 lógico): imagem lógica 400×200 (1:1 físico).
        let first = PinState::centered(1, (600, 300), 1.5, (1920, 1080), &[]);
        assert_eq!(first.image_logical_size(), (400.0, 200.0));
        let (sw, sh) = first.surface_logical_size();
        assert_eq!(sw, 400 + (2.0 * PIN_SHADOW_PAD) as u32);
        assert_eq!(sh, 200 + (2.0 * PIN_SHADOW_PAD) as u32);
        assert_eq!(first.x, (1920 - sw as i32) / 2);
        assert_eq!(first.y, (1080 - sh as i32) / 2);

        // Segunda imagem sem posição não cai exatamente em cima da primeira.
        let second = PinState::centered(2, (600, 300), 1.5, (1920, 1080), &[(first.x, first.y)]);
        assert_ne!((second.x, second.y), (first.x, first.y));
    }

    #[test]
    fn zoom_clamps_between_25_and_400_percent_and_keeps_anchor() {
        let mut pin = PinState::centered(1, (400, 200), 1.0, (1920, 1080), &[]);
        let before_size = pin.image_logical_size();
        assert!(pin.apply_zoom(1, Some((212.0, 112.0))));
        assert!(pin.zoom > 1.0);
        assert!(pin.image_logical_size().0 > before_size.0);

        // Sobe até o teto de 400 %.
        for _ in 0..40 {
            pin.apply_zoom(1, None);
        }
        assert!((pin.zoom - MAX_ZOOM).abs() < 1e-4);
        assert!(!pin.apply_zoom(1, None));

        // Desce até o piso de 25 %.
        for _ in 0..80 {
            pin.apply_zoom(-1, None);
        }
        assert!((pin.zoom - MIN_ZOOM).abs() < 1e-4);
        assert!(!pin.apply_zoom(-1, None));

        // Voltar passo a passo do padrão encaixa limpo em 1.0.
        let mut pin2 = PinState::centered(2, (400, 200), 1.0, (1920, 1080), &[]);
        pin2.apply_zoom(3, None);
        pin2.apply_zoom(-3, None);
        assert_eq!(pin2.zoom, 1.0);
    }

    #[test]
    fn opacity_clamps_between_20_and_100_percent() {
        let mut pin = PinState::centered(1, (200, 200), 1.0, (1920, 1080), &[]);
        assert_eq!(pin.opacity, 1.0);
        assert!(!pin.apply_opacity(1));
        assert!(pin.apply_opacity(-1));
        assert!((pin.opacity - 0.9).abs() < 1e-4);

        for _ in 0..20 {
            pin.apply_opacity(-1);
        }
        assert!((pin.opacity - MIN_OPACITY).abs() < 1e-4);
        assert!(!pin.apply_opacity(-1));

        for _ in 0..20 {
            pin.apply_opacity(1);
        }
        assert!((pin.opacity - MAX_OPACITY).abs() < 1e-4);
    }

    #[test]
    fn screen_scale_change_preserves_visual_center() {
        let mut pin = PinState::centered(1, (600, 300), 1.0, (1920, 1080), &[]);
        let old_center = (
            pin.x as f32 + pin.surface_logical_size().0 as f32 / 2.0,
            pin.y as f32 + pin.surface_logical_size().1 as f32 / 2.0,
        );
        assert!(pin.set_screen_scale(1.5));
        assert_eq!(pin.image_logical_size(), (400.0, 200.0));
        let new_center = (
            pin.x as f32 + pin.surface_logical_size().0 as f32 / 2.0,
            pin.y as f32 + pin.surface_logical_size().1 as f32 / 2.0,
        );
        assert!((old_center.0 - new_center.0).abs() <= 1.0);
        assert!((old_center.1 - new_center.1).abs() <= 1.0);
    }

    #[test]
    fn drag_sync_prevents_runaway_on_inflight_motion_events() {
        let mut drag = DragState::start(1, (100, 200), (50.0, 50.0));
        let no_clamp = |x, y| (x, y);

        // Primeiro movimento (+10, +5): comita (110, 205) com seq=1 e aguarda sync.
        let first = drag.on_motion((60.0, 55.0), no_clamp);
        assert_eq!(
            first,
            Some(DragCommit {
                origin: (110, 205),
                seq: 1
            })
        );
        assert!(drag.sync_pending());
        assert!(drag.moved);

        // Evento em trânsito antes do compositor aplicar (110, 205): ponteiro andou +20 desde
        // a origem antiga (100, 200) → local = (70, 60). NÃO pode somar sobre 110 (daria 130!).
        assert_eq!(drag.on_motion((70.0, 60.0), no_clamp), None);
        assert_eq!(drag.pending_origin, Some((120, 210)));

        // Sync atrasado de uma sequência antiga (seq=99) é ignorado.
        assert_eq!(drag.on_sync_done(99), None);
        assert_eq!(drag.committed_origin, (110, 205));
        assert!(drag.sync_pending());

        // Sync certo (seq=1) chega e aplica o destino pendente (120, 210) com seq=2.
        assert_eq!(
            drag.on_sync_done(1),
            Some(DragCommit {
                origin: (120, 210),
                seq: 2
            })
        );
        assert_eq!(drag.committed_origin, (120, 210));
        assert!(drag.sync_pending());

        // Segundo sync (seq=2) chega sem mais movimento pendente.
        assert_eq!(drag.on_sync_done(2), None);
        assert!(!drag.sync_pending());
    }

    #[test]
    fn effective_scale_uses_integer_ceil_without_viewport_to_avoid_protocol_error() {
        assert!((effective_pin_scale(180, true) - 1.5).abs() < 1e-4);
        assert!((effective_pin_scale(150, true) - 1.25).abs() < 1e-4);
        assert_eq!(effective_pin_scale(180, false), 2.0);
        assert_eq!(effective_pin_scale(120, false), 1.0);
        assert_eq!(effective_pin_scale(0, false), 1.0);
    }

    #[test]
    fn board_enforces_limit_of_8_and_evicts_oldest_releasing_memory() {
        let mut board: PinBoard<Arc<Vec<u8>>> = PinBoard::default();
        let mut weaks = Vec::new();
        for id in 1..=MAX_PINS as u64 {
            let payload = Arc::new(vec![id as u8; 4096]);
            weaks.push(Arc::downgrade(&payload));
            assert!(board.insert(id, payload).is_none());
        }
        assert_eq!(board.len(), MAX_PINS);

        // 9ª imagem remove a 1ª (mais antiga); ao descartar o retorno, a memória é liberada.
        let ninth = Arc::new(vec![9u8; 4096]);
        let evicted = board.insert(9, ninth);
        assert_eq!(evicted.as_ref().map(|(id, _)| *id), Some(1));
        drop(evicted);
        assert!(
            weaks[0].upgrade().is_none(),
            "memória da imagem expulsa deve ser liberada"
        );
        assert_eq!(board.len(), MAX_PINS);

        // Fechar uma específica libera a memória dela imediatamente.
        drop(board.remove(5));
        assert!(weaks[4].upgrade().is_none());
        assert_eq!(board.len(), MAX_PINS - 1);

        // Fechar todas libera todas as restantes.
        drop(board.clear());
        assert!(board.is_empty());
        assert!(weaks.iter().all(|w| w.upgrade().is_none()));
    }

    #[test]
    fn double_click_closes_only_when_same_pin_within_time_and_distance() {
        let mut clicks = ClickTracker::default();
        let t0 = Instant::now();
        assert!(!clicks.register(1, (50.0, 50.0), t0));
        // Longe demais não fecha.
        assert!(!clicks.register(1, (80.0, 50.0), t0 + Duration::from_millis(100)));
        // Outro pin não fecha.
        assert!(!clicks.register(2, (80.0, 50.0), t0 + Duration::from_millis(150)));
        // Mesmo pin, perto e dentro do tempo fecha.
        assert!(clicks.register(2, (82.0, 51.0), t0 + Duration::from_millis(300)));
        // Terceiro clique imediato não dispara outro duplo clique.
        assert!(!clicks.register(2, (82.0, 51.0), t0 + Duration::from_millis(350)));
        // Tempo excedido não fecha.
        assert!(!clicks.register(2, (82.0, 51.0), t0 + Duration::from_secs(2)));
    }

    #[test]
    fn context_menu_clamps_to_screen_and_hits_all_four_actions() {
        // Clique perto do canto inferior direito: o menu não sai da tela.
        let layout = ContextMenuLayout::place((1900.0, 1060.0), (1920.0, 1080.0));
        assert!(layout.x >= 0.0 && layout.x + layout.w <= 1920.0);
        assert!(layout.y >= 0.0 && layout.y + layout.h <= 1080.0);

        // Fora do menu devolve None.
        assert_eq!(layout.hit(layout.x - 5.0, layout.y), None);
        assert_eq!(layout.hit(layout.x, layout.y - 5.0), None);

        // Varrer a linha central acerta as 5 ações na ordem.
        let cx = layout.x + layout.w / 2.0;
        let mut seen = Vec::new();
        for dy in 0..layout.h as i32 {
            if let Some(action) = layout.hit(cx, layout.y + dy as f32)
                && seen.last() != Some(&action)
            {
                seen.push(action);
            }
        }
        assert_eq!(seen, MenuAction::ALL);
    }

    #[test]
    fn decode_png_handles_rgba_rgb_grayscale_and_rejects_corrupt() {
        for (color, rgba, expected_r) in [
            (png::ColorType::Rgba, [200, 100, 50, 255], 200),
            (png::ColorType::Rgb, [180, 90, 40, 255], 180),
            (png::ColorType::Grayscale, [120, 120, 120, 255], 120),
            (png::ColorType::GrayscaleAlpha, [200, 200, 200, 128], 100),
        ] {
            let bytes = solid_png(8, 6, color, rgba);
            let pix = decode_png(&bytes).expect("PNG válido");
            assert_eq!((pix.width(), pix.height()), (8, 6));
            let px = pix.pixel(4, 3).expect("pixel");
            assert!(
                px.red().abs_diff(expected_r) <= 1,
                "cor {color:?}: esperado ~{expected_r}, veio {}",
                px.red()
            );
        }
        assert!(decode_png(b"nao-e-png").is_err());
    }

    #[test]
    fn render_pin_draws_image_border_shadow_and_respects_opacity_and_zoom() {
        let skin = Skin::toolbox();
        let img = solid_pixmap(80, 60, 220, 60, 40, 255);
        let mut state = PinState::centered(1, (80, 60), 1.0, (1920, 1080), &[]);

        let full = render_pin(&img, &state, &skin).expect("render 100%");
        let (ew, eh) = state.buffer_pixel_size();
        assert_eq!((full.width(), full.height()), (ew, eh));
        // Centro contém os pixels vermelhos da imagem.
        let center = full.pixel(full.width() / 2, full.height() / 2).expect("px");
        assert!(center.red() > 200 && center.alpha() == 255);
        // Sombra abaixo da imagem tem pixels semitransparentes fora da imagem.
        let shadow_y = (PIN_SHADOW_PAD as u32) + 60 + 3;
        let shadow_px = full.pixel(full.width() / 2, shadow_y).expect("sombra");
        assert!(shadow_px.alpha() > 0 && shadow_px.alpha() < 255);

        // Opacidade 50 % reduz a opacidade do pixel central pela metade.
        state.opacity = 0.5;
        let half = render_pin(&img, &state, &skin).expect("render 50%");
        let half_center = half.pixel(half.width() / 2, half.height() / 2).expect("px");
        assert!(
            half_center.alpha().abs_diff(128) <= 2,
            "esperado alpha ~128, veio {}",
            half_center.alpha()
        );

        // Zoom 200 % dobra o tamanho da área da imagem renderizada.
        state.opacity = 1.0;
        state.zoom = 2.0;
        let zoomed = render_pin(&img, &state, &skin).expect("render 200%");
        assert!(zoomed.width() > full.width() + 70);
        assert!(zoomed.height() > full.height() + 50);
    }

    #[test]
    fn render_context_menu_paints_card_and_changes_pixels_on_hover() {
        let skin = Skin::toolbox();
        let layout = ContextMenuLayout::place((100.0, 100.0), (1920.0, 1080.0));
        let idle = render_context_menu(&layout, None, 100, 1.0, &skin).expect("menu ocioso");
        let hovered = render_context_menu(&layout, Some(MenuAction::SavePng), 100, 1.0, &skin)
            .expect("menu hover");
        let dimmed = render_context_menu(&layout, None, 70, 1.0, &skin).expect("menu 70%");
        assert_eq!(idle.width(), hovered.width());
        assert_eq!(idle.height(), hovered.height());
        assert_ne!(idle.data(), hovered.data(), "hover deve destacar a opção");
        assert_ne!(
            idle.data(),
            dimmed.data(),
            "percentual de opacidade deve atualizar no menu"
        );
    }

    #[test]
    fn wheel_steps_turn_up_into_positive_and_down_into_negative() {
        let mut acc = WheelAccumulator::default();
        assert_eq!(acc.push(-1, -15.0), 1);
        assert_eq!(acc.push(1, 15.0), -1);
        assert_eq!(acc.push(0, -15.0), 1);
        assert_eq!(acc.push(0, 30.0), -2);
        assert_eq!(acc.push(0, 0.0), 0);
    }

    #[test]
    fn wheel_accumulator_collects_small_touchpad_deltas_until_15_and_resets_on_reversal() {
        let mut acc = WheelAccumulator::default();
        // 7 eventos de -2.0 = -14.0 (< 15): nenhum passo ainda.
        for _ in 0..7 {
            assert_eq!(acc.push(0, -2.0), 0);
        }
        // 8º evento (-16.0): dispara 1 passo para cima e sobra -1.0.
        assert_eq!(acc.push(0, -2.0), 1);
        // Mais 7 eventos de -2.0 (-1.0 - 14.0 = -15.0): dispara o 2º passo exato.
        for _ in 0..6 {
            assert_eq!(acc.push(0, -2.0), 0);
        }
        assert_eq!(acc.push(0, -2.0), 1);
        // Acumula -10.0 e inverte direção (+15.0): resto negativo é descartado.
        assert_eq!(acc.push(0, -10.0), 0);
        assert_eq!(acc.push(0, 15.0), -1);
    }

    #[test]
    fn drag_relative_pointer_tracks_cursor_exactly_with_compositor_delay_0_1_and_4() {
        // Simula o compositor aplicando `set_margin` com atraso de 0, 1 e 4 eventos:
        // com `zwp_relative_pointer_v1`, a posição final é sempre exata em movimento contínuo,
        // aceleração e vai-e-volta.
        for delay in [0usize, 1, 4] {
            let run_pattern = |deltas: &[(f64, f64)]| -> (i32, i32) {
                let mut drag = DragState::start_relative(1, (100, 100));
                let no_clamp = |x, y| (x, y);
                let mut in_flight: std::collections::VecDeque<(usize, u64, (i32, i32))> =
                    std::collections::VecDeque::new();
                let mut applied = (100, 100);
                for (tick, &delta) in deltas.iter().enumerate() {
                    while let Some(&(ready_at, seq, pos)) = in_flight.front() {
                        if ready_at <= tick {
                            in_flight.pop_front();
                            applied = pos;
                            if let Some(next) = drag.on_sync_done(seq) {
                                in_flight.push_back((tick + delay, next.seq, next.origin));
                            }
                        } else {
                            break;
                        }
                    }
                    if let Some(commit) = drag.on_relative_motion(delta, no_clamp) {
                        if delay == 0 {
                            applied = commit.origin;
                            assert_eq!(drag.on_sync_done(commit.seq), None);
                        } else {
                            in_flight.push_back((tick + delay, commit.seq, commit.origin));
                        }
                    }
                }
                while let Some((_, seq, pos)) = in_flight.pop_front() {
                    applied = pos;
                    if let Some(next) = drag.on_sync_done(seq) {
                        in_flight.push_back((0, next.seq, next.origin));
                    }
                }
                if let Some(final_pos) = drag.finish() {
                    applied = final_pos;
                }
                applied
            };

            // 1) Movimento contínuo: 10 px/evento × 30 -> 100 + 300 = 400.
            let steady = vec![(10.0, 0.0); 30];
            assert_eq!(
                run_pattern(&steady),
                (400, 100),
                "movimento contínuo falhou com atraso={delay}"
            );

            // 2) Aceleração: 1..=35 -> soma = 630 -> 100 + 630 = 730.
            let accel: Vec<(f64, f64)> = (1..=35).map(|n| (n as f64, 0.0)).collect();
            assert_eq!(
                run_pattern(&accel),
                (730, 100),
                "aceleração falhou com atraso={delay}"
            );

            // 3) Vai e volta: +10 × 30 depois -10 × 30 -> volta exato a (100, 100).
            let mut roundtrip = vec![(10.0, 5.0); 30];
            roundtrip.extend(vec![(-10.0, -5.0); 30]);
            assert_eq!(
                run_pattern(&roundtrip),
                (100, 100),
                "vai-e-volta falhou com atraso={delay}"
            );
        }
    }

    #[test]
    fn four_k_pin_stays_one_to_one_and_eight_four_k_pins_fit_shm_budget() {
        let pin_4k_1x = PinState::centered(1, (3840, 2160), 1.0, (3840, 2160), &[]);
        assert_eq!(pin_4k_1x.image_logical_size(), (3840.0, 2160.0));
        // Mesmo num monitor 1080p, um recorte 4K a 100 % permanece 1:1.
        let pin_4k_on_1080p = PinState::centered(2, (3840, 2160), 1.0, (1920, 1080), &[]);
        assert_eq!(pin_4k_on_1080p.image_logical_size(), (3840.0, 2160.0));
        // 8 recortes 4K 1:1 (1 buffer SHM ativo cada) cabem no teto global sem expulsão por memória.
        assert!(
            pin_4k_1x.buffer_bytes(1) * MAX_PINS <= MAX_TOTAL_PIN_SHM_BYTES,
            "8 recortes 4K 1:1 devem caber no teto SHM"
        );
    }

    #[test]
    fn diagonal_touchpad_scroll_picks_dominant_axis_and_never_leaks_to_opacity() {
        let mut wv = WheelAccumulator::default();
        let mut wh = WheelAccumulator::default();
        let mut zooms = 0;
        let mut opacities = 0;
        // 10 eventos diagonais com vertical dominante (-6.0) e ruído horizontal (+3.0).
        for _ in 0..10 {
            if let Some(intent) = resolve_pin_axis((0, -6.0), (0, 3.0), false, &mut wv, &mut wh) {
                match intent {
                    AxisIntent::Zoom(steps) => zooms += steps,
                    AxisIntent::Opacity(steps) => opacities += steps,
                }
            }
        }
        assert_eq!(zooms, 4, "60/15 = 4 passos de zoom");
        assert_eq!(
            opacities, 0,
            "ruído horizontal não pode vazar para opacidade"
        );

        // Rolagem horizontal claramente dominante altera opacidade e não dá zoom.
        let mut h_zooms = 0;
        let mut h_opacities = 0;
        for _ in 0..5 {
            if let Some(intent) = resolve_pin_axis((0, 1.0), (0, 6.0), false, &mut wv, &mut wh) {
                match intent {
                    AxisIntent::Zoom(steps) => h_zooms += steps,
                    AxisIntent::Opacity(steps) => h_opacities += steps,
                }
            }
        }
        assert_eq!(h_zooms, 0);
        assert_eq!(h_opacities, 2);
    }

    #[test]
    fn drag_finish_flushes_pending_origin_when_released_with_sync_in_flight() {
        let mut drag = DragState::start(1, (100, 100), (50.0, 50.0));
        let no_clamp = |x, y| (x, y);
        let c1 = drag.on_motion((60.0, 50.0), no_clamp).expect("commit 1");
        assert_eq!(c1.origin, (110, 100));
        // Movimento enquanto sync está pendente guarda o destino final.
        assert_eq!(drag.on_motion((85.0, 70.0), no_clamp), None);
        // Soltar antes do sync voltar precisa aplicar o trecho final (135, 120).
        assert_eq!(drag.finish(), Some((135, 120)));

        // Sem pendente diferente do já enviado, finish devolve None.
        let mut drag2 = DragState::start(2, (100, 100), (50.0, 50.0));
        let c2 = drag2.on_motion((60.0, 50.0), no_clamp).expect("commit");
        assert_eq!(drag2.on_sync_done(c2.seq), None);
        assert_eq!(drag2.finish(), None);
    }

    #[test]
    fn initial_output_is_locked_after_first_enter_so_neighbor_monitor_does_not_reclamp() {
        let mut pin = PinState::centered(1, (300, 200), 1.0, (1920, 1080), &[]);
        // 1º enter (ainda sem saída fixada): aceita o tamanho real do monitor e centraliza.
        assert!(pin.accept_initial_output(false, (2560, 1440), &[]));
        assert_eq!(pin.output_size, (2560, 1440));
        let locked_pos = (pin.x, pin.y);

        // 2º enter (invadiu monitor vizinho menor durante arraste): ignora completamente!
        pin.x = 2400;
        pin.user_moved = true;
        assert!(!pin.accept_initial_output(true, (1366, 768), &[]));
        assert_eq!(pin.output_size, (2560, 1440));
        assert_eq!(pin.x, 2400);
        assert_eq!(pin.y, locked_pos.1);
    }

    #[test]
    fn context_menu_has_opacity_controls_that_keep_menu_open_and_idle_timeout() {
        assert_eq!(MenuAction::ALL.len(), 5);
        assert!(MenuAction::ALL.contains(&MenuAction::Opacity));
        assert!(!MenuAction::Opacity.closes_menu());
        assert!(MenuAction::CopyImage.closes_menu());
        assert!(MenuAction::Close.closes_menu());
        assert_eq!(MenuAction::Opacity.display_label(100), "Opacidade 100%");
        assert_eq!(MenuAction::Opacity.display_label(80), "Opacidade 80%");
        assert_eq!(MenuAction::Opacity.display_label(20), "Opacidade 20%");

        let now = Instant::now();
        assert_eq!(menu_poll_timeout_ms(None, now), None);
        assert_eq!(
            menu_poll_timeout_ms(Some(now + MENU_IDLE_TIMEOUT), now),
            Some(MENU_IDLE_TIMEOUT.as_millis() as i32)
        );
        assert_eq!(menu_poll_timeout_ms(Some(now), now), Some(0));
    }

    #[test]
    fn menu_opacity_row_renders_updated_value_in_place() {
        let skin = Skin::toolbox();
        let layout = ContextMenuLayout::place((100.0, 100.0), (1920.0, 1080.0));
        let full = render_context_menu(&layout, Some(MenuAction::Opacity), 100, 1.0, &skin)
            .expect("menu 100%");
        let eighty = render_context_menu(&layout, Some(MenuAction::Opacity), 80, 1.0, &skin)
            .expect("menu 80%");
        let twenty = render_context_menu(&layout, Some(MenuAction::Opacity), 20, 1.0, &skin)
            .expect("menu 20%");

        let row_slice = |pix: &Pixmap, action: MenuAction| -> Vec<u8> {
            let (y0, y1) = layout.item_y_bounds(action);
            let stride = pix.width() as usize * 4;
            let start = (y0.floor() as usize) * stride;
            let end = (y1.ceil() as usize).min(pix.height() as usize) * stride;
            pix.data()[start..end].to_vec()
        };

        // A faixa da linha de opacidade muda a cada valor (100% -> 80% -> 20%).
        assert_ne!(
            row_slice(&full, MenuAction::Opacity),
            row_slice(&eighty, MenuAction::Opacity),
            "linha de opacidade deve atualizar de 100% para 80%"
        );
        assert_ne!(
            row_slice(&eighty, MenuAction::Opacity),
            row_slice(&twenty, MenuAction::Opacity),
            "linha de opacidade deve atualizar de 80% para 20%"
        );
        // As demais linhas do cartão permanecem intactas.
        assert_eq!(
            row_slice(&full, MenuAction::CopyImage),
            row_slice(&eighty, MenuAction::CopyImage)
        );
        assert_eq!(
            row_slice(&full, MenuAction::CloseAll),
            row_slice(&twenty, MenuAction::CloseAll)
        );
    }

    #[test]
    fn menu_wheel_over_opacity_changes_state_and_image_immediately_without_closing() {
        let skin = Skin::toolbox();
        let img = solid_pixmap(60, 40, 220, 80, 40, 255);
        let mut pin = PinState::centered(1, (60, 40), 1.0, (1920, 1080), &[]);
        let layout = ContextMenuLayout::place((200.0, 200.0), (1920.0, 1080.0));
        let (oy0, oy1) = layout.item_y_bounds(MenuAction::Opacity);
        let on_opacity = (layout.x + layout.w / 2.0, layout.y + (oy0 + oy1) / 2.0);
        let mut wheel_v = WheelAccumulator::default();

        // Roda discreta para baixo reduz em passos de 10% até o piso de 20%, sem fechar o menu.
        for expected_pct in [90u8, 80, 70, 60, 50, 40, 30, 20] {
            let outcome = resolve_menu_axis(&layout, on_opacity, (1, 15.0), (0, 0.0), &mut wheel_v);
            assert_eq!(outcome, MenuAxisOutcome::ChangeOpacity(-1));
            assert!(pin.apply_opacity(-1));
            assert_eq!(pin.opacity_pct(), expected_pct);
        }
        // Já no piso de 20%: a roda não fecha o menu e não cai abaixo de 20%.
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (1, 15.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::ChangeOpacity(-1)
        );
        assert!(!pin.apply_opacity(-1));
        assert_eq!(pin.opacity_pct(), 20);

        // A imagem renderizada reflete imediatamente os 20% (~51 de alpha).
        let rendered_20 = render_pin(&img, &pin, &skin).expect("render 20%");
        let center_20 = rendered_20
            .pixel(rendered_20.width() / 2, rendered_20.height() / 2)
            .expect("pixel central");
        assert!(
            center_20.alpha().abs_diff(51) <= 2,
            "esperado alpha ~51 a 20%, veio {}",
            center_20.alpha()
        );

        // Roda para cima sobe até 100%.
        for expected_pct in [30u8, 40, 50, 60, 70, 80, 90, 100] {
            let outcome =
                resolve_menu_axis(&layout, on_opacity, (-1, -15.0), (0, 0.0), &mut wheel_v);
            assert_eq!(outcome, MenuAxisOutcome::ChangeOpacity(1));
            assert!(pin.apply_opacity(1));
            assert_eq!(pin.opacity_pct(), expected_pct);
        }
        assert!(!pin.apply_opacity(1));
        assert_eq!(pin.opacity_pct(), 100);
    }

    #[test]
    fn menu_wheel_touchpad_accumulates_over_opacity_and_resets_on_reversal() {
        let mut pin = PinState::centered(1, (80, 60), 1.0, (1920, 1080), &[]);
        let layout = ContextMenuLayout::place((200.0, 200.0), (1920.0, 1080.0));
        let (oy0, oy1) = layout.item_y_bounds(MenuAction::Opacity);
        let on_opacity = (layout.x + layout.w / 2.0, layout.y + (oy0 + oy1) / 2.0);
        let mut wheel_v = WheelAccumulator::default();

        // 7 deltas de +2.0 = 14.0 (< 15.0): mantém menu aberto (reinicia prazo) sem dar passo ainda.
        for _ in 0..7 {
            assert_eq!(
                resolve_menu_axis(&layout, on_opacity, (0, 2.0), (0, 0.0), &mut wheel_v),
                MenuAxisOutcome::KeepOpen
            );
            assert_eq!(pin.opacity_pct(), 100);
        }
        // 8º delta (+2.0 -> 16.0): dispara 1 passo para baixo (100% -> 90%).
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (0, 2.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::ChangeOpacity(-1)
        );
        assert!(pin.apply_opacity(-1));
        assert_eq!(pin.opacity_pct(), 90);

        // Acumula +10.0 e inverte para -15.0: descarta resto positivo e sobe para 100%.
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (0, 10.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (0, -15.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::ChangeOpacity(1)
        );
        assert!(pin.apply_opacity(1));
        assert_eq!(pin.opacity_pct(), 100);
    }

    #[test]
    fn menu_wheel_over_card_or_separator_keeps_open_and_outside_closes() {
        let layout = ContextMenuLayout::place((200.0, 200.0), (1920.0, 1080.0));
        let mut wheel_v = WheelAccumulator::default();

        // Sobre outra opção do cartão: não fecha e não muda opacidade.
        let (cy0, cy1) = layout.item_y_bounds(MenuAction::CopyImage);
        let on_copy = (layout.x + layout.w / 2.0, layout.y + (cy0 + cy1) / 2.0);
        assert_eq!(
            resolve_menu_axis(&layout, on_copy, (1, 15.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );

        // Sobre a divisória (dentro do cartão, entre opções): também não fecha o menu.
        let sep_y = layout.separator_ys()[0];
        let on_sep = (layout.x + layout.w / 2.0, layout.y + sep_y);
        assert!(layout.contains(on_sep.0, on_sep.1));
        assert_eq!(layout.hit(on_sep.0, on_sep.1), None);
        assert_eq!(
            resolve_menu_axis(&layout, on_sep, (1, 15.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );

        // Fora do cartão com rolagem real: fecha o menu.
        let outside = (layout.x - 10.0, layout.y + 10.0);
        assert_eq!(
            resolve_menu_axis(&layout, outside, (1, 15.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::CloseMenu
        );
        assert_eq!(
            resolve_menu_axis(&layout, outside, (0, 4.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::CloseMenu
        );

        // Micro-ruído (< 1.0) fora do cartão é ignorado.
        assert_eq!(
            resolve_menu_axis(&layout, outside, (0, 0.2), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::Ignore
        );

        // Acúmulo parcial sobre Opacidade é descartado ao rolar em outra opção do cartão.
        let (oy0, oy1) = layout.item_y_bounds(MenuAction::Opacity);
        let on_opacity = (layout.x + layout.w / 2.0, layout.y + (oy0 + oy1) / 2.0);
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (0, 10.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );
        assert_eq!(
            resolve_menu_axis(&layout, on_copy, (0, 5.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );
        // Voltando para Opacidade, +10.0 sozinho não completa 15.0 (o resto anterior foi zerado).
        assert_eq!(
            resolve_menu_axis(&layout, on_opacity, (0, 10.0), (0, 0.0), &mut wheel_v),
            MenuAxisOutcome::KeepOpen
        );
    }

    #[test]
    fn menu_axis_effect_updates_opacity_and_restarts_idle_deadline_without_redundant_redraws() {
        let mut pin = PinState::centered(1, (80, 60), 1.0, (1920, 1080), &[]);
        let layout = ContextMenuLayout::place((200.0, 200.0), (1920.0, 1080.0));
        let (oy0, oy1) = layout.item_y_bounds(MenuAction::Opacity);
        let on_opacity = (layout.x + layout.w / 2.0, layout.y + (oy0 + oy1) / 2.0);
        let outside = (layout.x - 20.0, layout.y + 10.0);
        let t0 = Instant::now();
        let mut menu_pct = pin.opacity_pct();
        let mut deadline = t0 + MENU_IDLE_TIMEOUT;
        let mut wheel_v = WheelAccumulator::default();

        // 1. Touchpad parcial 4 s depois: reinicia o prazo de 10 s, sem redesenhar nem fechar.
        let t1 = t0 + Duration::from_secs(4);
        let eff_partial = apply_menu_axis_effect(
            &mut pin,
            &mut menu_pct,
            &mut deadline,
            &mut wheel_v,
            &layout,
            on_opacity,
            (0, 5.0),
            (0, 0.0),
            t1,
        );
        assert_eq!(
            eff_partial,
            MenuAxisEffect {
                close_menu: false,
                pin_dirty: false,
                menu_dirty: false,
            }
        );
        assert_eq!(deadline, t1 + MENU_IDLE_TIMEOUT);
        assert_eq!(menu_pct, 100);

        // 2. Completa o passo (+10.0 -> 15.0) 2 s depois: reduz para 90%, marca imagem e menu
        //    como dirty e reinicia novamente o prazo de 10 s.
        let t2 = t1 + Duration::from_secs(2);
        let eff_step = apply_menu_axis_effect(
            &mut pin,
            &mut menu_pct,
            &mut deadline,
            &mut wheel_v,
            &layout,
            on_opacity,
            (0, 10.0),
            (0, 0.0),
            t2,
        );
        assert_eq!(
            eff_step,
            MenuAxisEffect {
                close_menu: false,
                pin_dirty: true,
                menu_dirty: true,
            }
        );
        assert_eq!(pin.opacity_pct(), 90);
        assert_eq!(menu_pct, 90);
        assert_eq!(deadline, t2 + MENU_IDLE_TIMEOUT);

        // 3. Sobe para 100% e tenta subir além do teto: no teto não redesenha à toa, não fecha e
        //    ainda reinicia o prazo de 10 s.
        let t3 = t2 + Duration::from_secs(1);
        let eff_up = apply_menu_axis_effect(
            &mut pin,
            &mut menu_pct,
            &mut deadline,
            &mut wheel_v,
            &layout,
            on_opacity,
            (-1, -15.0),
            (0, 0.0),
            t3,
        );
        assert!(eff_up.pin_dirty && eff_up.menu_dirty && !eff_up.close_menu);
        assert_eq!(menu_pct, 100);

        let t4 = t3 + Duration::from_secs(3);
        let eff_clamped = apply_menu_axis_effect(
            &mut pin,
            &mut menu_pct,
            &mut deadline,
            &mut wheel_v,
            &layout,
            on_opacity,
            (-1, -15.0),
            (0, 0.0),
            t4,
        );
        assert_eq!(
            eff_clamped,
            MenuAxisEffect {
                close_menu: false,
                pin_dirty: false,
                menu_dirty: false,
            }
        );
        assert_eq!(deadline, t4 + MENU_IDLE_TIMEOUT);

        // 4. Roda fora do cartão fecha o menu sem alterar opacidade.
        let t5 = t4 + Duration::from_secs(1);
        let eff_close = apply_menu_axis_effect(
            &mut pin,
            &mut menu_pct,
            &mut deadline,
            &mut wheel_v,
            &layout,
            outside,
            (1, 15.0),
            (0, 0.0),
            t5,
        );
        assert!(eff_close.close_menu);
        assert!(!eff_close.pin_dirty && !eff_close.menu_dirty);
        assert_eq!(pin.opacity_pct(), 100);
    }

    #[test]
    fn menu_click_on_opacity_toggles_between_full_and_last_value_and_wheel_works_after() {
        let mut pin = PinState::centered(1, (80, 60), 1.0, (1920, 1080), &[]);
        let layout = ContextMenuLayout::place((200.0, 200.0), (1920.0, 1080.0));
        let (oy0, oy1) = layout.item_y_bounds(MenuAction::Opacity);
        let on_opacity = (layout.x + layout.w / 2.0, layout.y + (oy0 + oy1) / 2.0);
        let mut wheel_v = WheelAccumulator::default();

        // Imagem nova a 100%: clicar na linha não fecha e não faz nada estranho.
        assert!(!MenuAction::Opacity.closes_menu());
        assert!(!pin.toggle_opacity());
        assert_eq!(pin.opacity_pct(), 100);

        // Logo depois do clique, a rodinha funciona imediatamente (100% -> 90% -> 80%).
        for expected in [90u8, 80] {
            let outcome = resolve_menu_axis(&layout, on_opacity, (1, 15.0), (0, 0.0), &mut wheel_v);
            assert_eq!(outcome, MenuAxisOutcome::ChangeOpacity(-1));
            assert!(pin.apply_opacity(-1));
            assert_eq!(pin.opacity_pct(), expected);
        }

        // Clicar agora alterna 80% -> 100% -> 80%.
        assert!(pin.toggle_opacity());
        assert_eq!(pin.opacity_pct(), 100);
        assert!(pin.toggle_opacity());
        assert_eq!(pin.opacity_pct(), 80);

        // Mudar por outro caminho (ex.: roda horizontal / botão do meio) atualiza o último valor.
        assert!(pin.apply_opacity(-3));
        assert_eq!(pin.opacity_pct(), 50);
        assert!(pin.toggle_opacity());
        assert_eq!(pin.opacity_pct(), 100);
        assert!(pin.toggle_opacity());
        assert_eq!(pin.opacity_pct(), 50);
    }

    #[test]
    fn middle_button_plus_wheel_still_changes_opacity_on_pin() {
        let mut wv = WheelAccumulator::default();
        let mut wh = WheelAccumulator::default();
        assert_eq!(
            resolve_pin_axis((1, 15.0), (0, 0.0), true, &mut wv, &mut wh),
            Some(AxisIntent::Opacity(-1))
        );
        assert_eq!(
            resolve_pin_axis((-1, -15.0), (0, 0.0), true, &mut wv, &mut wh),
            Some(AxisIntent::Opacity(1))
        );
    }

    #[test]
    fn memory_caps_buffer_side_to_twice_output_and_enforces_total_budget() {
        // Tela 800x600 @ 1x: lado máximo = 2 * 800 = 1600.
        let mut small = PinState::centered(1, (1000, 800), 1.0, (800, 600), &[]);
        for _ in 0..40 {
            small.apply_zoom(1, None);
        }
        let (bw, bh) = small.buffer_pixel_size();
        assert!(
            bw <= 1600 && bh <= 1600,
            "lado {bw}x{bh} passou de 2x saída"
        );

        // Orçamento restante apertado impede zoom que ultrapasse o teto total de memória.
        let mut budgeted = PinState::centered(2, (600, 600), 1.0, (1920, 1080), &[]);
        let current_buf = budgeted.buffer_bytes(1);
        // Com teto igual ao buffer atual, não pode crescer.
        assert!(!budgeted.apply_zoom_with_budget(1, None, current_buf));
        // Reduzir continua permitido mesmo no teto.
        assert!(budgeted.apply_zoom_with_budget(-1, None, current_buf));
        // 8 pins ampliados ao teto individual ultrapassam o teto SHM global, acionando limite.
        let mut zoomed = PinState::centered(3, (2560, 1440), 1.0, (2560, 1440), &[]);
        for _ in 0..20 {
            zoomed.apply_zoom(1, None);
        }
        assert!(
            zoomed.buffer_bytes(1) * MAX_PINS > MAX_TOTAL_PIN_SHM_BYTES,
            "o teto global SHM deve limitar 8 pins fortemente ampliados"
        );
    }

    #[test]
    fn report_pin_error_sends_integration_error_event_and_notice() {
        let (tx, rx) = mpsc::channel();
        let noticed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&noticed);
        let on_notice: Arc<dyn Fn(Result<String, String>) + Send + Sync> =
            Arc::new(move |res| sink.lock().expect("lock").push(res));
        report_pin_error(Some(&tx), &on_notice, "falha Wayland simulada");
        let ev = rx.try_recv().expect("evento");
        assert!(matches!(
            ev,
            toolbox_core::DaemonEvent::IntegrationError { source: "pin", .. }
        ));
        assert!(matches!(
            noticed.lock().expect("lock").as_slice(),
            [Err(msg)] if msg.contains("falha Wayland simulada")
        ));
    }

    #[test]
    fn sample_check_png_is_valid_and_decodes_to_expected_dimensions() {
        let png = sample_check_png();
        let pix = decode_png(&png).expect("PNG de teste");
        assert_eq!((pix.width(), pix.height()), (360, 220));
    }

    #[test]
    fn buffer_side_caps_giant_screenshot_at_400_percent() {
        let mut pin = PinState::centered(1, (3840, 2160), 1.0, (3840, 2160), &[]);
        for _ in 0..40 {
            pin.apply_zoom(1, None);
        }
        let (bw, bh) = pin.buffer_pixel_size();
        assert!(bw <= MAX_BUFFER_SIDE && bh <= MAX_BUFFER_SIDE);
    }

    #[test]
    fn drag_ignores_jitter_below_threshold_and_clamps_to_keep_handle_visible() {
        let pin = PinState::centered(1, (200, 100), 1.0, (1920, 1080), &[]);
        let mut drag = DragState::start(1, (pin.x, pin.y), (100.0, 50.0));
        // Tremor de 1 px não inicia arraste.
        assert_eq!(
            drag.on_motion((101.0, 50.5), |x, y| pin.clamp_coords(x, y)),
            None
        );
        assert!(!drag.moved);

        // Arrastar muito além da borda direita ainda mantém faixa mínima acessível na tela.
        let moved = drag
            .on_motion((5000.0, 5000.0), |x, y| pin.clamp_coords(x, y))
            .expect("clamped")
            .origin;
        let pad = PIN_SHADOW_PAD.round() as i32;
        assert!(moved.0 + pad <= 1920 - MIN_VISIBLE_HANDLE as i32);
        assert!(moved.1 + pad <= 1080 - MIN_VISIBLE_HANDLE as i32);
    }

    #[test]
    fn input_rect_covers_image_and_excludes_outer_shadow_padding() {
        let pin = PinState::centered(1, (200, 100), 1.0, (1920, 1080), &[]);
        let (rx, ry, rw, rh) = pin.input_rect();
        assert!(
            rx > 0 && ry > 0,
            "margem externa da sombra deixa cliques passarem"
        );
        assert!(rw >= 200 && rh >= 100, "imagem inteira é clicável");
        let (sw, sh) = pin.surface_logical_size();
        assert!((rx + rw) < sw as i32 && (ry + rh) < sh as i32);
    }

    #[test]
    fn context_menu_and_pin_clamp_across_small_and_large_screens() {
        for (w, h) in [(800, 600), (1366, 768), (1920, 1080), (3840, 2160)] {
            // Menu contextual nos 4 cantos nunca sai da tela e mantém as 5 opções clicáveis.
            for corner in [
                (0.0, 0.0),
                (w as f32 - 1.0, 0.0),
                (0.0, h as f32 - 1.0),
                (w as f32 - 1.0, h as f32 - 1.0),
            ] {
                let layout = ContextMenuLayout::place(corner, (w as f32, h as f32));
                assert!(layout.x >= 0.0 && layout.x + layout.w <= w as f32);
                assert!(layout.y >= 0.0 && layout.y + layout.h <= h as f32);
                let cx = layout.x + layout.w / 2.0;
                let mut seen = Vec::new();
                for dy in 0..layout.h as i32 {
                    if let Some(action) = layout.hit(cx, layout.y + dy as f32)
                        && seen.last() != Some(&action)
                    {
                        seen.push(action);
                    }
                }
                assert_eq!(seen, MenuAction::ALL);
            }

            // Pin arrastado muito além das 4 bordas mantém faixa mínima visível dentro da tela.
            let pin = PinState::centered(1, (320, 200), 1.0, (w, h), &[]);
            let (sw, sh) = pin.surface_logical_size();
            let pad = PIN_SHADOW_PAD.round() as i32;
            let handle = MIN_VISIBLE_HANDLE.round() as i32;
            let (lx, ly) = pin.clamp_coords(-5000, -5000);
            assert!(lx + sw as i32 - pad >= handle);
            assert!(ly + sh as i32 - pad >= handle);
            let (rx, ry) = pin.clamp_coords(10_000, 10_000);
            assert!(rx + pad <= w - handle);
            assert!(ry + pad <= h - handle);
        }
    }

    #[test]
    #[ignore = "requer compositor Wayland ativo (KWin); rode com -- --ignored --nocapture"]
    fn live_wayland_probe_pin_lifecycle_move_zoom_menu_and_limit() {
        let callbacks = PinCallbacks {
            copy_png: Arc::new(|_| Ok(())),
            save_png: Arc::new(|_| Ok("/tmp".into())),
            on_notice: Arc::new(|_| {}),
            events: None,
            on_empty: None,
            hold: None,
        };
        let mut rt = PinRuntime::connect(Theme::toolbox(), callbacks).expect("conecta Wayland");
        let qh = rt.queue.handle();
        let png = solid_png(120, 80, png::ColorType::Rgba, [0x40, 0x80, 0xF0, 0xFF]);

        // 1. Abre pin e espera configure + primeiro desenho.
        let added = rt
            .app
            .add_pin(png.clone(), Rc::clone(&rt.app.skin), None, &qh)
            .expect("add_pin");
        assert!(!added.evicted_oldest());
        assert!(
            rt.app.relative_pointer.is_some(),
            "KWin deve expor zwp_relative_pointer_v1"
        );
        rt.queue.roundtrip(&mut rt.app).expect("roundtrip 1");
        let pin = rt.app.pins.get(added.id).expect("pin existe");
        eprintln!(
            "[probe] após add_pin roundtrip: configured={} dirty={} logical={:?} pos=({},{}) scale={}",
            pin.configured,
            pin.dirty,
            pin.state.surface_logical_size(),
            pin.state.x,
            pin.state.y,
            pin.state.screen_scale
        );
        assert!(pin.configured, "compositor deve configurar a surface");
        assert!(pin.dirty, "primeiro desenho deve ficar pendente");
        rt.app.draw_dirty().expect("draw inicial");
        rt.queue.roundtrip(&mut rt.app).expect("roundtrip pós-draw");
        let pin = rt.app.pins.get(added.id).expect("pin");
        assert!(!pin.dirty, "parado não deve ficar dirty");
        assert_eq!(
            pin.bufs.len(),
            1,
            "apenas 1 buffer SHM deve ser alocado inicialmente (2º só sob demanda)"
        );

        // 1b. Parado por 100 ms: nada pede redesenho.
        std::thread::sleep(Duration::from_millis(100));
        rt.queue.roundtrip(&mut rt.app).expect("roundtrip parado");
        assert!(
            !rt.app.pins.get(added.id).expect("pin").dirty,
            "ocioso não pode redesenhar"
        );

        // 2. Simula set_margin positivo e negativo (arraste perto da borda).
        let (old_x, old_y) = {
            let p = rt.app.pins.get(added.id).expect("pin");
            (p.state.x, p.state.y)
        };
        for (nx, ny) in [(old_x + 40, old_y + 25), (-20, -15)] {
            let pin = rt.app.pins.get_mut(added.id).expect("pin");
            pin.state.x = nx;
            pin.state.y = ny;
            pin.layer.set_margin(ny, 0, 0, nx);
            pin.layer.commit();
            rt.queue
                .roundtrip(&mut rt.app)
                .expect("roundtrip pós-margin");
            assert!(
                !rt.app.pins.get(added.id).expect("pin").dirty,
                "mover margem não deve exigir redesenho"
            );
        }

        // 3. Simula zoom (+2 passos) e verifica resize + configure no KWin.
        let old_logical = rt
            .app
            .pins
            .get(added.id)
            .expect("pin")
            .state
            .surface_logical_size();
        assert!(
            rt.app
                .pins
                .get_mut(added.id)
                .expect("pin")
                .state
                .apply_zoom(2, None)
        );
        rt.app.apply_pin_geometry(added.id);
        rt.app.draw_dirty().expect("draw pós-zoom");
        rt.queue.roundtrip(&mut rt.app).expect("roundtrip pós-zoom");
        let pin = rt.app.pins.get(added.id).expect("pin");
        let new_logical = pin.state.surface_logical_size();
        eprintln!(
            "[probe] após zoom: old={old_logical:?} new={new_logical:?} last_drawn={:?} dirty={}",
            pin.last_drawn_logical, pin.dirty
        );
        assert!(new_logical.0 > old_logical.0 && new_logical.1 > old_logical.1);
        assert_eq!(pin.last_drawn_logical, new_logical);
        assert!(
            !pin.dirty,
            "após zoom e roundtrip não deve ficar em loop de redesenho"
        );

        // 4. Simula opacidade (-3 passos).
        assert!(
            rt.app
                .pins
                .get_mut(added.id)
                .expect("pin")
                .state
                .apply_opacity(-3)
        );
        rt.app.pins.get_mut(added.id).expect("pin").dirty = true;
        rt.app.draw_dirty().expect("draw pós-opacidade");
        rt.queue
            .roundtrip(&mut rt.app)
            .expect("roundtrip pós-opacidade");
        assert!(!rt.app.pins.get(added.id).expect("pin").dirty);

        // 5. Abre menu de clique direito, desenha e fecha.
        rt.app.open_menu(added.id, (30.0, 30.0), &qh);
        rt.queue.roundtrip(&mut rt.app).expect("roundtrip menu");
        assert!(
            rt.app
                .menu
                .as_ref()
                .is_some_and(|m| m.configured && m.dirty),
            "menu contextual deve configurar"
        );
        rt.app.draw_dirty().expect("draw menu");
        rt.queue
            .roundtrip(&mut rt.app)
            .expect("roundtrip menu draw");
        assert!(rt.app.menu.as_ref().is_some_and(|m| !m.dirty));
        // Ação de opacidade no menu (roda sobre a linha e clique para alternar) mantém menu aberto.
        let (oy0, oy1) = rt
            .app
            .menu
            .as_ref()
            .expect("menu")
            .layout
            .item_y_bounds(MenuAction::Opacity);
        let on_opacity = {
            let l = &rt.app.menu.as_ref().expect("menu").layout;
            (l.x + l.w / 2.0, l.y + (oy0 + oy1) / 2.0)
        };
        {
            let menu = rt.app.menu.as_mut().expect("menu");
            let pin = rt.app.pins.get_mut(added.id).expect("pin");
            let effect = apply_menu_axis_effect(
                &mut pin.state,
                &mut menu.opacity_pct,
                &mut menu.deadline,
                &mut menu.wheel_v,
                &menu.layout,
                on_opacity,
                (1, 15.0),
                (0, 0.0),
                Instant::now(),
            );
            assert!(!effect.close_menu);
            assert!(effect.pin_dirty && effect.menu_dirty);
            pin.dirty = true;
            menu.dirty = true;
        }
        rt.app.execute_menu_action(added.id, MenuAction::Opacity);
        assert!(
            rt.app.menu.is_some(),
            "ajuste de opacidade mantém menu aberto"
        );
        rt.app.draw_dirty().expect("redraw menu + pin opacidade");
        rt.queue
            .roundtrip(&mut rt.app)
            .expect("roundtrip menu opacidade");
        rt.app.close_menu();
        rt.queue
            .roundtrip(&mut rt.app)
            .expect("roundtrip close menu");
        assert!(rt.app.menu.is_none());

        // 6. Testa limite de 8 (adiciona mais 8 => total 9, 9ª expulsa a 1ª).
        for n in 2..=MAX_PINS {
            let res = rt
                .app
                .add_pin(png.clone(), Rc::clone(&rt.app.skin), None, &qh)
                .expect("add pin");
            assert_eq!(res.eviction, PinEviction::None, "pin {n} não deve expulsar");
        }
        let ninth = rt
            .app
            .add_pin(png.clone(), Rc::clone(&rt.app.skin), None, &qh)
            .expect("add 9th");
        assert_eq!(
            ninth.eviction,
            PinEviction::LimitReached,
            "9º pin deve expulsar o mais antigo por limite de 8"
        );
        assert!(
            rt.app.pins.get(added.id).is_none(),
            "1º pin deve ter sido fechado"
        );
        assert_eq!(rt.app.pins.len(), MAX_PINS);
        rt.app.close_all();
        rt.queue
            .roundtrip(&mut rt.app)
            .expect("roundtrip close_all");
        assert!(rt.app.pins.is_empty());

        // 7. Testa PinHandle de ponta a ponta (thread real, PNG inválido não derruba, limite de 8, on_empty).
        let (empty_tx, empty_rx) = mpsc::sync_channel::<()>(1);
        let handle = PinHandle::spawn(
            Theme::toolbox(),
            PinCallbacks {
                copy_png: Arc::new(|_| Ok(())),
                save_png: Arc::new(|_| Ok("/tmp".into())),
                on_notice: Arc::new(|_| {}),
                events: None,
                on_empty: Some(Arc::new(move || {
                    let _ = empty_tx.try_send(());
                })),
                hold: None,
            },
        )
        .expect("spawn PinHandle");
        assert!(matches!(
            handle.pin_png(b"invalido".to_vec()),
            Err(PinError::InvalidImage(_))
        ));
        assert!(
            handle.is_running(),
            "PNG inválido não pode derrubar a thread"
        );
        for _ in 0..MAX_PINS {
            let added = handle.pin_png(png.clone()).expect("pin válido");
            assert_eq!(added.eviction, PinEviction::None);
        }
        let evicted = handle.pin_png(png).expect("9º pin");
        assert_eq!(evicted.eviction, PinEviction::LimitReached);
        handle.set_theme(&Theme::toolbox());
        handle.close_all();
        empty_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("on_empty deve disparar ao fechar todas");
        drop(handle);
    }
}
