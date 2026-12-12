//! Categorias, navegação e prévia do seletor da Órbita.

use eframe::egui::Color32;
use toolbox_core::studio::{
    self, Category, Chain, OptionValues, Recipe, Step, StudioConfig, ToolCtx, ToolOutput, ToolRef,
    ToolSpec, run_tool,
};

use super::rail::{self, Tab};
use super::ring;

pub struct Picker {
    pub cats: Vec<Tab>,
    pub cat: usize,
    pub tool: Vec<usize>,
}

pub fn new(cfg: &StudioConfig, opened_set: Option<&str>) -> Picker {
    let opened_set = opened_set.and_then(|name| cfg.set(name));
    let mut cats = Vec::with_capacity(Category::LEVA1.len() + cfg.sets.len() + 1);
    // Abrir pela pílula dá acesso ao conjunto mesmo quando ele fica fora da lista fixa.
    if let Some(set) = opened_set.filter(|set| !set.in_picker) {
        cats.push(Tab::Set(set.name.clone()));
    }
    cats.push(Tab::Favorites);
    cats.extend(
        Category::LEVA1
            .into_iter()
            .filter(|category| !cfg.hidden_categories.contains(category))
            .map(Tab::Category),
    );
    cats.extend(
        cfg.sets
            .iter()
            .filter(|set| set.in_picker)
            .map(|set| Tab::Set(set.name.clone())),
    );
    if !cfg.recipes.is_empty() {
        cats.push(Tab::Recipes);
    }

    let cat = opened_set
        .and_then(|set| {
            cats.iter()
                .position(|tab| matches!(tab, Tab::Set(name) if name == &set.name))
        })
        .unwrap_or_else(|| {
            // Sem favoritas, começa na aba seguinte, se houver alguma.
            usize::from(tools(cfg, &Tab::Favorites).is_empty()).min(cats.len() - 1)
        });
    let tool = vec![0; cats.len()];
    Picker { cats, cat, tool }
}

pub fn tools(cfg: &StudioConfig, tab: &Tab) -> Vec<ToolRef> {
    match tab {
        Tab::Category(category) => {
            // Usa a ordem da categoria sem a promoção de favoritas feita por `ordered`.
            let category_cfg = StudioConfig {
                order: cfg.order.clone(),
                disabled: cfg.disabled.clone(),
                ..StudioConfig::default()
            };
            category_cfg.ordered(*category)
        }
        _ => rail::refs(cfg, tab),
    }
}

pub fn appearance<'a>(
    cfg: &'a StudioConfig,
    tab: &'a Tab,
    accent: Color32,
) -> (&'a str, Color32, Option<&'a str>) {
    match tab {
        Tab::Favorites => ("Favoritas", ring::category_color(None, accent), None),
        Tab::Recipes => ("Receitas", ring::category_color(None, accent), None),
        Tab::Category(category) => (
            category.label(),
            ring::category_color(Some(*category), accent),
            None,
        ),
        Tab::Set(name) => {
            let set = cfg.set(name);
            let color = set
                .and_then(|set| set.accent())
                .map_or(accent, |rgb| Color32::from_rgb(rgb.r, rgb.g, rgb.b));
            (name, color, set.and_then(|set| set.icon.as_deref()))
        }
    }
}

impl Picker {
    /// Recria as categorias, conservando o foco das que continuam disponíveis.
    pub fn sync_sets(&mut self, cfg: &StudioConfig, opened_set: Option<&str>) {
        let mut next = new(cfg, opened_set);
        for (index, tab) in next.cats.iter().enumerate() {
            if let Some(previous) = self.cats.iter().position(|old| old == tab) {
                let max = tools(cfg, tab).len().saturating_sub(1);
                next.tool[index] = self.tool[previous].min(max);
                if previous == self.cat {
                    next.cat = index;
                }
            }
        }
        *self = next;
    }

    pub fn step_tool(&mut self, len: usize, steps: i32) {
        if let Some(index) = self.tool.get_mut(self.cat) {
            *index = index
                .saturating_add_signed(steps as isize)
                .min(len.saturating_sub(1));
        }
    }

    pub fn step_cat(&mut self, steps: i32) {
        self.cat = self
            .cat
            .saturating_add_signed(steps as isize)
            .min(self.cats.len().saturating_sub(1));
    }

    pub fn focused(&self, cfg: &StudioConfig) -> Option<ToolRef> {
        let tab = self.cats.get(self.cat)?;
        let index = *self.tool.get(self.cat)?;
        tools(cfg, tab).into_iter().nth(index)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Preview {
    Text { before: String, after: String },
    Big,
    Manual,
    Error(String),
    Empty,
}

pub fn preview(spec: &ToolSpec, values: &OptionValues, input: &str, live_limit: usize) -> Preview {
    if spec.is_manual() {
        return Preview::Manual;
    }
    if input.is_empty() {
        return Preview::Empty;
    }
    if input.len() > live_limit {
        return Preview::Big;
    }

    let output = run_tool(spec, &ToolCtx::system(input), input, values);
    let after = match &output {
        Ok(ToolOutput::Text(text)) => text,
        // Relatórios, tabelas, árvores e diferenças preservam o texto na cadeia.
        Ok(_) => input,
        Err(error) => return Preview::Error(excerpt(&error.message(), 80)),
    };
    Preview::Text {
        before: excerpt(input, 90),
        after: excerpt(after, 90),
    }
}

/// O que o seletor escreve num item: ícone, nome e descrição.
pub fn card_info(cfg: &StudioConfig, reference: &ToolRef) -> Option<(String, String, String)> {
    if let Some(name) = reference.recipe_name() {
        let steps: Vec<&str> = cfg
            .recipe(name)?
            .steps
            .iter()
            .filter_map(|step| match step {
                Step::Tool { id, .. } => studio::tool(id).map(|spec| spec.name),
                Step::Manual { .. } => None,
            })
            .collect();
        return Some(("»".into(), name.to_owned(), steps.join(" › ")));
    }
    let spec = reference.resolve()?;
    let (icon, name) = reference
        .variant()
        .and_then(|id| spec.variants.iter().find(|variant| variant.id == id))
        .map_or((spec.icon, spec.name), |variant| {
            (variant.icon, variant.label)
        });
    Some((icon.into(), name.into(), spec.description.into()))
}

/// Prévia da receita inteira, com o mesmo limite de texto grande das ferramentas.
pub fn preview_recipe(
    recipe: &Recipe,
    input: &str,
    second: Option<&str>,
    live_limit: usize,
) -> Preview {
    if input.is_empty() {
        return Preview::Empty;
    }
    if input.len() > live_limit {
        return Preview::Big;
    }
    let mut chain = Chain::new(input.to_owned());
    chain.set_clock(
        studio::run_ctx_fns().0,
        toolbox_linux::localtime::utc_offset,
    );
    chain.set_second(second.map(str::to_owned));
    for step in &recipe.steps {
        if let Step::Tool { id, values } = step {
            chain.append_tool(id, values.clone());
        }
    }
    let error = (0..chain.steps().len())
        .find_map(|i| chain.state(i).and_then(|state| state.error.as_ref()));
    if let Some(error) = error {
        return Preview::Error(excerpt(&error.message(), 80));
    }
    if chain.first_waiting().is_some() {
        return Preview::Manual;
    }
    Preview::Text {
        before: excerpt(input, 90),
        after: excerpt(chain.result(), 90),
    }
}

/// Limita a duas linhas e reserva espaço para as reticências quando houver corte.
fn excerpt(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut chars = text.char_indices();
    let mut truncated = false;
    let mut prefix = text;
    if let Some((end, _)) = chars.nth(max_chars.saturating_sub(1))
        && chars.next().is_some()
    {
        truncated = true;
        prefix = &text[..end];
    }
    if let Some((end, _)) = prefix.match_indices('\n').nth(1) {
        truncated |= end + 1 < prefix.len();
        prefix = prefix[..end].trim_end_matches('\r');
    }
    if truncated {
        format!("{}…", prefix.trim_end_matches(['\r', '\n']))
    } else {
        prefix.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toolbox_core::studio::{Recipe, Step, ToolError, ToolSet, tool, tools_in};

    fn tool_ref(id: &str) -> ToolRef {
        ToolRef(id.into())
    }

    #[test]
    fn sets_in_picker_after_data_in_order() {
        let (cfg, _) = StudioConfig::parse(
            "[[sets]]\nname = 'Zeta'\ntools = ['dev.json#format']\n\
             [[sets]]\nname = 'Alfa'\ntools = ['text.sort']",
        )
        .unwrap();
        let picker = new(&cfg, None);
        assert_eq!(
            &picker.cats[3..],
            [
                Tab::Category(Category::Data),
                Tab::Set("Zeta".into()),
                Tab::Set("Alfa".into()),
            ]
        );
        assert_eq!(tools(&cfg, &picker.cats[4]), [tool_ref("dev.json#format")]);
    }

    #[test]
    fn hidden_set_not_in_picker_but_opens_by_pill() {
        let (cfg, _) = StudioConfig::parse(
            "[[sets]]\nname = 'Oculto'\ntools = ['text.clean']\nin_picker = false",
        )
        .unwrap();
        let hidden = Tab::Set("Oculto".into());
        assert!(!new(&cfg, None).cats.contains(&hidden));
        let picker = new(&cfg, Some("Oculto"));
        assert_eq!(picker.cats[picker.cat], hidden);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("text.clean")));
    }

    #[test]
    fn visible_set_stays_after_data_when_selected_by_pill() {
        let cfg = StudioConfig {
            favorites: vec![tool_ref("text.sort")],
            disabled: vec!["text.clean".into()],
            sets: vec![ToolSet::new(
                "Meu conjunto",
                vec![
                    tool_ref("text.clean"),
                    tool_ref("dev.json#format"),
                    tool_ref("text.case#camel"),
                ],
            )],
            ..StudioConfig::default()
        };
        let picker = new(&cfg, Some("Meu conjunto"));
        assert_eq!(
            picker.cats,
            [
                Tab::Favorites,
                Tab::Category(Category::Text),
                Tab::Category(Category::Dev),
                Tab::Category(Category::Data),
                Tab::Set("Meu conjunto".into()),
            ]
        );
        assert_eq!(picker.cat, 4);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("dev.json#format")));
    }

    #[test]
    fn starts_on_favorites_or_text_when_empty() {
        let mut cfg = StudioConfig::default();
        let picker = new(&cfg, None);
        assert_eq!(picker.cats[picker.cat], Tab::Category(Category::Text));

        cfg.favorites = vec![tool_ref("text.sort"), tool_ref("dev.json#format")];
        cfg.disabled.push("text.sort".into());
        let picker = new(&cfg, None);
        assert_eq!(picker.cats[picker.cat], Tab::Favorites);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("dev.json#format")));

        cfg.disabled.push("dev.json".into());
        let picker = new(&cfg, None);
        assert_eq!(picker.cats[picker.cat], Tab::Category(Category::Text));
    }

    #[test]
    fn missing_set_is_skipped_in_picker() {
        let mut cfg = StudioConfig::default();
        let picker = new(&cfg, Some("Conjunto apagado"));
        assert_eq!(picker.cats[0], Tab::Favorites);
        assert_eq!(picker.cats[picker.cat], Tab::Category(Category::Text));

        cfg.favorites.push(tool_ref("text.case#camel"));
        let picker = new(&cfg, Some("Conjunto apagado"));
        assert_eq!(picker.cats[picker.cat], Tab::Favorites);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("text.case#camel")));
    }

    #[test]
    fn category_tools_do_not_repeat_favorites_first() {
        let tab = Tab::Category(Category::Text);
        let mut cfg = StudioConfig {
            disabled: vec!["text.clean".into()],
            ..StudioConfig::default()
        };
        cfg.order.insert(Category::Text, vec!["text.case".into()]);
        let in_order = cfg.ordered(Category::Text);
        assert_eq!(in_order[0], tool_ref("text.case"));

        cfg.favorites = vec![
            tool_ref("text.sort"),
            tool_ref("text.case#camel"),
            tool_ref("dev.json"),
            tool_ref("text.clean"),
        ];
        assert_eq!(tools(&cfg, &tab), in_order);
        assert_eq!(
            tools(&cfg, &Tab::Favorites),
            [
                tool_ref("text.sort"),
                tool_ref("text.case#camel"),
                tool_ref("dev.json"),
            ]
        );
    }

    #[test]
    fn hidden_category_not_in_picker() {
        let cfg = StudioConfig {
            hidden_categories: vec![Category::Text],
            ..StudioConfig::default()
        };
        let picker = new(&cfg, None);
        assert_eq!(
            picker.cats,
            [
                Tab::Favorites,
                Tab::Category(Category::Dev),
                Tab::Category(Category::Data),
            ]
        );
        assert_eq!(picker.cats[picker.cat], Tab::Category(Category::Dev));
    }

    #[test]
    fn all_hidden_shows_favorites_and_sets() {
        let mut cfg = StudioConfig {
            hidden_categories: Category::LEVA1.to_vec(),
            sets: vec![ToolSet::new("Meu", vec![tool_ref("text.clean")])],
            ..StudioConfig::default()
        };
        let picker = new(&cfg, None);
        assert_eq!(picker.cats, [Tab::Favorites, Tab::Set("Meu".into())]);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("text.clean")));

        cfg.favorites = vec![tool_ref("text.sort")];
        let picker = new(&cfg, None);
        assert_eq!(picker.cats[picker.cat], Tab::Favorites);
        assert_eq!(picker.focused(&cfg), Some(tool_ref("text.sort")));
    }

    fn recipe(name: &str, ids: &[&str]) -> Recipe {
        Recipe {
            name: name.into(),
            steps: ids
                .iter()
                .map(|id| Step::Tool {
                    id: (*id).into(),
                    values: tool(id).unwrap().default_values(),
                })
                .collect(),
        }
    }

    #[test]
    fn saved_recipe_appears_in_picker() {
        let cfg = StudioConfig {
            recipes: vec![recipe("Limpa", &["text.clean", "text.sort"])],
            sets: vec![ToolSet::new("Meu", vec![ToolRef::recipe("Limpa")])],
            ..StudioConfig::default()
        };
        let picker = new(&cfg, None);
        assert_eq!(picker.cats.last(), Some(&Tab::Recipes));
        assert_eq!(tools(&cfg, &Tab::Recipes), [ToolRef::recipe("Limpa")]);
        assert_eq!(
            tools(&cfg, &Tab::Set("Meu".into())),
            [ToolRef::recipe("Limpa")]
        );
    }

    #[test]
    fn recipe_category_hidden_when_no_recipes() {
        let cfg = StudioConfig {
            sets: vec![ToolSet::new("Meu", vec![ToolRef::recipe("Sumiu")])],
            ..StudioConfig::default()
        };
        assert!(!new(&cfg, None).cats.contains(&Tab::Recipes));
        assert!(tools(&cfg, &Tab::Set("Meu".into())).is_empty());
    }

    #[test]
    fn recipe_preview_runs_every_step_within_the_limit() {
        let two = recipe("Dois", &["text.clean", "text.sort"]);
        let input = "  b  \n  a  ";
        let Preview::Text { after, .. } = preview_recipe(&two, input, None, input.len()) else {
            panic!("a receita deveria produzir texto");
        };
        assert_eq!(after, "a\nb");
        assert_eq!(
            preview_recipe(&two, input, None, input.len() - 1),
            Preview::Big
        );
        assert_eq!(preview_recipe(&two, "", None, 10), Preview::Empty);
        // Passo que espera a pessoa (IA) nunca roda na prévia.
        let ai = recipe("IA", &["ai.ask"]);
        assert_eq!(preview_recipe(&ai, input, None, 100), Preview::Manual);
    }

    #[test]
    fn step_tool_clamps_at_ends() {
        let mut picker = new(&StudioConfig::default(), None);
        picker.step_tool(8, -1);
        assert_eq!(picker.tool[picker.cat], 0);
        picker.step_tool(8, 20);
        assert_eq!(picker.tool[picker.cat], 7);
        picker.step_tool(8, i32::MIN);
        assert_eq!(picker.tool[picker.cat], 0);
    }

    #[test]
    fn step_cat_remembers_tool_per_category() {
        let cfg = StudioConfig::default();
        let mut picker = new(&cfg, None);
        let text = picker.cat;
        picker.step_tool(8, 2);
        let text_tool = picker.focused(&cfg).unwrap();
        picker.step_cat(1);
        let dev = picker.cat;
        picker.step_tool(8, 5);
        picker.step_cat(-1);
        assert_eq!(picker.cat, text);
        assert_eq!(picker.focused(&cfg), Some(text_tool));
        picker.step_cat(1);
        assert_eq!(picker.cat, dev);
        assert_eq!(picker.tool[dev], 5);
        picker.step_cat(i32::MIN);
        assert_eq!(picker.cat, 0);
        picker.step_cat(i32::MAX);
        assert_eq!(picker.cat, picker.cats.len() - 1);
    }

    #[test]
    fn empty_category_has_no_focus() {
        let cfg = StudioConfig {
            disabled: tools_in(Category::Text)
                .iter()
                .map(|spec| spec.id.to_owned())
                .collect(),
            ..StudioConfig::default()
        };
        let mut picker = new(&cfg, None);
        assert_eq!(picker.cats[picker.cat], Tab::Category(Category::Text));
        picker.step_tool(0, 10);
        assert_eq!(picker.tool[picker.cat], 0);
        assert_eq!(picker.focused(&cfg), None);
        picker.step_cat(-1);
        assert_eq!(picker.cats[picker.cat], Tab::Favorites);
        assert_eq!(picker.focused(&cfg), None);
    }

    #[test]
    fn preview_formats_json() {
        let json = tool("dev.json").unwrap();
        let input = r#"{"b":1,"a":2}"#;
        let Preview::Text { before, after } =
            preview(json, &json.default_values(), input, input.len())
        else {
            panic!("a formatação deveria produzir texto");
        };
        assert_eq!(before, input);
        assert!(after.starts_with("{\n  \""));
        assert!(after.ends_with('…'));
        assert_eq!(after.lines().count(), 2);
    }

    #[test]
    fn preview_limits_unicode_to_90_characters() {
        let json = tool("dev.json").unwrap();
        let input = format!("\"{}\"", "é".repeat(100));
        let Preview::Text { before, after } =
            preview(json, &json.default_values(), &input, input.len())
        else {
            panic!("a formatação deveria produzir texto");
        };
        for text in [before, after] {
            assert_eq!(text.chars().count(), 90);
            assert_eq!(text, format!("\"{}…", "é".repeat(88)));
        }
    }

    #[test]
    fn preview_big_text() {
        let json = ToolSpec {
            run: |_, _, _| panic!("a ferramenta não deve rodar acima do limite"),
            ..*tool("dev.json").unwrap()
        };
        assert_eq!(
            preview(&json, &json.default_values(), "\"é\"", 3),
            Preview::Big
        );
    }

    #[test]
    fn preview_error_is_short() {
        let json = tool("dev.json").unwrap();
        let Preview::Error(message) = preview(json, &json.default_values(), "{", 100) else {
            panic!("o JSON inválido deveria produzir um erro");
        };
        assert!(!message.is_empty());
        assert!(message.chars().count() <= 80);

        let long_error = ToolSpec {
            run: |_, _, _| {
                Err(ToolError::Invalid {
                    message: "á".repeat(100),
                })
            },
            ..*json
        };
        assert_eq!(
            preview(&long_error, &long_error.default_values(), "{", 100),
            Preview::Error(format!("{}…", "á".repeat(79)))
        );
    }

    #[test]
    fn preview_empty_input() {
        let json = ToolSpec {
            run: |_, _, _| panic!("a ferramenta não deve rodar com entrada vazia"),
            ..*tool("dev.json").unwrap()
        };
        assert_eq!(
            preview(&json, &json.default_values(), "", 0),
            Preview::Empty
        );
    }

    #[test]
    fn excerpt_zero_is_safe() {
        assert_eq!(excerpt("", 0), "");
        assert_eq!(excerpt("ação\nsegundo verso", 0), "");
    }
}
