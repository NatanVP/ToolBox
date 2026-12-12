//! Categorias do seletor e referências de ferramentas das listas do Estúdio.

use toolbox_core::studio::{Category, StudioConfig, ToolRef};

/// Categoria ou lista de ferramentas do seletor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    Favorites,
    Category(Category),
    /// Um conjunto fixo no seletor ou aberto por pílula.
    Set(String),
    /// As receitas salvas.
    Recipes,
}

/// O que a aba mostra, na ordem: favoritas; categoria (favoritas dela primeiro, depois a
/// ordem própria e a de fábrica, sem as desligadas); conjunto, na ordem dele.
pub fn refs(cfg: &StudioConfig, tab: &Tab) -> Vec<ToolRef> {
    let enabled = |r: &ToolRef| !cfg.disabled.iter().any(|d| d == r.tool_id());
    match tab {
        Tab::Favorites => cfg
            .favorites
            .iter()
            .filter(|r| enabled(r))
            .cloned()
            .collect(),
        Tab::Category(c) => cfg.ordered(*c),
        Tab::Set(name) => cfg
            .set(name)
            .map(|s| {
                s.tools
                    .iter()
                    .filter(|r| match r.recipe_name() {
                        Some(name) => cfg.recipe(name).is_some(),
                        None => enabled(r),
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
        Tab::Recipes => cfg
            .recipes
            .iter()
            .map(|recipe| ToolRef::recipe(&recipe.name))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rail_orders_favorites_then_custom_order() {
        let cfg = StudioConfig {
            favorites: vec![
                ToolRef("text.sort".into()),
                ToolRef("text.case#camel".into()),
            ],
            ..StudioConfig::default()
        };
        let list = refs(&cfg, &Tab::Category(Category::Text));
        assert_eq!(&list[..2], &cfg.favorites);
        assert!(list.len() > 5);
        assert_eq!(refs(&cfg, &Tab::Favorites).len(), 2);
    }
}
