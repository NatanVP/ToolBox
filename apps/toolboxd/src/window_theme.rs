//! Tema das janelas do serviço (histórico, frases, prévia do Texto com IA, Pedir à IA, imagem
//! fixada e Perguntar sobre a tela) conforme quem as abre.
//!
//! O gesto que abre uma janela tem um tema: o do item (`theme` dele), o da gaveta em que ele
//! estava, o do botão ou o geral (ver `State::pill_theme`). Esse nome chega à thread de
//! trabalho como [`Job::PillTheme`](crate::worker::Job::PillTheme), na fila, antes do trabalho
//! que abre a janela; aqui ele vira o tema completo. Pela bandeja ou pelo `ctl` o nome é
//! `None`: o tema geral. Cada abertura fica com o tema de quem a abriu; a seguinte, de outro
//! gesto, com o dela.

use std::sync::Arc;

use toolbox_core::theme::Theme;

use crate::activity::PillTheme;

/// O tema geral, os outros temas citados nos menus, a preferência do histórico e o nome do
/// tema de quem abre agora.
///
/// Preferência do histórico (`clipboard.theme`, o "Tema da janela do histórico" das
/// Configurações): vale no histórico e nas frases (a mesma janela) quando quem abre não tem
/// tema próprio, isto é, pela bandeja, pelo `ctl`, pelo atalho do controle ou pela raiz do
/// menu (o nome do tema geral); vence o tema geral. Uma gaveta, um botão ou um item com tema
/// próprio vencem a preferência. Limite: um tema próprio igual ao geral não se distingue da
/// raiz, e a preferência vale ali também.
#[derive(Debug, Clone)]
pub struct WindowThemes {
    general: Theme,
    others: Arc<[Theme]>,
    history: Option<Theme>,
    opener: PillTheme,
}

impl Default for WindowThemes {
    fn default() -> Self {
        Self {
            general: Theme::toolbox(),
            others: Arc::from([]),
            history: None,
            opener: None,
        }
    }
}

impl WindowThemes {
    /// Temas em vigor (início e recarga). O nome de quem abre continua o mesmo.
    pub fn set_catalog(&mut self, general: Theme, others: Arc<[Theme]>, history: Option<Theme>) {
        self.general = general;
        self.others = others;
        self.history = history;
    }

    /// Tema do gesto que vem abrir as próximas janelas (`None`: o geral). Devolve se o nome
    /// mudou: mesmo com o tema resolvido igual, a origem guardada pelas próximas janelas muda
    /// o que a recarga faz com elas.
    pub fn set_opener(&mut self, opener: PillTheme) -> bool {
        let changed = self.opener != opener;
        self.opener = opener;
        changed
    }

    /// Nome do tema de quem abre agora.
    pub fn opener(&self) -> &PillTheme {
        &self.opener
    }

    /// O tema de nome `origin`, se é um tema em vigor; senão (nome nenhum ou um que sumiu na
    /// recarga), o geral.
    pub fn resolve(&self, origin: Option<&str>) -> &Theme {
        toolbox_core::theme::resolve_named(&self.general, &self.others, origin)
    }

    /// Como [`Self::resolve`], para o histórico e as frases: sem tema próprio, a preferência
    /// do histórico vence o geral.
    pub fn resolve_history(&self, origin: Option<&str>) -> &Theme {
        let own = self.resolve(origin);
        match &self.history {
            Some(history) if own.name == self.general.name => history,
            _ => own,
        }
    }

    /// O tema das janelas abertas agora (prévia do Texto com IA, Pedir à IA, imagem fixada e
    /// Perguntar sobre a tela).
    pub fn current(&self) -> &Theme {
        self.resolve(self.opener.as_deref())
    }

    /// O tema do histórico e das frases abertos agora.
    pub fn current_history(&self) -> &Theme {
        self.resolve_history(self.opener.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(name: &str) -> Theme {
        let mut t = Theme::toolbox();
        t.name = name.to_owned();
        t
    }

    #[test]
    fn opener_picks_its_theme_and_falls_back_to_the_general() {
        let mut themes = WindowThemes::default();
        themes.set_catalog(
            theme("geral"),
            Arc::from([theme("pixel"), theme("memphis")]),
            None,
        );
        assert_eq!(themes.current().name, "geral");
        assert!(themes.set_opener(Some("pixel".into())));
        assert_eq!(themes.current().name, "pixel");
        // Mesmo tema: nada muda.
        assert!(!themes.set_opener(Some("pixel".into())));
        // O geral pelo nome, e pela bandeja ou `ctl` (sem nome).
        assert!(themes.set_opener(Some("geral".into())));
        assert_eq!(themes.current().name, "geral");
        themes.set_opener(Some("memphis".into()));
        assert!(themes.set_opener(None));
        assert_eq!(themes.current().name, "geral");
        // Um nome fora dos temas em vigor cai no geral (mas é outro nome).
        assert!(themes.set_opener(Some("sumiu".into())));
        assert_eq!(themes.current().name, "geral");
    }

    /// `clipboard.theme` (o "Tema da janela do histórico" das Configurações) vence o tema
    /// geral no histórico e nas frases; a gaveta, o botão ou o item com tema próprio vencem a
    /// preferência. As outras janelas não a usam.
    #[test]
    fn history_preference_beats_the_general_but_not_the_drawer() {
        let mut themes = WindowThemes::default();
        themes.set_catalog(
            theme("geral"),
            Arc::from([theme("pixel")]),
            Some(theme("bege")),
        );
        // Bandeja, ctl ou a raiz do menu (o nome do geral): a preferência.
        for opener in [None, Some("geral"), Some("sumiu")] {
            themes.set_opener(opener.map(Arc::from));
            assert_eq!(themes.current_history().name, "bege", "{opener:?}");
            assert_eq!(themes.current().name, "geral", "{opener:?}");
        }
        // Gaveta com tema próprio: a gaveta.
        themes.set_opener(Some("pixel".into()));
        assert_eq!(themes.current_history().name, "pixel");
        // Sem preferência: o geral.
        themes.set_catalog(theme("geral"), Arc::from([theme("pixel")]), None);
        themes.set_opener(None);
        assert_eq!(themes.current_history().name, "geral");
    }

    /// Cada janela aberta guarda o nome de quem a abriu; a recarga resolve esse nome nos
    /// temas novos, sem olhar quem abre agora.
    #[test]
    fn reload_resolves_each_window_by_its_own_opener() {
        let mut themes = WindowThemes::default();
        themes.set_catalog(
            theme("novo"),
            Arc::from([theme("pixel")]),
            Some(theme("bege")),
        );
        themes.set_opener(Some("pixel".into()));
        assert_eq!(themes.resolve(None).name, "novo");
        assert_eq!(themes.resolve(Some("pixel")).name, "pixel");
        assert_eq!(themes.resolve_history(None).name, "bege");
        assert_eq!(themes.resolve_history(Some("pixel")).name, "pixel");
        assert_eq!(themes.resolve_history(Some("novo")).name, "bege");
    }

    #[test]
    fn reload_keeps_the_opener_and_resolves_it_again() {
        let mut themes = WindowThemes::default();
        themes.set_catalog(theme("geral"), Arc::from([theme("pixel")]), None);
        themes.set_opener(Some("pixel".into()));
        // A recarga tirou o "pixel" dos menus: volta ao geral novo.
        themes.set_catalog(theme("novo"), Arc::from([]), None);
        assert_eq!(themes.current().name, "novo");
        // Voltou: o mesmo gesto volta a ter o dele.
        themes.set_catalog(theme("novo"), Arc::from([theme("pixel")]), None);
        assert_eq!(themes.current().name, "pixel");
    }
}
