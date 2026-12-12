//! Argumentos do `toolbox-studio`, leitura do texto pelo stdin e as pastas do Estúdio.
//!
//! O texto selecionado chega só pelo stdin (nunca por argv, que aparece em `/proc`).

use std::ffi::OsString;
use std::io::{self, Read};
use std::path::PathBuf;

use toolbox_core::studio::StudioOpen;
use toolbox_core::transform::MAX_INPUT;

pub const USAGE: &str = "Uso: toolbox-studio [--stdin] [--open last|category:<c>|set:<nome>|recipe:<nome>] [--tool <id>]";

/// Como a janela foi aberta.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchArgs {
    pub stdin: bool,
    pub open: StudioOpen,
    pub tool: Option<String>,
}

/// Lê os argumentos (sem o nome do programa). Argumento desconhecido: erro com o uso.
pub fn parse_args(args: impl IntoIterator<Item = OsString>) -> Result<LaunchArgs, String> {
    let mut out = LaunchArgs::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let arg = arg.into_string().map_err(|_| USAGE.to_owned())?;
        match arg.as_str() {
            "--stdin" => out.stdin = true,
            "--open" => {
                let value = next_str(&mut args)?;
                out.open = StudioOpen::from_arg(&value)
                    .ok_or_else(|| format!("--open inválido. {USAGE}"))?;
            }
            "--tool" => out.tool = Some(next_str(&mut args)?),
            _ => return Err(USAGE.to_owned()),
        }
    }
    Ok(out)
}

fn next_str(args: &mut impl Iterator<Item = OsString>) -> Result<String, String> {
    args.next()
        .and_then(|a| a.into_string().ok())
        .ok_or_else(|| USAGE.to_owned())
}

/// O texto que chegou e um aviso, quando não deu para usar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Input {
    pub text: String,
    pub notice: Option<&'static str>,
}

/// Lê até [`MAX_INPUT`] bytes. Maior que isso ou fora de UTF-8: abre vazio, com aviso.
pub fn read_input(mut reader: impl Read) -> Input {
    let mut buf = Vec::new();
    let limit = u64::try_from(MAX_INPUT).unwrap_or(u64::MAX) + 1;
    if reader.by_ref().take(limit).read_to_end(&mut buf).is_err() {
        return Input {
            text: String::new(),
            notice: Some("Não deu para ler o texto selecionado."),
        };
    }
    if buf.len() > MAX_INPUT {
        return Input {
            text: String::new(),
            notice: Some("A seleção passou de 1 MiB: cole o texto na Entrada."),
        };
    }
    match String::from_utf8(buf) {
        Ok(text) => Input { text, notice: None },
        Err(_) => Input {
            text: String::new(),
            notice: Some("A seleção não é texto."),
        },
    }
}

/// `~/.config/toolbox` (onde ficam o `config.toml` e o `studio.toml`).
pub fn config_dir() -> io::Result<PathBuf> {
    let path = crate::storage::config_path()?;
    path.parent()
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("pasta de configuração indisponível"))
}

/// `~/.local/state/toolbox` (tamanho da janela e última ferramenta; nunca texto).
pub fn state_dir() -> io::Result<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .ok_or_else(|| io::Error::other("pasta de estado indisponível"))?;
    Ok(base.join("toolbox"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::studio::Category;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn launch_args_parse() {
        let a = parse_args(args(&[
            "--stdin",
            "--open",
            "category:text",
            "--tool",
            "text.clean",
        ]))
        .unwrap();
        assert!(a.stdin);
        assert_eq!(
            a.open,
            StudioOpen::Category {
                category: Category::Text
            }
        );
        assert_eq!(a.tool.as_deref(), Some("text.clean"));
        assert_eq!(parse_args(args(&[])).unwrap(), LaunchArgs::default());
        assert_eq!(parse_args(args(&["--xyz"])).unwrap_err(), USAGE);
        assert!(parse_args(args(&["--open"])).is_err());
        assert!(parse_args(args(&["--open", "nada:x"])).is_err());
    }

    #[test]
    fn stdin_too_large_opens_empty_with_notice() {
        let big = vec![b'a'; MAX_INPUT + 1];
        let input = read_input(big.as_slice());
        assert!(input.text.is_empty());
        assert!(input.notice.is_some());
        let exact = vec![b'a'; MAX_INPUT];
        assert_eq!(read_input(exact.as_slice()).text.len(), MAX_INPUT);
        let binary = read_input([0xffu8, 0xfe, 0x00].as_slice());
        assert_eq!(binary.notice, Some("A seleção não é texto."));
        assert_eq!(read_input("Maçã".as_bytes()).text, "Maçã");
    }
}
