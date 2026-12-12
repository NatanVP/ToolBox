//! Configuração do Estúdio (`~/.config/toolbox/studio.toml`) e estado da janela
//! (`~/.local/state/toolbox/studio.toml`).
//!
//! O config é tolerante: ferramenta, variante, opção ou receita que não existe mais (id
//! renomeado, ferramenta retirada) sai da lista e vira aviso, e o resto carrega. O estado
//! guarda só tamanho e última ferramenta, nunca texto.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Category, OptionValues, Step, ToolSpec, tool, tools_in};
use crate::theme::{Rgba, is_valid_theme_name};

/// Nome do arquivo do config, em `~/.config/toolbox/`.
pub const STUDIO_FILE: &str = "studio.toml";
/// Nome do arquivo do estado da janela, em `~/.local/state/toolbox/`.
pub const STATE_FILE: &str = "studio.toml";
/// Acima deste tamanho de entrada as opções não valem na hora: aparece o botão Aplicar.
pub const LIVE_LIMIT_DEFAULT: usize = 1024 * 1024;

/// Configuração do Estúdio.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudioConfig {
    /// Favoritas; a ordem aqui é a ordem no topo da coluna.
    pub favorites: Vec<ToolRef>,
    /// Ids de ferramentas desligadas.
    pub disabled: Vec<String>,
    /// Categorias fora do seletor; a busca e as favoritas continuam achando as ferramentas.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_categories: Vec<Category>,
    /// Ordem própria por categoria; o que não está aqui segue a ordem de fábrica.
    pub order: BTreeMap<Category, Vec<String>>,
    /// Padrões das opções escolhidos pela pessoa, por id de ferramenta.
    pub defaults: BTreeMap<String, OptionValues>,
    pub recipes: Vec<Recipe>,
    pub sets: Vec<ToolSet>,
    pub behavior: Behavior,
}

/// Começo de um item de conjunto que é uma receita: `"recipe:Nome"`.
const RECIPE_PREFIX: &str = "recipe:";

/// Referência a uma ferramenta: `"dev.codec"` ou, com variante, `"text.case#camel"`. Nos
/// conjuntos também pode apontar uma receita salva: `"recipe:Nome"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolRef(pub String);

impl ToolRef {
    pub fn recipe(name: &str) -> Self {
        Self(format!("{RECIPE_PREFIX}{name}"))
    }

    /// O nome da receita, se a referência é a uma receita.
    pub fn recipe_name(&self) -> Option<&str> {
        self.0.strip_prefix(RECIPE_PREFIX)
    }

    /// O id da ferramenta, sem a variante. Numa receita, a referência inteira (o nome pode
    /// ter `#`), que não é id de nenhuma ferramenta.
    pub fn tool_id(&self) -> &str {
        match self.0.split_once('#') {
            Some((id, _)) if self.recipe_name().is_none() => id,
            _ => &self.0,
        }
    }

    /// A variante, se houver.
    pub fn variant(&self) -> Option<&str> {
        if self.recipe_name().is_some() {
            return None;
        }
        self.0.split_once('#').map(|(_, v)| v)
    }

    /// A ferramenta, se ela e a variante existem.
    pub fn resolve(&self) -> Option<&'static ToolSpec> {
        let spec = tool(self.tool_id())?;
        match self.variant() {
            Some(v) if !spec.variants.iter().any(|x| x.id == v) => None,
            _ => Some(spec),
        }
    }
}

/// Sequência de passos salva com nome. Só `Step::Tool`: a Edição manual não entra.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    pub steps: Vec<Step>,
}

/// Ícones disponíveis para os conjuntos e seus rótulos no editor.
pub const SET_ICONS: [(&str, &str); 7] = [
    ("gaveta", "Pasta"),
    ("resumir", "Texto"),
    ("apps", "Grade"),
    ("ia", "Brilho"),
    ("teclado", "Teclado"),
    ("globo", "Globo"),
    ("historico", "Relógio"),
];

/// Lista de ferramentas (de qualquer categoria) e de receitas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSet {
    pub name: String,
    pub tools: Vec<ToolRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default = "visible_in_picker")]
    pub in_picker: bool,
}

fn visible_in_picker() -> bool {
    true
}

impl ToolSet {
    pub fn new(name: impl Into<String>, tools: Vec<ToolRef>) -> Self {
        Self {
            name: name.into(),
            tools,
            icon: None,
            color: None,
            in_picker: visible_in_picker(),
        }
    }

    /// Aceita somente a forma de seis dígitos, sem transparência.
    pub fn accent(&self) -> Option<Rgba> {
        let color = self.color.as_deref()?;
        let rgb = color.strip_prefix('#')?;
        if rgb.len() != 6 || !rgb.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        Rgba::parse(color).ok()
    }
}

/// Comportamento da janela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Behavior {
    /// Sugestões pelo conteúdo ("Parece JSON → Formatar").
    pub suggestions: bool,
    /// Bytes de entrada até onde as opções valem na hora.
    pub live_limit: usize,
    /// "Copiar e fechar" em vez de só copiar.
    pub copy_and_close: bool,
    /// Tema da janela; `None` segue o do toolbox-settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

impl Default for Behavior {
    fn default() -> Self {
        Behavior {
            suggestions: true,
            live_limit: LIVE_LIMIT_DEFAULT,
            copy_and_close: true,
            theme: None,
        }
    }
}

/// Estado da janela entre uma abertura e outra. Nunca guarda texto.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudioState {
    pub width: f32,
    pub height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tool: Option<String>,
}

impl Default for StudioState {
    fn default() -> Self {
        StudioState {
            width: 1000.0,
            height: 680.0,
            last_tool: None,
        }
    }
}

/// Limites do tamanho guardado; fora disso vale o padrão.
const STATE_SIZE_RANGE: std::ops::RangeInclusive<f32> = 200.0..=16384.0;

impl StudioState {
    pub fn to_toml(&self) -> String {
        to_toml_string(self)
    }

    /// Tamanho fora dos limites ou última ferramenta que não existe voltam ao padrão.
    fn sanitized(mut self) -> Self {
        let default = StudioState::default();
        if !STATE_SIZE_RANGE.contains(&self.width) || !STATE_SIZE_RANGE.contains(&self.height) {
            self.width = default.width;
            self.height = default.height;
        }
        if self
            .last_tool
            .as_deref()
            .is_some_and(|id| tool(id).is_none())
        {
            self.last_tool = None;
        }
        self
    }
}

/// Serializa para TOML. Os tipos daqui (mapas com chave de texto, números, textos) sempre
/// serializam; se um dia falhar, sai vazio (o [`save`] recusa gravar nesse caso).
fn to_toml_string<T: Serialize>(value: &T) -> String {
    toml_bytes(value).unwrap_or_default()
}

fn toml_bytes<T: Serialize>(value: &T) -> io::Result<String> {
    toml::to_string(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

impl StudioConfig {
    /// Lê o TOML; ids, variantes e receitas que não existem são retirados e viram avisos.
    /// A antiga chave `modo` é ignorada. TOML inválido ou outro campo desconhecido é erro.
    pub fn parse(src: &str) -> Result<(StudioConfig, Vec<String>), String> {
        let cfg = toml::de::DeTable::parse(src)
            .and_then(|mut table| {
                table.get_mut().remove("modo");
                Self::deserialize(toml::de::Deserializer::from(table))
            })
            .map_err(|mut e| {
                e.set_input(Some(src));
                format!("{STUDIO_FILE} inválido: {e}")
            })?;
        let mut warnings = Vec::new();
        let cfg = cfg.sanitized(&mut warnings);
        Ok((cfg, warnings))
    }

    pub fn to_toml(&self) -> String {
        to_toml_string(self)
    }

    fn sanitized(mut self, warnings: &mut Vec<String>) -> Self {
        self.favorites = refs(self.favorites, "favorites", warnings);
        self.disabled = ids(self.disabled, "disabled", warnings);
        self.order = std::mem::take(&mut self.order)
            .into_iter()
            .map(|(category, list)| {
                let field = format!("order.{}", category.id());
                (category, ids(list, &field, warnings))
            })
            .collect();
        self.defaults = std::mem::take(&mut self.defaults)
            .into_iter()
            .filter_map(|(id, values)| {
                let Some(spec) = tool(&id) else {
                    warnings.push(format!("defaults: ferramenta `{id}` não existe; ignorada"));
                    return None;
                };
                let values = values
                    .into_iter()
                    .filter(|(key, _)| {
                        let known = spec.options.iter().any(|o| o.key == key);
                        if !known {
                            warnings.push(format!(
                                "defaults.`{id}`: opção `{key}` não existe; ignorada"
                            ));
                        }
                        known
                    })
                    .collect();
                Some((id, values))
            })
            .collect();

        let mut names = BTreeSet::new();
        self.recipes = std::mem::take(&mut self.recipes)
            .into_iter()
            .filter_map(|mut recipe| {
                if !take_name(&recipe.name, "recipes", &mut names, warnings) {
                    return None;
                }
                let before = recipe.steps.len();
                recipe.steps.retain(|step| match step {
                    Step::Tool { id, .. } if tool(id).is_some() => true,
                    Step::Tool { id, .. } => {
                        warnings.push(format!(
                            "recipes `{}`: ferramenta `{id}` não existe; passo ignorado",
                            recipe.name
                        ));
                        false
                    }
                    // O texto do passo nunca vai para o aviso.
                    Step::Manual { .. } => {
                        warnings.push(format!(
                            "recipes `{}`: Edição manual não entra em receita; passo ignorado",
                            recipe.name
                        ));
                        false
                    }
                });
                if recipe.steps.is_empty() {
                    if before > 0 {
                        warnings.push(format!(
                            "recipes `{}`: nenhum passo sobrou; receita ignorada",
                            recipe.name
                        ));
                    }
                    return None;
                }
                Some(recipe)
            })
            .collect();

        let mut names = BTreeSet::new();
        self.sets = std::mem::take(&mut self.sets)
            .into_iter()
            .filter_map(|mut set| {
                if !take_name(&set.name, "sets", &mut names, warnings) {
                    return None;
                }
                let field = format!("sets `{}`", set.name);
                set.tools = set_items(set.tools, &self.recipes, &field, warnings);
                if set
                    .icon
                    .as_deref()
                    .is_some_and(|icon| !SET_ICONS.iter().any(|(name, _)| *name == icon))
                {
                    warnings.push(format!("{field}.icon: ícone desconhecido; ignorado"));
                    set.icon = None;
                }
                if set.color.is_some() && set.accent().is_none() {
                    warnings.push(format!("{field}.color: use #RRGGBB; cor ignorada"));
                    set.color = None;
                }
                Some(set)
            })
            .collect();

        if self.behavior.live_limit == 0 {
            warnings.push(format!(
                "behavior.live_limit = 0 inválido; vale o padrão ({LIVE_LIMIT_DEFAULT})"
            ));
            self.behavior.live_limit = LIVE_LIMIT_DEFAULT;
        }
        if let Some(theme) = &self.behavior.theme
            && !is_valid_theme_name(theme)
        {
            warnings.push(format!(
                "behavior.theme = \"{theme}\" inválido; segue o tema do toolbox-settings"
            ));
            self.behavior.theme = None;
        }
        self
    }

    /// Ferramentas da categoria, na ordem da coluna: favoritas daquela categoria primeiro,
    /// depois a ordem própria, depois a de fábrica. Sem as desligadas (nem as variantes delas).
    pub fn ordered(&self, category: Category) -> Vec<ToolRef> {
        let in_category: Vec<&str> = tools_in(category).iter().map(|t| t.id).collect();
        let visible =
            |id: &str| in_category.contains(&id) && !self.disabled.iter().any(|d| d == id);
        let mut out: Vec<ToolRef> = Vec::new();
        let push = |r: ToolRef, out: &mut Vec<ToolRef>| {
            if visible(r.tool_id()) && r.resolve().is_some() && !out.contains(&r) {
                out.push(r);
            }
        };
        for r in &self.favorites {
            push(r.clone(), &mut out);
        }
        for id in self.order.get(&category).into_iter().flatten() {
            push(ToolRef(id.clone()), &mut out);
        }
        for id in in_category.iter().copied() {
            push(ToolRef(id.into()), &mut out);
        }
        out
    }

    /// Valores das opções: os padrões da pessoa por cima dos de fábrica. Chave que não é
    /// opção da ferramenta é ignorada.
    pub fn values_for(&self, tool: &ToolSpec) -> OptionValues {
        let mut values = tool.default_values();
        if let Some(mine) = self.defaults.get(tool.id) {
            for (key, value) in mine {
                if values.contains_key(key) {
                    values.insert(key.clone(), value.clone());
                }
            }
        }
        values
    }

    /// Liga ou desliga a favorita; nova favorita vai para o fim.
    pub fn toggle_favorite(&mut self, r: ToolRef) {
        if let Some(i) = self.favorites.iter().position(|f| *f == r) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(r);
        }
    }

    pub fn recipe(&self, name: &str) -> Option<&Recipe> {
        self.recipes.iter().find(|r| r.name == name)
    }

    pub fn set(&self, name: &str) -> Option<&ToolSet> {
        self.sets.iter().find(|s| s.name == name)
    }
}

/// Ids de ferramenta que existem, sem repetição.
fn ids(list: Vec<String>, field: &str, warnings: &mut Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for id in list {
        if tool(&id).is_none() {
            warnings.push(format!("{field}: ferramenta `{id}` não existe; ignorada"));
        } else if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Referências cuja ferramenta e variante existem, sem repetição.
fn refs(list: Vec<ToolRef>, field: &str, warnings: &mut Vec<String>) -> Vec<ToolRef> {
    let mut out: Vec<ToolRef> = Vec::with_capacity(list.len());
    for r in list {
        if r.resolve().is_none() {
            warnings.push(format!("{field}: `{}` não existe; ignorada", r.0));
        } else if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// Itens de conjunto: ferramentas e receitas que existem, sem repetição.
fn set_items(
    list: Vec<ToolRef>,
    recipes: &[Recipe],
    field: &str,
    warnings: &mut Vec<String>,
) -> Vec<ToolRef> {
    let mut out: Vec<ToolRef> = Vec::with_capacity(list.len());
    for r in list {
        let exists = match r.recipe_name() {
            Some(name) => recipes.iter().any(|recipe| recipe.name == name),
            None => r.resolve().is_some(),
        };
        if !exists {
            warnings.push(format!("{field}: `{}` não existe; ignorada", r.0));
        } else if !out.contains(&r) {
            out.push(r);
        }
    }
    out
}

/// Nome de receita ou conjunto: não vazio e sem repetir. Devolve se pode ficar.
fn take_name(
    name: &str,
    field: &str,
    names: &mut BTreeSet<String>,
    warnings: &mut Vec<String>,
) -> bool {
    if name.trim().is_empty() {
        warnings.push(format!("{field}: nome vazio; ignorado"));
        false
    } else if !names.insert(name.to_owned()) {
        warnings.push(format!(
            "{field}: nome `{name}` repetido; só o primeiro vale"
        ));
        false
    } else {
        true
    }
}

/// Lê o config da pasta. Arquivo ausente = padrão, sem aviso; ilegível ou inválido =
/// padrão e um aviso.
pub fn load(dir: &Path) -> (StudioConfig, Vec<String>) {
    match std::fs::read_to_string(dir.join(STUDIO_FILE)) {
        Ok(src) => match StudioConfig::parse(&src) {
            Ok(parsed) => parsed,
            Err(e) => (StudioConfig::default(), vec![e]),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (StudioConfig::default(), Vec::new()),
        Err(e) => (
            StudioConfig::default(),
            vec![format!("{STUDIO_FILE} ilegível: {:?}", e.kind())],
        ),
    }
}

/// Grava o config com escrita atômica (temporário + rename), permissão 0600.
pub fn save(dir: &Path, cfg: &StudioConfig) -> io::Result<()> {
    write_atomic(dir, STUDIO_FILE, &toml_bytes(cfg)?)
}

/// Lê o estado da janela; ausente, ilegível ou inválido = padrão.
pub fn load_state(dir: &Path) -> StudioState {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|src| toml::from_str::<StudioState>(&src).ok())
        .map(StudioState::sanitized)
        .unwrap_or_default()
}

/// Grava o estado da janela, como [`save`].
pub fn save_state(dir: &Path, st: &StudioState) -> io::Result<()> {
    write_atomic(dir, STATE_FILE, &toml_bytes(st)?)
}

/// Escreve `dir/name` por um temporário na mesma pasta e troca com `rename`; quem lê ao
/// mesmo tempo vê o arquivo antigo ou o novo, nunca metade.
fn write_atomic(dir: &Path, name: &str, contents: &str) -> io::Result<()> {
    use std::io::Write;

    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&tmp)?;
        // `mode` só vale na criação: um temporário que sobrou de antes é corrigido aqui.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    #[test]
    fn recipe_with_ai_step_round_trips() {
        let source = r#"
[[recipes]]
name = "Resumir"
[[recipes.steps]]
[recipes.steps.Tool]
id = "ai.ask"
[recipes.steps.Tool.values]
instrucao = "Resuma em português."
[[recipes.steps]]
[recipes.steps.Tool]
id = "text.clean"
[recipes.steps.Tool.values]
"#;
        let (cfg, warnings) = StudioConfig::parse(source).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let recipe = &cfg.recipes[0];
        assert_eq!(recipe.steps.len(), 2);
        assert_eq!(
            recipe.steps[0],
            Step::Tool {
                id: "ai.ask".into(),
                values: OptionValues::from([(
                    "instrucao".into(),
                    OptionValue::Text("Resuma em português.".into()),
                )]),
            }
        );
        assert_eq!(StudioConfig::parse(&cfg.to_toml()).unwrap().0, cfg);
    }

    const RECIPE_IN_SET: &str = "[[sets]]\nname = 'Dia'\ntools = ['recipe:Limpa #1', 'text.sort']\n\
        [[recipes]]\nname = 'Limpa #1'\nsteps = [{ Tool = { id = 'text.clean', values = {} } }]\n";

    #[test]
    fn set_can_hold_recipe_and_tool() {
        let (cfg, warnings) = StudioConfig::parse(RECIPE_IN_SET).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let items = &cfg.sets[0].tools;
        assert_eq!(
            items,
            &[ToolRef::recipe("Limpa #1"), ToolRef("text.sort".into())]
        );
        // `#` no nome da receita não vira variante.
        assert_eq!(items[0].recipe_name(), Some("Limpa #1"));
        assert_eq!(items[0].variant(), None);
        assert_eq!(items[1].recipe_name(), None);
        assert_eq!(StudioConfig::parse(&cfg.to_toml()).unwrap().0, cfg);
    }

    #[test]
    fn deleted_recipe_in_set_is_skipped() {
        let (cfg, warnings) = StudioConfig::parse(
            "favorites = ['recipe:Sumiu']\n[[sets]]\nname = 'Dia'\ntools = ['recipe:Sumiu', 'text.sort']",
        )
        .unwrap();
        assert_eq!(cfg.sets[0].tools, [ToolRef("text.sort".into())]);
        // Favorita é só de ferramenta.
        assert!(cfg.favorites.is_empty());
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[test]
    fn old_toolset_defaults() {
        let (cfg, warnings) =
            StudioConfig::parse("[[sets]]\nname = 'Diário'\ntools = ['text.clean']").unwrap();
        assert!(warnings.is_empty());
        let set = &cfg.sets[0];
        assert!(set.in_picker);
        assert_eq!(set.icon, None);
        assert_eq!(set.color, None);
    }

    #[test]
    fn invalid_color_ignored_with_warning() {
        let (cfg, warnings) = StudioConfig::parse(
            "[[sets]]\nname = 'Diário'\ntools = ['text.clean']\ncolor = '#123'",
        )
        .unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("#RRGGBB"));
        assert_eq!(cfg.sets.len(), 1);
        assert_eq!(cfg.sets[0].color, None);
    }

    #[test]
    fn legacy_mode_is_ignored_and_never_serialized() {
        for mode in ["orbita", "simples", "valor obsoleto"] {
            let source = format!("modo = '{mode}'\nfavorites = []\n");
            let (cfg, warnings) = StudioConfig::parse(&source).unwrap();
            assert_eq!(cfg, StudioConfig::default());
            assert!(warnings.is_empty());
            assert!(!cfg.to_toml().contains("modo"));
        }
    }

    /// Só as ferramentas de teste: as reais (Tasks 4 a 8) também entram no registro.
    fn only_test(v: Vec<ToolRef>) -> Vec<ToolRef> {
        v.into_iter().filter(|r| r.0.starts_with("test.")).collect()
    }

    use super::*;
    use crate::studio::{OptionValue, Step};

    fn sample() -> StudioConfig {
        let mut values = OptionValues::new();
        values.insert("suffix".into(), OptionValue::Text("?".into()));
        StudioConfig {
            favorites: vec![
                ToolRef("test.upper#loud".into()),
                ToolRef("test.info".into()),
            ],
            disabled: vec!["test.fail".into()],
            hidden_categories: vec![Category::Dev],
            order: BTreeMap::from([(
                Category::Text,
                vec!["test.huge".into(), "test.upper".into()],
            )]),
            defaults: BTreeMap::from([("test.upper".to_string(), values.clone())]),
            recipes: vec![Recipe {
                name: "Gritar e contar".into(),
                steps: vec![
                    Step::Tool {
                        id: "test.upper".into(),
                        values,
                    },
                    Step::Tool {
                        id: "test.info".into(),
                        values: OptionValues::new(),
                    },
                ],
            }],
            sets: vec![ToolSet::new(
                "Do dia a dia",
                vec![
                    ToolRef("test.info".into()),
                    ToolRef("test.upper#loud".into()),
                ],
            )],
            behavior: Behavior {
                suggestions: false,
                live_limit: 4096,
                copy_and_close: false,
                theme: Some("noturno".into()),
            },
        }
    }

    #[test]
    fn studio_config_roundtrip() {
        let cfg = sample();
        let text = cfg.to_toml();
        let (back, warnings) = StudioConfig::parse(&text).expect("TOML válido");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(back, cfg);
        // O padrão também vai e volta, e arquivo vazio é o padrão.
        let (empty, warnings) = StudioConfig::parse("").expect("vazio");
        assert!(warnings.is_empty());
        assert_eq!(empty, StudioConfig::default());
        assert_eq!(
            StudioConfig::parse(&StudioConfig::default().to_toml())
                .expect("padrão")
                .0,
            StudioConfig::default()
        );
    }

    #[test]
    fn behavior_defaults() {
        let b = StudioConfig::default().behavior;
        assert!(b.suggestions && b.copy_and_close);
        assert_eq!(b.live_limit, LIVE_LIMIT_DEFAULT);
        assert_eq!(b.theme, None);
        // Só um campo do behavior: o resto fica no padrão.
        let (cfg, _) = StudioConfig::parse("[behavior]\nsuggestions = false\n").expect("TOML");
        assert!(!cfg.behavior.suggestions && cfg.behavior.copy_and_close);
    }

    #[test]
    fn unknown_tool_is_dropped_with_warning() {
        let (cfg, warnings) =
            StudioConfig::parse("favorites = [\"text.nao_existe\", \"test.upper#loud\"]\n")
                .expect("TOML");
        assert_eq!(cfg.favorites, vec![ToolRef("test.upper#loud".into())]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("text.nao_existe"));
    }

    #[test]
    fn unknown_ids_everywhere_are_dropped_and_the_rest_loads() {
        let src = r#"
disabled = ["sumiu.a", "test.fail"]
favorites = ["test.upper#nao_tem", "test.info", "test.info"]

[order]
text = ["sumiu.b", "test.upper"]

[defaults."sumiu.c"]
x = 1

[defaults."test.upper"]
suffix = "!"
nao_e_opcao = true

[[recipes]]
name = "Meia receita"
steps = [{ Tool = { id = "sumiu.d", values = {} } }, { Tool = { id = "test.upper", values = {} } }]

[[recipes]]
name = "Só fantasma"
steps = [{ Tool = { id = "sumiu.e", values = {} } }]

[[sets]]
name = "Misto"
tools = ["sumiu.f", "test.info"]

[behavior]
live_limit = 0
theme = "../fora"
"#;
        let (cfg, warnings) = StudioConfig::parse(src).expect("TOML");
        assert_eq!(cfg.disabled, vec!["test.fail".to_string()]);
        assert_eq!(cfg.favorites, vec![ToolRef("test.info".into())]);
        assert_eq!(cfg.order[&Category::Text], vec!["test.upper".to_string()]);
        assert_eq!(cfg.defaults.len(), 1);
        assert_eq!(
            cfg.defaults["test.upper"].keys().collect::<Vec<_>>(),
            vec!["suffix"]
        );
        assert_eq!(cfg.recipes.len(), 1);
        assert_eq!(cfg.recipes[0].steps.len(), 1);
        assert_eq!(cfg.sets[0].tools, vec![ToolRef("test.info".into())]);
        assert_eq!(cfg.behavior.live_limit, LIVE_LIMIT_DEFAULT);
        assert_eq!(cfg.behavior.theme, None);
        for id in [
            "sumiu.a",
            "test.upper#nao_tem",
            "sumiu.b",
            "sumiu.c",
            "nao_e_opcao",
            "sumiu.d",
            "Só fantasma",
            "sumiu.f",
            "live_limit",
            "theme",
        ] {
            assert!(
                warnings.iter().any(|w| w.contains(id)),
                "sem aviso de {id}: {warnings:?}"
            );
        }
    }

    #[test]
    fn manual_steps_and_duplicate_names_are_dropped() {
        let src = r#"
[[recipes]]
name = "R"
steps = [{ Manual = { text = "segredo" } }, { Tool = { id = "test.upper", values = {} } }]

[[recipes]]
name = "R"
steps = [{ Tool = { id = "test.info", values = {} } }]

[[sets]]
name = "  "
tools = []
"#;
        let (cfg, warnings) = StudioConfig::parse(src).expect("TOML");
        assert_eq!(cfg.recipes.len(), 1);
        assert_eq!(
            cfg.recipes[0].steps,
            vec![Step::Tool {
                id: "test.upper".into(),
                values: OptionValues::new()
            }]
        );
        assert!(cfg.sets.is_empty());
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        // O texto do passo manual nunca entra num aviso.
        assert!(warnings.iter().all(|w| !w.contains("segredo")));
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(StudioConfig::parse("favorites = 3").is_err());
        assert!(StudioConfig::parse("campo_que_nao_existe = 1").is_err());
    }

    #[test]
    fn category_id_matches_toml() {
        for c in Category::ALL {
            assert_eq!(
                toml::Value::try_from(c).ok(),
                Some(toml::Value::from(c.id()))
            );
            assert_eq!(Category::from_id(c.id()), Some(c));
        }
        assert_eq!(Category::from_id("Texto"), None);
    }

    #[test]
    fn tool_ref_splits_variant() {
        let plain = ToolRef("dev.codec".into());
        assert_eq!((plain.tool_id(), plain.variant()), ("dev.codec", None));
        let variant = ToolRef("text.case#camel".into());
        assert_eq!(
            (variant.tool_id(), variant.variant()),
            ("text.case", Some("camel"))
        );
    }

    #[test]
    fn ordered_puts_favorites_first_and_hides_disabled() {
        let factory: Vec<_> = crate::studio::tools_in(Category::Text)
            .iter()
            .map(|t| ToolRef(t.id.into()))
            .collect();
        assert_eq!(StudioConfig::default().ordered(Category::Text), factory);

        let cfg = StudioConfig {
            // test.info é de Dados: não entra na lista de Texto.
            favorites: vec![
                ToolRef("test.info".into()),
                ToolRef("test.upper#loud".into()),
            ],
            order: BTreeMap::from([(Category::Text, vec!["test.huge".into()])]),
            ..StudioConfig::default()
        };
        assert_eq!(
            only_test(cfg.ordered(Category::Text)),
            vec![
                ToolRef("test.upper#loud".into()),
                ToolRef("test.huge".into()),
                ToolRef("test.upper".into()),
            ]
        );

        let cfg = StudioConfig {
            favorites: vec![
                ToolRef("test.upper#loud".into()),
                ToolRef("test.fail".into()),
            ],
            disabled: vec!["test.upper".into()],
            ..StudioConfig::default()
        };
        // Dev: test.fail (favorita) e test.upper (also_in), mas test.upper está desligada,
        // e a variante dela some junto.
        assert_eq!(
            only_test(cfg.ordered(Category::Dev)),
            vec![ToolRef("test.fail".into())]
        );
        // Favorita da ferramenta inteira não repete mais embaixo.
        let cfg = StudioConfig {
            favorites: vec![ToolRef("test.huge".into())],
            ..StudioConfig::default()
        };
        let text = only_test(cfg.ordered(Category::Text));
        assert_eq!(text.first(), Some(&ToolRef("test.huge".into())));
        assert_eq!(
            text.iter().filter(|r| r.0 == "test.huge").count(),
            1,
            "{text:?}"
        );
    }

    #[test]
    fn values_for_overrides_factory_defaults() {
        let upper = crate::studio::tool("test.upper").expect("ferramenta de teste");
        let cfg = StudioConfig::default();
        assert_eq!(cfg.values_for(upper), upper.default_values());

        let mut mine = OptionValues::new();
        mine.insert("suffix".into(), OptionValue::Text("?".into()));
        mine.insert("repeat".into(), OptionValue::Number(3));
        let cfg = StudioConfig {
            defaults: BTreeMap::from([("test.upper".to_string(), mine)]),
            ..StudioConfig::default()
        };
        let values = cfg.values_for(upper);
        assert_eq!(values["suffix"], OptionValue::Text("?".into()));
        assert_eq!(values["repeat"], OptionValue::Number(3));
        assert_eq!(values["mode"], OptionValue::Text("upper".into()));
        assert_eq!(values["trim"], OptionValue::Bool(false));
    }

    #[test]
    fn toggle_favorite_and_lookups() {
        let mut cfg = sample();
        cfg.toggle_favorite(ToolRef("test.info".into()));
        assert_eq!(cfg.favorites, vec![ToolRef("test.upper#loud".into())]);
        cfg.toggle_favorite(ToolRef("test.huge".into()));
        assert_eq!(cfg.favorites.last(), Some(&ToolRef("test.huge".into())));
        assert_eq!(
            cfg.recipe("Gritar e contar").map(|r| r.steps.len()),
            Some(2)
        );
        assert!(cfg.recipe("Outra").is_none());
        assert_eq!(cfg.set("Do dia a dia").map(|s| s.tools.len()), Some(2));
        assert!(cfg.set("Outro").is_none());
    }

    #[test]
    fn load_and_save_files() {
        let dir = std::env::temp_dir().join(format!(
            "toolbox-studio-config-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        // Sem arquivo: padrão, sem aviso.
        let (cfg, warnings) = load(&dir);
        assert_eq!(cfg, StudioConfig::default());
        assert!(warnings.is_empty());

        save(&dir, &sample()).expect("salva");
        let (cfg, warnings) = load(&dir);
        assert_eq!(cfg, sample());
        assert!(warnings.is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(STUDIO_FILE))
                .expect("arquivo")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // Nenhum temporário sobra na pasta.
        let names: Vec<_> = std::fs::read_dir(&dir)
            .expect("pasta")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(STUDIO_FILE)]);

        // Arquivo quebrado: padrão e um aviso.
        std::fs::write(dir.join(STUDIO_FILE), "favorites = 3").expect("escreve");
        let (cfg, warnings) = load(&dir);
        assert_eq!(cfg, StudioConfig::default());
        assert_eq!(warnings.len(), 1);

        // Estado da janela.
        assert_eq!(load_state(&dir), StudioState::default());
        let st = StudioState {
            width: 900.0,
            height: 600.0,
            last_tool: Some("test.upper".into()),
        };
        save_state(&dir, &st).expect("salva o estado");
        assert_eq!(load_state(&dir), st);
        std::fs::write(dir.join(STATE_FILE), "width = \"largo\"").expect("escreve");
        assert_eq!(load_state(&dir), StudioState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_never_has_text() {
        let st = StudioState {
            width: 800.0,
            height: 500.0,
            last_tool: Some("test.upper".into()),
        };
        let value: toml::Table = toml::from_str(&st.to_toml()).expect("TOML");
        let mut keys: Vec<_> = value.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["height", "last_tool", "width"]);
        // Campo a mais (ex.: um texto) é recusado, não guardado.
        assert!(toml::from_str::<StudioState>("width = 1.0\ntext = \"x\"").is_err());
    }
}
