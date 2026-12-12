//! Serviço D-Bus do KRunner (`org.kde.krunner1`) em `org.toolbox.krunner`, objeto `/runner`.
//! O Plasma o descobre pelo `.desktop` em `~/.local/share/krunner/dbusplugins/`.
//!
//! Só o barramento de sessão do usuário. A busca digitada nunca vai para o log. Sem chamada
//! do KRunner, nada acorda aqui.

use std::collections::HashMap;
use std::io;
use std::sync::Arc;

use zbus::blocking::{Connection, connection::Builder};
use zbus::zvariant::{OwnedValue, Str};

const SERVICE: &str = "org.toolbox.krunner";
const PATH: &str = "/runner";
/// Maior busca atendida, em bytes: acima disso não é um nome de ação.
const MAX_QUERY: usize = 128;

/// Um resultado a mostrar.
#[derive(Debug, Clone, PartialEq)]
pub struct RunnerMatch {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub icon: String,
    /// De 0 a 1.
    pub relevance: f64,
}

/// Quem responde às buscas. `run` não pode demorar: roda na thread do D-Bus.
pub trait Runner: Send + Sync + 'static {
    fn matches(&self, query: &str) -> Vec<RunnerMatch>;
    fn run(&self, id: &str);
}

/// `(id, texto, ícone, relevância da categoria, relevância, propriedades)`.
type WireMatch = (
    String,
    String,
    String,
    i32,
    f64,
    HashMap<String, OwnedValue>,
);

fn wire(m: RunnerMatch) -> WireMatch {
    let text = |s: &str| OwnedValue::from(Str::from(s.to_owned()));
    let properties = HashMap::from([
        ("subtext".to_owned(), text(&m.subtitle)),
        ("category".to_owned(), text("ToolBox")),
    ]);
    let category = (m.relevance.clamp(0.0, 1.0) * 100.0) as i32;
    (m.id, m.title, m.icon, category, m.relevance, properties)
}

struct Interface(Arc<dyn Runner>);

#[zbus::interface(name = "org.kde.krunner1")]
impl Interface {
    #[zbus(name = "Match")]
    fn find(&self, query: &str) -> Vec<WireMatch> {
        if query.len() > MAX_QUERY {
            return Vec::new();
        }
        self.0.matches(query).into_iter().map(wire).collect()
    }

    /// Sem ações extras por resultado.
    fn actions(&self) -> Vec<(String, String, String)> {
        Vec::new()
    }

    fn run(&self, match_id: &str, _action_id: &str) {
        self.0.run(match_id);
    }
}

/// O serviço fica no ar enquanto este valor viver.
#[derive(Debug)]
pub struct KrunnerHandle(#[allow(dead_code, reason = "só mantém a conexão viva")] Connection);

impl KrunnerHandle {
    pub fn spawn(runner: Arc<dyn Runner>) -> io::Result<Self> {
        let connect = || -> zbus::Result<Connection> {
            Builder::session()?
                .serve_at(PATH, Interface(runner))?
                .name(SERVICE)?
                .build()
        };
        connect().map(Self).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Type;

    #[test]
    fn match_reply_has_the_krunner_signature() {
        assert_eq!(Vec::<WireMatch>::SIGNATURE.to_string(), "a(sssida{sv})");
        let (id, title, _, category, relevance, properties) = wire(RunnerMatch {
            id: "studio:text.case".into(),
            title: "Caixa".into(),
            subtitle: "ToolBox · ação".into(),
            icon: "x".into(),
            relevance: 0.9,
        });
        assert_eq!((id.as_str(), title.as_str()), ("studio:text.case", "Caixa"));
        assert_eq!((category, relevance), (90, 0.9));
        assert!(properties.contains_key("subtext"));
    }
}
