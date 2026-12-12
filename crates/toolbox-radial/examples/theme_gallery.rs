//! Galeria dos temas para conferir com o canvas: grava, em `$1` (uma pasta), um RGBA cru por
//! tema (`<nome>.rgba`, com `<nome>.txt` dizendo largura e altura). Menu parado com o item 4
//! em foco, submenu com o voltar, e as pílulas embaixo.
use std::io::Write;

use toolbox_radial::{RadialIcon, Skin, builtin_catalog, layout};

const LABELS: [&str; 8] = [
    "Ditado",
    "Copiar",
    "Colar",
    "Histórico",
    "Texto IA",
    "Texto",
    "Imagens",
    "Apps",
];

fn icon(px: u32) -> RadialIcon {
    // Um anel com um traço: só para ver a cor e a posição do ícone.
    let mut rgba = Vec::with_capacity((px * px * 4) as usize);
    let c = px as f32 / 2.0;
    for y in 0..px {
        for x in 0..px {
            let d = ((x as f32 + 0.5 - c).hypot(y as f32 + 0.5 - c) - c * 0.6).abs();
            let on =
                d < px as f32 * 0.08 || ((x as f32 - c).abs() < px as f32 * 0.06 && y as f32 > c);
            let a = if on { 255 } else { 0 };
            rgba.extend([a, a / 2, a / 3, a]);
        }
    }
    RadialIcon::new(px, px, rgba).expect("ícone")
}

fn main() {
    let dir = std::env::args().nth(1).expect("pasta de saída");
    let catalog = builtin_catalog();
    let names: Vec<String> = catalog.names().map(|(n, _)| n.to_owned()).collect();
    for name in names {
        let skin = Skin::new(catalog.resolve(&name).expect("tema"));
        let scale = 1.0;
        let l = layout(8, scale);
        let side = (l.center.0 * 2.0).ceil() as u32;
        let ic = icon(skin.icon_px(&l));
        let icons: Vec<Option<&RadialIcon>> = vec![Some(&ic); 8];
        let (w, h) = (side * 2, side + 140);
        let mut out = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        out.fill(tiny_skia::Color::from_rgba8(128, 128, 128, 255));
        let mut tile = tiny_skia::Pixmap::new(side, side).expect("tile");
        let settled = skin.open_animation_ms(8) + 1.0;
        skin.render_menu(
            &mut tile.as_mut(),
            &l,
            &LABELS,
            &icons,
            Some(4),
            None,
            settled,
        );
        out.draw_pixmap(
            0,
            0,
            tile.as_ref(),
            &Default::default(),
            Default::default(),
            None,
        );
        skin.render_menu(
            &mut tile.as_mut(),
            &l,
            &LABELS,
            &icons,
            Some(1),
            Some(true),
            settled,
        );
        out.draw_pixmap(
            side as i32,
            0,
            tile.as_ref(),
            &Default::default(),
            Default::default(),
            None,
        );
        let mut y = side as i32 + 4;
        let mut x = 4;
        let mut put = |p: &tiny_skia::Pixmap, out: &mut tiny_skia::Pixmap| {
            out.draw_pixmap(
                x,
                y,
                p.as_ref(),
                &Default::default(),
                Default::default(),
                None,
            );
            x += p.width() as i32 + 8;
            if x > 500 {
                x = 4;
                y += 44;
            }
        };
        let (pw, ph) = skin.pill_size("Corrigindo texto…");
        let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pílula");
        skin.render_pill(&mut p.as_mut(), "Corrigindo texto…", 1.0, 0.3);
        put(&p, &mut out);
        let (pw, ph) = skin.pill_recording_size();
        let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pílula");
        skin.render_pill_recording(&mut p.as_mut(), 1.0, 0.2, Some(0.7));
        put(&p, &mut out);
        let msg = "Não deu para corrigir";
        let (pw, ph) = skin.pill_notice_size(msg);
        let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pílula");
        skin.render_pill_notice(&mut p.as_mut(), msg, 1.0);
        put(&p, &mut out);
        let (pw, ph) = skin.pill_notice_size("15 linhas");
        let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pílula");
        skin.render_pill_info(&mut p.as_mut(), "15 linhas", 1.0);
        put(&p, &mut out);
        let (pw, ph) = skin.pill_notice_size("#3DAEE9 copiado");
        let mut p = tiny_skia::Pixmap::new(pw, ph).expect("pílula");
        skin.render_pill_color(&mut p.as_mut(), "#3DAEE9 copiado", [61, 174, 233], 1.0);
        put(&p, &mut out);
        let path = format!("{dir}/{name}");
        std::fs::File::create(format!("{path}.rgba"))
            .and_then(|mut f| f.write_all(out.data()))
            .expect("gravar");
        std::fs::write(format!("{path}.txt"), format!("{w} {h}")).expect("gravar");
    }
}
