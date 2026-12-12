//! Preferências do Plasma lidas pelo ToolBox, só leitura.
//!
//! O "Reduzir movimento" (`AnimationDurationFactor` do grupo `[KDE]`) e se o esquema de cores
//! é escuro (`BackgroundNormal` do grupo `[Colors:Window]`), ambos do `kdeglobals`. O arquivo
//! é lido linha a linha, por bytes, e nada dele é guardado nem registrado.
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Caminho do `kdeglobals` do usuário: `$XDG_CONFIG_HOME/kdeglobals` (se absoluto) ou
/// `~/.config/kdeglobals`.
pub fn kdeglobals_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("kdeglobals"))
}

/// Maior `kdeglobals` lido (bytes): o de verdade tem poucos KiB.
const MAX_KDEGLOBALS: u64 = 1024 * 1024;

/// Linhas do arquivo em `path`, por bytes: uma linha que não seja UTF-8 (um valor em Latin-1
/// noutro grupo) não pode interromper a leitura antes do grupo procurado. Só a linha é
/// convertida, com perdas. `None`: arquivo ausente, ilegível, que não seja um arquivo regular
/// (um FIFO no lugar não pode travar a janela) ou maior que [`MAX_KDEGLOBALS`].
fn lines_at(path: &Path) -> Option<impl Iterator<Item = String>> {
    // `O_NONBLOCK`: abrir um FIFO sem escritor volta na hora em vez de esperar; num arquivo
    // regular não muda nada. O tipo é conferido no arquivo já aberto, sem corrida.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_KDEGLOBALS {
        return None;
    }
    Some(
        BufReader::new(file.take(MAX_KDEGLOBALS))
            .split(b'\n')
            .map_while(Result::ok)
            .map(|line| String::from_utf8_lossy(&line).into_owned()),
    )
}

/// O esquema de cores do Plasma é escuro? Lê `BackgroundNormal` (`R,G,B` ou `R,G,B,A`, de 0 a
/// 255) do grupo `[Colors:Window]`: luminância abaixo de 0,5 é escuro. A luminância é a média
/// ponderada Rec. 709 dos valores como estão no arquivo (sem linearizar), para o cinza do meio
/// (128) cair na fronteira. Como no KConfig, vale a última ocorrência. `None`: sem o grupo, sem
/// a chave ou com um valor malformado; quem chama decide de outro jeito.
pub fn window_scheme_is_dark<I, S>(lines: I) -> Option<bool>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut in_window = false;
    let mut found = None;
    for line in lines {
        let line = line.as_ref().trim();
        if line.starts_with('[') {
            in_window = line
                .strip_prefix("[Colors:Window]")
                .is_some_and(only_markers);
            continue;
        }
        if !in_window {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.split('[').next().unwrap_or("").trim() == "BackgroundNormal" {
            found = Some(background_is_dark(value));
        }
    }
    found.flatten()
}

/// O que vem depois do nome do grupo são só marcadores do KConfig (`[$i]`), não uma seção
/// filha (`[Inactive]`).
fn only_markers(rest: &str) -> bool {
    let mut rest = rest;
    while !rest.is_empty() {
        let Some(inner) = rest.strip_prefix("[$") else {
            return false;
        };
        let Some(end) = inner.find(']') else {
            return false;
        };
        rest = &inner[end + 1..];
    }
    true
}

/// `R,G,B` ou `R,G,B,A` → escuro? `None` se malformado.
fn background_is_dark(value: &str) -> Option<bool> {
    let parts: Vec<u8> = value
        .split(',')
        .map(|v| v.trim().parse::<u8>().ok())
        .collect::<Option<_>>()?;
    let [r, g, b] = match parts.as_slice() {
        [r, g, b] | [r, g, b, _] => [*r, *g, *b],
        _ => return None,
    };
    let luminance = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0;
    Some(luminance < 0.5)
}

/// Esquema do `kdeglobals` em `path` (ver [`window_scheme_is_dark`]).
pub fn window_scheme_is_dark_at(path: &Path) -> Option<bool> {
    window_scheme_is_dark(lines_at(path)?)
}

/// Esquema do usuário (ver [`window_scheme_is_dark`]).
pub fn window_scheme_is_dark_now() -> Option<bool> {
    window_scheme_is_dark_at(&kdeglobals_path()?)
}

/// `AnimationDurationFactor` do `kdeglobals` em `path` (0 = sem animação). `None`: arquivo
/// ausente, ilegível, sem a chave ou com valor inválido; quem chama usa 1.
pub fn animation_factor_at(path: &Path) -> Option<f32> {
    toolbox_core::config::kde_animation_factor(lines_at(path)?)
}

/// O fator do usuário (ver [`animation_factor_at`]).
pub fn animation_factor() -> Option<f32> {
    animation_factor_at(&kdeglobals_path()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn le_o_fator_de_um_kdeglobals_de_exemplo() {
        let dir = tempfile::tempdir().expect("pasta temporária");
        let path = dir.path().join("kdeglobals");
        let mut f = std::fs::File::create(&path).expect("arquivo de exemplo");
        writeln!(
            f,
            "[General]\nColorScheme=BreezeDark\n\n[KDE]\nLookAndFeelPackage=org.kde.breezedark.desktop\nAnimationDurationFactor=0\nSingleClick=false"
        )
        .expect("escrita");
        drop(f);
        assert_eq!(animation_factor_at(&path), Some(0.0));
        std::fs::write(&path, "[KDE]\nAnimationDurationFactor=0.5\n").expect("escrita");
        assert_eq!(animation_factor_at(&path), Some(0.5));
        std::fs::write(&path, "[KDE]\nSingleClick=false\n").expect("escrita");
        assert_eq!(animation_factor_at(&path), None);
        assert_eq!(animation_factor_at(&dir.path().join("nao-existe")), None);
    }

    #[test]
    fn esquema_claro_escuro_ausente_e_malformado() {
        // Brisa clara e Brisa escura, como o Plasma grava.
        let claro = "[General]\nColorScheme=BreezeLight\n\n[Colors:View]\nBackgroundNormal=20,20,20\n\n[Colors:Window]\nBackgroundAlternate=227,229,231\nBackgroundNormal=239,240,241\nForegroundNormal=35,38,41\n";
        assert_eq!(window_scheme_is_dark(claro.lines()), Some(false));
        let escuro =
            "[Colors:Window]\nBackgroundNormal=32,35,38\n[KDE]\nAnimationDurationFactor=1\n";
        assert_eq!(window_scheme_is_dark(escuro.lines()), Some(true));
        // Com alfa e com marcadores na chave.
        assert_eq!(
            window_scheme_is_dark("[Colors:Window]\nBackgroundNormal[$i]=250,250,250,255".lines()),
            Some(false)
        );
        // Sem o grupo, sem a chave, ou só noutro grupo: não dá para saber.
        assert_eq!(window_scheme_is_dark("[General]\nName=x\n".lines()), None);
        assert_eq!(
            window_scheme_is_dark("[Colors:View]\nBackgroundNormal=0,0,0\n".lines()),
            None
        );
        assert_eq!(window_scheme_is_dark("".lines()), None);
        // Malformados.
        for valor in ["abc", "1,2", "300,0,0", "10,20,x", "", "1,2,3,4,5"] {
            let texto = format!("[Colors:Window]\nBackgroundNormal={valor}\n");
            assert_eq!(window_scheme_is_dark(texto.lines()), None, "{valor}");
        }
        // Vale a última ocorrência, como no KConfig.
        assert_eq!(
            window_scheme_is_dark(
                "[Colors:Window]\nBackgroundNormal=0,0,0\n[Colors:Window]\nBackgroundNormal=255,255,255\n"
                    .lines()
            ),
            Some(false)
        );
    }

    #[test]
    fn esquema_de_um_kdeglobals_de_exemplo() {
        let dir = tempfile::tempdir().expect("pasta temporária");
        let path = dir.path().join("kdeglobals");
        let mut bytes = b"[General]\nName=Jos\xe9\n".to_vec();
        bytes.extend_from_slice(b"[Colors:Window]\nBackgroundNormal=32,35,38\n");
        std::fs::write(&path, bytes).expect("escrita");
        assert_eq!(window_scheme_is_dark_at(&path), Some(true));
        assert_eq!(
            window_scheme_is_dark_at(&dir.path().join("nao-existe")),
            None
        );
    }

    #[test]
    fn so_o_grupo_exato_decide_o_esquema() {
        // Uma seção filha posterior não sobrescreve o grupo pedido (como no kreadconfig6).
        let texto = "[Colors:Window]\nBackgroundNormal=32,35,38\n[Colors:Window][Inactive]\nBackgroundNormal=255,255,255\n";
        assert_eq!(window_scheme_is_dark(texto.lines()), Some(true));
        let so_filha = "[Colors:Window][Inactive]\nBackgroundNormal=255,255,255\n";
        assert_eq!(window_scheme_is_dark(so_filha.lines()), None);
        // O marcador de imutável não é uma seção filha.
        let imutavel = "[Colors:Window][$i]\nBackgroundNormal=255,255,255\n";
        assert_eq!(window_scheme_is_dark(imutavel.lines()), Some(false));
    }

    #[test]
    fn fifo_e_arquivo_enorme_nao_bloqueiam_nem_sao_lidos() {
        let dir = tempfile::tempdir().expect("pasta temporária");
        let fifo = dir.path().join("kdeglobals");
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).expect("caminho");
        // SAFETY: `c` é um caminho C válido e terminado em zero durante a chamada.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let _ = tx.send((window_scheme_is_dark_at(&path), animation_factor_at(&path)));
        });
        let lido = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("a leitura de um FIFO sem escritor não pode bloquear");
        assert_eq!(lido, (None, None));
        // Um arquivo regular acima do teto também fica de fora.
        let grande = dir.path().join("grande");
        let mut texto = "[Colors:Window]\nBackgroundNormal=32,35,38\n".to_owned();
        texto.push_str(&"# x\n".repeat(MAX_KDEGLOBALS as usize / 4 + 1));
        std::fs::write(&grande, texto).expect("escrita");
        assert_eq!(window_scheme_is_dark_at(&grande), None);
    }

    #[test]
    fn linha_latin1_antes_do_kde_nao_esconde_o_fator() {
        let dir = tempfile::tempdir().expect("pasta temporária");
        let path = dir.path().join("kdeglobals");
        let mut bytes = b"[General]\nName=Jos\xe9\n".to_vec();
        bytes.extend_from_slice(b"[KDE]\nAnimationDurationFactor=0\n");
        bytes.extend_from_slice(b"[KDE]\nAnimationDurationFactor=0.25\n");
        std::fs::write(&path, bytes).expect("escrita");
        assert_eq!(animation_factor_at(&path), Some(0.25));
    }
}
