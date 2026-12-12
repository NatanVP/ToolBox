//! Planejamento portável de ferramentas de arquivos, sem acesso ao disco.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_FILES: usize = 128;
pub const MAX_URI_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
}
impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
    /// MIME do formato, para oferecer o resultado no clipboard.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
    /// Nome curto para avisos ("JPEG").
    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
        }
    }
    /// Formato de um MIME de imagem do clipboard (`image/jpg` é um alias comum de JPEG).
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "image/png" => Some(Self::Png),
            "image/jpeg" | "image/jpg" => Some(Self::Jpeg),
            "image/webp" => Some(Self::Webp),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image(ImageFormat),
    Pdf,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageOp {
    Convert,
    Compress,
    Resize,
    StripMetadata,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfOp {
    Merge,
    Split,
    Rotate,
}

/// Só aceita arquivos locais absolutos; mantém ordem, ignora comentários e outros esquemas.
/// Percentuais inválidos, hosts remotos, NUL e UTF-8 inválido são recusados, nunca corrigidos.
pub fn parse_uri_list(text: &str) -> Result<Vec<PathBuf>, &'static str> {
    if text.len() > MAX_URI_BYTES {
        return Err("lista de arquivos muito grande");
    }
    let mut paths = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(uri) = line.strip_prefix("file://") else {
            continue;
        };
        let path = if uri.starts_with('/') {
            uri
        } else if let Some(p) = uri.strip_prefix("localhost/") {
            // O corte preserva a barra inicial do caminho.
            &uri[uri.len() - p.len() - 1..]
        } else {
            return Err("URI de arquivo remoto não é aceita");
        };
        if path.contains(['?', '#']) {
            return Err("URI de arquivo com consulta ou fragmento");
        }
        let mut decoded = Vec::with_capacity(path.len());
        let mut bytes = path.bytes();
        while let Some(b) = bytes.next() {
            let b = if b == b'%' {
                let digit = |v: u8| char::from(v).to_digit(16).map(|d| d as u8);
                let a = bytes
                    .next()
                    .and_then(digit)
                    .ok_or("percent-encoding inválido")?;
                let b = bytes
                    .next()
                    .and_then(digit)
                    .ok_or("percent-encoding inválido")?;
                a * 16 + b
            } else {
                b
            };
            if b == 0 {
                return Err("URI de arquivo contém NUL");
            }
            decoded.push(b);
        }
        if decoded.len() > 4096 {
            return Err("caminho muito longo");
        }
        let decoded = String::from_utf8(decoded).map_err(|_| "URI de arquivo não é UTF-8")?;
        let path = PathBuf::from(decoded);
        if !path.is_absolute() || path.file_name().is_none() {
            return Err("caminho de arquivo inválido");
        }
        if !paths.contains(&path) {
            paths.push(path);
        }
        if paths.len() > MAX_FILES {
            return Err("selecione no máximo 128 arquivos");
        }
    }
    Ok(paths)
}

/// Extensão e assinatura precisam concordar; não confia no nome nem no MIME do clipboard.
pub fn detect_kind(path: &Path, header: &[u8]) -> Option<FileKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" if header.starts_with(b"\x89PNG\r\n\x1a\n") => {
            Some(FileKind::Image(ImageFormat::Png))
        }
        "jpg" | "jpeg" if header.starts_with(b"\xff\xd8\xff") => {
            Some(FileKind::Image(ImageFormat::Jpeg))
        }
        "webp" if header.starts_with(b"RIFF") && header.get(8..12) == Some(b"WEBP") => {
            Some(FileKind::Image(ImageFormat::Webp))
        }
        "pdf" if header.starts_with(b"%PDF-") => Some(FileKind::Pdf),
        _ => None,
    }
}

/// `exists` permite testar colisões sem sistema de arquivos. A criação real ainda precisa
/// ser exclusiva (`create_new`): o planejamento sozinho não protege contra corridas.
pub fn output_path(
    input: &Path,
    label: &str,
    extension: &str,
    exists: impl Fn(&Path) -> bool,
) -> Result<PathBuf, &'static str> {
    if label.is_empty()
        || label.contains(['/', '\\', '\0'])
        || !extension.bytes().all(|b| b.is_ascii_alphanumeric())
        || extension.is_empty()
    {
        return Err("nome de saída inválido");
    }
    let stem = input.file_stem().ok_or("arquivo sem nome")?;
    let parent = input.parent().ok_or("arquivo sem pasta")?;
    for number in 0..10_000 {
        let mut name = stem.to_os_string();
        name.push(format!(" ({label})"));
        if number != 0 {
            name.push(format!(" {number}"));
        }
        name.push(format!(".{extension}"));
        let candidate = parent.join(name);
        if candidate != input && !exists(&candidate) {
            return Ok(candidate);
        }
    }
    Err("nomes de saída esgotados")
}

pub fn validate_image(
    op: ImageOp,
    format: Option<ImageFormat>,
    quality: Option<u8>,
    max_width: Option<u32>,
    percent: Option<u16>,
) -> Result<(), String> {
    if quality.is_some_and(|q| !(1..=100).contains(&q)) {
        return Err("image_tool: qualidade deve ser 1–100".into());
    }
    if max_width.is_some_and(|w| w == 0 || w > 16_384) || percent.is_some_and(|p| p == 0 || p > 100)
    {
        return Err("image_tool: largura deve ser 1–16384 e percentual 1–100".into());
    }
    if op == ImageOp::Convert && format.is_none() {
        return Err("image_tool: converter exige format".into());
    }
    if op == ImageOp::Resize {
        if max_width.is_some() == percent.is_some() {
            return Err("image_tool: escolha max_width ou percent".into());
        }
    } else if max_width.is_some() || percent.is_some() {
        return Err("image_tool: dimensões só valem para resize".into());
    }
    // O encoder WebP do image é lossless. Não promete qualidade com perdas que não oferece.
    if op == ImageOp::Compress && format.is_some_and(|f| f != ImageFormat::Jpeg) {
        return Err("image_tool: compress com qualidade gera JPEG".into());
    }
    if quality.is_some() && op != ImageOp::Compress && format != Some(ImageFormat::Jpeg) {
        return Err("image_tool: qualidade só vale para saída JPEG".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uris_preserve_order_decode_and_ignore_other_schemes() {
        assert_eq!(parse_uri_list("# seleção\r\nfile:///tmp/foto%20a%C3%A7%C3%A3o.png\r\nhttps://x\nfile://localhost/tmp/b.pdf\nfile:///tmp/b.pdf").expect("fixture válida"), vec![PathBuf::from("/tmp/foto ação.png"), PathBuf::from("/tmp/b.pdf")]);
        for bad in [
            "file://server/tmp/a",
            "file:///tmp/%xx",
            "file:///tmp/%00",
            "file:///tmp/%ff",
            "file:///tmp/a?x",
            "file:///",
        ] {
            assert!(parse_uri_list(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn image_formats_round_trip_through_mime() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Webp] {
            assert_eq!(ImageFormat::from_mime(format.mime()), Some(format));
        }
        assert_eq!(ImageFormat::from_mime("image/jpg"), Some(ImageFormat::Jpeg));
        assert_eq!(ImageFormat::from_mime("image/bmp"), None);
        assert_eq!(ImageFormat::Jpeg.label(), "JPEG");
    }
    #[test]
    fn signatures_require_matching_extensions() {
        assert_eq!(
            detect_kind(Path::new("A.PNG"), b"\x89PNG\r\n\x1a\n"),
            Some(FileKind::Image(ImageFormat::Png))
        );
        assert_eq!(detect_kind(Path::new("a.jpg"), b"%PDF-1.7"), None);
        assert_eq!(
            detect_kind(Path::new("a.pdf"), b"%PDF-1.7"),
            Some(FileKind::Pdf)
        );
        assert_eq!(
            detect_kind(Path::new("a.webp"), b"RIFF1234WEBP"),
            Some(FileKind::Image(ImageFormat::Webp))
        );
    }
    #[test]
    fn output_names_never_choose_existing_or_original() {
        let p = output_path(Path::new("/tmp/foto.jpg"), "redimensionada", "webp", |p| {
            p.ends_with("foto (redimensionada).webp")
        })
        .expect("fixture válida");
        assert_eq!(p, PathBuf::from("/tmp/foto (redimensionada) 1.webp"));
        assert!(output_path(Path::new("/tmp/a.png"), "../ruim", "png", |_| false).is_err());
    }
    #[test]
    fn image_options_are_unambiguous() {
        assert!(validate_image(ImageOp::Resize, None, None, Some(10), None).is_ok());
        assert!(validate_image(ImageOp::Resize, None, None, Some(10), Some(50)).is_err());
        assert!(validate_image(ImageOp::Compress, None, Some(0), None, None).is_err());
        assert!(
            validate_image(
                ImageOp::Convert,
                Some(ImageFormat::Webp),
                Some(80),
                None,
                None
            )
            .is_err()
        );
    }
}
