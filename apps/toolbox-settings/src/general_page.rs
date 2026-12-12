//! Página Geral: Texto com IA, backup e o comportamento do controle. Velocidade,
//! intensidade, loop, "Reduzir movimento" e fundo padrão ficam na página Temas
//! ("Todos os temas"), ao lado da prévia ao vivo.
use crate::{widgets, widgets_shell};
use eframe::egui;
use toolbox_core::Config;

pub fn general_ui(
    ui: &mut egui::Ui,
    config: &mut Config,
    anchor: &mut Option<String>,
    backup: impl FnOnce(&mut egui::Ui),
) {
    widgets_shell::page_header(
        ui,
        "Geral",
        "Texto com IA, cópia de segurança e o que vale fora dos temas e do menu.",
    );
    menu_and_backup(ui, config, anchor, backup);
}

fn menu_and_backup(
    ui: &mut egui::Ui,
    config: &mut Config,
    anchor: &mut Option<String>,
    backup: impl FnOnce(&mut egui::Ui),
) {
    let preview = widgets_shell::group(ui, "Texto com IA", |ui| {
        widgets_shell::switch_row(
            ui,
            &mut config.text_ai.preview,
            "Mostrar prévia antes de substituir",
            Some("Um cartão compara antes e depois; nada muda sem você confirmar."),
        );
    });
    widgets::scroll_anchor(anchor, "previa", &preview.response);
    let response = ui.scope(backup).response;
    widgets::scroll_anchor(anchor, "exportar", &response);
}

#[cfg(test)]
mod tests {
    use toolbox_core::Config;

    #[test]
    fn general_page_keeps_legacy_window_theme_and_has_no_motion() {
        // Config antiga com o visual escolhido: abre, salva e guarda o valor sem usá-lo.
        let old = "motion_speed = 0.5\n[settings]\nwindow_theme = 'pixel'\n";
        let mut config = Config::from_toml_str(old).unwrap();
        config.text_ai.preview = !config.text_ai.preview;
        let source = crate::storage::update_preferences(old, &config).unwrap();
        let saved = Config::from_toml_str(&source).unwrap();
        assert_eq!(saved.settings.window_theme, "pixel");
        assert_eq!(saved.motion_speed, 0.5);
        assert_eq!(saved.text_ai.preview, config.text_ai.preview);
        // A página não mostra mais nada de animação: isso é da página Temas.
        let ctx = crate::ui_test::context();
        let mut anchor = None;
        let out = crate::ui_test::frame(&ctx, 900.0, vec![], |ui| {
            super::general_ui(ui, &mut config, &mut anchor, |_| {});
        });
        let texts: Vec<String> = crate::ui_test::texts(&out)
            .map(|t| t.galley.text().to_owned())
            .collect();
        assert!(texts.iter().any(|t| t == "Geral"));
        assert!(texts.iter().any(|t| t == "Texto com IA"));
        for gone in [
            "Velocidade",
            "Intensidade",
            "Demonstração",
            "Loop com o menu aberto",
            "Respeitar reduzir movimento do KDE",
            "Fundo padrão",
        ] {
            assert!(!texts.iter().any(|t| t == gone), "{gone}");
        }
    }
}
