//! Ícone do aplicativo (o "Valete cursor").
//!
//! No sistema ele é achado pelo nome [`NAME`] no tema hicolor (o instalador copia os arquivos de
//! `packaging/linux/icons`). Alguns PNGs vão também embutidos no binário: são a reserva da
//! bandeja quando o tema não acha o nome e o ícone das janelas (Configurações e Estúdio).
//! Os arquivos são refeitos por `scripts/gerar-icones.sh`.

/// Nome do ícone no tema (`Icon=toolbox` nos .desktop, `IconName` da bandeja).
pub const NAME: &str = "toolbox";

/// Tamanhos embutidos, em pixels (quadrados). 22 é o da bandeja do Plasma.
pub const EMBEDDED: [u32; 5] = [22, 32, 48, 64, 128];

/// Pixels RGBA (8 bits, sem pré-multiplicar), linha a linha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// O PNG embutido do tamanho exato, se existir.
pub fn png(size: u32) -> Option<&'static [u8]> {
    Some(match size {
        22 => include_bytes!("../../../packaging/linux/icons/hicolor/22x22/apps/toolbox.png"),
        32 => include_bytes!("../../../packaging/linux/icons/hicolor/32x32/apps/toolbox.png"),
        48 => include_bytes!("../../../packaging/linux/icons/hicolor/48x48/apps/toolbox.png"),
        64 => include_bytes!("../../../packaging/linux/icons/hicolor/64x64/apps/toolbox.png"),
        128 => include_bytes!("../../../packaging/linux/icons/hicolor/128x128/apps/toolbox.png"),
        _ => return None,
    })
}

/// O ícone embutido de `size` px decodificado; `None` se o tamanho não for um de [`EMBEDDED`]
/// ou o PNG não decodificar (não acontece com os arquivos do repositório; o teste confere).
pub fn rgba(size: u32) -> Option<Rgba> {
    decode(png(size)?)
}

/// Decodifica um PNG pequeno para RGBA de 8 bits (cinza e RGB ganham alfa opaco).
fn decode(data: &[u8]) -> Option<Rgba> {
    let mut decoder = png::Decoder::new(data);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    // Os ícones têm no máximo 128 px: 1 MiB de RGBA sobra.
    decoder.set_limits(png::Limits { bytes: 1 << 20 });
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let frame = reader.next_frame(&mut buf).ok()?;
    if frame.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let data = buf.get(..frame.buffer_size())?;
    let pixels: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (pixels.len() == frame.width as usize * frame.height as usize * 4).then_some(Rgba {
        width: frame.width,
        height: frame.height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_size_decodes_square_and_visible() {
        for size in EMBEDDED {
            let icon = rgba(size).unwrap_or_else(|| panic!("{size} px não decodifica"));
            assert_eq!((icon.width, icon.height), (size, size));
            assert_eq!(icon.pixels.len(), (size * size * 4) as usize);
            // O centro é a carta: opaco.
            let c = ((size / 2 * size + size / 2) * 4) as usize;
            assert_eq!(icon.pixels[c + 3], 255, "{size} px: centro transparente");
        }
        assert!(rgba(16).is_none() && rgba(0).is_none());
    }

    #[test]
    fn embedded_pngs_are_the_packaged_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packaging/linux/icons/hicolor");
        for size in EMBEDDED {
            let file = dir.join(format!("{size}x{size}/apps/toolbox.png"));
            let bytes = std::fs::read(&file).expect("PNG empacotado");
            assert_eq!(png(size), Some(bytes.as_slice()), "{}", file.display());
        }
        assert!(dir.join("scalable/apps/toolbox.svg").is_file());
    }

    #[test]
    fn decode_handles_rgb_and_rejects_garbage() {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 2, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().expect("cabeçalho");
            w.write_image_data(&[1, 2, 3, 4, 5, 6]).expect("dados");
        }
        let icon = decode(&out).expect("RGB");
        assert_eq!(icon.pixels, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(decode(b"nada de png").is_none());
    }
}
