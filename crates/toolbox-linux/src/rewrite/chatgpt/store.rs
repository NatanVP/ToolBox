//! Registros do login ChatGPT. Só no Secret Service (nunca em arquivo, nunca em log), em dois
//! itens com atributos `application = toolbox`, `toolbox-kind = chatgpt-…`:
//!
//! - **registro** (`chatgpt-registration`): identidade do host (`ext_agent_host_id`, opaca e
//!   persistente), o `client_id` emitido no registro dinâmico, o `sub` validado e o e-mail
//!   (para `login_hint`) e o aceite do usuário de mandar o texto ditado à OpenAI (`consent_at`,
//!   dado no `toolboxd chatgpt login`). Sobrevive ao logout, como pede a documentação SIWC; o
//!   logout só apaga o aceite.
//! - **sessão** (`chatgpt-session`): ID token, access token, refresh token rotativo, validade e
//!   escopos concedidos. Apagada no logout ou quando a renovação se torna impossível.

use std::sync::Mutex;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::rewrite::secrets::{Connect, Secret, SecretError, SecretServiceClient, Unlock};

use super::oauth::PLAN_SCOPE;

/// Item do armazenamento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    Registration,
    Session,
}

impl Slot {
    fn kind(self) -> &'static str {
        match self {
            Slot::Registration => "chatgpt-registration",
            Slot::Session => "chatgpt-session",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Slot::Registration => "ToolBox: registro do Sign in with ChatGPT",
            Slot::Session => "ToolBox: sessão do Sign in with ChatGPT",
        }
    }
}

/// Onde os registros ficam. Produção: [`SecretServiceStore`]; testes: [`MemoryStore`].
pub trait CredentialStore: Send + Sync {
    fn load(&self, slot: Slot) -> Result<Option<Secret>, SecretError>;
    fn save(&self, slot: Slot, value: &Secret) -> Result<(), SecretError>;
    fn delete(&self, slot: Slot) -> Result<(), SecretError>;
}

/// Secret Service do usuário, com uma conexão por operação.
#[derive(Debug, Clone, Copy)]
pub struct SecretServiceStore {
    pub unlock: Unlock,
    pub connect: Connect,
}

impl SecretServiceStore {
    /// Daemon e `doctor`: sem diálogo, sem ativar o serviço e com prazo curto por chamada.
    pub fn background() -> Self {
        Self {
            unlock: Unlock::Never,
            connect: Connect::BACKGROUND,
        }
    }

    /// CLI interativa: pode mostrar o diálogo de desbloqueio até `timeout`.
    pub fn interactive(timeout: std::time::Duration) -> Self {
        Self {
            unlock: Unlock::Prompt(timeout),
            connect: Connect::INTERACTIVE,
        }
    }

    fn attributes(slot: Slot) -> [(&'static str, &'static str); 1] {
        [("toolbox-kind", slot.kind())]
    }
}

impl CredentialStore for SecretServiceStore {
    fn load(&self, slot: Slot) -> Result<Option<Secret>, SecretError> {
        SecretServiceClient::connect(self.connect)?.lookup(&Self::attributes(slot), self.unlock)
    }

    fn save(&self, slot: Slot, value: &Secret) -> Result<(), SecretError> {
        SecretServiceClient::connect(self.connect)?.store(
            slot.label(),
            &Self::attributes(slot),
            value,
            self.unlock,
        )
    }

    fn delete(&self, slot: Slot) -> Result<(), SecretError> {
        SecretServiceClient::connect(self.connect)?
            .delete(&Self::attributes(slot), self.unlock)
            .map(drop)
    }
}

/// Armazenamento em memória (testes).
#[derive(Debug, Default)]
pub struct MemoryStore {
    items: Mutex<std::collections::HashMap<Slot, Secret>>,
}

impl CredentialStore for MemoryStore {
    fn load(&self, slot: Slot) -> Result<Option<Secret>, SecretError> {
        Ok(self
            .items
            .lock()
            .map_err(|_| SecretError::Unavailable)?
            .get(&slot)
            .cloned())
    }

    fn save(&self, slot: Slot, value: &Secret) -> Result<(), SecretError> {
        self.items
            .lock()
            .map_err(|_| SecretError::Unavailable)?
            .insert(slot, value.clone());
        Ok(())
    }

    fn delete(&self, slot: Slot) -> Result<(), SecretError> {
        self.items
            .lock()
            .map_err(|_| SecretError::Unavailable)?
            .remove(&slot);
        Ok(())
    }
}

/// Registro deste host. `client_id` só existe depois do primeiro login concluído.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Quando (segundos Unix) o usuário aceitou, no `toolboxd chatgpt login`, que o texto ditado
    /// vá para a OpenAI pela conta dele. Apagado no logout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_at: Option<u64>,
}

/// Sessão renovável. `Debug` nunca mostra os tokens (são [`Secret`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub client_id: String,
    pub subject: String,
    pub id_token: Secret,
    pub access_token: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<Secret>,
    /// Validade do access token, em segundos Unix.
    pub expires_at: u64,
    /// Escopos concedidos pelo servidor (não os pedidos).
    pub scopes: Vec<String>,
}

impl Session {
    /// O servidor concedeu o uso do plano ChatGPT?
    pub fn plan_enabled(&self) -> bool {
        self.scopes.iter().any(|s| s == PLAN_SCOPE)
    }
}

/// Lê e desserializa um registro. JSON inválido vira erro sem citar o conteúdo.
pub fn load<T: DeserializeOwned>(
    store: &dyn CredentialStore,
    slot: Slot,
) -> Result<Option<T>, SecretError> {
    let Some(secret) = store.load(slot)? else {
        return Ok(None);
    };
    serde_json::from_str(secret.expose())
        .map(Some)
        .map_err(|_| SecretError::Io(format!("registro {} inválido", slot.kind())))
}

pub fn save<T: Serialize>(
    store: &dyn CredentialStore,
    slot: Slot,
    value: &T,
) -> Result<(), SecretError> {
    let json = serde_json::to_string(value)
        .map_err(|_| SecretError::Io("falha ao serializar o registro".into()))?;
    store.save(slot, &Secret::new(json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_roundtrip_keeps_tokens_out_of_debug() {
        let store = MemoryStore::default();
        let session = Session {
            client_id: "oaiapp_1".into(),
            subject: "user-1".into(),
            id_token: Secret::new("id-token-secreto".into()),
            access_token: Secret::new("access-secreto".into()),
            refresh_token: Some(Secret::new("refresh-secreto".into())),
            expires_at: 10,
            scopes: vec!["openid".into(), PLAN_SCOPE.into()],
        };
        save(&store, Slot::Session, &session).expect("grava");
        let back: Session = load(&store, Slot::Session).expect("lê").expect("existe");
        assert_eq!(back, session);
        assert!(back.plan_enabled());
        let debug = format!("{back:?}");
        assert!(!debug.contains("secreto"), "{debug}");
        store.delete(Slot::Session).expect("apaga");
        assert!(
            load::<Session>(&store, Slot::Session)
                .expect("lê")
                .is_none()
        );
        store
            .save(Slot::Registration, &Secret::new("{quebrado".into()))
            .expect("grava");
        let err = load::<Registration>(&store, Slot::Registration).expect_err("inválido");
        assert!(!err.to_string().contains("quebrado"));
    }
}
