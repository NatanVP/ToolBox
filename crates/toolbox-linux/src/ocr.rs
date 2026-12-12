//! OCR: Tesseract já instalado primeiro; imagens só saem da máquina por opt-in explícito.
use crate::capture::{CaptureError, HelperOp, HelperRequest};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Tesseract,
    ChatGpt,
}
/// Aviso quando o config revoga o ChatGPT e a ação pede OCR remoto.
pub const REVOKED: &str = "OCR remoto bloqueado: consentimento do ChatGPT revogado no config";

/// `config_consent`: `consent` de `[dictation.providers.chatgpt]`. `Some(false)` explícito
/// bloqueia o remoto mesmo com `cloud_consent`; `None` (omitido) não interfere.
pub fn choose_backend(
    local_available: bool,
    cloud_consent: bool,
    config_consent: Option<bool>,
) -> Result<Backend, CaptureError> {
    if local_available {
        Ok(Backend::Tesseract)
    } else if cloud_consent && config_consent == Some(false) {
        Err(CaptureError::Ocr(REVOKED.into()))
    } else if cloud_consent {
        Ok(Backend::ChatGpt)
    } else {
        Err(CaptureError::Ocr(
            "Tesseract ausente; OCR remoto exige cloud_consent = true na ação configurada".into(),
        ))
    }
}
fn tesseract_in(path: &OsStr) -> Option<PathBuf> {
    crate::actions::find_in_path(path, "tesseract")
}

fn tesseract() -> Option<PathBuf> {
    std::env::var_os("PATH").as_deref().and_then(tesseract_in)
}

/// Disponibilidade do OCR local com idioma automático, para o diagnóstico.
#[derive(Debug)]
pub enum LocalStatus {
    Missing,
    MissingLanguages,
    Unavailable,
    Ready,
}

/// Consulta somente a lista de idiomas, com prazo e o mesmo critério do OCR.
pub fn local_status(path: Option<&OsStr>) -> LocalStatus {
    let Some(exe) = path.and_then(tesseract_in) else {
        return LocalStatus::Missing;
    };
    let output = crate::probe::command_output(
        Command::new(exe).arg("--list-langs"),
        crate::probe::COMMAND_TIMEOUT,
    );
    match output {
        Ok(output) if output.status.success() => {
            if installed_language(&String::from_utf8_lossy(&output.stdout)).is_some() {
                LocalStatus::Ready
            } else {
                LocalStatus::MissingLanguages
            }
        }
        _ => LocalStatus::Unavailable,
    }
}
pub fn recognize(
    png: &[u8],
    language: &str,
    cloud_consent: bool,
    config_consent: Option<bool>,
    model: Option<String>,
) -> Result<String, CaptureError> {
    crate::capture::validate_png(png)?;
    match choose_backend(tesseract().is_some(), cloud_consent, config_consent)? {
        Backend::Tesseract => {
            use base64::Engine;
            crate::capture::run_helper(HelperRequest {
                op: HelperOp::Ocr,
                png: base64::engine::general_purpose::STANDARD.encode(png),
                directory: None,
                language: language.into(),
            })
        }
        Backend::ChatGpt => {
            let provider = crate::rewrite::ChatGpt::new(
                "ocr".into(),
                model,
                Some(true),
                crate::rewrite::chatgpt::oauth::Endpoints::openai(),
                Box::new(crate::rewrite::chatgpt::store::SecretServiceStore::background()),
            );
            provider
                .ocr_png(png, Instant::now() + Duration::from_secs(60))
                .map_err(|_| {
                    CaptureError::Ocr(
                        "OCR ChatGPT indisponível: confira login, modelo e cota; nada foi copiado"
                            .into(),
                    )
                })
        }
    }
}
fn bounded_command(
    mut command: Command,
    input: Option<&[u8]>,
    limit: u64,
) -> Result<Vec<u8>, String> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // ETXTBSY: o executável pode ter acabado de ser gravado (ou outro `fork` ainda segura o fd de
    // escrita); `spawn_retrying` repete o spawn só nesse caso.
    let mut child =
        crate::handy::spawn_retrying(&mut command).map_err(|_| "Tesseract indisponível")?;
    let result = (|| {
        if let Some(bytes) = input {
            child
                .stdin
                .take()
                .ok_or("stdin indisponível")?
                .write_all(bytes)
                .map_err(|_| "Tesseract recusou a imagem")?;
        }
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .ok_or("saída indisponível")?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "falha ao ler OCR")?;
        if bytes.len() as u64 > limit {
            return Err("OCR excedeu o limite de saída".into());
        }
        if !child
            .wait()
            .map_err(|_| "Tesseract não respondeu")?
            .success()
        {
            return Err("Tesseract falhou; confira o idioma instalado ou a imagem".into());
        }
        Ok(bytes)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
/// Só no auxiliar limitado. Nenhum modelo é baixado nem programa instalado.
pub(crate) fn local(png: &[u8], language: &str) -> Result<String, String> {
    if !valid_language(language) {
        return Err("idioma OCR inválido".into());
    }
    let exe = tesseract().ok_or("Tesseract não está instalado")?;
    local_with_exe(png, language, &exe)
}

fn local_with_exe(png: &[u8], language: &str, exe: &std::path::Path) -> Result<String, String> {
    let language = if language == "auto" {
        let mut cmd = Command::new(exe);
        cmd.arg("--list-langs");
        let bytes = bounded_command(cmd, None, 8192)?;
        installed_language(&String::from_utf8_lossy(&bytes))
            .ok_or(NO_LANGUAGE)?
            .to_owned()
    } else {
        language.to_owned()
    };
    let mut cmd = Command::new(exe);
    cmd.args(["stdin", "stdout", "-l", &language, "--psm", "3"]);
    let bytes = bounded_command(cmd, Some(png), crate::clipboard::MAX_TEXT_BYTES as u64)?;
    let text = String::from_utf8(bytes).map_err(|_| "OCR não retornou UTF-8")?;
    if text.trim().is_empty() {
        return Err("nenhum texto reconhecido no recorte".into());
    }
    Ok(text.trim().into())
}
pub use toolbox_core::action::valid_ocr_language as valid_language;
/// OCR `auto` sem `por` nem `eng`: só `osd` (orientação) ou outros idiomas não servem.
const NO_LANGUAGE: &str = "Tesseract sem português nem inglês: instale o pacote tesseract-data-por (e tesseract-data-eng)";
/// Escolhe, entre os idiomas listados por `tesseract --list-langs`, `por+eng` ou o que houver
/// dos dois. A linha de cabeçalho ("List of available languages…"), `osd` e os outros
/// idiomas são ignorados.
fn installed_language(list: &str) -> Option<&'static str> {
    let has = |name| list.lines().any(|line| line.trim() == name);
    match (has("por"), has("eng")) {
        (true, true) => Some("por+eng"),
        (true, false) => Some("por"),
        (false, true) => Some("eng"),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Tesseract falso: lista `langs` e, no reconhecimento, devolve o argv recebido.
    fn fake_tesseract(dir: &std::path::Path, langs: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join(format!("tesseract {}", langs.replace('\n', "_")));
        std::fs::write(
            &exe,
            format!(
                r#"#!/bin/sh
if [ "$1" = --list-langs ]; then
printf 'List of available languages in "/usr/share/tessdata/" (9):\n{langs}'
else
cat >/dev/null
echo "$@"
fi
"#
            ),
        )
        .expect("stub");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).expect("permissão");
        exe
    }

    #[test]
    fn auto_language_passes_por_and_eng_to_tesseract() {
        let dir = tempfile::tempdir().expect("pasta");
        for (langs, expected) in [
            ("afr\neng\nosd\npor\n", "por+eng"),
            ("osd\npor\n", "por"),
            ("eng\nosd\n", "eng"),
        ] {
            let exe = fake_tesseract(dir.path(), langs);
            assert_eq!(
                local_with_exe(b"imagem sintetica", "auto", &exe).expect("OCR falso"),
                format!("stdin stdout -l {expected} --psm 3"),
                "{langs}"
            );
        }
        // Só `osd` e outros idiomas (como nesta máquina, com afr+osd): erro que diz o pacote.
        let exe = fake_tesseract(dir.path(), "afr\nosd\n");
        let err = local_with_exe(b"imagem sintetica", "auto", &exe).expect_err("sem por/eng");
        assert!(err.contains("tesseract-data-por"), "{err}");
        // Idioma explícito passa direto, sem consultar a lista.
        assert_eq!(
            local_with_exe(b"imagem sintetica", "deu", &exe).expect("OCR falso"),
            "stdin stdout -l deu --psm 3"
        );
    }

    #[test]
    fn local_ocr_uses_only_installed_languages_and_bounded_stdout() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("pasta");
        let exe = dir.path().join("tesseract falso");
        // Executável de teste próprio; nenhum Tesseract/modelo real é usado.
        std::fs::write(
            &exe,
            r#"#!/bin/sh
if [ "$1" = --list-langs ]; then
printf 'eng\npor\n'
else
cat >/dev/null
printf 'texto reconhecido\n'
fi
"#,
        )
        .expect("stub");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).expect("permissão");
        assert_eq!(
            local_with_exe(b"imagem sintetica", "auto", &exe).expect("OCR falso"),
            "texto reconhecido"
        );
    }

    #[test]
    fn cloud_is_never_implicit() {
        for config in [None, Some(true), Some(false)] {
            assert_eq!(choose_backend(true, false, config), Ok(Backend::Tesseract));
            assert_eq!(choose_backend(true, true, config), Ok(Backend::Tesseract));
            assert!(choose_backend(false, false, config).is_err());
        }
        // Consentimento do config omitido ou `true`: a ação decide.
        assert_eq!(choose_backend(false, true, None), Ok(Backend::ChatGpt));
        assert_eq!(
            choose_backend(false, true, Some(true)),
            Ok(Backend::ChatGpt)
        );
        // `consent = false` explícito revoga mesmo com `cloud_consent = true` na ação.
        assert_eq!(
            choose_backend(false, true, Some(false)),
            Err(CaptureError::Ocr(REVOKED.into()))
        );
    }
    #[test]
    fn installed_languages_are_selected_without_download() {
        assert_eq!(installed_language("List:\neng\npor\n"), Some("por+eng"));
        assert_eq!(installed_language("por\n"), Some("por"));
        assert_eq!(installed_language("eng\n"), Some("eng"));
        assert_eq!(installed_language("fra\n"), None);
        assert_eq!(installed_language("osd\n"), None);
        assert_eq!(
            installed_language("List of available languages in \"/x/\" (2):\nosd\neng\n"),
            Some("eng")
        );
        assert!(!valid_language("por;id"));
        assert!(!valid_language("../eng"));
    }
}
