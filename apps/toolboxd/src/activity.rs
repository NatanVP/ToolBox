//! Indicador de trabalho em andamento: a pílula do overlay (perto de onde o item do menu foi
//! escolhido) e o ícone da bandeja, enquanto a IA ou uma ferramenta lenta trabalha.
//!
//! Quem trabalha chama [`Activity::begin`] e segura a guarda até o fim; a pílula e o ícone somem
//! quando ela cai, em qualquer desfecho (sucesso, erro, recusa, cancelamento ou pânico), ou,
//! se a guarda nunca cai (um trabalho travado), depois de [`PILL_MAX`], o mesmo prazo nos dois. Os
//! rótulos são fixos ([`text_ai_label`], [`RECORDING`], [`DICTATION`], [`OCR`], [`FILES`]):
//! nunca conteúdo. A gravação do ditado ([`Activity::begin_recording`]) usa a mesma guarda e o
//! mesmo prazo, com a cor de gravação.
//!
//! O overlay e a bandeja nascem depois dos serviços; até lá (ou sem eles) `begin` só devolve
//! uma guarda vazia.
//!
//! Tema da pílula: a fila da thread de trabalho leva, antes de cada trabalho, o tema do gesto
//! que o criou ([`Activity::set_theme`], na ordem da fila). Quem continua o trabalho em outra
//! thread (lote de arquivos, captura, texto com IA, reescrita do ditado) guarda uma cópia
//! [`Activity::pinned`] ao começar, e as pílulas dele, até o aviso de conclusão, saem nesse
//! tema mesmo que outro trabalho comece no meio.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use toolbox_core::action::TextAiOp;
use toolbox_linux::overlay::{PILL_MAX, PillGuard, PillHandle, PillOutcome};
use toolbox_linux::tray::TrayNotifier;

/// Gravação do ditado (do início ao fim do gesto, ou do toggle do menu).
pub const RECORDING: &str = "Pode falar";
/// Gravação do modo "Editar por voz": a pessoa fala o pedido à IA.
pub const RECORDING_VOICE_EDIT: &str = "Fale o pedido";
pub const RECORDING_UNCONFIRMED: &str = "Gravando…";
pub const PREPARING_RECORDING: &str = "Preparando…";
/// Reescrita do ditado pela IA.
pub const DICTATION: &str = "Reescrevendo ditado…";
/// OCR de um recorte da tela.
pub const OCR: &str = "Lendo texto…";
/// Ferramentas de imagens e PDF.
pub const FILES: &str = "Processando arquivos…";

/// Rótulo da pílula para uma ação `text_ai`.
pub fn text_ai_label(op: TextAiOp) -> &'static str {
    match op {
        TextAiOp::Corrigir => "Corrigindo…",
        TextAiOp::Traduzir | TextAiOp::TraduzirEn | TextAiOp::TraduzirPt => "Traduzindo…",
        TextAiOp::Resumir => "Resumindo…",
        TextAiOp::Formal | TextAiOp::Informal | TextAiOp::MaisCurto | TextAiOp::Custom => {
            "Reescrevendo…"
        }
    }
}

/// Pílulas clicáveis guardadas nos testes: rótulo e resposta.
#[cfg(test)]
type TestOffer = (String, Box<dyn FnOnce(PillOutcome) + Send>);

/// Trabalho em andamento: id da guarda, rótulo e início.
type Job = (u64, &'static str, Instant);

/// Rótulo e prazo da bandeja em `now`: o trabalho mais novo, se ainda não passou de
/// [`PILL_MAX`] (o mais novo é também o de prazo mais distante; os anteriores já venceram).
fn tray_busy(jobs: &[Job], now: Instant) -> Option<(&'static str, Instant)> {
    jobs.last()
        .map(|&(_, label, since)| (label, since + PILL_MAX))
        .filter(|&(_, until)| now < until)
}

/// Tema de pílula (`None`: o geral).
pub type PillTheme = Option<Arc<str>>;

#[derive(Default)]
struct Inner {
    pill: Mutex<Option<PillHandle>>,
    /// Tema do trabalho que a thread de trabalho está começando agora ([`Activity::set_theme`]).
    theme: Mutex<PillTheme>,
    tray: Mutex<Option<TrayNotifier>>,
    /// Trabalhos em andamento (id, rótulo, início), do mais antigo ao mais novo; a bandeja
    /// mostra o mais novo enquanto ele não passa de [`PILL_MAX`].
    jobs: Mutex<Vec<Job>>,
    next_id: AtomicU64,
    /// Avisos de falha mandados à pílula (só nos testes, para conferir a frase).
    #[cfg(test)]
    notices: Mutex<Vec<String>>,
    /// Pílulas clicáveis pedidas (só nos testes).
    #[cfg(test)]
    offers: Mutex<Vec<TestOffer>>,
    /// Avisos informativos mandados à pílula (só nos testes).
    #[cfg(test)]
    infos: Mutex<Vec<String>>,
    /// Resultados do conta-gotas mandados à pílula (só nos testes).
    #[cfg(test)]
    colors: Mutex<Vec<(String, [u8; 3])>>,
    /// Tema de cada pílula começada ou aviso mandado, em ordem (só nos testes).
    #[cfg(test)]
    themes: Mutex<Vec<PillTheme>>,
}

/// Indicador compartilhado (um `Arc`) entre o ditado, o texto com IA, a captura e os arquivos.
/// `pinned`: o tema fixado por [`Activity::pinned`]; sem ele, vale o do trabalho atual.
#[derive(Clone, Default)]
pub struct Activity(Arc<Inner>, Option<PillTheme>);

impl std::fmt::Debug for Activity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Activity").finish_non_exhaustive()
    }
}

/// Só listas, handles e o rótulo: um pânico com o lock na mão não deixa nada inválido.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Activity {
    /// Tema das pílulas do trabalho que a thread de trabalho vai começar (o do gesto que o
    /// criou, levado pela fila junto com ele).
    pub fn set_theme(&self, theme: PillTheme) {
        *lock(&self.0.theme) = theme;
    }

    /// Esta atividade com o tema do trabalho atual fixado: para quem continua o trabalho em
    /// outra thread, depois que a fila já passou a outro.
    pub fn pinned(&self) -> Activity {
        Activity(Arc::clone(&self.0), Some(self.theme()))
    }

    /// Tema das pílulas mandadas agora por esta atividade.
    pub fn theme(&self) -> PillTheme {
        match &self.1 {
            Some(theme) => theme.clone(),
            None => lock(&self.0.theme).clone(),
        }
    }

    /// A pílula do overlay, no tema desta atividade.
    fn pill(&self) -> Option<PillHandle> {
        let theme = self.theme().map(|t| t.to_string());
        lock(&self.0.pill).as_ref().map(|p| p.with_theme(theme))
    }

    /// Liga a pílula do overlay (ele nasce depois dos serviços).
    pub fn set_pill(&self, pill: PillHandle) {
        *lock(&self.0.pill) = Some(pill);
    }

    /// Liga o ícone da bandeja.
    pub fn set_tray(&self, tray: TrayNotifier) {
        *lock(&self.0.tray) = Some(tray);
        self.0.publish();
    }

    /// Começa um trabalho com o rótulo fixo `label`. `near_choice`: a pílula vai para perto de
    /// onde o item do menu foi escolhido (o ditado usa `false`: centro de baixo da tela).
    pub fn begin(&self, label: &'static str, near_choice: bool) -> ActivityGuard {
        self.start(label, |p| p.begin(label, near_choice))
    }

    pub fn begin_preparing_recording(&self) -> ActivityGuard {
        self.start(PREPARING_RECORDING, |p| {
            p.begin_dictation_status(PREPARING_RECORDING)
        })
    }

    pub fn begin_unconfirmed_recording(&self) -> ActivityGuard {
        self.start(RECORDING_UNCONFIRMED, |pill| {
            pill.begin_dictation_status(RECORDING_UNCONFIRMED)
        })
    }

    /// Começa a gravação do ditado: pílula [`RECORDING`] com a cor de gravação, no centro de
    /// baixo da tela. Some quando a guarda cai (parada, cancelamento, falha) ou no prazo.
    pub fn begin_recording(&self) -> ActivityGuard {
        self.begin_recording_with(RECORDING)
    }

    /// Como [`Activity::begin_recording`], escolhendo o rótulo fixo (`"Pode falar"` ou
    /// `"Fale o pedido"` no modo Editar por voz).
    pub fn begin_recording_with(&self, label: &'static str) -> ActivityGuard {
        self.start(label, |p| p.begin_recording(label))
    }

    fn start(
        &self,
        label: &'static str,
        pill: impl FnOnce(&PillHandle) -> PillGuard,
    ) -> ActivityGuard {
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        lock(&self.0.themes).push(self.theme());
        let mut jobs = lock(&self.0.jobs);
        jobs.push((id, label, Instant::now()));
        let pill = self.pill().as_ref().map(pill);
        drop(jobs);
        self.0.publish();
        ActivityGuard {
            activity: Arc::clone(&self.0),
            id,
            _pill: pill,
        }
    }

    /// Aviso de falha na pílula por alguns segundos (no lugar do arco, com cor de aviso).
    /// `text` é uma frase fixa montada pelo chamador: nunca conteúdo do usuário. Quem quiser
    /// a bandeja também avisa pelo próprio `Notify` (a captura só usa a pílula).
    pub fn fail(&self, text: String) {
        #[cfg(test)]
        lock(&self.0.notices).push(text.clone());
        #[cfg(test)]
        lock(&self.0.themes).push(self.theme());
        if let Some(pill) = self.pill() {
            pill.notice(text, true);
        }
    }

    /// Resultado curto na pílula por alguns segundos (no lugar do arco, nas cores da pílula de
    /// trabalho, sem o tom de aviso): a contagem de "Contar", o desfecho de uma captura. `text`
    /// leva números, frases fixas ou o resultado pedido (o caminho da captura salva), nunca
    /// conteúdo lido do usuário; não vai para o log.
    pub fn inform(&self, text: String) {
        #[cfg(test)]
        lock(&self.0.infos).push(text.clone());
        #[cfg(test)]
        lock(&self.0.themes).push(self.theme());
        if let Some(pill) = self.pill() {
            pill.info(text, true);
        }
    }

    /// Pílula clicável ([`PillHandle::offer`]) no tema desta atividade. `None` sem overlay.
    pub fn offer(
        &self,
        label: String,
        ttl: std::time::Duration,
        on_click: impl FnOnce(PillOutcome) + Send + 'static,
    ) -> Option<PillGuard> {
        #[cfg(test)]
        {
            let _ = ttl;
            // Como no overlay: a oferta nova substitui a anterior.
            let mut offers = lock(&self.0.offers);
            offers.clear();
            offers.push((label, Box::new(on_click)));
            None
        }
        #[cfg(not(test))]
        self.pill().map(|pill| pill.offer(label, ttl, on_click))
    }

    /// A pílula clicável mais antiga ainda não consumida pelo teste.
    #[cfg(test)]
    pub fn take_offer(&self) -> Option<TestOffer> {
        let mut offers = lock(&self.0.offers);
        (!offers.is_empty()).then(|| offers.remove(0))
    }

    /// Resultado do conta-gotas na pílula: amostra circular da cor `rgb` e `text` (o código
    /// copiado, que é o resultado pedido pela pessoa). Nunca vai para o log.
    pub fn inform_color(&self, text: String, rgb: [u8; 3]) {
        #[cfg(test)]
        lock(&self.0.colors).push((text.clone(), rgb));
        #[cfg(test)]
        lock(&self.0.themes).push(self.theme());
        if let Some(pill) = self.pill() {
            pill.color(text, rgb, true);
        }
    }

    /// Resultados do conta-gotas mandados até agora.
    #[cfg(test)]
    pub fn colors(&self) -> Vec<(String, [u8; 3])> {
        lock(&self.0.colors).clone()
    }

    /// Avisos de falha mandados até agora.
    #[cfg(test)]
    pub fn notices(&self) -> Vec<String> {
        lock(&self.0.notices).clone()
    }

    /// Tema de cada pílula começada e de cada aviso, em ordem.
    #[cfg(test)]
    pub fn themes(&self) -> Vec<PillTheme> {
        lock(&self.0.themes).clone()
    }

    /// Avisos informativos mandados até agora.
    #[cfg(test)]
    pub fn infos(&self) -> Vec<String> {
        lock(&self.0.infos).clone()
    }

    /// Recarga de configuração: as guardas antigas podem cair depois sem reabrir a pílula.
    pub fn clear(&self) {
        let mut jobs = lock(&self.0.jobs);
        jobs.clear();
        if let Some(pill) = lock(&self.0.pill).as_ref() {
            pill.clear();
        }
        drop(jobs);
        self.0.publish();
    }

    /// Rótulo mostrado na bandeja agora.
    #[cfg(test)]
    pub(crate) fn current(&self) -> Option<&'static str> {
        self.0.current()
    }
}

impl Inner {
    #[cfg(test)]
    fn current(&self) -> Option<&'static str> {
        tray_busy(&lock(&self.jobs), Instant::now()).map(|(label, _)| label)
    }

    fn publish(&self) {
        // Mantém a leitura e o envio serializados: um Drop concorrente não pode
        // publicar um rótulo antigo depois do estado mais recente.
        let jobs = lock(&self.jobs);
        if let Some(tray) = lock(&self.tray).as_ref() {
            // O prazo vai junto: a bandeja volta ao normal sozinha se a guarda nunca cair.
            tray.set_busy(tray_busy(&jobs, Instant::now()));
        }
    }
}

/// Trabalho em andamento; o `Drop` tira a pílula e devolve o ícone da bandeja.
#[must_use = "a pílula some quando a guarda cai"]
pub struct ActivityGuard {
    activity: Arc<Inner>,
    id: u64,
    _pill: Option<PillGuard>,
}

impl std::fmt::Debug for ActivityGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivityGuard")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Drop for ActivityGuard {
    fn drop(&mut self) {
        lock(&self.activity.jobs).retain(|(id, _, _)| *id != self.id);
        self.activity.publish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn labels_are_fixed_and_never_content() {
        assert_eq!(text_ai_label(TextAiOp::Corrigir), "Corrigindo…");
        for op in [
            TextAiOp::Traduzir,
            TextAiOp::TraduzirEn,
            TextAiOp::TraduzirPt,
        ] {
            assert_eq!(text_ai_label(op), "Traduzindo…");
        }
        assert_eq!(text_ai_label(TextAiOp::Resumir), "Resumindo…");
        for op in [
            TextAiOp::Formal,
            TextAiOp::Informal,
            TextAiOp::MaisCurto,
            TextAiOp::Custom,
        ] {
            assert_eq!(text_ai_label(op), "Reescrevendo…");
        }
    }

    #[test]
    fn tray_shows_the_newest_job_and_clears_when_all_end() {
        let a = Activity::default();
        assert_eq!(a.current(), None);
        let first = a.begin(FILES, true);
        assert_eq!(a.current(), Some(FILES));
        let second = a.begin(OCR, true);
        assert_eq!(a.current(), Some(OCR));
        drop(second);
        assert_eq!(a.current(), Some(FILES));
        drop(first);
        assert_eq!(a.current(), None);
    }

    #[test]
    fn tray_busy_has_the_same_deadline_as_the_pill() {
        let t0 = Instant::now();
        assert_eq!(tray_busy(&[], t0), None);
        let jobs = [(1, FILES, t0), (2, OCR, t0 + Duration::from_secs(30))];
        assert_eq!(
            tray_busy(&jobs, t0),
            Some((OCR, t0 + Duration::from_secs(30) + PILL_MAX))
        );
        // O mais novo passou do prazo: a bandeja volta ao normal (os mais velhos também venceram).
        assert_eq!(
            tray_busy(&jobs, t0 + Duration::from_secs(30) + PILL_MAX),
            None
        );
        assert_eq!(tray_busy(&jobs[..1], t0 + PILL_MAX), None);
        assert_eq!(
            tray_busy(&jobs[..1], t0 + PILL_MAX - Duration::from_millis(1)),
            Some((FILES, t0 + PILL_MAX))
        );
    }

    #[test]
    fn reload_clears_old_jobs_without_affecting_new_guards() {
        let a = Activity::default();
        let old = a.begin(FILES, true);
        a.clear();
        assert_eq!(a.current(), None);
        let new = a.begin(OCR, true);
        drop(old);
        assert_eq!(a.current(), Some(OCR));
        drop(new);
        assert_eq!(a.current(), None);
    }

    #[test]
    fn recording_shows_its_label_and_hands_over_to_the_rewrite() {
        let a = Activity::default();
        let rec = a.begin_recording();
        assert_eq!(a.current(), Some(RECORDING));
        // Fim da gravação: some; a reescrita (se houver) abre a dela.
        drop(rec);
        assert_eq!(a.current(), None);
        let rewrite = a.begin(DICTATION, false);
        assert_eq!(a.current(), Some(DICTATION));
        drop(rewrite);
        assert_eq!(a.current(), None);
    }

    #[test]
    fn pinned_keeps_the_theme_of_its_job_when_another_starts() {
        let a = Activity::default();
        let named = |t: &str| Some(Arc::<str>::from(t));
        // O lote de arquivos nasce numa gaveta cyberpunk e fixa o tema.
        a.set_theme(named("cyberpunk"));
        let batch = a.pinned();
        let busy = batch.begin(FILES, true);
        // Antes de ele acabar, a fila passa a uma ação escolhida numa gaveta jellykit.
        a.set_theme(named("jellykit"));
        let text = a.pinned();
        let other = text.begin(OCR, true);
        // O aviso de conclusão do lote continua em cyberpunk; o da outra ação, em jellykit.
        batch.inform("2 arquivos criados".into());
        drop(busy);
        text.fail("Não deu para ler".into());
        drop(other);
        // O que veio do ctl ou da bandeja: o geral.
        a.set_theme(None);
        a.inform("geral".into());
        assert_eq!(
            a.themes(),
            [
                named("cyberpunk"),
                named("jellykit"),
                named("cyberpunk"),
                named("jellykit"),
                None
            ]
        );
        // Uma cópia fixada antes continua com o tema dela.
        assert_eq!(batch.theme(), named("cyberpunk"));
    }

    #[test]
    fn panic_with_the_guard_alive_still_clears() {
        let a = Activity::default();
        let b = a.clone();
        let _ = std::panic::catch_unwind(move || {
            let _guard = b.begin(DICTATION, false);
            panic!("pânico de teste");
        });
        assert_eq!(a.current(), None);
    }
}
