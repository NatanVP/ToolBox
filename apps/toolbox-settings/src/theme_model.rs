//! Modelo da página Temas, sem interface: o rascunho é o tema de origem mais as mudanças do
//! usuário, guardadas como a camada TOML de um tema do usuário (`base = "<origem>"`). Toda
//! mudança é resolvida pelo mesmo catálogo do daemon, então a prévia mostra exatamente o que
//! o menu vai desenhar e a validação é a do núcleo.
//!
//! Guardar as mudanças como camada (e não como o tema resolvido) faz a cor principal valer
//! para tudo o que cita `@accent` no tema de origem, como no protótipo aprovado.
//!
//! O movimento só é gravado como letras em `[motion]` (pack, open, close, focus, select, loop,
//! pill), intensidade, velocidade e loop_on. As versões (`[[motion.variant]]`) são sempre
//! as do tema de origem (regra da Task 1 da Fase 5).

use toolbox_core::theme::{
    BackdropMode, ItemShape, MotionIntensity, MotionLetters, MotionVariant, PillMotion,
    ThemeMotion, VariantLetter,
};
use toolbox_core::{Rgba, Theme, ThemeCatalog};

/// Nome do rascunho no catálogo de trabalho; nunca é gravado.
const DRAFT_NAME: &str = "rascunho-das-configuracoes";

/// Um dos seis momentos, na ordem do protótipo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Open,
    Focus,
    Select,
    Close,
    /// Com o menu aberto.
    Loop,
    Pill,
}

impl Moment {
    pub const ALL: [Moment; 6] = [
        Moment::Open,
        Moment::Focus,
        Moment::Select,
        Moment::Close,
        Moment::Loop,
        Moment::Pill,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Moment::Open => "Abrir",
            Moment::Focus => "Foco",
            Moment::Select => "Seleção",
            Moment::Close => "Fechar",
            Moment::Loop => "Com o menu aberto",
            Moment::Pill => "Pílula do ditado",
        }
    }

    /// Chave em `[motion]`.
    pub fn key(self) -> &'static str {
        match self {
            Moment::Open => "open",
            Moment::Focus => "focus",
            Moment::Select => "select",
            Moment::Close => "close",
            Moment::Loop => "loop",
            Moment::Pill => "pill",
        }
    }

    pub fn get(self, letters: &MotionLetters) -> VariantLetter {
        match self {
            Moment::Open => letters.open,
            Moment::Focus => letters.focus,
            Moment::Select => letters.select,
            Moment::Close => letters.close,
            Moment::Loop => letters.ambient,
            Moment::Pill => letters.pill,
        }
    }

    pub fn set(self, letters: &mut MotionLetters, letter: VariantLetter) {
        match self {
            Moment::Open => letters.open = letter,
            Moment::Focus => letters.focus = letter,
            Moment::Select => letters.select = letter,
            Moment::Close => letters.close = letter,
            Moment::Loop => letters.ambient = letter,
            Moment::Pill => letters.pill = letter,
        }
    }

    /// Sobrescrita explícita do momento no `[motion]` já resolvido.
    fn explicit(self, motion: &ThemeMotion) -> Option<VariantLetter> {
        match self {
            Moment::Open => motion.open,
            Moment::Focus => motion.focus,
            Moment::Select => motion.select,
            Moment::Close => motion.close,
            Moment::Loop => motion.ambient,
            Moment::Pill => motion.pill,
        }
    }

    /// Nome do movimento que a versão usa neste momento ("Elástico").
    pub fn movement(self, variant: &MotionVariant) -> &'static str {
        match self {
            Moment::Open => variant.open.label(),
            Moment::Focus => variant.focus.label(),
            Moment::Select => variant.select.label(),
            Moment::Close => variant.close.label(),
            Moment::Loop => variant.ambient.label(),
            Moment::Pill => pill_label(variant.pill),
        }
    }
}

fn pill_label(motion: PillMotion) -> &'static str {
    match motion {
        PillMotion::Rise => "Sobe",
        PillMotion::Pop => "Salta",
        PillMotion::Fade => "Esmaece",
        PillMotion::Drop => "Cai do alto",
        PillMotion::Glitch => "Falha",
        PillMotion::Type => "Digitação",
        PillMotion::Slide => "Desliza",
        PillMotion::Squash => "Espreme",
    }
}

/// Formas oferecidas no modo Simples, com o nome na janela.
pub const SHAPES: [(ItemShape, &str); 10] = [
    (ItemShape::Circle, "Círculo"),
    (ItemShape::Rounded, "Arredondado"),
    (ItemShape::Square, "Quadrado"),
    (ItemShape::Diamond, "Losango"),
    (ItemShape::Blob, "Bolha"),
    (ItemShape::CutCorners, "Cantos cortados"),
    (ItemShape::Pixel, "Pixel"),
    (ItemShape::Arch, "Arco"),
    (ItemShape::ArchRight, "Arco deitado"),
    (ItemShape::Brick, "Bloco de montar"),
];

/// Intensidades, na ordem do protótipo.
pub const INTENSITIES: [(MotionIntensity, &str); 4] = [
    (MotionIntensity::Sem, "Sem"),
    (MotionIntensity::Sutil, "Sutil"),
    (MotionIntensity::Medio, "Médio"),
    (MotionIntensity::Exagerado, "Exagerado"),
];

/// Cores da paleta que o modo Simples troca.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteKey {
    Accent,
    Background,
}

impl PaletteKey {
    fn key(self) -> &'static str {
        match self {
            PaletteKey::Accent => "accent",
            PaletteKey::Background => "background",
        }
    }
}

/// A camada `[motion]` mínima que, sobre o `[motion]` de origem (`base`), dá `letters` com o
/// pacote `pack` e a intensidade `intensity`. Uma letra igual à que já viria da origem não é
/// escrita, para o tema continuar seguindo a origem. A camada não consegue apagar uma
/// intensidade que a origem declara: pedir `None` nesse caso mantém a da origem.
pub fn motion_layer(
    base: &ThemeMotion,
    pack: VariantLetter,
    letters: MotionLetters,
    intensity: Option<MotionIntensity>,
) -> toml::Table {
    let mut layer = toml::Table::new();
    if base.pack.unwrap_or(VariantLetter::A) != pack {
        layer.insert("pack".into(), pack.as_str().into());
    }
    for moment in Moment::ALL {
        let inherited = moment.explicit(base).unwrap_or(pack);
        let wanted = moment.get(&letters);
        if inherited != wanted {
            layer.insert(moment.key().into(), wanted.as_str().into());
        }
    }
    if let Some(intensity) = intensity.filter(|i| base.intensity != Some(*i))
        && let Ok(value) = toml::Value::try_from(intensity)
    {
        layer.insert("intensity".into(), value);
    }
    layer
}

/// Ajustes que o tema pode declarar para vencer os valores de "Todos os temas", com o nome
/// curto mostrado na página.
pub const GLOBAL_KEYS: [(&str, &str, &str); 4] = [
    ("motion", "speed", "velocidade"),
    ("motion", "intensity", "intensidade"),
    ("motion", "loop_on", "loop"),
    ("backdrop", "mode", "fundo"),
];

/// Rascunho do tema em edição.
#[derive(Debug, Clone)]
pub struct ThemeDraft {
    base: String,
    base_theme: Theme,
    /// Mudanças, como a camada de um tema do usuário (sem `base` e sem `title`).
    layer: toml::Table,
    /// Chaves de [`GLOBAL_KEYS`] que a origem declara e o tema passa a herdar dos globais: a
    /// camada não consegue apagar um valor da origem, então elas saem do arquivo ao salvar
    /// e do tema resolvido aqui.
    inherit: Vec<(&'static str, &'static str)>,
    theme: Theme,
}

impl ThemeDraft {
    /// Rascunho sem mudanças sobre `base`.
    pub fn new(catalog: &ThemeCatalog, base: &str) -> Result<Self, String> {
        let base_theme = catalog
            .resolve(base)
            .map_err(|_| "Tema indisponível".to_owned())?;
        Ok(Self {
            base: base.to_owned(),
            theme: base_theme.clone(),
            base_theme,
            layer: toml::Table::new(),
            inherit: Vec::new(),
        })
    }

    /// Rascunho sobre um tema já resolvido, sem catálogo (último recurso da janela).
    pub fn from_theme(theme: Theme) -> Self {
        Self {
            base: toolbox_core::theme::DEFAULT_THEME.to_owned(),
            theme: theme.clone(),
            base_theme: theme,
            layer: toml::Table::new(),
            inherit: Vec::new(),
        }
    }

    /// Nome do tema de origem.
    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn base_theme(&self) -> &Theme {
        &self.base_theme
    }

    /// O tema com as mudanças, já resolvido e validado.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Há ajustes por desfazer.
    pub fn is_dirty(&self) -> bool {
        !self.layer.is_empty() || !self.inherit.is_empty()
    }

    /// Quantas chaves o tema passa a herdar dos globais (contam como mudanças).
    pub fn inherited_count(&self) -> usize {
        self.inherit.len()
    }

    /// Desfaz todos os ajustes.
    pub fn reset(&mut self) {
        self.layer.clear();
        self.inherit.clear();
        self.theme = self.base_theme.clone();
    }

    /// Os ajustes de [`GLOBAL_KEYS`] que o tema resolvido declara (salvos, herdados da origem
    /// ou do rascunho) e que por isso vencem os valores de "Todos os temas".
    pub fn own_globals(&self) -> Vec<&'static str> {
        GLOBAL_KEYS
            .iter()
            .filter(|(table, field, _)| declares(&self.theme, table, field))
            .map(|(_, _, label)| *label)
            .collect()
    }

    /// Faz o tema voltar a herdar velocidade, intensidade, loop e modo do fundo dos valores
    /// de "Todos os temas": tira as chaves do rascunho e marca as que vêm da origem para
    /// saírem do arquivo ao salvar.
    pub fn follow_globals(&mut self, catalog: &ThemeCatalog) -> Result<(), String> {
        let from_base: Vec<_> = GLOBAL_KEYS
            .iter()
            .filter(|(table, field, _)| declares(&self.base_theme, table, field))
            .map(|(table, field, _)| (*table, *field))
            .collect();
        self.edit(catalog, |layer| {
            for (table, field, _) in GLOBAL_KEYS {
                with_table(layer, table, |t| {
                    t.remove(field);
                });
            }
        })?;
        for key in from_base {
            if !self.inherit.contains(&key) {
                self.inherit.push(key);
            }
        }
        self.refresh(catalog)
    }

    /// Tira de `table` (um arquivo de tema) as chaves que o tema passa a herdar.
    fn drop_inherited(&self, table: &mut toml::Table) {
        for (name, field) in &self.inherit {
            if let Some(t) = table.get_mut(*name).and_then(toml::Value::as_table_mut) {
                t.remove(*field);
            }
        }
    }

    /// O arquivo do "Testar na tela": o rascunho com as chaves herdadas dos globais escritas
    /// com os valores em edição de `config`, já que a camada não consegue apagá-las da origem.
    pub fn test_source(
        &self,
        title: &str,
        config: &toolbox_core::Config,
    ) -> Result<String, String> {
        let mut table: toml::Table =
            toml::from_str(&self.source(Some(title))?).map_err(|_| "Tema inválido".to_owned())?;
        for (name, field) in &self.inherit {
            let value = match *field {
                "speed" => {
                    toml::Value::Float((f64::from(config.motion_speed) * 100.0).round() / 100.0)
                }
                "intensity" => toml::Value::try_from(config.motion_intensity)
                    .map_err(|_| "Tema inválido".to_owned())?,
                "loop_on" => toml::Value::Boolean(config.motion_loop),
                _ => toml::Value::try_from(config.menu_backdrop)
                    .map_err(|_| "Tema inválido".to_owned())?,
            };
            with_table(&mut table, name, |t| {
                t.insert((*field).into(), value);
            });
        }
        toml::to_string_pretty(&table).map_err(|_| "Tema inválido".to_owned())
    }

    /// Quantas das chaves `(tabela, campo)` têm ajuste.
    pub fn override_count(&self, keys: &[(&str, &str)]) -> usize {
        keys.iter()
            .filter(|(table, field)| {
                self.layer
                    .get(*table)
                    .and_then(toml::Value::as_table)
                    .is_some_and(|table| table.contains_key(*field))
            })
            .count()
    }

    /// Desfaz só os ajustes das chaves `(tabela, campo)`.
    pub fn clear_overrides(
        &mut self,
        catalog: &ThemeCatalog,
        keys: &[(&str, &str)],
    ) -> Result<(), String> {
        self.edit(catalog, |layer| {
            for (table, field) in keys {
                with_table(layer, table, |table| {
                    table.remove(*field);
                });
            }
        })
    }

    /// Pacote escolhido (A quando nenhum é declarado).
    pub fn pack(&self) -> VariantLetter {
        self.theme.motion.pack.unwrap_or(VariantLetter::A)
    }

    /// Letra efetiva de cada momento.
    pub fn letters(&self) -> MotionLetters {
        self.theme.motion.letters()
    }

    /// Intensidade própria do tema (`None`: a geral do `config.toml`).
    pub fn intensity(&self) -> Option<MotionIntensity> {
        self.theme.motion.intensity
    }

    /// As versões do tema de origem, na ordem A–D.
    pub fn variants(&self) -> &[MotionVariant] {
        &self.theme.motion.variants
    }

    pub fn set_color(
        &mut self,
        catalog: &ThemeCatalog,
        key: PaletteKey,
        color: Rgba,
    ) -> Result<(), String> {
        self.edit(catalog, |layer| {
            with_table(layer, "palette", |t| {
                t.insert(key.key().into(), color.to_string().into());
            });
        })
    }

    pub fn set_shape(&mut self, catalog: &ThemeCatalog, shape: ItemShape) -> Result<(), String> {
        let value = toml::Value::try_from(shape).map_err(|_| "Forma inválida".to_owned())?;
        self.edit(catalog, |layer| {
            with_table(layer, "item", |t| {
                t.insert("shape".into(), value);
            });
        })
    }

    pub fn set_font(&mut self, catalog: &ThemeCatalog, family: &str) -> Result<(), String> {
        self.edit(catalog, |layer| {
            with_table(layer, "font", |t| {
                t.insert("family".into(), family.into());
            });
        })
    }

    /// Escolhe a mesma versão para os seis momentos.
    pub fn set_pack(&mut self, catalog: &ThemeCatalog, pack: VariantLetter) -> Result<(), String> {
        self.set_motion(catalog, pack, MotionLetters::all(pack), self.intensity())
    }

    /// Troca um momento só, entre as versões do próprio tema.
    pub fn set_moment(
        &mut self,
        catalog: &ThemeCatalog,
        moment: Moment,
        letter: VariantLetter,
    ) -> Result<(), String> {
        let mut letters = self.letters();
        moment.set(&mut letters, letter);
        self.set_motion(catalog, self.pack(), letters, self.intensity())
    }

    pub fn set_intensity(
        &mut self,
        catalog: &ThemeCatalog,
        intensity: Option<MotionIntensity>,
    ) -> Result<(), String> {
        self.set_motion(catalog, self.pack(), self.letters(), intensity)
    }

    /// Define o modo e a versão do fundo. Sem modo, limpa as escolhas desta camada.
    /// Sem letra, remove apenas a escolha da versão do modo indicado.
    #[allow(dead_code)] // A página Temas da Task 10 consumirá este setter.
    pub fn set_backdrop(
        &mut self,
        catalog: &ThemeCatalog,
        mode: Option<BackdropMode>,
        letter: Option<VariantLetter>,
    ) -> Result<(), String> {
        self.edit(catalog, |layer| {
            with_table(layer, "backdrop", |table| {
                if let Some(mode) = mode {
                    let key = match mode {
                        BackdropMode::Disco => "disco",
                        BackdropMode::Anel => "anel",
                        BackdropMode::Pilulas => "pilulas",
                    };
                    table.insert("mode".into(), key.into());
                    if let Some(letter) = letter {
                        table.insert(key.into(), letter.as_str().into());
                    } else {
                        table.remove(key);
                    }
                } else {
                    for key in ["mode", "disco", "anel", "pilulas"] {
                        table.remove(key);
                    }
                }
            });
        })
    }

    /// Sobrescreve a velocidade; None volta a herdar da origem.
    #[allow(dead_code)] // A página Temas da Task 10 consumirá este setter.
    pub fn set_speed(&mut self, catalog: &ThemeCatalog, speed: Option<f32>) -> Result<(), String> {
        if speed.is_some_and(|value| !toolbox_core::theme::is_valid_motion_speed(value)) {
            return Err("Velocidade fora de 0,25 a 1,5".into());
        }
        self.edit(catalog, |layer| {
            with_table(layer, "motion", |table| {
                if let Some(speed) = speed {
                    // Em centésimos: `f64::from(0.6f32)` gravaria 0.6000000238418579.
                    let tidy = (f64::from(speed) * 100.0).round() / 100.0;
                    table.insert("speed".into(), toml::Value::Float(tidy));
                } else {
                    table.remove("speed");
                }
            });
        })
    }

    /// Sobrescreve o loop sem mudar a letra de sua animação.
    #[allow(dead_code)] // A página Temas da Task 10 consumirá este setter.
    pub fn set_loop_on(
        &mut self,
        catalog: &ThemeCatalog,
        enabled: Option<bool>,
    ) -> Result<(), String> {
        self.edit(catalog, |layer| {
            with_table(layer, "motion", |table| {
                if let Some(enabled) = enabled {
                    table.insert("loop_on".into(), enabled.into());
                } else {
                    table.remove("loop_on");
                }
            });
        })
    }

    fn set_motion(
        &mut self,
        catalog: &ThemeCatalog,
        pack: VariantLetter,
        letters: MotionLetters,
        intensity: Option<MotionIntensity>,
    ) -> Result<(), String> {
        let motion = motion_layer(&self.base_theme.motion, pack, letters, intensity);
        self.edit(catalog, |layer| {
            with_table(layer, "motion", |table| {
                for key in [
                    "pack",
                    "open",
                    "close",
                    "focus",
                    "select",
                    "loop",
                    "pill",
                    "intensity",
                ] {
                    table.remove(key);
                }
                table.extend(motion);
            });
        })
    }

    /// Os campos do modo Avançado: o tema serializado sem `[animation]` (o movimento legado
    /// não é editável: num tema do usuário ele tiraria as versões A–D da origem).
    pub fn fields(&self) -> toml::Value {
        let mut fields =
            toml::Value::try_from(&self.theme).unwrap_or(toml::Value::Table(toml::Table::new()));
        drop_legacy_animation(&mut fields);
        fields
    }

    /// Modo Avançado: `fields` é o tema serializado (como [`ThemeDraft::fields`]), editado
    /// pelo formulário genérico. Vira camada guardando só o que difere da origem; as versões
    /// de movimento e o `[animation]` legado nunca entram (o legado vale sempre o da origem).
    pub fn set_fields(
        &mut self,
        catalog: &ThemeCatalog,
        fields: &toml::Value,
    ) -> Result<(), String> {
        let mut base =
            toml::Value::try_from(&self.base_theme).map_err(|_| "Tema inválido".to_owned())?;
        let mut fields = fields.clone();
        if let (Some(table), Some(animation)) = (fields.as_table_mut(), base.get("animation")) {
            table.insert("animation".into(), animation.clone());
        }
        let theme: Theme = fields
            .try_into()
            .map_err(|_| "Tokens inválidos".to_owned())?;
        theme.validate().map_err(|e| e.join(" "))?;
        let mut edited = toml::Value::try_from(&theme).map_err(|_| "Tema inválido".to_owned())?;
        drop_variants(&mut edited);
        drop_variants(&mut base);
        drop_legacy_animation(&mut edited);
        drop_legacy_animation(&mut base);
        retain_changes(&mut edited, &base);
        let mut layer = match edited {
            toml::Value::Table(table) => table,
            _ => return Err("Tema inválido".into()),
        };
        // O título é o do arquivo salvo, não um ajuste.
        layer.remove("title");
        let previous = std::mem::replace(&mut self.layer, layer);
        if let Err(e) = self.refresh(catalog) {
            self.layer = previous;
            return Err(e);
        }
        Ok(())
    }

    /// Aplica `change` na camada; se o resultado não resolve, nada muda.
    fn edit(
        &mut self,
        catalog: &ThemeCatalog,
        change: impl FnOnce(&mut toml::Table),
    ) -> Result<(), String> {
        let previous = (self.layer.clone(), self.inherit.clone());
        change(&mut self.layer);
        // Uma chave que o rascunho volta a declarar deixa de ser herdada.
        let layer = &self.layer;
        self.inherit.retain(|(table, field)| {
            !layer
                .get(*table)
                .and_then(toml::Value::as_table)
                .is_some_and(|t| t.contains_key(*field))
        });
        if let Err(e) = self.refresh(catalog) {
            (self.layer, self.inherit) = previous;
            return Err(e);
        }
        Ok(())
    }

    fn refresh(&mut self, catalog: &ThemeCatalog) -> Result<(), String> {
        let source = self.source(None)?;
        let mut check = catalog.clone();
        check
            .add_user(DRAFT_NAME, &source)
            .map_err(|e| e.to_string())?;
        let mut theme = check.resolve(DRAFT_NAME).map_err(|e| e.to_string())?;
        theme.name = self.base.clone();
        for (table, field) in &self.inherit {
            match (*table, *field) {
                ("motion", "speed") => theme.motion.speed = None,
                ("motion", "intensity") => theme.motion.intensity = None,
                ("motion", "loop_on") => theme.motion.loop_on = None,
                _ => theme.backdrop.mode = None,
            }
        }
        self.theme = theme;
        Ok(())
    }

    /// O arquivo do tema do usuário: `base`, o título (se dado) e as mudanças.
    pub fn source(&self, title: Option<&str>) -> Result<String, String> {
        let mut table = toml::Table::new();
        table.insert("base".into(), self.base.clone().into());
        if let Some(title) = title {
            table.insert("title".into(), title.into());
        }
        table.extend(self.layer.clone());
        toml::to_string_pretty(&table).map_err(|_| "Tema inválido".to_owned())
    }

    /// O arquivo de "Salvar como": `name` no formato dos temas do usuário, validado num
    /// catálogo de prova (nome livre, sem sombra de um tema pronto, herança e tokens).
    pub fn saved_source(
        &self,
        catalog: &ThemeCatalog,
        name: &str,
        title: &str,
    ) -> Result<String, String> {
        let mut source = self.source(Some(title))?;
        // Cópia de um tema pronto alterado leva as alterações: restaurar o original depois
        // não muda a cópia.
        if let Some(altered) = catalog.override_of(&self.base) {
            let mut table = altered.clone();
            let draft = toml::from_str(&source).map_err(|_| "Tema inválido".to_owned())?;
            merge_tables(&mut table, draft);
            self.drop_inherited(&mut table);
            source = toml::to_string_pretty(&table).map_err(|_| "Tema inválido".to_owned())?;
        }
        let mut check = catalog.clone();
        check
            .add_user(name, &source)
            .map_err(|_| "Nome de tema inválido ou reservado".to_owned())?;
        check
            .resolve(name)
            .map_err(|_| "Tokens do tema inválidos".to_owned())?;
        Ok(source)
    }

    /// O arquivo do tema do usuário `name` com as mudanças do rascunho por cima de `existing`
    /// (o conteúdo atual dele): as chaves que o arquivo já tinha e o rascunho não tocou ficam,
    /// inclusive `base` e `title`. Validado num catálogo de prova, como `saved_source`.
    pub fn merged_into(
        &self,
        catalog: &ThemeCatalog,
        name: &str,
        existing: &str,
    ) -> Result<String, String> {
        let mut table: toml::Table =
            toml::from_str(existing).map_err(|_| "O arquivo do tema está inválido".to_owned())?;
        merge_tables(&mut table, self.layer.clone());
        self.drop_inherited(&mut table);
        let source = toml::to_string_pretty(&table).map_err(|_| "Tema inválido".to_owned())?;
        let mut check = catalog.clone();
        check
            .add_user(name, &source)
            .map_err(|_| "Nome de tema inválido ou reservado".to_owned())?;
        check
            .resolve(name)
            .map_err(|_| "Tokens do tema inválidos".to_owned())?;
        Ok(source)
    }

    /// O arquivo `<tema pronto>.toml` de "Mudar o X": as mudanças do rascunho por cima de
    /// `existing` (o arquivo atual, se o tema já foi alterado), sem `base`.
    pub fn override_source(
        &self,
        catalog: &ThemeCatalog,
        existing: Option<&str>,
    ) -> Result<String, String> {
        let mut table: toml::Table = toml::from_str(existing.unwrap_or_default())
            .map_err(|_| "O arquivo do tema está inválido".to_owned())?;
        merge_tables(&mut table, self.layer.clone());
        self.drop_inherited(&mut table);
        table.remove("base");
        let source = toml::to_string_pretty(&table).map_err(|_| "Tema inválido".to_owned())?;
        let mut check = catalog.clone();
        check
            .add_override(&self.base, &source)
            .and_then(|()| check.resolve(&self.base))
            .map_err(|_| "Tokens do tema inválidos".to_owned())?;
        Ok(source)
    }

    /// Nome sugerido para a cópia de um tema pronto.
    pub fn suggested_title(&self) -> String {
        format!("Meu {}", self.base_theme.title)
    }

    /// Nome de arquivo e título da cópia chamada `title`. Um nome já usado é recusado:
    /// nunca ganha número sozinho.
    pub fn copy_name(catalog: &ThemeCatalog, title: &str) -> Result<(String, String), String> {
        let title = title.trim();
        let mut name = String::new();
        for c in crate::fold(title).chars() {
            if c.is_ascii_alphanumeric() || c == '_' {
                name.push(c);
            } else if !name.is_empty() && !name.ends_with('-') {
                name.push('-');
            }
        }
        let name = name.trim_end_matches('-').to_owned();
        if !toolbox_core::theme::is_valid_theme_name(&name) {
            return Err("Use um nome mais curto, com letras ou números.".into());
        }
        let taken = catalog.contains(&name)
            || catalog.names().any(|(other, _)| {
                catalog
                    .resolve(other)
                    .is_ok_and(|theme| crate::fold(&theme.title) == crate::fold(title))
            });
        if taken {
            return Err("Já existe um tema com esse nome.".into());
        }
        Ok((name, title.to_owned()))
    }
}

/// Mescla `over` em `base`: tabelas campo a campo, qualquer outro valor substitui.
/// `theme` declara o ajuste `(tabela, campo)` de [`GLOBAL_KEYS`].
fn declares(theme: &Theme, table: &str, field: &str) -> bool {
    match (table, field) {
        ("motion", "speed") => theme.motion.speed.is_some(),
        ("motion", "intensity") => theme.motion.intensity.is_some(),
        ("motion", "loop_on") => theme.motion.loop_on.is_some(),
        ("backdrop", "mode") => theme.backdrop.mode.is_some(),
        _ => false,
    }
}

fn merge_tables(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(inner)), toml::Value::Table(value)) => {
                merge_tables(inner, value)
            }
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Aplica `change` à tabela `key` da camada, criada se faltar (um valor de outro tipo é
/// trocado por uma tabela).
fn with_table(layer: &mut toml::Table, key: &str, change: impl FnOnce(&mut toml::Table)) {
    let mut table = match layer.remove(key) {
        Some(toml::Value::Table(table)) => table,
        _ => toml::Table::new(),
    };
    change(&mut table);
    if !table.is_empty() {
        layer.insert(key.into(), toml::Value::Table(table));
    }
}

fn drop_variants(theme: &mut toml::Value) {
    if let Some(motion) = theme.get_mut("motion").and_then(toml::Value::as_table_mut) {
        motion.remove("variant");
    }
}

fn drop_legacy_animation(theme: &mut toml::Value) {
    if let Some(table) = theme.as_table_mut() {
        table.remove("animation");
    }
}

/// Mantém só o que difere da origem, para o tema continuar herdando o resto.
fn retain_changes(value: &mut toml::Value, base: &toml::Value) {
    if let (Some(table), Some(original)) = (value.as_table_mut(), base.as_table()) {
        table.retain(|key, value| {
            if let Some(base) = original.get(key) {
                if value == base {
                    return false;
                }
                retain_changes(value, base);
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use VariantLetter::{A, B, C, D};

    fn catalog() -> ThemeCatalog {
        toolbox_radial::builtin_catalog()
    }

    /// Resolve o texto salvo como um tema do usuário de verdade.
    fn reload(catalog: &ThemeCatalog, source: &str) -> Theme {
        let mut check = catalog.clone();
        check.add_user("salvo", source).unwrap();
        check.resolve("salvo").unwrap()
    }

    #[test]
    fn saved_overrides_count_and_follow_globals_drops_them_on_save() {
        // Pixel alterado e salvo com intensidade, velocidade, loop e fundo próprios: com o
        // rascunho vazio, eles ainda vencem os globais e precisam aparecer.
        let saved = "[motion]\nintensity = \"sem\"\nspeed = 0.5\nloop_on = false\npack = \"b\"\n\n[backdrop]\nmode = \"anel\"\n";
        let mut catalog = catalog();
        catalog.add_override("pixel", saved).unwrap();
        let mut draft = ThemeDraft::new(&catalog, "pixel").unwrap();
        assert!(!draft.is_dirty());
        assert_eq!(
            draft.own_globals(),
            ["velocidade", "intensidade", "loop", "fundo"]
        );
        // Seguir os globais: o tema resolvido deixa de declarar e o rascunho tem o que salvar.
        draft.follow_globals(&catalog).unwrap();
        assert!(draft.own_globals().is_empty());
        assert!(draft.is_dirty());
        let theme = draft.theme();
        assert_eq!(theme.motion.intensity, None);
        assert_eq!(theme.motion.speed, None);
        assert_eq!(theme.motion.loop_on, None);
        assert_eq!(theme.backdrop.mode, None);
        // "Mudar o Pixel": o arquivo perde as chaves e o resto do que estava salvo fica.
        let source = draft.override_source(&catalog, Some(saved)).unwrap();
        let mut check = toolbox_radial::builtin_catalog();
        check.add_override("pixel", &source).unwrap();
        let reopened = check.resolve("pixel").unwrap();
        assert_eq!(reopened.motion.intensity, None);
        assert_eq!(reopened.motion.speed, None);
        assert_eq!(reopened.motion.loop_on, None);
        assert_eq!(reopened.backdrop.mode, None);
        assert_eq!(reopened.motion.pack, Some(B));
        // Tema do usuário: o mesmo pelo arquivo dele.
        let mut catalog = self::catalog();
        let mine = "base = \"pixel\"\ntitle = \"Meu\"\n[motion]\nspeed = 1.25\n";
        catalog.add_user("meu", mine).unwrap();
        let mut draft = ThemeDraft::new(&catalog, "meu").unwrap();
        assert_eq!(draft.own_globals(), ["velocidade"]);
        draft.follow_globals(&catalog).unwrap();
        let source = draft.merged_into(&catalog, "meu", mine).unwrap();
        assert_eq!(reload(&self::catalog(), &source).motion.speed, None);
        assert!(source.contains("Meu"));
        // Mudar a velocidade depois volta a gravar uma velocidade própria.
        draft.set_speed(&catalog, Some(0.75)).unwrap();
        assert_eq!(draft.theme().motion.speed, Some(0.75));
        let source = draft.merged_into(&catalog, "meu", mine).unwrap();
        assert_eq!(reload(&self::catalog(), &source).motion.speed, Some(0.75));
        // Desfazer tudo volta ao salvo.
        draft.reset();
        assert!(!draft.is_dirty());
        assert_eq!(draft.own_globals(), ["velocidade"]);
    }

    #[test]
    fn fase5_user_theme_round_trips() {
        let mut catalog = catalog();
        catalog
            .add_user("antigo", "base = \"jellykit\"\n[motion]\npack = \"B\"\n")
            .unwrap();
        let draft = ThemeDraft::new(&catalog, "antigo").unwrap();
        let source = draft.saved_source(&catalog, "copia", "Cópia").unwrap();
        assert!(!source.contains("backdrop"));
        assert!(!source.contains("speed"));
        assert!(!source.contains("loop_on"));
        assert_eq!(reload(&catalog, &source), {
            let mut theme = draft.theme().clone();
            theme.name = "salvo".into();
            theme.title = "Cópia".into();
            theme
        });
    }

    #[test]
    fn changes_to_a_user_theme_merge_into_its_own_file() {
        let mut catalog = catalog();
        let existing = "base = \"jellykit\"\ntitle = \"Meu Jelly\"\n[motion]\nloop_on = false\n";
        catalog.add_user("meu-jellykit", existing).unwrap();
        let mut draft = ThemeDraft::new(&catalog, "meu-jellykit").unwrap();
        draft.set_speed(&catalog, Some(0.5)).unwrap();
        let source = draft
            .merged_into(&catalog, "meu-jellykit", existing)
            .unwrap();
        let table: toml::Table = toml::from_str(&source).unwrap();
        assert_eq!(table["base"].as_str(), Some("jellykit"));
        assert_eq!(table["title"].as_str(), Some("Meu Jelly"));
        assert_eq!(table["motion"]["loop_on"].as_bool(), Some(false));
        assert_eq!(table["motion"]["speed"].as_float(), Some(0.5));
        let mut check = catalog.clone();
        check.add_user("meu-jellykit", &source).unwrap();
        assert_eq!(
            check.resolve("meu-jellykit").unwrap().motion.speed,
            Some(0.5)
        );
    }

    #[test]
    fn draft_writes_only_changed_backdrop_keys() {
        let catalog = catalog();
        let mut draft = ThemeDraft::new(&catalog, "toolbox").unwrap();
        draft
            .set_backdrop(&catalog, Some(BackdropMode::Anel), Some(D))
            .unwrap();
        let source = draft.source(None).unwrap();
        let table: toml::Table = toml::from_str(&source).unwrap();
        assert_eq!(table["backdrop"].as_table().unwrap().len(), 2);
        assert_eq!(table["backdrop"]["mode"].as_str(), Some("anel"));
        assert_eq!(table["backdrop"]["anel"].as_str(), Some("d"));
        draft.set_backdrop(&catalog, None, None).unwrap();
        assert!(!draft.is_dirty());
    }

    #[test]
    fn new_overrides_survive_advanced_edits_and_clear_to_inherited_values() {
        let mut catalog = catalog();
        catalog
            .add_user(
                "origem",
                r#"
base = "toolbox"
[backdrop]
mode = "anel"
anel = "C"
[motion]
speed = 0.5
loop_on = false
"#,
            )
            .unwrap();
        let mut draft = ThemeDraft::new(&catalog, "origem").unwrap();
        draft
            .set_backdrop(&catalog, Some(BackdropMode::Pilulas), Some(D))
            .unwrap();
        draft.set_speed(&catalog, Some(1.2)).unwrap();
        draft.set_loop_on(&catalog, Some(true)).unwrap();
        let mut fields = draft.fields();
        fields["font"]["size"] = toml::Value::Float(17.0);
        draft.set_fields(&catalog, &fields).unwrap();
        let saved = reload(&catalog, &draft.source(None).unwrap());
        assert_eq!(saved.backdrop.mode, Some(BackdropMode::Pilulas));
        assert_eq!(saved.backdrop.pilulas, Some(D));
        assert_eq!(saved.motion.speed, Some(1.2));
        assert_eq!(saved.motion.loop_on, Some(true));
        draft.set_backdrop(&catalog, None, None).unwrap();
        draft.set_speed(&catalog, None).unwrap();
        draft.set_loop_on(&catalog, None).unwrap();
        assert_eq!(draft.theme().backdrop.mode, Some(BackdropMode::Anel));
        assert_eq!(draft.theme().backdrop.anel, Some(C));
        assert_eq!(draft.theme().motion.speed, Some(0.5));
        assert_eq!(draft.theme().motion.loop_on, Some(false));
        assert_eq!(draft.theme().font.size, 17.0);
    }

    #[test]
    fn motion_setters_preserve_new_overrides_and_reject_invalid_speed() {
        let catalog = catalog();
        let mut draft = ThemeDraft::new(&catalog, "toolbox").unwrap();
        draft.set_speed(&catalog, Some(0.6)).unwrap();
        draft.set_loop_on(&catalog, Some(false)).unwrap();
        draft.set_pack(&catalog, B).unwrap();
        draft
            .set_intensity(&catalog, Some(MotionIntensity::Sutil))
            .unwrap();
        let source = draft.source(None).unwrap();
        assert!(
            source.contains("speed = 0.6\n"),
            "sem ruído de f32: {source}"
        );
        let saved = reload(&catalog, &source);
        assert_eq!(saved.motion.speed, Some(0.6));
        assert_eq!(saved.motion.loop_on, Some(false));
        let before = draft.source(None).unwrap();
        for speed in [0.1, 1.6, f32::NAN, f32::INFINITY] {
            assert!(draft.set_speed(&catalog, Some(speed)).is_err());
            assert_eq!(draft.source(None).unwrap(), before);
        }
        draft.set_speed(&catalog, None).unwrap();
        draft.set_loop_on(&catalog, None).unwrap();
        assert_eq!(draft.theme().motion.speed, None);
        assert_eq!(draft.theme().motion.loop_on, None);
        assert_eq!(draft.pack(), B);
    }

    #[test]
    fn pack_and_letters_become_minimal_motion_toml_for_every_theme() {
        let catalog = catalog();
        let names: Vec<_> = catalog.names().map(|(n, _)| n.to_owned()).collect();
        assert_eq!(names.len(), 11);
        for name in names {
            let mut draft = ThemeDraft::new(&catalog, &name).unwrap();
            // Sem mudanças: nada de `[motion]` no arquivo.
            let untouched = draft.source(Some("Meu")).unwrap();
            assert!(!untouched.contains("motion"), "{name}: {untouched}");
            let count = draft.variants().len();
            for index in 0..count {
                let pack = VariantLetter::from_index(index).unwrap();
                draft.set_pack(&catalog, pack).unwrap();
                assert_eq!(draft.letters(), MotionLetters::all(pack), "{name}");
                let text = draft.source(Some("Meu")).unwrap();
                assert!(!text.contains("variant"), "{name}: {text}");
                let saved = reload(&catalog, &text);
                assert_eq!(saved.motion.letters(), MotionLetters::all(pack), "{name}");
                assert_eq!(saved.motion.variants, draft.base_theme().motion.variants);
                // Voltar ao pacote de fábrica apaga a camada de movimento.
                let factory = draft.base_theme().motion.letters();
                if factory == MotionLetters::all(pack) {
                    assert!(!text.contains("[motion]"), "{name} {pack}: {text}");
                }
            }
        }
    }

    #[test]
    fn single_moment_is_saved_as_its_letter_only() {
        let catalog = catalog();
        let mut draft = ThemeDraft::new(&catalog, "jellykit").unwrap();
        draft.set_pack(&catalog, B).unwrap();
        draft.set_moment(&catalog, Moment::Close, D).unwrap();
        draft.set_moment(&catalog, Moment::Loop, A).unwrap();
        let text = draft.source(Some("Meu Jellykit")).unwrap();
        let parsed: toml::Table = toml::from_str(&text).unwrap();
        let motion = parsed["motion"].as_table().unwrap();
        assert_eq!(motion["pack"].as_str(), Some("b"));
        assert_eq!(motion["close"].as_str(), Some("d"));
        assert_eq!(motion["loop"].as_str(), Some("a"));
        assert_eq!(motion.len(), 3, "{text}");
        let saved = reload(&catalog, &text);
        let letters = saved.motion.letters();
        assert_eq!(
            (letters.open, letters.close, letters.ambient, letters.pill),
            (B, D, A, B)
        );
        // A versão C não existe? Então o momento recusa e o rascunho não muda.
        let mut legacy = catalog.clone();
        legacy
            .add_user("antigo", "[animation]\nopen = \"fade\"\n")
            .unwrap();
        let mut old = ThemeDraft::new(&legacy, "antigo").unwrap();
        assert_eq!(old.variants().len(), 1);
        assert!(old.set_moment(&legacy, Moment::Open, C).is_err());
        assert!(!old.is_dirty());
    }

    #[test]
    fn motion_layer_respects_explicit_letters_and_intensity_of_the_base() {
        let base = ThemeMotion {
            pack: Some(D),
            open: Some(B),
            intensity: Some(MotionIntensity::Sutil),
            ..ThemeMotion::default()
        };
        // Igual à origem: camada vazia.
        let mut same = MotionLetters::all(D);
        same.open = B;
        assert!(motion_layer(&base, D, same, Some(MotionIntensity::Sutil)).is_empty());
        // `None` não consegue apagar a intensidade da origem: nada é escrito.
        assert!(motion_layer(&base, D, same, None).is_empty());
        // Pacote C: a abertura explícita da origem (B) precisa ser sobrescrita.
        let layer = motion_layer(
            &base,
            C,
            MotionLetters::all(C),
            Some(MotionIntensity::Exagerado),
        );
        assert_eq!(layer["pack"].as_str(), Some("c"));
        assert_eq!(layer["open"].as_str(), Some("c"));
        assert_eq!(layer["intensity"].as_str(), Some("exagerado"));
        assert_eq!(layer.len(), 3);
    }

    #[test]
    fn accent_follows_palette_references_and_reset_undoes() {
        let catalog = catalog();
        let mut draft = ThemeDraft::new(&catalog, "toolbox").unwrap();
        let green = Rgba::parse("#30a46c").unwrap();
        draft
            .set_color(&catalog, PaletteKey::Accent, green)
            .unwrap();
        assert_eq!(draft.theme().palette.accent, green);
        let text = draft.source(Some("Meu ToolBox")).unwrap();
        assert!(
            text.contains("[palette]") && text.contains("#30a46c"),
            "{text}"
        );
        assert_eq!(reload(&catalog, &text).palette.accent, green);
        draft.set_shape(&catalog, ItemShape::Diamond).unwrap();
        draft.set_font(&catalog, "Jost").unwrap();
        draft
            .set_intensity(&catalog, Some(MotionIntensity::Sem))
            .unwrap();
        let saved = reload(&catalog, &draft.source(Some("x")).unwrap());
        assert_eq!(saved.item.shape.values(), &[ItemShape::Diamond]);
        assert_eq!(saved.font.family, "Jost");
        assert_eq!(saved.motion.intensity, Some(MotionIntensity::Sem));
        assert!(draft.is_dirty());
        draft.reset();
        assert!(!draft.is_dirty());
        assert_eq!(draft.theme(), draft.base_theme());
    }

    #[test]
    fn advanced_fields_keep_only_changes_and_never_variants() {
        let catalog = catalog();
        let mut draft = ThemeDraft::new(&catalog, "bauhaus").unwrap();
        let mut fields = toml::Value::try_from(draft.theme()).unwrap();
        fields["font"]["size"] = toml::Value::Float(17.0);
        // O que o formulário faria se as versões aparecessem: elas são descartadas.
        fields["motion"]["variant"][0]["name"] = "Editada".into();
        draft.set_fields(&catalog, &fields).unwrap();
        let text = draft.source(Some("Meu Bauhaus")).unwrap();
        assert!(!text.contains("variant"), "{text}");
        assert!(text.contains("size = 17"), "{text}");
        assert!(!text.contains("[palette]"), "só o que mudou: {text}");
        assert_eq!(reload(&catalog, &text).font.size, 17.0);
        // Um token inválido não entra.
        fields["font"]["size"] = toml::Value::Float(-1.0);
        assert!(draft.set_fields(&catalog, &fields).is_err());
        assert_eq!(draft.theme().font.size, 17.0);
    }

    #[test]
    fn advanced_never_writes_legacy_animation_and_keeps_variants() {
        let catalog = catalog();
        for name in ["jellykit", "bauhaus", "toolbox"] {
            let mut draft = ThemeDraft::new(&catalog, name).unwrap();
            let origin = draft.base_theme().motion.variants.clone();
            let mut fields = draft.fields();
            // O formulário nem mostra `[animation]`.
            assert!(fields.get("animation").is_none(), "{name}");
            // Mesmo que chegue um `[animation]` editado, ele não entra na camada.
            let mut animation = toml::Value::try_from(&draft.theme().animation).unwrap();
            animation["duration_ms"] = toml::Value::Integer(999);
            animation["open"] = "fade".into();
            fields
                .as_table_mut()
                .unwrap()
                .insert("animation".into(), animation);
            fields["font"]["size"] = toml::Value::Float(17.0);
            draft.set_fields(&catalog, &fields).unwrap();
            let text = draft.source(Some("Meu")).unwrap();
            assert!(!text.contains("animation"), "{name}: {text}");
            assert!(!text.contains("[motion]"), "{name}: {text}");
            assert_eq!(draft.theme().animation, draft.base_theme().animation);
            assert_eq!(draft.variants(), origin.as_slice(), "{name}");
            let saved = reload(&catalog, &text);
            assert_eq!(saved.motion.variants, origin, "{name}");
            assert_eq!(saved.font.size, 17.0);
            assert!(saved.warnings.is_empty(), "{name}: {:?}", saved.warnings);
        }
    }

    #[test]
    fn copy_name_never_adds_a_number_and_validates() {
        let mut catalog = catalog();
        let draft = ThemeDraft::new(&catalog, "jellykit").unwrap();
        assert_eq!(draft.suggested_title(), "Meu Jellykit");
        assert_eq!(
            ThemeDraft::copy_name(&catalog, " Meu Jellykit ").unwrap(),
            ("meu-jellykit".into(), "Meu Jellykit".into())
        );
        assert_eq!(
            ThemeDraft::copy_name(&catalog, "Verão, à noite!")
                .unwrap()
                .0,
            "verao-a-noite"
        );
        let source = draft
            .saved_source(&catalog, "meu-jellykit", "Meu Jellykit")
            .unwrap();
        catalog.add_user("meu-jellykit", &source).unwrap();
        for taken in ["Meu Jellykit", "meu jellykit", "Jellykit", "  ", "!!!"] {
            assert!(ThemeDraft::copy_name(&catalog, taken).is_err(), "{taken}");
        }
        assert!(draft.saved_source(&catalog, "jellykit", "x").is_err());
        assert!(draft.saved_source(&catalog, "../fora", "x").is_err());
    }
}
