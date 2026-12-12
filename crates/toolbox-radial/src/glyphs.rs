//! Glyphs do canvas aprovado: coordenadas em grade 24 e partes preservadas para animação.
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    Transform,
};
use toolbox_core::theme::{IconCap, IconStyle, IconTokens, Rgba};

use crate::motion::Ease;

/// Primitivas portáveis da referência `fase5-canvas/icons.py`.
#[derive(Debug, Clone, Copy)]
pub enum Primitive {
    Line(f32, f32, f32, f32),
    Polyline(&'static [(f32, f32)]),
    Rect(f32, f32, f32, f32, f32),
    Circle(f32, f32, f32),
    Arc(f32, f32, f32, f32, f32),
    Polygon(&'static [(f32, f32)]),
    /// Caminho de arcos relativos do meridiano do globo.
    Meridian,
}
/// Nome estável da parte e sua geometria, para a Task 8 transformar separadamente.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    pub primitive: Primitive,
}
/// Definição aprovada de um ícone.
#[derive(Debug)]
pub struct Glyph {
    pub name: &'static str,
    pub parts: &'static [Part],
}
pub static GLYPHS: &[Glyph] = &[
    // Aspas: a página Frases das Configurações.
    Glyph {
        name: "citacao",
        parts: &[
            Part {
                name: "left",
                primitive: Primitive::Circle(7.5, 14.5, 3.0),
            },
            Part {
                name: "left",
                primitive: Primitive::Polyline(&[(4.5, 14.5), (5.5, 9.5), (9.5, 6.5)]),
            },
            Part {
                name: "right",
                primitive: Primitive::Circle(16.5, 14.5, 3.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Polyline(&[(13.5, 14.5), (14.5, 9.5), (18.5, 6.5)]),
            },
        ],
    },
    Glyph {
        name: "ditado",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(9.0, 3.0, 6.0, 11.0, 3.0),
            },
            Part {
                name: "body",
                primitive: Primitive::Arc(12.0, 11.0, 6.5, 0.0, 180.0),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(12.0, 17.5, 12.0, 21.0),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(8.5, 21.0, 15.5, 21.0),
            },
        ],
    },
    Glyph {
        name: "copiar",
        parts: &[
            Part {
                name: "back",
                primitive: Primitive::Polyline(&[(5.0, 15.0), (5.0, 5.5), (6.0, 4.5), (15.0, 4.5)]),
            },
            Part {
                name: "front",
                primitive: Primitive::Rect(9.0, 9.0, 11.0, 11.0, 2.0),
            },
        ],
    },
    Glyph {
        name: "colar",
        parts: &[
            Part {
                name: "board",
                primitive: Primitive::Rect(5.0, 4.5, 14.0, 16.5, 2.0),
            },
            Part {
                name: "board",
                primitive: Primitive::Rect(9.0, 2.5, 6.0, 4.0, 1.0),
            },
            Part {
                name: "sheet",
                primitive: Primitive::Line(9.0, 11.0, 15.0, 11.0),
            },
            Part {
                name: "sheet",
                primitive: Primitive::Line(9.0, 15.0, 13.0, 15.0),
            },
        ],
    },
    Glyph {
        name: "excluir",
        parts: &[
            Part {
                name: "lid",
                primitive: Primitive::Line(4.0, 7.0, 20.0, 7.0),
            },
            Part {
                name: "lid",
                primitive: Primitive::Polyline(&[
                    (10.0, 7.0),
                    (10.0, 4.0),
                    (14.0, 4.0),
                    (14.0, 7.0),
                ]),
            },
            Part {
                name: "body",
                primitive: Primitive::Polyline(&[
                    (6.0, 7.0),
                    (7.0, 20.0),
                    (17.0, 20.0),
                    (18.0, 7.0),
                ]),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(10.0, 11.0, 10.0, 16.5),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(14.0, 11.0, 14.0, 16.5),
            },
        ],
    },
    Glyph {
        name: "historico",
        parts: &[
            Part {
                name: "face",
                primitive: Primitive::Circle(12.0, 12.0, 8.5),
            },
            Part {
                name: "hand",
                primitive: Primitive::Line(12.0, 12.0, 12.0, 7.0),
            },
            Part {
                name: "hand2",
                primitive: Primitive::Line(12.0, 12.0, 15.5, 14.0),
            },
        ],
    },
    Glyph {
        name: "ia",
        parts: &[
            Part {
                name: "star",
                primitive: Primitive::Polygon(&[
                    (12.0, 3.0),
                    (13.9, 8.1),
                    (19.0, 10.0),
                    (13.9, 11.9),
                    (12.0, 17.0),
                    (10.1, 11.9),
                    (5.0, 10.0),
                    (10.1, 8.1),
                ]),
            },
            Part {
                name: "star2",
                primitive: Primitive::Polygon(&[
                    (18.5, 15.0),
                    (19.2, 16.8),
                    (21.0, 17.5),
                    (19.2, 18.2),
                    (18.5, 20.0),
                    (17.8, 18.2),
                    (16.0, 17.5),
                    (17.8, 16.8),
                ]),
            },
        ],
    },
    Glyph {
        name: "tela",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(3.0, 7.0, 18.0, 13.0, 2.5),
            },
            Part {
                name: "body",
                primitive: Primitive::Polyline(&[(8.0, 7.0), (9.5, 4.5), (14.5, 4.5), (16.0, 7.0)]),
            },
            Part {
                name: "lens",
                primitive: Primitive::Circle(12.0, 13.5, 3.5),
            },
        ],
    },
    Glyph {
        name: "regiao",
        parts: &[
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(3.0, 8.0), (3.0, 3.0), (8.0, 3.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(16.0, 3.0), (21.0, 3.0), (21.0, 8.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(21.0, 16.0), (21.0, 21.0), (16.0, 21.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(8.0, 21.0), (3.0, 21.0), (3.0, 16.0)]),
            },
            Part {
                name: "inner",
                primitive: Primitive::Rect(8.0, 8.0, 8.0, 8.0, 1.0),
            },
        ],
    },
    Glyph {
        name: "ocr",
        parts: &[
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(3.0, 7.0), (3.0, 3.0), (7.0, 3.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(17.0, 3.0), (21.0, 3.0), (21.0, 7.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(21.0, 17.0), (21.0, 21.0), (17.0, 21.0)]),
            },
            Part {
                name: "corners",
                primitive: Primitive::Polyline(&[(7.0, 21.0), (3.0, 21.0), (3.0, 17.0)]),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(8.0, 9.0, 16.0, 9.0),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(12.0, 9.0, 12.0, 16.0),
            },
            Part {
                name: "scan",
                primitive: Primitive::Line(5.0, 12.0, 19.0, 12.0),
            },
        ],
    },
    Glyph {
        name: "contagotas",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Line(13.0, 11.0, 5.5, 18.5),
            },
            Part {
                name: "body",
                primitive: Primitive::Polygon(&[
                    (14.5, 4.5),
                    (19.5, 9.5),
                    (17.0, 12.0),
                    (12.0, 7.0),
                ]),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(11.0, 9.0, 15.0, 13.0),
            },
            Part {
                name: "drop",
                primitive: Primitive::Circle(4.5, 20.8, 1.3),
            },
        ],
    },
    Glyph {
        name: "apps",
        parts: &[
            Part {
                name: "a1",
                primitive: Primitive::Rect(4.0, 4.0, 6.5, 6.5, 1.5),
            },
            Part {
                name: "a2",
                primitive: Primitive::Rect(13.5, 4.0, 6.5, 6.5, 1.5),
            },
            Part {
                name: "a3",
                primitive: Primitive::Rect(4.0, 13.5, 6.5, 6.5, 1.5),
            },
            Part {
                name: "a4",
                primitive: Primitive::Rect(13.5, 13.5, 6.5, 6.5, 1.5),
            },
        ],
    },
    Glyph {
        name: "config",
        parts: &[
            Part {
                name: "gear",
                primitive: Primitive::Circle(12.0, 12.0, 3.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Circle(12.0, 12.0, 7.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(19.0, 12.0, 22.0, 12.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(16.94975, 16.94975, 19.07107, 19.07107),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(12.0, 19.0, 12.0, 22.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(7.050253, 16.94975, 4.928932, 19.07107),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(5.0, 12.0, 2.0, 12.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(7.050253, 7.050253, 4.928932, 4.928932),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(12.0, 5.0, 12.0, 2.0),
            },
            Part {
                name: "gear",
                primitive: Primitive::Line(16.94975, 7.050253, 19.07107, 4.928932),
            },
        ],
    },
    Glyph {
        name: "recortar",
        parts: &[
            Part {
                name: "a",
                primitive: Primitive::Circle(6.0, 17.5, 2.6),
            },
            Part {
                name: "a",
                primitive: Primitive::Circle(18.0, 17.5, 2.6),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(8.0, 15.6, 19.0, 4.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(16.0, 15.6, 5.0, 4.0),
            },
        ],
    },
    Glyph {
        name: "teclado",
        parts: &[
            Part {
                name: "a",
                primitive: Primitive::Rect(2.5, 6.0, 19.0, 12.0, 2.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(6.0, 10.0, 6.01, 10.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(10.0, 10.0, 10.01, 10.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(14.0, 10.0, 14.01, 10.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(18.0, 10.0, 18.01, 10.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Line(8.0, 14.0, 16.0, 14.0),
            },
        ],
    },
    Glyph {
        name: "globo",
        parts: &[
            Part {
                name: "a",
                primitive: Primitive::Circle(12.0, 12.0, 9.0),
            },
            Part {
                name: "a",
                primitive: Primitive::Line(3.0, 12.0, 21.0, 12.0),
            },
            Part {
                name: "b",
                primitive: Primitive::Meridian,
            },
        ],
    },
    // Play (só ▷), do canvas aprovado. Fica sem apelido freedesktop e fora do seletor: a ação
    // de mídia é tocar *ou* pausar, e o `media-playback-start` dela usa `tocar` (▶‖).
    Glyph {
        name: "play",
        parts: &[Part {
            name: "a",
            primitive: Primitive::Polygon(&[(8.0, 5.0), (19.0, 12.0), (8.0, 19.0)]),
        }],
    },
    Glyph {
        name: "mais",
        parts: &[
            Part {
                name: "a",
                primitive: Primitive::Line(12.0, 5.0, 12.0, 19.0),
            },
            Part {
                name: "a",
                primitive: Primitive::Line(5.0, 12.0, 19.0, 12.0),
            },
        ],
    },
    Glyph {
        name: "resumir",
        parts: &[
            Part {
                name: "a",
                primitive: Primitive::Line(4.0, 6.0, 20.0, 6.0),
            },
            Part {
                name: "a",
                primitive: Primitive::Line(4.0, 12.0, 16.0, 12.0),
            },
            Part {
                name: "a",
                primitive: Primitive::Line(4.0, 18.0, 11.0, 18.0),
            },
        ],
    },
    Glyph {
        name: "gaveta",
        parts: &[
            Part {
                name: "lid",
                primitive: Primitive::Polyline(&[
                    (3.0, 9.0),
                    (3.0, 6.0),
                    (9.0, 6.0),
                    (11.0, 8.0),
                    (21.0, 8.0),
                    (21.0, 11.0),
                ]),
            },
            Part {
                name: "body",
                primitive: Primitive::Rect(3.0, 10.0, 18.0, 10.0, 1.5),
            },
        ],
    },
    // ---- Ícones das ações que caíam no tema do sistema (estilo/ícones). ----
    // Documento de texto: página com a dobra e linhas.
    Glyph {
        name: "documento",
        parts: &[
            Part {
                name: "page",
                primitive: Primitive::Polygon(&[
                    (6.0, 3.0),
                    (14.0, 3.0),
                    (18.0, 7.0),
                    (18.0, 21.0),
                    (6.0, 21.0),
                ]),
            },
            Part {
                name: "page",
                primitive: Primitive::Polyline(&[(14.0, 3.0), (14.0, 7.0), (18.0, 7.0)]),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(9.0, 12.0, 15.0, 12.0),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(9.0, 16.0, 13.0, 16.0),
            },
        ],
    },
    // PDF: página com a faixa do tipo de arquivo de borda a borda (sem cruzar a página).
    Glyph {
        name: "pdf",
        parts: &[
            Part {
                name: "page",
                primitive: Primitive::Polygon(&[
                    (5.0, 3.0),
                    (14.0, 3.0),
                    (19.0, 8.0),
                    (19.0, 21.0),
                    (5.0, 21.0),
                ]),
            },
            Part {
                name: "page",
                primitive: Primitive::Polyline(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)]),
            },
            Part {
                name: "label",
                primitive: Primitive::Rect(5.0, 12.0, 14.0, 5.5, 1.0),
            },
            Part {
                name: "label",
                primitive: Primitive::Line(9.0, 14.75, 15.0, 14.75),
            },
        ],
    },
    // Volume alto: alto-falante com duas ondas.
    Glyph {
        name: "volume-alto",
        parts: &[
            Part {
                name: "speaker",
                primitive: Primitive::Polygon(&[
                    (4.0, 9.5),
                    (8.0, 9.5),
                    (13.0, 5.0),
                    (13.0, 19.0),
                    (8.0, 14.5),
                    (4.0, 14.5),
                ]),
            },
            Part {
                name: "wave",
                primitive: Primitive::Arc(13.0, 12.0, 4.0, -45.0, 45.0),
            },
            Part {
                name: "wave",
                primitive: Primitive::Arc(13.0, 12.0, 7.5, -50.0, 50.0),
            },
        ],
    },
    // Volume baixo: alto-falante com uma onda.
    Glyph {
        name: "volume-baixo",
        parts: &[
            Part {
                name: "speaker",
                primitive: Primitive::Polygon(&[
                    (4.0, 9.5),
                    (8.0, 9.5),
                    (13.0, 5.0),
                    (13.0, 19.0),
                    (8.0, 14.5),
                    (4.0, 14.5),
                ]),
            },
            Part {
                name: "wave",
                primitive: Primitive::Arc(13.0, 12.0, 4.0, -45.0, 45.0),
            },
        ],
    },
    // Cronômetro: mostrador, botão de cima e ponteiro.
    Glyph {
        name: "cronometro",
        parts: &[
            Part {
                name: "face",
                primitive: Primitive::Circle(12.0, 13.5, 7.5),
            },
            Part {
                name: "face",
                primitive: Primitive::Line(10.0, 3.0, 14.0, 3.0),
            },
            Part {
                name: "face",
                primitive: Primitive::Line(12.0, 3.0, 12.0, 6.0),
            },
            Part {
                name: "face",
                primitive: Primitive::Line(17.5, 7.0, 19.0, 5.5),
            },
            Part {
                name: "hand",
                primitive: Primitive::Line(12.0, 13.5, 12.0, 9.5),
            },
        ],
    },
    // Cancelar: círculo com X.
    Glyph {
        name: "cancelar",
        parts: &[
            Part {
                name: "ring",
                primitive: Primitive::Circle(12.0, 12.0, 8.5),
            },
            Part {
                name: "x",
                primitive: Primitive::Line(9.0, 9.0, 15.0, 15.0),
            },
            Part {
                name: "x",
                primitive: Primitive::Line(15.0, 9.0, 9.0, 15.0),
            },
        ],
    },
    // Senha: chave na diagonal.
    Glyph {
        name: "senha",
        parts: &[
            Part {
                name: "bow",
                primitive: Primitive::Circle(8.0, 16.0, 4.0),
            },
            Part {
                name: "shaft",
                primitive: Primitive::Line(10.8, 13.2, 19.5, 4.5),
            },
            Part {
                name: "shaft",
                primitive: Primitive::Line(17.0, 7.0, 19.5, 9.5),
            },
            Part {
                name: "shaft",
                primitive: Primitive::Line(14.5, 9.5, 16.5, 11.5),
            },
        ],
    },
    // Código: sinais de menor e maior com a barra.
    Glyph {
        name: "codigo",
        parts: &[
            Part {
                name: "left",
                primitive: Primitive::Polyline(&[(8.0, 7.0), (3.0, 12.0), (8.0, 17.0)]),
            },
            Part {
                name: "right",
                primitive: Primitive::Polyline(&[(16.0, 7.0), (21.0, 12.0), (16.0, 17.0)]),
            },
            Part {
                name: "slash",
                primitive: Primitive::Line(13.5, 5.0, 10.5, 19.0),
            },
        ],
    },
    // Chaves de código: { }.
    Glyph {
        name: "chaves",
        parts: &[
            Part {
                name: "left",
                primitive: Primitive::Polyline(&[
                    (9.0, 4.0),
                    (8.0, 4.0),
                    (6.5, 5.5),
                    (6.5, 10.0),
                    (4.5, 12.0),
                    (6.5, 14.0),
                    (6.5, 18.5),
                    (8.0, 20.0),
                    (9.0, 20.0),
                ]),
            },
            Part {
                name: "right",
                primitive: Primitive::Polyline(&[
                    (15.0, 4.0),
                    (16.0, 4.0),
                    (17.5, 5.5),
                    (17.5, 10.0),
                    (19.5, 12.0),
                    (17.5, 14.0),
                    (17.5, 18.5),
                    (16.0, 20.0),
                    (15.0, 20.0),
                ]),
            },
        ],
    },
    // Maiúsculas e minúsculas: Aa.
    Glyph {
        name: "maiusculas",
        parts: &[
            Part {
                name: "big",
                primitive: Primitive::Polyline(&[(3.0, 19.0), (8.0, 5.0), (13.0, 19.0)]),
            },
            Part {
                name: "big",
                primitive: Primitive::Line(5.0, 14.5, 11.0, 14.5),
            },
            Part {
                name: "small",
                primitive: Primitive::Circle(17.5, 15.5, 3.3),
            },
            Part {
                name: "small",
                primitive: Primitive::Line(20.8, 11.5, 20.8, 19.0),
            },
        ],
    },
    // Tachado: S com o risco no meio.
    Glyph {
        name: "tachado",
        parts: &[
            Part {
                name: "s",
                primitive: Primitive::Arc(12.0, 8.0, 4.0, 90.0, 330.0),
            },
            Part {
                name: "s",
                primitive: Primitive::Arc(12.0, 16.0, 4.0, -90.0, 150.0),
            },
            Part {
                name: "strike",
                primitive: Primitive::Line(4.0, 12.0, 20.0, 12.0),
            },
        ],
    },
    // Imagem: moldura, sol e montanha.
    Glyph {
        name: "imagem",
        parts: &[
            Part {
                name: "frame",
                primitive: Primitive::Rect(3.0, 4.5, 18.0, 15.0, 2.0),
            },
            Part {
                name: "sun",
                primitive: Primitive::Circle(15.5, 9.5, 1.8),
            },
            Part {
                name: "hill",
                primitive: Primitive::Polyline(&[
                    (3.0, 17.0),
                    (9.0, 11.5),
                    (13.5, 16.0),
                    (16.0, 13.5),
                    (21.0, 18.0),
                ]),
            },
        ],
    },
    // Mouse: corpo arredondado com a roda.
    Glyph {
        name: "mouse",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(6.5, 3.0, 11.0, 18.0, 5.5),
            },
            Part {
                name: "wheel",
                primitive: Primitive::Line(12.0, 7.0, 12.0, 10.0),
            },
        ],
    },
    // Inserir texto: linhas e o cursor de texto.
    Glyph {
        name: "inserir-texto",
        parts: &[
            Part {
                name: "text",
                primitive: Primitive::Line(4.0, 6.0, 20.0, 6.0),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(4.0, 11.0, 12.0, 11.0),
            },
            Part {
                name: "text",
                primitive: Primitive::Line(4.0, 16.0, 11.0, 16.0),
            },
            Part {
                name: "cursor",
                primitive: Primitive::Line(16.5, 10.5, 16.5, 20.0),
            },
            Part {
                name: "cursor",
                primitive: Primitive::Line(14.5, 10.5, 18.5, 10.5),
            },
            Part {
                name: "cursor",
                primitive: Primitive::Line(14.5, 20.0, 18.5, 20.0),
            },
        ],
    },
    // Navegador: janela com a barra de endereço.
    Glyph {
        name: "navegador",
        parts: &[
            Part {
                name: "window",
                primitive: Primitive::Rect(3.0, 4.0, 18.0, 16.0, 2.5),
            },
            Part {
                name: "window",
                primitive: Primitive::Line(3.0, 9.0, 21.0, 9.0),
            },
            Part {
                name: "dots",
                primitive: Primitive::Line(6.0, 6.5, 6.01, 6.5),
            },
            Part {
                name: "dots",
                primitive: Primitive::Line(8.5, 6.5, 8.51, 6.5),
            },
        ],
    },
    // Tocar ou pausar: triângulo e duas barras. É o glifo da mídia (`media-playback-start`, a
    // ação PlayPause); o `play` aprovado (só ▷) não é oferecido no seletor.
    Glyph {
        name: "tocar",
        parts: &[
            Part {
                name: "play",
                primitive: Primitive::Polygon(&[(4.0, 6.0), (12.0, 12.0), (4.0, 18.0)]),
            },
            Part {
                name: "pause",
                primitive: Primitive::Line(16.0, 6.0, 16.0, 18.0),
            },
            Part {
                name: "pause",
                primitive: Primitive::Line(20.0, 6.0, 20.0, 18.0),
            },
        ],
    },
    // Faixa anterior: barra e triângulo para a esquerda.
    Glyph {
        name: "faixa-anterior",
        parts: &[
            Part {
                name: "bar",
                primitive: Primitive::Line(5.0, 6.0, 5.0, 18.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polygon(&[(19.0, 6.0), (9.0, 12.0), (19.0, 18.0)]),
            },
        ],
    },
    // Próxima faixa: triângulo para a direita e barra.
    Glyph {
        name: "proxima-faixa",
        parts: &[
            Part {
                name: "arrow",
                primitive: Primitive::Polygon(&[(5.0, 6.0), (15.0, 12.0), (5.0, 18.0)]),
            },
            Part {
                name: "bar",
                primitive: Primitive::Line(19.0, 6.0, 19.0, 18.0),
            },
        ],
    },
    // Arquivos: arquivo de gavetas com puxadores.
    Glyph {
        name: "arquivos",
        parts: &[
            Part {
                name: "cabinet",
                primitive: Primitive::Rect(5.0, 3.0, 14.0, 18.0, 2.0),
            },
            Part {
                name: "cabinet",
                primitive: Primitive::Line(5.0, 12.0, 19.0, 12.0),
            },
            Part {
                name: "handle",
                primitive: Primitive::Line(10.0, 7.5, 14.0, 7.5),
            },
            Part {
                name: "handle",
                primitive: Primitive::Line(10.0, 16.5, 14.0, 16.5),
            },
        ],
    },
    // QR code: três quadros de canto e pontos.
    Glyph {
        name: "qrcode",
        parts: &[
            Part {
                name: "finder",
                primitive: Primitive::Rect(3.0, 3.0, 7.0, 7.0, 1.0),
            },
            Part {
                name: "finder",
                primitive: Primitive::Line(6.5, 6.5, 6.51, 6.5),
            },
            Part {
                name: "finder",
                primitive: Primitive::Rect(14.0, 3.0, 7.0, 7.0, 1.0),
            },
            Part {
                name: "finder",
                primitive: Primitive::Line(17.5, 6.5, 17.51, 6.5),
            },
            Part {
                name: "finder",
                primitive: Primitive::Rect(3.0, 14.0, 7.0, 7.0, 1.0),
            },
            Part {
                name: "finder",
                primitive: Primitive::Line(6.5, 17.5, 6.51, 17.5),
            },
            Part {
                name: "data",
                primitive: Primitive::Line(14.5, 14.5, 14.51, 14.5),
            },
            Part {
                name: "data",
                primitive: Primitive::Line(20.0, 14.5, 20.01, 14.5),
            },
            Part {
                name: "data",
                primitive: Primitive::Line(17.25, 17.25, 17.26, 17.25),
            },
            Part {
                name: "data",
                primitive: Primitive::Line(14.5, 20.0, 14.51, 20.0),
            },
            Part {
                name: "data",
                primitive: Primitive::Line(20.0, 20.0, 20.01, 20.0),
            },
        ],
    },
    // Calendário: folha com argolas e dias.
    Glyph {
        name: "calendario",
        parts: &[
            Part {
                name: "sheet",
                primitive: Primitive::Rect(3.0, 5.0, 18.0, 16.0, 2.5),
            },
            Part {
                name: "sheet",
                primitive: Primitive::Line(3.0, 10.0, 21.0, 10.0),
            },
            Part {
                name: "rings",
                primitive: Primitive::Line(8.0, 3.0, 8.0, 7.0),
            },
            Part {
                name: "rings",
                primitive: Primitive::Line(16.0, 3.0, 16.0, 7.0),
            },
            Part {
                name: "days",
                primitive: Primitive::Line(8.0, 14.0, 8.01, 14.0),
            },
            Part {
                name: "days",
                primitive: Primitive::Line(12.0, 14.0, 12.01, 14.0),
            },
            Part {
                name: "days",
                primitive: Primitive::Line(16.0, 14.0, 16.01, 14.0),
            },
            Part {
                name: "days",
                primitive: Primitive::Line(8.0, 17.5, 8.01, 17.5),
            },
            Part {
                name: "days",
                primitive: Primitive::Line(12.0, 17.5, 12.01, 17.5),
            },
        ],
    },
    // Atualizar: duas setas em volta.
    Glyph {
        name: "atualizar",
        parts: &[
            Part {
                name: "arrows",
                primitive: Primitive::Arc(12.0, 12.0, 8.0, 180.0, 325.0),
            },
            Part {
                name: "arrows",
                primitive: Primitive::Polyline(&[(18.5, 3.0), (18.5, 7.5), (14.0, 7.5)]),
            },
            Part {
                name: "arrows",
                primitive: Primitive::Arc(12.0, 12.0, 8.0, 0.0, 145.0),
            },
            Part {
                name: "arrows",
                primitive: Primitive::Polyline(&[(5.5, 21.0), (5.5, 16.5), (10.0, 16.5)]),
            },
        ],
    },
    // Girar: seta curva no sentido horário.
    Glyph {
        name: "girar",
        parts: &[
            Part {
                name: "arrow",
                primitive: Primitive::Arc(12.0, 13.0, 7.0, 135.0, 360.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(16.0, 10.5), (19.0, 13.5), (21.5, 10.5)]),
            },
        ],
    },
    // Fixar: alfinete de pressão.
    Glyph {
        name: "fixar",
        parts: &[
            Part {
                name: "pin",
                primitive: Primitive::Line(8.5, 3.0, 15.5, 3.0),
            },
            Part {
                name: "pin",
                primitive: Primitive::Polygon(&[
                    (10.0, 3.0),
                    (10.0, 9.0),
                    (7.0, 13.0),
                    (17.0, 13.0),
                    (14.0, 9.0),
                    (14.0, 3.0),
                ]),
            },
            Part {
                name: "needle",
                primitive: Primitive::Line(12.0, 13.0, 12.0, 21.0),
            },
        ],
    },
    // Cadeado fechado: codificar e criptografar.
    Glyph {
        name: "cadeado",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(5.0, 10.5, 14.0, 10.5, 2.0),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(12.0, 14.5, 12.0, 17.0),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Line(8.0, 10.5, 8.0, 7.5),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Arc(12.0, 7.5, 4.0, 180.0, 360.0),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Line(16.0, 7.5, 16.0, 10.5),
            },
        ],
    },
    // Cadeado aberto: decodificar.
    Glyph {
        name: "cadeado-aberto",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(5.0, 10.5, 14.0, 10.5, 2.0),
            },
            Part {
                name: "body",
                primitive: Primitive::Line(12.0, 14.5, 12.0, 17.0),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Line(8.0, 10.5, 8.0, 6.5),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Arc(12.0, 6.5, 4.0, 180.0, 360.0),
            },
            Part {
                name: "shackle",
                primitive: Primitive::Line(16.0, 6.5, 16.0, 7.5),
            },
        ],
    },
    // Limpar: borracha inclinada sobre a linha.
    Glyph {
        name: "limpar",
        parts: &[
            Part {
                name: "eraser",
                primitive: Primitive::Polygon(&[
                    (3.5, 14.5),
                    (12.5, 5.5),
                    (18.5, 11.5),
                    (9.5, 20.5),
                ]),
            },
            Part {
                name: "eraser",
                primitive: Primitive::Line(8.0, 10.0, 14.0, 16.0),
            },
            Part {
                name: "base",
                primitive: Primitive::Line(9.5, 20.5, 20.0, 20.5),
            },
        ],
    },
    // Editar: lápis na diagonal.
    Glyph {
        name: "editar",
        parts: &[
            Part {
                name: "pencil",
                primitive: Primitive::Polygon(&[
                    (4.0, 20.0),
                    (5.0, 15.5),
                    (15.5, 5.0),
                    (19.0, 8.5),
                    (8.5, 19.0),
                ]),
            },
            Part {
                name: "pencil",
                primitive: Primitive::Line(13.5, 7.0, 17.0, 10.5),
            },
        ],
    },
    // Sorriso: rosto com olhos e boca.
    Glyph {
        name: "sorriso",
        parts: &[
            Part {
                name: "face",
                primitive: Primitive::Circle(12.0, 12.0, 8.5),
            },
            Part {
                name: "mouth",
                primitive: Primitive::Arc(12.0, 12.5, 4.5, 30.0, 150.0),
            },
            Part {
                name: "eyes",
                primitive: Primitive::Line(9.0, 9.5, 9.01, 9.5),
            },
            Part {
                name: "eyes",
                primitive: Primitive::Line(15.0, 9.5, 15.01, 9.5),
            },
        ],
    },
    // E-mail: envelope.
    Glyph {
        name: "email",
        parts: &[
            Part {
                name: "envelope",
                primitive: Primitive::Rect(3.0, 5.0, 18.0, 14.0, 2.0),
            },
            Part {
                name: "flap",
                primitive: Primitive::Polyline(&[(3.5, 6.5), (12.0, 13.0), (20.5, 6.5)]),
            },
        ],
    },
    // Ortografia: letra A com o sublinhado ondulado do corretor.
    Glyph {
        name: "ortografia",
        parts: &[
            Part {
                name: "letter",
                primitive: Primitive::Polyline(&[(7.0, 14.0), (12.0, 3.0), (17.0, 14.0)]),
            },
            Part {
                name: "letter",
                primitive: Primitive::Line(8.8, 10.0, 15.2, 10.0),
            },
            Part {
                name: "wave",
                primitive: Primitive::Polyline(&[
                    (4.0, 19.0),
                    (6.0, 17.0),
                    (8.0, 19.0),
                    (10.0, 21.0),
                    (12.0, 19.0),
                    (14.0, 17.0),
                    (16.0, 19.0),
                    (18.0, 21.0),
                    (20.0, 19.0),
                ]),
            },
        ],
    },
    // Terminal: janela com o prompt.
    Glyph {
        name: "terminal",
        parts: &[
            Part {
                name: "window",
                primitive: Primitive::Rect(3.0, 4.0, 18.0, 16.0, 2.5),
            },
            Part {
                name: "prompt",
                primitive: Primitive::Polyline(&[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)]),
            },
            Part {
                name: "prompt",
                primitive: Primitive::Line(12.0, 15.0, 17.0, 15.0),
            },
        ],
    },
    // Calculadora: visor e quatro teclas (2×2, legíveis em 16 px).
    Glyph {
        name: "calculadora",
        parts: &[
            Part {
                name: "body",
                primitive: Primitive::Rect(5.0, 3.0, 14.0, 18.0, 2.0),
            },
            Part {
                name: "screen",
                primitive: Primitive::Rect(8.0, 6.0, 8.0, 3.5, 0.8),
            },
            Part {
                name: "keys",
                primitive: Primitive::Line(9.5, 13.5, 9.51, 13.5),
            },
            Part {
                name: "keys",
                primitive: Primitive::Line(14.5, 13.5, 14.51, 13.5),
            },
            Part {
                name: "keys",
                primitive: Primitive::Line(9.5, 17.5, 9.51, 17.5),
            },
            Part {
                name: "keys",
                primitive: Primitive::Line(14.5, 17.5, 14.51, 17.5),
            },
        ],
    },
    // Comprimir: caixa de arquivo com tampa e alça.
    Glyph {
        name: "comprimir",
        parts: &[
            Part {
                name: "lid",
                primitive: Primitive::Rect(3.0, 4.0, 18.0, 5.0, 1.5),
            },
            Part {
                name: "box",
                primitive: Primitive::Polyline(&[
                    (5.0, 9.0),
                    (5.0, 19.0),
                    (6.5, 20.5),
                    (17.5, 20.5),
                    (19.0, 19.0),
                    (19.0, 9.0),
                ]),
            },
            Part {
                name: "box",
                primitive: Primitive::Line(10.0, 13.0, 14.0, 13.0),
            },
        ],
    },
    // Exportar: seta saindo da bandeja.
    Glyph {
        name: "exportar",
        parts: &[
            Part {
                name: "tray",
                primitive: Primitive::Polyline(&[
                    (4.0, 14.0),
                    (4.0, 20.0),
                    (20.0, 20.0),
                    (20.0, 14.0),
                ]),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Line(12.0, 15.0, 12.0, 3.5),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(7.5, 8.0), (12.0, 3.5), (16.5, 8.0)]),
            },
        ],
    },
    // Importar: seta entrando na bandeja.
    Glyph {
        name: "importar",
        parts: &[
            Part {
                name: "tray",
                primitive: Primitive::Polyline(&[
                    (4.0, 14.0),
                    (4.0, 20.0),
                    (20.0, 20.0),
                    (20.0, 14.0),
                ]),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Line(12.0, 3.5, 12.0, 15.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(7.5, 10.5), (12.0, 15.0), (16.5, 10.5)]),
            },
        ],
    },
    // Aumentar recuo: linhas e triângulo para a direita.
    Glyph {
        name: "recuo-mais",
        parts: &[
            Part {
                name: "lines",
                primitive: Primitive::Line(4.0, 5.0, 20.0, 5.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(11.0, 10.0, 20.0, 10.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(11.0, 14.0, 20.0, 14.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(4.0, 19.0, 20.0, 19.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polygon(&[(4.0, 9.0), (8.0, 12.0), (4.0, 15.0)]),
            },
        ],
    },
    // Diminuir recuo: linhas e triângulo para a esquerda.
    Glyph {
        name: "recuo-menos",
        parts: &[
            Part {
                name: "lines",
                primitive: Primitive::Line(4.0, 5.0, 20.0, 5.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(11.0, 10.0, 20.0, 10.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(11.0, 14.0, 20.0, 14.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(4.0, 19.0, 20.0, 19.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polygon(&[(8.0, 9.0), (4.0, 12.0), (8.0, 15.0)]),
            },
        ],
    },
    // Link: dois elos e a ligação.
    Glyph {
        name: "link",
        parts: &[
            Part {
                name: "left",
                primitive: Primitive::Line(7.0, 8.0, 10.0, 8.0),
            },
            Part {
                name: "left",
                primitive: Primitive::Arc(7.0, 12.0, 4.0, 90.0, 270.0),
            },
            Part {
                name: "left",
                primitive: Primitive::Line(7.0, 16.0, 10.0, 16.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Line(14.0, 8.0, 17.0, 8.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Arc(17.0, 12.0, 4.0, -90.0, 90.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Line(14.0, 16.0, 17.0, 16.0),
            },
            Part {
                name: "bridge",
                primitive: Primitive::Line(8.5, 12.0, 15.5, 12.0),
            },
        ],
    },
    // Juntar: dois caminhos que viram um.
    Glyph {
        name: "juntar",
        parts: &[
            Part {
                name: "paths",
                primitive: Primitive::Polyline(&[
                    (6.0, 3.0),
                    (6.0, 8.0),
                    (12.0, 14.0),
                    (12.0, 21.0),
                ]),
            },
            Part {
                name: "paths",
                primitive: Primitive::Polyline(&[(18.0, 3.0), (18.0, 8.0), (12.0, 14.0)]),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(9.0, 18.0), (12.0, 21.0), (15.0, 18.0)]),
            },
        ],
    },
    // Dividir: um caminho que vira dois.
    Glyph {
        name: "dividir",
        parts: &[
            Part {
                name: "paths",
                primitive: Primitive::Polyline(&[
                    (12.0, 3.0),
                    (12.0, 10.0),
                    (6.0, 16.0),
                    (6.0, 21.0),
                ]),
            },
            Part {
                name: "paths",
                primitive: Primitive::Polyline(&[(12.0, 10.0), (18.0, 16.0), (18.0, 21.0)]),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(3.5, 18.5), (6.0, 21.0), (8.5, 18.5)]),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(15.5, 18.5), (18.0, 21.0), (20.5, 18.5)]),
            },
        ],
    },
    // Redimensionar: quadro pequeno e seta até o canto do grande.
    Glyph {
        name: "redimensionar",
        parts: &[
            Part {
                name: "frame",
                primitive: Primitive::Polyline(&[
                    (3.0, 9.0),
                    (3.0, 3.0),
                    (21.0, 3.0),
                    (21.0, 21.0),
                    (15.0, 21.0),
                ]),
            },
            Part {
                name: "small",
                primitive: Primitive::Rect(3.0, 13.0, 8.0, 8.0, 1.5),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Line(11.0, 13.0, 17.0, 7.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(12.5, 7.0), (17.0, 7.0), (17.0, 11.5)]),
            },
        ],
    },
    // Ordem crescente: seta para baixo e linhas do menor ao maior.
    Glyph {
        name: "ordem-crescente",
        parts: &[
            Part {
                name: "arrow",
                primitive: Primitive::Line(6.0, 4.0, 6.0, 19.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(3.0, 16.0), (6.0, 19.0), (9.0, 16.0)]),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 6.0, 15.0, 6.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 12.0, 18.0, 12.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 18.0, 21.0, 18.0),
            },
        ],
    },
    // Ordem decrescente: seta para baixo e linhas do maior ao menor.
    Glyph {
        name: "ordem-decrescente",
        parts: &[
            Part {
                name: "arrow",
                primitive: Primitive::Line(6.0, 4.0, 6.0, 19.0),
            },
            Part {
                name: "arrow",
                primitive: Primitive::Polyline(&[(3.0, 16.0), (6.0, 19.0), (9.0, 16.0)]),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 6.0, 21.0, 6.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 12.0, 18.0, 12.0),
            },
            Part {
                name: "lines",
                primitive: Primitive::Line(12.0, 18.0, 15.0, 18.0),
            },
        ],
    },
    // Mais opções: reticências.
    Glyph {
        name: "reticencias",
        parts: &[
            Part {
                name: "dots",
                primitive: Primitive::Circle(5.5, 12.0, 1.3),
            },
            Part {
                name: "dots",
                primitive: Primitive::Circle(12.0, 12.0, 1.3),
            },
            Part {
                name: "dots",
                primitive: Primitive::Circle(18.5, 12.0, 1.3),
            },
        ],
    },
    // Hash: o sinal # (SHA, MD5 e o número do horário Unix).
    Glyph {
        name: "hash",
        parts: &[
            Part {
                name: "bars",
                primitive: Primitive::Line(10.0, 4.0, 8.0, 20.0),
            },
            Part {
                name: "bars",
                primitive: Primitive::Line(16.0, 4.0, 14.0, 20.0),
            },
            Part {
                name: "rungs",
                primitive: Primitive::Line(5.0, 9.0, 19.0, 9.0),
            },
            Part {
                name: "rungs",
                primitive: Primitive::Line(4.5, 15.0, 18.5, 15.0),
            },
        ],
    },
    // Binário: os algarismos 0 e 1 (Base64).
    Glyph {
        name: "binario",
        parts: &[
            Part {
                name: "zero",
                primitive: Primitive::Rect(4.0, 5.0, 7.0, 14.0, 3.5),
            },
            Part {
                name: "one",
                primitive: Primitive::Polyline(&[(14.0, 7.5), (17.0, 5.0), (17.0, 19.0)]),
            },
            Part {
                name: "one",
                primitive: Primitive::Line(14.0, 19.0, 20.0, 19.0),
            },
        ],
    },
    // Link solto: a corrente partida (desfazer a codificação de URL).
    Glyph {
        name: "link-solto",
        parts: &[
            Part {
                name: "left",
                primitive: Primitive::Line(6.0, 8.0, 9.0, 8.0),
            },
            Part {
                name: "left",
                primitive: Primitive::Arc(6.0, 12.0, 4.0, 90.0, 270.0),
            },
            Part {
                name: "left",
                primitive: Primitive::Line(6.0, 16.0, 9.0, 16.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Line(15.0, 8.0, 18.0, 8.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Arc(18.0, 12.0, 4.0, -90.0, 90.0),
            },
            Part {
                name: "right",
                primitive: Primitive::Line(15.0, 16.0, 18.0, 16.0),
            },
            Part {
                name: "break",
                primitive: Primitive::Line(12.0, 3.0, 12.0, 6.0),
            },
            Part {
                name: "break",
                primitive: Primitive::Line(12.0, 18.0, 12.0, 21.0),
            },
        ],
    },
    // Inverter: uma seta sobe e outra desce (inverter a ordem das linhas).
    Glyph {
        name: "inverter",
        parts: &[
            Part {
                name: "up",
                primitive: Primitive::Line(8.0, 20.0, 8.0, 4.0),
            },
            Part {
                name: "up",
                primitive: Primitive::Polyline(&[(4.0, 8.0), (8.0, 4.0), (12.0, 8.0)]),
            },
            Part {
                name: "down",
                primitive: Primitive::Line(16.0, 4.0, 16.0, 20.0),
            },
            Part {
                name: "down",
                primitive: Primitive::Polyline(&[(12.0, 16.0), (16.0, 20.0), (20.0, 16.0)]),
            },
        ],
    },
    // Pasta aberta: abrir uma pasta (ação). A pasta fechada é a gaveta, o submenu.
    Glyph {
        name: "pasta",
        parts: &[
            Part {
                name: "back",
                primitive: Primitive::Polyline(&[
                    (3.0, 20.0),
                    (3.0, 6.0),
                    (9.0, 6.0),
                    (11.0, 8.0),
                    (19.0, 8.0),
                    (19.0, 11.0),
                ]),
            },
            Part {
                name: "front",
                primitive: Primitive::Polygon(&[
                    (3.0, 20.0),
                    (6.5, 11.0),
                    (21.5, 11.0),
                    (18.0, 20.0),
                ]),
            },
        ],
    },
];

/// Cópia colorida deslocada, em pixels do canvas (ícone de 30 px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CopyEffect {
    pub dx: f32,
    pub dy: f32,
    pub color: Rgba,
}
/// Tratamento de renderização derivado dos tokens do tema.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphStyle {
    pub width: f32,
    pub square: bool,
    pub fill: Option<Rgba>,
    pub grid: Option<u32>,
    pub shadow: Option<CopyEffect>,
    pub glow: Option<Rgba>,
    pub chromatic: Option<CopyEffect>,
    pub volume: Option<CopyEffect>,
    pub tile: Option<Rgba>,
    pub glow_radius: f32,
    pub tile_radius: f32,
}
const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
    Rgba::new(r, g, b, 255)
}
impl GlyphStyle {
    pub fn from_tokens(t: &IconTokens) -> Self {
        let effect = |e: toolbox_core::theme::IconOffset| {
            (!e.color.is_transparent()).then_some(CopyEffect {
                dx: e.x,
                dy: e.y,
                color: e.color,
            })
        };
        Self {
            width: t.stroke_width,
            square: t.cap == IconCap::Square,
            fill: (t.style == IconStyle::Duotone).then_some(t.duotone_fill),
            grid: (t.style == IconStyle::Pixel).then_some(t.grid),
            shadow: effect(t.shadow),
            glow: (!t.glow.color.is_transparent()).then_some(t.glow.color),
            chromatic: effect(t.chromatic),
            volume: effect(t.volume),
            tile: (!t.tile.color.is_transparent()).then_some(t.tile.color),
            glow_radius: t.glow.radius,
            tile_radius: t.tile.radius,
        }
    }
}

fn paint(c: Rgba, aa: bool) -> Paint<'static> {
    let mut p = Paint {
        anti_alias: aa,
        ..Paint::default()
    };
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p
}
fn path(p: Primitive) -> Option<Path> {
    let mut b = PathBuilder::new();
    match p {
        Primitive::Line(x, y, u, v) => {
            b.move_to(x, y);
            b.line_to(u, v);
        }
        Primitive::Polyline(ps) | Primitive::Polygon(ps) => {
            let &(x, y) = ps.first()?;
            b.move_to(x, y);
            for &(x, y) in &ps[1..] {
                b.line_to(x, y);
            }
            if matches!(p, Primitive::Polygon(_)) {
                b.close();
            }
        }
        Primitive::Circle(x, y, r) => return PathBuilder::from_circle(x, y, r),
        Primitive::Rect(x, y, w, h, r) => {
            let k = 0.5522848;
            b.move_to(x + r, y);
            b.line_to(x + w - r, y);
            b.cubic_to(x + w - r + k * r, y, x + w, y + r - k * r, x + w, y + r);
            b.line_to(x + w, y + h - r);
            b.cubic_to(
                x + w,
                y + h - r + k * r,
                x + w - r + k * r,
                y + h,
                x + w - r,
                y + h,
            );
            b.line_to(x + r, y + h);
            b.cubic_to(x + r - k * r, y + h, x, y + h - r + k * r, x, y + h - r);
            b.line_to(x, y + r);
            b.cubic_to(x, y + r - k * r, x + r - k * r, y, x + r, y);
            b.close();
        }
        Primitive::Arc(x, y, r, start, end) => {
            for i in 0..=64 {
                let a = (start + (end - start) * i as f32 / 64.).to_radians();
                let (u, v) = (x + r * a.cos(), y + r * a.sin());
                if i == 0 {
                    b.move_to(u, v);
                } else {
                    b.line_to(u, v);
                }
            }
        }
        Primitive::Meridian => {
            // Dois arcos SVG de raio 14, flecha calculada a partir da corda de 18.
            let d = (14_f32 * 14. - 9. * 9.).sqrt();
            let a = (9_f32 / 14.).asin();
            b.move_to(12., 3.);
            for side in [1., -1.] {
                for i in 1..=64 {
                    let t = -a + 2. * a * i as f32 / 64.;
                    b.line_to(12. + side * (14. * t.cos() - d), 12. + side * 14. * t.sin());
                }
            }
        }
    }
    b.finish()
}
/// Glifos sem o preenchimento duotone: os triângulos de mídia ficam só no contorno, como o
/// `play` aprovado.
const OUTLINE_ONLY: &[&str] = &["play", "tocar", "faixa-anterior", "proxima-faixa"];
fn vector(
    g: &Glyph,
    size: u32,
    s: GlyphStyle,
    color: Rgba,
    pixel: bool,
    pose: Option<&Pose>,
) -> Option<Pixmap> {
    let mut out = Pixmap::new(size, size)?;
    let scale = size as f32 / 24.;
    let base_tr = Transform::from_scale(scale, scale);
    let stroke = Stroke {
        width: s.width,
        line_cap: if s.square || pixel {
            LineCap::Square
        } else {
            LineCap::Round
        },
        line_join: if s.square {
            LineJoin::Miter
        } else {
            LineJoin::Round
        },
        ..Stroke::default()
    };
    for part in g.parts {
        let Some(p) = path(part.primitive) else {
            continue;
        };
        let closed = matches!(
            part.primitive,
            Primitive::Rect(..) | Primitive::Circle(..) | Primitive::Polygon(..)
        );
        // Pose do ciclo de foco: só a parte nomeada se move; o resto sai como no cache.
        let (tr, opacity) = match pose.and_then(|pose| pose.of(part.name)) {
            Some((t, o)) => (base_tr.pre_concat(t), o),
            None => (base_tr, 1.0),
        };
        if opacity <= 0.0 {
            continue;
        }
        let fade = |c: Rgba| Rgba::new(c.r, c.g, c.b, (f32::from(c.a) * opacity).round() as u8);
        let solid = g.name == "ia" || (g.name == "contagotas" && part.name == "drop");
        if closed && !OUTLINE_ONLY.contains(&g.name) && (solid || s.fill.is_some()) {
            out.fill_path(
                &p,
                &paint(fade(s.fill.unwrap_or(color)), true),
                FillRule::Winding,
                tr,
                None,
            );
        }
        out.stroke_path(&p, &paint(fade(color), true), &stroke, tr, None);
    }
    Some(out)
}

// Desenhos manuais: estrela principal de quatro pontas e estrela menor separada.
// Cada linha é um bitmap; não passa pela rasterização vetorial.
const IA14: &[&str] = &[
    "..............",
    ".......#......",
    ".......#......",
    "......###.....",
    ".....#####....",
    "...#########..",
    ".....#####....",
    "......###.....",
    ".......#......",
    ".......#...#..",
    "..........###.",
    ".........#####",
    "..........###.",
    "...........#..",
];
const IA16: &[&str] = &[
    "................",
    "........#.......",
    "........#.......",
    ".......###......",
    ".......###......",
    "......#####.....",
    "....#########...",
    "......#####.....",
    ".......###......",
    ".......###......",
    "........#...#...",
    "........#..###..",
    "..........#####.",
    "...........###..",
    "............#...",
    "................",
];
const IA20: &[&str] = &[
    "....................",
    "....................",
    "..........#.........",
    "..........#.........",
    ".........###........",
    ".........###........",
    "........#####.......",
    "......#########.....",
    "....#############...",
    "......#########.....",
    "........#####.......",
    ".........###........",
    ".........###....#...",
    "..........#....###..",
    "..........#...#####.",
    ".............#######",
    "..............#####.",
    "...............###..",
    "................#...",
    "....................",
];
/// Bitmap manual aprovado para conferência; uma entrada booleana por célula.
pub fn ia_bitmap(grid: u32) -> Option<Vec<bool>> {
    let rows = match grid {
        14 => IA14,
        16 => IA16,
        20 => IA20,
        _ => return None,
    };
    Some(
        rows.iter()
            .flat_map(|r| r.bytes().map(|b| b == b'#'))
            .collect(),
    )
}
fn base(g: &Glyph, size: u32, s: GlyphStyle, c: Rgba, pose: Option<&Pose>) -> Option<Pixmap> {
    let Some(grid) = s.grid else {
        return vector(g, size, s, c, false, pose);
    };
    if !(1..=64).contains(&grid) {
        return None;
    }
    let cells = if g.name == "ia" {
        ia_bitmap(grid)?
    } else {
        let hi = vector(g, grid * 8, s, rgb(255, 255, 255), true, None)?;
        (0..grid * grid)
            .map(|i| {
                let (x, y) = (i % grid, i / grid);
                let mut sum = 0u32;
                for v in 0..8 {
                    for u in 0..8 {
                        sum += u32::from(hi.pixel(x * 8 + u, y * 8 + v).map_or(0, |p| p.alpha()));
                    }
                }
                sum > 80 * 64
            })
            .collect()
    };
    let mut out = Pixmap::new(size, size)?;
    let (unit, origin_x, origin_y) = pixel_layout(size, grid, s);
    for y in 0..grid {
        for x in 0..grid {
            if cells[(y * grid + x) as usize]
                && let Some(r) = Rect::from_xywh(
                    origin_x + x as f32 * unit,
                    origin_y + y as f32 * unit,
                    unit,
                    unit,
                )
            {
                out.fill_rect(r, &paint(c, false), Transform::identity(), None);
            }
        }
    }
    Some(out)
}
// Reserva dos dois lados: efeitos negativos deslocam a origem da máscara.
fn pixel_layout(size: u32, grid: u32, s: GlyphStyle) -> (f32, f32, f32) {
    let (mut left, mut right, mut top, mut bottom) = (0_f32, 0_f32, 0_f32, 0_f32);
    for e in [s.shadow, s.chromatic, s.volume].into_iter().flatten() {
        left = left.max(-e.dx);
        right = right.max(e.dx);
        top = top.max(-e.dy);
        bottom = bottom.max(e.dy);
    }
    let extent = grid + (left.ceil() + right.ceil()).max(top.ceil() + bottom.ceil()) as u32;
    let unit = (size / extent).max(1) as f32;
    let x = ((size as f32 - (grid as f32 + left.ceil() + right.ceil()) * unit) / 2.).floor()
        + left.ceil() * unit;
    let y = ((size as f32 - (grid as f32 + top.ceil() + bottom.ceil()) * unit) / 2.).floor()
        + top.ceil() * unit;
    (unit, x, y)
}
fn copy_mask(out: &mut Pixmap, src: &Pixmap, e: CopyEffect, pixel: bool) {
    let mut layer = src.clone();
    for p in layer.pixels_mut() {
        let a = (u16::from(p.alpha()) * u16::from(e.color.a) / 255) as u8;
        *p = tiny_skia::Color::from_rgba8(e.color.r, e.color.g, e.color.b, a)
            .to_color_u8()
            .premultiply();
    }
    let k = out.width() as f32 / 30.;
    // A translação da sombra pixel também precisa cair em pixels inteiros.
    let (dx, dy) = if pixel {
        ((e.dx * k).round(), (e.dy * k).round())
    } else {
        (e.dx * k, e.dy * k)
    };
    out.draw_pixmap(
        0,
        0,
        layer.as_ref(),
        &PixmapPaint::default(),
        Transform::from_translate(dx, dy),
        None,
    );
}
/// Os 20 desenhos do canvas aprovado (`fase5-canvas/icons.py`); os demais de [`GLYPHS`] foram
/// desenhados depois, na mesma grade e com as mesmas primitivas.
pub const APPROVED: [&str; 20] = [
    "citacao",
    "ditado",
    "copiar",
    "colar",
    "excluir",
    "historico",
    "ia",
    "tela",
    "regiao",
    "ocr",
    "contagotas",
    "apps",
    "config",
    "recortar",
    "teclado",
    "globo",
    "play",
    "mais",
    "resumir",
    "gaveta",
];
/// Apelidos freedesktop (os nomes que o menu de fábrica, o catálogo e o seletor de ícones
/// gravam) para os desenhos próprios, que seguem o tema. Nome freedesktop à esquerda, glifo à
/// direita.
pub const ALIASES: &[(&str, &str)] = &[
    ("audio-input-microphone", "ditado"),
    ("edit-copy", "copiar"),
    ("edit-paste", "colar"),
    ("edit-delete", "excluir"),
    ("edit-cut", "recortar"),
    ("edit-clear", "limpar"),
    ("edit-entry", "editar"),
    ("edit-image", "editar"),
    ("klipper", "historico"),
    ("clock", "historico"),
    ("tools-wizard", "ia"),
    ("tools-check-spelling", "ortografia"),
    ("camera-photo", "tela"),
    ("transform-crop", "regiao"),
    ("transform-scale", "redimensionar"),
    ("object-rotate-right", "girar"),
    ("edit-select-text", "ocr"),
    ("color-picker", "contagotas"),
    ("applications-other", "apps"),
    ("view-grid", "apps"),
    ("view-more", "reticencias"),
    ("preferences-system", "config"),
    ("preferences-desktop-locale", "globo"),
    ("list-add", "mais"),
    ("view-list-text", "resumir"),
    ("view-sort-ascending", "ordem-crescente"),
    ("view-sort-descending", "ordem-decrescente"),
    ("view-refresh", "atualizar"),
    ("view-calendar", "calendario"),
    ("view-barcode-qr", "qrcode"),
    ("folder", "gaveta"),
    ("input-keyboard", "teclado"),
    ("input-mouse", "mouse"),
    ("insert-text", "inserir-texto"),
    ("insert-link", "link"),
    ("remove-link", "link-solto"),
    ("object-flip-vertical", "inverter"),
    ("folder-open", "pasta"),
    ("internet-web-browser", "navegador"),
    ("system-file-manager", "arquivos"),
    ("utilities-terminal", "terminal"),
    ("accessories-calculator", "calculadora"),
    ("archive-insert", "comprimir"),
    ("application-pdf", "pdf"),
    ("text-plain", "documento"),
    ("document-export", "exportar"),
    ("document-import", "importar"),
    ("document-encrypt", "cadeado"),
    ("document-encrypted", "cadeado"),
    ("document-decrypt", "cadeado-aberto"),
    ("dialog-password", "senha"),
    ("dialog-cancel", "cancelar"),
    ("chronometer", "cronometro"),
    ("image-x-generic", "imagem"),
    ("image-png", "imagem"),
    ("image-jpeg", "imagem"),
    ("applications-graphics", "imagem"),
    ("format-text-code", "codigo"),
    ("code-class", "chaves"),
    ("code-context", "chaves"),
    ("code-variable", "chaves"),
    ("format-text-uppercase", "maiusculas"),
    ("format-text-lowercase", "maiusculas"),
    ("format-text-capitalize", "maiusculas"),
    ("format-text-strikethrough", "tachado"),
    ("format-text-blockquote", "citacao"),
    ("format-indent-more", "recuo-mais"),
    ("format-indent-less", "recuo-menos"),
    ("mail-message-new", "email"),
    ("face-smile", "sorriso"),
    ("merge", "juntar"),
    ("split", "dividir"),
    ("window-pin", "fixar"),
    ("media-playback-start", "tocar"),
    ("media-skip-forward", "proxima-faixa"),
    ("media-skip-backward", "faixa-anterior"),
    ("audio-volume-high", "volume-alto"),
    ("audio-volume-low", "volume-baixo"),
];
/// Glifo do apelido freedesktop; nome sem apelido volta como veio.
pub fn alias(name: &str) -> &str {
    ALIASES
        .iter()
        .find(|(from, _)| *from == name)
        .map_or(name, |(_, to)| to)
}
/// Desenho aprovado do nome, direto ou pelo apelido freedesktop; `None` se não há.
pub fn find(name: &str) -> Option<&'static Glyph> {
    let name = alias(name);
    GLYPHS.iter().find(|g| g.name == name)
}
/// Renderiza um glyph próprio. Nome desconhecido ou tamanho inválido retorna `None`.
pub fn render(
    name: &str,
    theme: &toolbox_core::theme::Theme,
    size: u32,
    color: Rgba,
) -> Option<Pixmap> {
    render_styled(name, size, GlyphStyle::from_tokens(&theme.icons), color)
}
/// Renderização com tratamento explícito, também útil para prévias e animações.
pub fn render_styled(name: &str, size: u32, s: GlyphStyle, color: Rgba) -> Option<Pixmap> {
    render_posed(name, size, s, color, None)
}
fn render_posed(
    name: &str,
    size: u32,
    s: GlyphStyle,
    color: Rgba,
    pose: Option<&Pose>,
) -> Option<Pixmap> {
    if !(1..=512).contains(&size) {
        return None;
    }
    let g = GLYPHS.iter().find(|g| g.name == name)?;
    let src = base(g, size, s, color, pose)?;
    let mut out = Pixmap::new(size, size)?;
    if let Some(c) = s.tile
        && let Some(p) = path(Primitive::Rect(0., 0., 24., 24., s.tile_radius))
    {
        out.fill_path(
            &p,
            &paint(c, true),
            FillRule::Winding,
            Transform::from_scale(size as f32 / 24., size as f32 / 24.),
            None,
        );
    }
    if let Some(c) = s.glow {
        // Convolução separável aproximada por cópias ponderadas da máscara.
        let radius = s.glow_radius.ceil() as i32;
        for y in -radius..=radius {
            for x in -radius..=radius {
                if (x * x + y * y) as f32 <= s.glow_radius * s.glow_radius {
                    copy_mask(
                        &mut out,
                        &src,
                        CopyEffect {
                            dx: x as f32,
                            dy: y as f32,
                            color: Rgba::new(c.r, c.g, c.b, c.a / 12),
                        },
                        false,
                    );
                }
            }
        }
    }
    for e in [s.shadow, s.chromatic, s.volume].into_iter().flatten() {
        let e = if s.grid.is_some() {
            CopyEffect {
                dx: e.dx * pixel_layout(size, s.grid?, s).0 * 30. / size as f32,
                dy: e.dy * pixel_layout(size, s.grid?, s).0 * 30. / size as f32,
                ..e
            }
        } else {
            e
        };
        copy_mask(&mut out, &src, e, s.grid.is_some());
    }
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(out)
}

// ------------------------------------------------------------------- ciclo de foco (Task 8)

/// Duração de um ciclo de foco na escala do tempo 1 (`icon_anim_css` do canvas: 1,1 s).
pub const FOCUS_CYCLE_MS: f32 = 1100.0;
/// Atraso entre os quadrados de `apps` (`icPop` em sequência: 70 ms cada).
const APPS_STAGGER_MS: f32 = 70.0;
/// Maior atraso de uma parte: o quarto quadrado de `apps`.
const MAX_DELAY_MS: f32 = 4.0 * APPS_STAGGER_MS;
/// Curva do ciclo vetorial: `cubic-bezier(.3,.7,.3,1)`.
const CYCLE_EASE: Ease = Ease::Bezier(0.3, 0.7, 0.3, 1.0);

/// Um quadro-chave de transformação, na grade 24: translada, gira (graus) e escala, nessa
/// ordem, em torno do pivô da parte (como o `transform` do CSS com `transform-origin`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    at: f32,
    tx: f32,
    ty: f32,
    rot: f32,
    scale: f32,
}
const fn key(at: f32, tx: f32, ty: f32, rot: f32, scale: f32) -> Key {
    Key {
        at,
        tx,
        ty,
        rot,
        scale,
    }
}
/// `transform: none` no instante `at`.
const fn rest(at: f32) -> Key {
    key(at, 0., 0., 0., 1.)
}

/// O ciclo de uma parte nomeada: quadros-chave de transformação e de opacidade (cada lista
/// começa em 0 e termina em 1; vazia: a propriedade não anima), curva por trecho, atraso e
/// pivô (`None`: o centro da caixa da parte, o `transform-box: fill-box` do canvas).
#[derive(Debug)]
struct PartCycle {
    part: &'static str,
    keys: &'static [Key],
    opacity: &'static [(f32, f32)],
    ease: Ease,
    delay_ms: f32,
    pivot: Option<(f32, f32)>,
}
const fn moves(part: &'static str, keys: &'static [Key]) -> PartCycle {
    PartCycle {
        part,
        keys,
        opacity: &[],
        ease: CYCLE_EASE,
        delay_ms: 0.,
        pivot: None,
    }
}
const IC_PULSE: &[Key] = &[
    rest(0.),
    key(0.3, 0., 0., 0., 1.18),
    key(0.6, 0., 0., 0., 0.94),
    rest(1.),
];
const IC_FRONT: &[Key] = &[rest(0.), key(0.4, -3., -3., 0., 1.), rest(1.)];
const IC_SHEET: &[Key] = &[rest(0.), key(0.35, 0., -4., 0., 1.), rest(1.)];
const IC_LID: &[Key] = &[rest(0.), key(0.35, 0., -2., -22., 1.), rest(1.)];
const IC_HAND: &[Key] = &[rest(0.), key(1., 0., 0., 360., 1.)];
const IC_STAR: &[Key] = &[rest(0.), key(0.4, 0., 0., 25., 1.2), rest(1.)];
const IC_BLINK: &[(f32, f32)] = &[(0., 1.), (0.3, 0.1), (0.6, 1.), (1., 1.)];
const IC_LENS: &[Key] = &[
    rest(0.),
    key(0.25, 0., 0., 0., 0.6),
    key(0.5, 0., 0., 0., 1.2),
    rest(1.),
];
const IC_CORNERS: &[Key] = &[rest(0.), key(0.4, 0., 0., 0., 1.14), rest(1.)];
// Como no canvas: a linha começa e termina 5 acima; fora do ciclo o ícone volta ao cache.
const IC_SCAN: &[Key] = &[
    key(0., 0., -5., 0., 1.),
    key(0.5, 0., 5., 0., 1.),
    key(1., 0., -5., 0., 1.),
];
const IC_DROP: &[Key] = &[rest(0.), key(0.7, 0., 4., 0., 1.), rest(0.71), rest(1.)];
const IC_DROP_OPACITY: &[(f32, f32)] = &[(0., 1.), (0.7, 0.), (0.71, 0.), (1., 1.)];
const IC_POP: &[Key] = &[
    rest(0.),
    key(0.4, 0., 0., 0., 0.55),
    key(0.7, 0., 0., 0., 1.12),
    rest(1.),
];
const IC_TURN: &[Key] = &[rest(0.), key(1., 0., 0., 90., 1.)];
const IC_HOP: &[Key] = &[rest(0.), key(0.35, 0., -4., 0., 1.), rest(1.)];
/// `icPx`: o ícone em pixel inteiro, em px do canvas (ícone de 30 px), com `steps(3,end)`.
const IC_PX: &[Key] = &[
    rest(0.),
    key(0.33, 0., -3., 0., 1.),
    key(0.66, 0., 1., 0., 1.),
    rest(1.),
];
const fn pop(part: &'static str, n: f32) -> PartCycle {
    PartCycle {
        delay_ms: n * APPS_STAGGER_MS,
        ..moves(part, IC_POP)
    }
}
/// `ICON_CSS` + `icon_anim_css` de `fase5-canvas/icons.py`: a parte que anima em cada ação.
static CYCLES: &[(&str, &[PartCycle])] = &[
    ("ditado", &[moves("body", IC_PULSE)]),
    ("copiar", &[moves("front", IC_FRONT)]),
    ("colar", &[moves("sheet", IC_SHEET)]),
    ("excluir", &[moves("lid", IC_LID)]),
    (
        "historico",
        &[PartCycle {
            pivot: Some((12., 12.)),
            ..moves("hand", IC_HAND)
        }],
    ),
    (
        "ia",
        &[
            moves("star", IC_STAR),
            PartCycle {
                part: "star2",
                keys: &[],
                opacity: IC_BLINK,
                ease: Ease::Linear,
                delay_ms: 0.,
                pivot: None,
            },
        ],
    ),
    ("tela", &[moves("lens", IC_LENS)]),
    ("regiao", &[moves("corners", IC_CORNERS)]),
    ("ocr", &[moves("scan", IC_SCAN)]),
    (
        "contagotas",
        &[PartCycle {
            opacity: IC_DROP_OPACITY,
            ..moves("drop", IC_DROP)
        }],
    ),
    (
        "apps",
        &[pop("a1", 1.), pop("a2", 2.), pop("a3", 3.), pop("a4", 4.)],
    ),
    ("config", &[moves("gear", IC_TURN)]),
    ("gaveta", &[moves("lid", IC_HOP)]),
];
/// Parte especial do ciclo genérico: move o glifo inteiro.
const WHOLE: &str = "*";
/// Pulso leve do glifo inteiro em volta do centro, para os glifos sem ciclo próprio: no foco,
/// todo ícone vetorial se mexe, como os do canvas. A escala máxima (1,07) mantém a grade 2–22
/// dentro da caixa, com o traço.
const IC_NUDGE: &[Key] = &[
    rest(0.),
    key(0.3, 0., 0., 0., 1.07),
    key(0.6, 0., 0., 0., 0.97),
    rest(1.),
];
static NUDGE: &[PartCycle] = &[PartCycle {
    pivot: Some((12., 12.)),
    ..moves(WHOLE, IC_NUDGE)
}];
/// Ciclo próprio do canvas (`CYCLES`), sem o pulso genérico.
fn cycles_of(name: &str) -> &'static [PartCycle] {
    CYCLES
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(&[], |(_, c)| *c)
}
/// Ciclo de foco do glifo `name`: o próprio ou, se não tem, o pulso genérico. Nome que não é
/// glifo: nenhum.
fn focus_cycles(name: &str) -> &'static [PartCycle] {
    match cycles_of(name) {
        [] if GLYPHS.iter().any(|g| g.name == name) => NUDGE,
        own => own,
    }
}

/// Valor da lista `keys` (início em 0, fim em 1) na fração `p`, com `ease` em cada trecho.
fn eval_keys<T: Copy>(
    keys: &[(f32, T)],
    p: f32,
    ease: Ease,
    lerp: impl Fn(T, T, f32) -> T,
) -> Option<T> {
    let (first, last) = (keys.first()?, keys.last()?);
    if p <= first.0 {
        return Some(first.1);
    }
    if p >= last.0 {
        return Some(last.1);
    }
    let i = keys.windows(2).position(|w| p < w[1].0)?;
    let (a, b) = (keys[i], keys[i + 1]);
    let span = b.0 - a.0;
    let local = if span > 0. { (p - a.0) / span } else { 1. };
    Some(lerp(a.1, b.1, ease.apply(local)))
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn eval_xf(keys: &[Key], p: f32, ease: Ease) -> Option<Key> {
    let pairs: Vec<(f32, Key)> = keys.iter().map(|k| (k.at, *k)).collect();
    eval_keys(&pairs, p, ease, |a, b, t| {
        key(
            0.,
            lerp(a.tx, b.tx, t),
            lerp(a.ty, b.ty, t),
            lerp(a.rot, b.rot, t),
            lerp(a.scale, b.scale, t),
        )
    })
}
/// Fração do ciclo de uma parte `ms` depois do foco, com a duração já escalada (`dur`).
fn progress(ms: f32, delay: f32, dur: f32) -> f32 {
    if dur <= 0. {
        return 1.;
    }
    (ms - delay) / dur
}

/// Centro da caixa das primitivas da parte `part`, na grade 24 (sem o traço).
fn part_center(g: &Glyph, part: &str) -> Option<(f32, f32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut add = |x: f32, y: f32| {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    };
    for p in g.parts.iter().filter(|p| p.name == part) {
        match p.primitive {
            Primitive::Circle(x, y, r) => {
                add(x - r, y - r);
                add(x + r, y + r);
            }
            other => {
                for pt in path(other)?.points() {
                    add(pt.x, pt.y);
                }
            }
        }
    }
    (x0 <= x1 && y0 <= y1).then_some(((x0 + x1) / 2., (y0 + y1) / 2.))
}

/// Um quadro do ciclo: transformação (grade 24) e opacidade de cada parte que se move.
#[derive(Debug, Default)]
struct Pose {
    parts: Vec<(&'static str, Transform, f32)>,
}
impl Pose {
    fn of(&self, part: &str) -> Option<(Transform, f32)> {
        self.parts
            .iter()
            .find(|(n, ..)| *n == part || *n == WHOLE)
            .map(|(_, t, o)| (*t, *o))
    }
    fn at(g: &Glyph, ms: f32, k: f32) -> Self {
        let dur = FOCUS_CYCLE_MS * k;
        let parts = focus_cycles(g.name)
            .iter()
            .filter_map(|c| {
                let p = progress(ms, c.delay_ms * k, dur);
                let t = match eval_xf(c.keys, p, c.ease) {
                    Some(v) => {
                        let (px, py) = c.pivot.or_else(|| part_center(g, c.part))?;
                        Transform::from_translate(px + v.tx, py + v.ty)
                            .pre_rotate(v.rot)
                            .pre_scale(v.scale, v.scale)
                            .pre_translate(-px, -py)
                    }
                    None => Transform::identity(),
                };
                let o = eval_keys(c.opacity, p, c.ease, lerp).unwrap_or(1.);
                Some((c.part, t, o))
            })
            .collect();
        Self { parts }
    }
}

/// Intensidade válida para o ciclo: inválida ou negativa vale 0 (parado).
fn cycle_scale(k: f32) -> f32 {
    if k.is_finite() && k > 0. { k } else { 0. }
}

/// Duração do ciclo de foco de `name`, em ms, na escala do tempo `k` (0: parado). Nos ícones em
/// pixel (`pixel`), o ícone inteiro anda em passos e todo glyph tem ciclo; nos vetoriais, as
/// ações de `ICON_CSS` têm o próprio (com o atraso dos quadrados de `apps`) e os demais glifos
/// pulsam inteiros. Nome que não é glifo: 0.
pub fn focus_cycle_ms(name: &str, pixel: bool, k: f32) -> f32 {
    let k = cycle_scale(k);
    if pixel {
        return FOCUS_CYCLE_MS * k;
    }
    focus_cycles(name)
        .iter()
        .map(|c| (FOCUS_CYCLE_MS + c.delay_ms) * k)
        .fold(0., f32::max)
}
/// O maior ciclo de qualquer glyph na escala do tempo `k`: o limite dos quadros pedidos depois
/// de o foco mudar.
pub fn focus_cycle_max_ms(k: f32) -> f32 {
    (FOCUS_CYCLE_MS + MAX_DELAY_MS) * cycle_scale(k)
}
/// Ícone vetorial `ms` depois de ganhar o foco, com só as partes do ciclo transformadas.
/// Fora do ciclo, em pixel ou sem ciclo: `None` (use o glyph parado do cache).
pub fn render_focus_frame(
    name: &str,
    size: u32,
    s: GlyphStyle,
    color: Rgba,
    ms: f32,
    k: f32,
) -> Option<Pixmap> {
    let k = cycle_scale(k);
    if s.grid.is_some() || !(ms >= 0. && ms < focus_cycle_ms(name, false, k)) {
        return None;
    }
    let g = GLYPHS.iter().find(|g| g.name == name)?;
    render_posed(name, size, s, color, Some(&Pose::at(g, ms, k)))
}
/// Deslocamento vertical, em px inteiros e em células inteiras da grade, do ícone em pixel
/// `ms` depois de ganhar o foco (`icPx`, `steps(3,end)`). Fora do ciclo ou vetorial: `None`.
pub fn pixel_focus_offset(size: u32, s: GlyphStyle, ms: f32, k: f32) -> Option<f32> {
    let grid = s.grid?;
    let k = cycle_scale(k);
    if !(ms >= 0. && ms < focus_cycle_ms("", true, k)) || size == 0 {
        return None;
    }
    let v = eval_xf(IC_PX, progress(ms, 0., FOCUS_CYCLE_MS * k), Ease::Steps(3))?;
    let unit = pixel_layout(size, grid, s).0;
    let cells = (v.ty * size as f32 / 30. / unit).round();
    Some(cells * unit)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn theme(name: &str) -> toolbox_core::theme::Theme {
        crate::builtin_catalog().resolve(name).expect("tema")
    }
    fn style(name: &str) -> GlyphStyle {
        GlyphStyle::from_tokens(&theme(name).icons)
    }
    fn render(name: &str, theme_name: &str, size: u32, color: Rgba) -> Option<Pixmap> {
        super::render(name, &theme(theme_name), size, color)
    }
    const WHITE: Rgba = rgb(255, 255, 255);
    #[test]
    fn find_accepts_glyph_names_and_freedesktop_aliases() {
        assert_eq!(find("copiar").map(|g| g.name), Some("copiar"));
        assert_eq!(find("edit-copy").map(|g| g.name), Some("copiar"));
        assert_eq!(
            find("audio-input-microphone").map(|g| g.name),
            Some("ditado")
        );
        assert!(find("firefox").is_none());
        assert!(find("").is_none());
        assert_eq!(alias("firefox"), "firefox");
        // Todo apelido leva a um desenho que existe, e nenhum apelido aparece duas vezes.
        for (i, (from, to)) in ALIASES.iter().enumerate() {
            assert_eq!(find(from).map(|g| g.name), Some(*to), "{from}");
            assert!(
                ALIASES[..i].iter().all(|(f, _)| f != from),
                "{from} repetido"
            );
        }
        assert_eq!(find("media-playback-start").map(|g| g.name), Some("tocar"));
        assert_eq!(find("window-pin").map(|g| g.name), Some("fixar"));
    }
    /// Caixa das primitivas na grade 24, sem o traço.
    fn bounds(g: &Glyph) -> (f32, f32, f32, f32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for part in g.parts {
            let pts: Vec<(f32, f32)> = match part.primitive {
                Primitive::Circle(x, y, r) => vec![(x - r, y - r), (x + r, y + r)],
                other => path(other)
                    .expect("caminho")
                    .points()
                    .iter()
                    .map(|p| (p.x, p.y))
                    .collect(),
            };
            for (x, y) in pts {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x0, y0, x1, y1)
    }
    #[test]
    fn every_glyph_fits_the_grid_and_draws_in_light_dark_and_untinted_themes() {
        // Os desenhos novos ficam na margem dos aprovados: a engrenagem vai de 2 a 22 (o
        // conta-gotas, aprovado antes, passa um pouco).
        for name in APPROVED {
            assert!(GLYPHS.iter().any(|g| g.name == name), "{name} sumiu");
        }
        let new: Vec<&Glyph> = GLYPHS
            .iter()
            .filter(|g| !APPROVED.contains(&g.name))
            .collect();
        assert_eq!(new.len(), GLYPHS.len() - APPROVED.len());
        assert!(!new.is_empty());
        for g in new {
            let (x0, y0, x1, y1) = bounds(g);
            assert!(
                x0 >= 2. && y0 >= 2. && x1 <= 22. && y1 <= 22.,
                "{}: {x0},{y0} a {x1},{y1}",
                g.name
            );
            assert!(x1 - x0 >= 8. || y1 - y0 >= 8., "{} pequeno demais", g.name);
        }
        // Claro (Jellykit, duotone), escuro (Noturno) e o padrão, que não tinge ícones.
        for theme_name in ["jellykit", "noturno", "toolbox"] {
            let t = theme(theme_name);
            if theme_name == "toolbox" {
                assert!(!t.item.tint_icons);
            }
            let mut plain = GlyphStyle::from_tokens(&t.icons);
            (
                plain.shadow,
                plain.glow,
                plain.chromatic,
                plain.volume,
                plain.tile,
            ) = (None, None, None, None, None);
            for g in GLYPHS {
                for size in [16, 32, 64] {
                    let p = super::render(g.name, &t, size, t.item.icon).expect("glifo");
                    assert_eq!((p.width(), p.height()), (size, size));
                    let inked = p.pixels().iter().filter(|p| p.alpha() > 0).count();
                    assert!(inked > 0, "{} vazio em {theme_name} {size}", g.name);
                    // Não vira um borrão: o traço cobre só parte da caixa.
                    assert!(
                        inked < (size * size) as usize * 3 / 4,
                        "{} cheio em {theme_name} {size}",
                        g.name
                    );
                    // Sem efeitos, o traço não encosta na borda da caixa.
                    if size >= 32 {
                        let q = render_styled(g.name, size, plain, WHITE).expect("glifo");
                        let edge = (0..size).all(|i| {
                            [(i, 0), (i, size - 1), (0, i), (size - 1, i)]
                                .iter()
                                .all(|&(x, y)| alpha_at(&q, x, y) == 0)
                        });
                        assert!(edge, "{} encosta na borda em {theme_name} {size}", g.name);
                    }
                }
            }
        }
    }
    #[test]
    fn user_theme_inherits_phosphor_pixels_and_glow() {
        let mut catalog = crate::builtin_catalog();
        catalog
            .add_user("meu-fosforo", r#"base = "fosforo""#)
            .unwrap();
        let parent = catalog.resolve("fosforo").unwrap();
        let child = catalog.resolve("meu-fosforo").unwrap();
        assert_eq!(child.icons, parent.icons);
        for glyph in GLYPHS {
            assert_eq!(
                super::render(glyph.name, &child, 60, child.item.icon)
                    .unwrap()
                    .data(),
                super::render(glyph.name, &parent, 60, parent.item.icon)
                    .unwrap()
                    .data()
            );
        }
    }

    #[test]
    fn every_glyph_draws_in_every_theme() {
        for theme in [
            "toolbox",
            "jellykit",
            "comando",
            "fosforo",
            "bauhaus",
            "pixel",
            "memphis",
            "cyberpunk",
            "blocos",
            "bege",
            "noturno",
        ] {
            for g in GLYPHS {
                let p = render(g.name, theme, 60, WHITE).unwrap();
                assert!(
                    p.pixels().iter().any(|p| p.alpha() > 0),
                    "{} {theme}",
                    g.name
                );
                assert!(g.parts.iter().all(|p| !p.name.is_empty()));
            }
        }
    }
    #[test]
    fn pixel_cells_are_binary_and_constant() {
        for grid in [14, 16, 20] {
            let mut s = style("toolbox");
            s.grid = Some(grid);
            s.width = 2.2;
            for g in GLYPHS {
                let p = render_styled(g.name, grid * 8, s, WHITE).unwrap();
                assert!(p.pixels().iter().all(|p| matches!(p.alpha(), 0 | 255)));
                for y in 0..grid {
                    for x in 0..grid {
                        let c = p.pixel(x * 8, y * 8).unwrap();
                        for v in 0..8 {
                            for u in 0..8 {
                                assert_eq!(p.pixel(x * 8 + u, y * 8 + v).unwrap(), c);
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn pixel_effect_margins_include_negative_chromatic_and_volume() {
        let mut s = style("pixel");
        s.shadow = None;
        s.glow = None;
        s.chromatic = Some(CopyEffect {
            dx: -3.,
            dy: 2.,
            color: WHITE,
        });
        s.volume = Some(CopyEffect {
            dx: 2.,
            dy: -4.,
            color: WHITE,
        });
        let grid = s.grid.unwrap();
        let (unit, x, y) = pixel_layout(64, grid, s);
        assert!(x - 3. * unit >= 0.);
        assert!(y - 4. * unit >= 0.);
        assert!(x + (grid as f32 + 2.) * unit <= 64.);
        assert!(y + (grid as f32 + 2.) * unit <= 64.);
        assert!(render_styled("ia", 64, s, WHITE).is_some());
    }
    #[test]
    fn pixel_cells_at_real_icon_size_with_shadow_are_uniform() {
        for theme in ["fosforo", "pixel", "bege"] {
            let skin = crate::Skin::new(crate::builtin_catalog().resolve(theme).expect("tema"));
            let size = skin.icon_px(&crate::layout(8, 1.0));
            let mut style = style(theme);
            // Isola as células e a sombra: o brilho do Fósforo tem alfa gradual por definição.
            style.glow = None;
            style.shadow = Some(CopyEffect {
                dx: 1.,
                dy: 1.,
                color: rgb(0, 0, 0),
            });
            let grid = style.grid.expect("grade pixel");
            let unit = (size / (grid + 1)).max(1);
            let origin = ((size as f32 - (grid + 1) as f32 * unit as f32) / 2.).floor() as u32;
            for glyph in GLYPHS {
                let pix = render_styled(glyph.name, size, style, WHITE).expect("glyph");
                assert!(pix.pixels().iter().all(|p| matches!(p.alpha(), 0 | 255)));
                for y in 0..=grid {
                    for x in 0..=grid {
                        let (left, top) = (origin + x * unit, origin + y * unit);
                        let color = pix.pixel(left, top).expect("célula");
                        for v in 0..unit {
                            for u in 0..unit {
                                assert_eq!(
                                    pix.pixel(left + u, top + v).unwrap(),
                                    color,
                                    "{theme}: {}",
                                    glyph.name
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn duotone_fills_closed_shapes() {
        let a = render("copiar", "toolbox", 96, WHITE).unwrap();
        let b = render("copiar", "jellykit", 96, WHITE).unwrap();
        assert_eq!(a.pixel(56, 56).unwrap().alpha(), 0);
        assert_eq!(
            b.pixel(56, 56).unwrap().demultiply(),
            tiny_skia::ColorU8::from_rgba(255, 227, 241, 255)
        );
        assert_eq!(
            render("play", "jellykit", 96, WHITE)
                .unwrap()
                .pixel(44, 48)
                .unwrap()
                .alpha(),
            0
        );
    }
    #[test]
    fn chromatic_copy_is_shifted_pink() {
        let p = render("mais", "cyberpunk", 120, WHITE).unwrap();
        assert!(
            p.pixels()
                .iter()
                .any(|p| p.demultiply() == tiny_skia::ColorU8::from_rgba(255, 42, 109, 255))
        );
        let mut s = style("cyberpunk");
        s.chromatic = None;
        let plain = render_styled("mais", 120, s, WHITE).unwrap();
        assert!(
            p.pixels()
                .iter()
                .zip(plain.pixels())
                .any(|(a, b)| a.alpha() > 0 && b.alpha() == 0)
        );
    }
    #[test]
    fn shadows_glow_volume_and_tile_have_visible_effects() {
        for theme in ["memphis", "pixel", "fosforo", "blocos"] {
            let s = style(theme);
            let mut plain = s;
            plain.shadow = None;
            plain.glow = None;
            plain.volume = None;
            plain.tile = None;
            let a = render_styled("mais", 120, s, WHITE).unwrap();
            let b = render_styled("mais", 120, plain, WHITE).unwrap();
            assert_ne!(a.data(), b.data(), "{theme}");
        }
        let b = render("mais", "blocos", 120, WHITE).unwrap();
        assert_eq!(
            b.pixel(10, 60).unwrap().demultiply(),
            tiny_skia::ColorU8::from_rgba(0, 85, 191, 255)
        );
    }
    #[test]
    fn stroke_width_and_square_caps_change_pixels() {
        let mut s = style("toolbox");
        let thin = render_styled("mais", 96, s, WHITE).unwrap();
        s.width = 3.;
        let thick = render_styled("mais", 96, s, WHITE).unwrap();
        assert!(
            thick.pixels().iter().filter(|p| p.alpha() > 0).count()
                > thin.pixels().iter().filter(|p| p.alpha() > 0).count()
        );
        s.square = true;
        assert_ne!(
            thick.data(),
            render_styled("mais", 96, s, WHITE).unwrap().data()
        );
    }
    #[test]
    fn manual_ia_bitmaps_have_exact_dimensions() {
        for grid in [14, 16, 20] {
            let b = ia_bitmap(grid).unwrap();
            assert_eq!(b.len(), (grid * grid) as usize);
            assert!(b.iter().any(|b| *b));
        }
        assert!(render("unknown", "toolbox", 32, WHITE).is_none());
        assert!(render("ia", "toolbox", 513, WHITE).is_none());
    }

    // ------------------------------------------------------------- ciclo de foco (Task 8)

    fn alpha_at(p: &Pixmap, x: u32, y: u32) -> u8 {
        p.pixel(x, y).map_or(0, |c| c.alpha())
    }
    /// Linhas `rows` iguais nos dois quadros (a parte parada não muda).
    fn same_rows(a: &Pixmap, b: &Pixmap, rows: std::ops::Range<u32>) -> bool {
        let w = a.width() as usize * 4;
        rows.into_iter().all(|y| {
            let r = y as usize * w..(y as usize + 1) * w;
            a.data()[r.clone()] == b.data()[r]
        })
    }

    #[test]
    fn trash_lid_lifts_mid_cycle_and_body_stays() {
        let s = style("toolbox");
        let still = render_styled("excluir", 96, s, WHITE).unwrap();
        // 35%: a tampa no ponto mais alto (-2 e -22°).
        let mid = render_focus_frame("excluir", 96, s, WHITE, 0.35 * FOCUS_CYCLE_MS, 1.).unwrap();
        assert_ne!(mid.data(), still.data());
        // A alça da tampa (x 10..14, y 4) sobe: acima dela, nada parado; no quadro, traço.
        let above = |p: &Pixmap| (0..96).map(|x| alpha_at(p, x, 9)).max().unwrap_or(0);
        assert_eq!(above(&still), 0);
        assert!(above(&mid) > 0, "a tampa não levantou");
        // O corpo (abaixo de y 12 na grade) é o mesmo do cache.
        assert!(same_rows(&still, &mid, 48..96));
    }

    #[test]
    fn clock_hand_turns_around_center() {
        let s = style("toolbox");
        let still = render_styled("historico", 96, s, WHITE).unwrap();
        // O ponteiro grande vai de (12,12) a (12,7): o ponto (12, 8.5) é só dele.
        assert!(alpha_at(&still, 48, 34) > 0);
        let mid = render_focus_frame("historico", 96, s, WHITE, 0.25 * FOCUS_CYCLE_MS, 1.).unwrap();
        assert_eq!(alpha_at(&mid, 48, 34), 0, "o ponteiro não girou");
        // Girado em volta do centro: a ponta continua a 5 unidades de (12,12).
        let (cx, cy) = (48., 48.);
        let tip = mid
            .pixels()
            .iter()
            .enumerate()
            .filter(|(_, p)| p.alpha() > 200)
            .map(|(i, _)| ((i % 96) as f32 - cx, (i / 96) as f32 - cy))
            .filter(|(x, y)| x.hypot(*y) < 26.)
            .map(|(x, y)| x.hypot(y))
            .fold(0_f32, f32::max);
        assert!((18. ..=24.).contains(&tip), "ponta a {tip} px do centro");
        // Rostos iguais: o círculo não gira nem muda.
        let ring = |p: &Pixmap| alpha_at(p, 48, 14);
        assert_eq!(ring(&still), ring(&mid));
    }

    #[test]
    fn pixel_icon_moves_in_discrete_whole_cell_steps() {
        for theme in ["fosforo", "pixel", "bege"] {
            let s = style(theme);
            let size = 60;
            let unit = pixel_layout(size, s.grid.unwrap(), s).0;
            let offsets: Vec<f32> = (0..1100)
                .map(|ms| pixel_focus_offset(size, s, ms as f32, 1.).unwrap())
                .collect();
            assert!(offsets.iter().all(|d| (d / unit).fract() == 0.), "{theme}");
            assert!(offsets.iter().any(|d| *d < 0.), "{theme}: não subiu");
            let mut distinct = offsets.clone();
            distinct.dedup();
            // Três degraus por trecho, nunca um movimento contínuo.
            assert!(distinct.len() <= 9, "{theme}: {distinct:?}");
            // O ícone vetorial não é redesenhado em pixel.
            assert!(render_focus_frame("excluir", size, s, WHITE, 400., 1.).is_none());
            assert!(pixel_focus_offset(size, s, FOCUS_CYCLE_MS, 1.).is_none());
        }
        assert!(pixel_focus_offset(60, style("toolbox"), 400., 1.).is_none());
    }

    #[test]
    fn cycle_ends_at_rest_and_scales_with_intensity() {
        let s = style("toolbox");
        for g in GLYPHS {
            let total = focus_cycle_ms(g.name, false, 1.);
            assert!(render_focus_frame(g.name, 64, s, WHITE, total, 1.).is_none());
            if total == 0. {
                continue;
            }
            // Antes do fim, o quadro é (quase) o parado: só o ponteiro e a engrenagem (que
            // terminam numa volta) e a linha do OCR (fora do lugar no canvas) diferem.
            let near = render_focus_frame(g.name, 64, s, WHITE, total - 0.01, 1.).unwrap();
            let still = render_styled(g.name, 64, s, WHITE).unwrap();
            let diff = near
                .pixels()
                .iter()
                .zip(still.pixels())
                .filter(|(a, b)| a.alpha().abs_diff(b.alpha()) > 8)
                .count();
            if g.name != "ocr" {
                assert!(diff < 8, "{}: {diff}", g.name);
            }
        }
        // Intensidade 2: o ciclo dura o dobro; 0 ou inválida: parado.
        assert_eq!(focus_cycle_ms("excluir", false, 2.), 2. * FOCUS_CYCLE_MS);
        assert_eq!(focus_cycle_ms("apps", false, 1.), FOCUS_CYCLE_MS + 280.);
        for k in [0., -1., f32::NAN] {
            assert_eq!(focus_cycle_ms("excluir", false, k), 0.);
            assert!(render_focus_frame("excluir", 64, s, WHITE, 100., k).is_none());
            assert_eq!(focus_cycle_max_ms(k), 0.);
        }
        let slow = render_focus_frame("excluir", 96, s, WHITE, 0.7 * FOCUS_CYCLE_MS, 2.).unwrap();
        let fast = render_focus_frame("excluir", 96, s, WHITE, 0.35 * FOCUS_CYCLE_MS, 1.).unwrap();
        assert_eq!(slow.data(), fast.data());
    }

    /// Nos temas vetoriais, todo glifo se mexe ao ganhar o foco: os que não têm ciclo próprio
    /// do canvas pulsam inteiros, de leve, em volta do centro.
    #[test]
    fn every_glyph_moves_on_focus_in_vector_themes() {
        let s = style("toolbox");
        for g in GLYPHS {
            let total = focus_cycle_ms(g.name, false, 1.);
            assert!(total >= FOCUS_CYCLE_MS, "{} não anima", g.name);
            let still = render_styled(g.name, 64, s, WHITE).unwrap();
            let moved = [0.15, 0.3, 0.45, 0.6].iter().any(|f| {
                render_focus_frame(g.name, 64, s, WHITE, f * FOCUS_CYCLE_MS, 1.)
                    .is_some_and(|p| p.data() != still.data())
            });
            assert!(moved, "{} parado no foco", g.name);
        }
        // O pulso genérico não sai da caixa de 24: nada encosta na borda no ponto mais largo.
        let mut plain = s;
        (
            plain.shadow,
            plain.glow,
            plain.chromatic,
            plain.volume,
            plain.tile,
        ) = (None, None, None, None, None);
        for g in GLYPHS.iter().filter(|g| cycles_of(g.name).is_empty()) {
            for f in [0.2, 0.3, 0.4] {
                let p = render_focus_frame(g.name, 64, plain, WHITE, f * FOCUS_CYCLE_MS, 1.)
                    .expect("quadro");
                let edge = (0..64).all(|i| {
                    [(i, 0), (i, 63), (0, i), (63, i)]
                        .iter()
                        .all(|&(x, y)| alpha_at(&p, x, y) == 0)
                });
                assert!(edge, "{} encosta na borda no foco", g.name);
            }
        }
        assert_eq!(focus_cycle_ms("nao-existe", false, 1.), 0.);
    }

    /// Em 16 px de verdade, os desenhos de corpo retangular parecido (arquivos, calculadora,
    /// comprimir) não se confundem: a sobreposição da tinta (interseção sobre união) fica
    /// abaixo de 70%. E as teclas da calculadora ficam a pelo menos 4 unidades (2,7 px) umas
    /// das outras, para não virarem uma mancha.
    #[test]
    fn boxy_glyphs_stay_distinct_at_16px() {
        let t = theme("toolbox");
        let mask = |name: &str| -> Vec<bool> {
            super::render(name, &t, 16, WHITE)
                .unwrap()
                .pixels()
                .iter()
                .map(|p| p.alpha() > 96)
                .collect()
        };
        let names = ["arquivos", "calculadora", "comprimir"];
        for (i, a) in names.iter().enumerate() {
            for b in &names[..i] {
                let (ma, mb) = (mask(a), mask(b));
                let inter = ma.iter().zip(&mb).filter(|(x, y)| **x && **y).count();
                let union = ma.iter().zip(&mb).filter(|(x, y)| **x || **y).count();
                let iou = inter as f32 / union as f32;
                assert!(iou < 0.7, "{a} e {b} iguais em 16 px: {iou}");
            }
        }
        let keys: Vec<(f32, f32)> = find("calculadora")
            .unwrap()
            .parts
            .iter()
            .filter(|p| p.name == "keys")
            .filter_map(|p| match p.primitive {
                Primitive::Line(x, y, ..) => Some((x, y)),
                _ => None,
            })
            .collect();
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[..i] {
                let d = (a.0 - b.0).hypot(a.1 - b.1);
                assert!(d >= 4., "teclas a {d} unidades");
            }
        }
    }

    /// No pixel, a etiqueta do PDF não pode cruzar a borda da página: a página aparecia por
    /// dentro dela e o desenho lia como impressora.
    #[test]
    fn pdf_label_stays_inside_the_page() {
        let g = find("pdf").expect("pdf");
        let part_box = |name: &str| {
            bounds(&Glyph {
                name: "x",
                parts: Box::leak(
                    g.parts
                        .iter()
                        .filter(|p| p.name == name)
                        .copied()
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
            })
        };
        let (px0, _, px1, _) = part_box("page");
        let (lx0, _, lx1, _) = part_box("label");
        assert!(
            lx0 >= px0 && lx1 <= px1,
            "etiqueta {lx0}..{lx1}, página {px0}..{px1}"
        );
    }

    #[test]
    fn apps_squares_pop_in_sequence_and_ai_star_blinks() {
        let s = style("toolbox");
        let still = render_styled("apps", 96, s, WHITE).unwrap();
        // 150 ms: o 1º quadrado (atraso 70) já encolheu; o 4º (atraso 280) ainda parado.
        let p = render_focus_frame("apps", 96, s, WHITE, 150., 1.).unwrap();
        let quad = |x0: u32, y0: u32| (x0, y0, 40, 40);
        let same = |(x0, y0, w, h): (u32, u32, u32, u32)| {
            (y0..y0 + h).all(|y| (x0..x0 + w).all(|x| p.pixel(x, y) == still.pixel(x, y)))
        };
        assert!(!same(quad(8, 8)), "a1 não se moveu");
        assert!(same(quad(50, 50)), "a4 se moveu antes do atraso");
        // A estrela menor some quase toda aos 30% (opacidade 0,1).
        let ia = render_styled("ia", 96, s, WHITE).unwrap();
        let blink = render_focus_frame("ia", 96, s, WHITE, 0.3 * FOCUS_CYCLE_MS, 1.).unwrap();
        assert!(alpha_at(&blink, 74, 70) < alpha_at(&ia, 74, 70) / 4);
    }
}
