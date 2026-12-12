//! Segredos dos provedores de reescrita (chaves de API). Nunca no `config.toml`:
//! lá fica só o nome. O valor nunca vai para log, `Debug` ou mensagem de erro.
//!
//! Chaves de API: arquivo `~/.config/toolbox/secrets.toml` com permissão 0600, no formato
//! `nome = "valor"`. Tokens do login ChatGPT: só no Secret Service (KWallet no Plasma 6), pelo
//! [`SecretServiceClient`] (D-Bus com zbus bloqueante), nunca em arquivo.

use std::{
    fmt,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// Tamanho máximo do arquivo de segredos.
const MAX_SECRETS_BYTES: u64 = 64 * 1024;

/// Valor secreto. `Debug` não mostra o conteúdo e o `Drop` zera os bytes.
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0).into_bytes());
    }
}

/// Zera os bytes antes de devolvê-los ao alocador. Melhor esforço, sem a crate `zeroize`:
/// `black_box` impede o compilador de remover as escritas num buffer que vai ser liberado.
/// Cópias feitas antes (realocação, buffers internos do parser TOML) não são alcançadas;
/// por isso a leitura reserva o buffer inteiro de uma vez.
fn wipe(mut bytes: Vec<u8>) {
    bytes.iter_mut().for_each(|b| *b = 0);
    std::hint::black_box(&bytes);
}

/// Zera todas as strings de uma tabela TOML (as outras chaves do arquivo também são segredos).
fn wipe_table(table: toml::Table) {
    for (_, value) in table {
        wipe_value(value);
    }
}

fn wipe_value(value: toml::Value) {
    match value {
        toml::Value::String(s) => wipe(s.into_bytes()),
        toml::Value::Array(items) => items.into_iter().for_each(wipe_value),
        toml::Value::Table(table) => wipe_table(table),
        _ => {}
    }
}

/// Erros sem o valor do segredo (só o nome, quando ajuda o usuário).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// O armazenamento não existe ou não responde.
    Unavailable,
    /// O arquivo pode ser lido por outros usuários, ou não é do usuário.
    InsecurePermissions(PathBuf),
    /// Arquivo inválido (TOML, tamanho, valor não textual).
    Invalid(PathBuf),
    Io(String),
    /// Secret Service trancado e sem permissão para mostrar o diálogo de desbloqueio.
    Locked,
    /// O usuário recusou (ou deixou expirar) o diálogo do Secret Service.
    Dismissed,
    /// O Secret Service não tem coleção padrão (carteira) onde gravar.
    NoCollection,
}

impl SecretError {
    /// A carteira não respondeu agora (serviço sem dono, prazo, E/S, trancada ou desbloqueio
    /// recusado): o segredo pode existir, então isso não é "falta login".
    pub fn is_wallet_unavailable(&self) -> bool {
        matches!(
            self,
            SecretError::Unavailable
                | SecretError::Io(_)
                | SecretError::Locked
                | SecretError::Dismissed
        )
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecretError::Unavailable => f.write_str("armazenamento de segredos indisponível"),
            SecretError::InsecurePermissions(p) => write!(
                f,
                "{} precisa ser do usuário e ter permissão 0600 (chmod 600)",
                p.display()
            ),
            SecretError::Invalid(p) => write!(f, "{} inválido", p.display()),
            SecretError::Io(e) => write!(f, "falha ao ler segredos: {e}"),
            SecretError::Locked => f.write_str("carteira de senhas trancada"),
            SecretError::Dismissed => {
                f.write_str("desbloqueio da carteira recusado ou sem resposta")
            }
            SecretError::NoCollection => {
                f.write_str("a carteira de senhas não tem coleção padrão (crie uma no KWallet)")
            }
        }
    }
}

impl std::error::Error for SecretError {}

/// Fonte de segredos. `Ok(None)` = o nome não existe nesta fonte.
pub trait SecretSource: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError>;
}

/// `secrets.toml` com permissão 0600 e dono igual ao usuário atual.
#[derive(Debug, Clone)]
pub struct FileSecrets {
    path: PathBuf,
}

impl FileSecrets {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// `$XDG_CONFIG_HOME/toolbox/secrets.toml` ou `~/.config/toolbox/secrets.toml`.
    pub fn default_path() -> Option<PathBuf> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(config.join("toolbox").join("secrets.toml"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Só os metadados, sem ler o conteúdo (diagnóstico): `Ok(None)` = não existe,
    /// `Ok(Some(modo))` = arquivo comum do usuário sem acesso de grupo/outros.
    pub fn check(&self) -> Result<Option<u32>, SecretError> {
        Ok(self.metadata()?.map(|m| m.mode() & 0o7777))
    }

    /// Metadados validados: arquivo comum (não link), do usuário atual, sem bits de grupo/outros.
    fn metadata(&self) -> Result<Option<fs::Metadata>, SecretError> {
        // `symlink_metadata`: um link poderia apontar para o arquivo de outro programa.
        let meta = match fs::symlink_metadata(&self.path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(SecretError::Io(e.kind().to_string())),
        };
        self.validate(&meta)?;
        Ok(Some(meta))
    }

    /// Arquivo comum, do usuário atual, sem bits de grupo/outros.
    fn validate(&self, meta: &fs::Metadata) -> Result<(), SecretError> {
        // SAFETY: geteuid não tem pré-condições e não falha.
        let uid = unsafe { libc::geteuid() };
        if !meta.file_type().is_file() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return Err(SecretError::InsecurePermissions(self.path.clone()));
        }
        Ok(())
    }

    /// Abre com `O_NOFOLLOW` (um link trocado depois da checagem falha com `ELOOP`) e
    /// `O_NONBLOCK` (um FIFO no lugar do arquivo não trava a thread), e valida de novo
    /// pelo `fstat` do próprio descritor: o que é lido é o que foi conferido.
    fn read(&self) -> Result<Option<Secret>, SecretError> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(&self.path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(SecretError::InsecurePermissions(self.path.clone()));
            }
            Err(e) => return Err(SecretError::Io(e.kind().to_string())),
        };
        let meta = file
            .metadata()
            .map_err(|e| SecretError::Io(e.kind().to_string()))?;
        self.validate(&meta)?;
        if meta.len() > MAX_SECRETS_BYTES {
            return Err(SecretError::Invalid(self.path.clone()));
        }
        // Buffer reservado inteiro antes da leitura: sem realocação, sem cópia solta.
        let mut bytes = Vec::with_capacity(MAX_SECRETS_BYTES as usize + 1);
        let read = file.take(MAX_SECRETS_BYTES + 1).read_to_end(&mut bytes);
        if let Err(e) = read {
            wipe(bytes);
            return Err(SecretError::Io(e.kind().to_string()));
        }
        if bytes.len() as u64 > MAX_SECRETS_BYTES {
            wipe(bytes);
            return Err(SecretError::Invalid(self.path.clone()));
        }
        match String::from_utf8(bytes) {
            Ok(text) => Ok(Some(Secret::new(text))),
            Err(e) => {
                wipe(e.into_bytes());
                Err(SecretError::Invalid(self.path.clone()))
            }
        }
    }
}

impl SecretSource for FileSecrets {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        let Some(text) = self.read()? else {
            return Ok(None);
        };
        // O erro do parser pode citar trechos do arquivo: é descartado.
        let mut table: toml::Table =
            toml::from_str(text.expose()).map_err(|_| SecretError::Invalid(self.path.clone()))?;
        // O valor sai da tabela sem cópia; o resto da tabela é zerado.
        let value = table.remove(name);
        wipe_table(table);
        match value {
            None => Ok(None),
            Some(toml::Value::String(value)) if !value.is_empty() => Ok(Some(Secret::new(value))),
            Some(other) => {
                wipe_value(other);
                Err(SecretError::Invalid(self.path.clone()))
            }
        }
    }
}

/// Chaves de API no Secret Service: ainda não. A cadeia passa sempre para o arquivo, porque
/// consultar o Secret Service a cada reescrita poderia abrir o assistente da carteira do KWallet
/// no meio de um ditado. O cliente do Secret Service ([`SecretServiceClient`]) já existe e é
/// usado pelos tokens do login ChatGPT, sempre num contexto em que o usuário espera um diálogo.
#[derive(Debug, Default, Clone, Copy)]
pub struct SecretService;

impl SecretSource for SecretService {
    fn get(&self, _name: &str) -> Result<Option<Secret>, SecretError> {
        Err(SecretError::Unavailable)
    }
}

/// O que fazer com uma coleção ou item trancado no Secret Service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// Nunca mostrar diálogo (daemon, `doctor`): trancado vira [`SecretError::Locked`].
    Never,
    /// Mostrar o diálogo de desbloqueio e esperar a resposta até o prazo (CLI interativa).
    Prompt(std::time::Duration),
}

/// Como conectar ao Secret Service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connect {
    /// Prazo de cada chamada D-Bus (`None` = sem prazo). O daemon usa um prazo curto: um
    /// serviço travado não pode prender a thread do ditado.
    pub method_timeout: Option<std::time::Duration>,
    /// O barramento pode iniciar o serviço (ativação D-Bus)? O daemon não: ativar o kwalletd no
    /// meio de um ditado pode abrir o assistente da carteira e demorar sem prazo. Sem dono do
    /// nome `org.freedesktop.secrets`, a conexão falha com [`SecretError::Unavailable`].
    pub auto_start: bool,
}

impl Connect {
    /// CLI interativa (`toolboxd chatgpt …`): o usuário espera, pode haver ativação e diálogo.
    pub const INTERACTIVE: Connect = Connect {
        method_timeout: None,
        auto_start: true,
    };
    /// Daemon e `doctor`: cada chamada com no máximo 2 s e sem ativação do serviço.
    pub const BACKGROUND: Connect = Connect {
        method_timeout: Some(std::time::Duration::from_secs(2)),
        auto_start: false,
    };
}

/// Cliente mínimo do Secret Service (`org.freedesktop.secrets`, especificação freedesktop 0.2;
/// KWallet no Plasma 6), sobre o barramento de sessão com `zbus` bloqueante.
///
/// Transferência `plain`: o valor atravessa só o barramento de sessão, local e do próprio
/// usuário, como no `secret-tool` e na libsecret sem criptografia de sessão. Todo item leva o
/// atributo `application = toolbox`, somado aos do chamador. Nada aqui registra valores.
pub struct SecretServiceClient {
    conn: zbus::blocking::Connection,
}

impl fmt::Debug for SecretServiceClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretServiceClient")
    }
}

const SS_BUS: &str = "org.freedesktop.secrets";
const SS_PATH: &str = "/org/freedesktop/secrets";
const SS_SERVICE: &str = "org.freedesktop.Secret.Service";
const SS_COLLECTION: &str = "org.freedesktop.Secret.Collection";
const SS_ITEM: &str = "org.freedesktop.Secret.Item";
const SS_SESSION: &str = "org.freedesktop.Secret.Session";
const SS_PROMPT: &str = "org.freedesktop.Secret.Prompt";
/// Atributo comum a todos os itens do ToolBox.
const APP_ATTRIBUTE: (&str, &str) = ("application", "toolbox");

type ObjPath = zbus::zvariant::OwnedObjectPath;
/// `(oayays)`: sessão, parâmetros, valor e tipo de conteúdo.
type WireSecret = (ObjPath, Vec<u8>, Vec<u8>, String);

/// Erro do D-Bus sem detalhes do servidor (a mensagem pode citar o item).
fn bus_error(e: &zbus::Error) -> SecretError {
    match e {
        zbus::Error::MethodError(name, _, _) if name.as_str().ends_with(".IsLocked") => {
            SecretError::Locked
        }
        zbus::Error::MethodError(name, _, _)
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown" =>
        {
            SecretError::Unavailable
        }
        _ => SecretError::Io("Secret Service: falha no D-Bus".into()),
    }
}

/// `/` é o "nenhum objeto" da especificação.
fn is_none_path(path: &ObjPath) -> bool {
    path.as_str() == "/"
}

impl SecretServiceClient {
    /// Conecta ao barramento de sessão. Sem barramento (ou, sem `auto_start`, sem o serviço
    /// já rodando): [`SecretError::Unavailable`].
    pub fn connect(options: Connect) -> Result<Self, SecretError> {
        let mut builder =
            zbus::blocking::connection::Builder::session().map_err(|_| SecretError::Unavailable)?;
        if let Some(timeout) = options.method_timeout {
            builder = builder.method_timeout(timeout);
        }
        let conn = builder.build().map_err(|_| SecretError::Unavailable)?;
        if !options.auto_start {
            // Só fala com um serviço que já existe: `NameHasOwner` não ativa ninguém.
            let dbus =
                zbus::blocking::fdo::DBusProxy::new(&conn).map_err(|_| SecretError::Unavailable)?;
            let name =
                zbus::names::BusName::try_from(SS_BUS).map_err(|_| SecretError::Unavailable)?;
            if !dbus
                .name_has_owner(name)
                .map_err(|_| SecretError::Unavailable)?
            {
                return Err(SecretError::Unavailable);
            }
        }
        Ok(Self { conn })
    }

    /// Cliente sobre uma conexão já aberta (testes com um serviço falso ponto a ponto).
    pub fn with_connection(conn: zbus::blocking::Connection) -> Self {
        Self { conn }
    }

    fn proxy<'a>(
        &'a self,
        path: &'a str,
        iface: &'a str,
    ) -> Result<zbus::blocking::Proxy<'a>, SecretError> {
        zbus::blocking::Proxy::new(&self.conn, SS_BUS, path, iface).map_err(|e| bus_error(&e))
    }

    fn attributes<'a>(
        attributes: &[(&'a str, &'a str)],
    ) -> std::collections::HashMap<&'a str, &'a str> {
        let mut map: std::collections::HashMap<&str, &str> = attributes.iter().copied().collect();
        map.insert(APP_ATTRIBUTE.0, APP_ATTRIBUTE.1);
        map
    }

    /// Abre uma sessão `plain`; quem chama fecha com [`Self::close_session`].
    fn open_session(&self) -> Result<ObjPath, SecretError> {
        let service = self.proxy(SS_PATH, SS_SERVICE)?;
        let (_, session): (zbus::zvariant::OwnedValue, ObjPath) = service
            .call("OpenSession", &("plain", zbus::zvariant::Value::from("")))
            .map_err(|e| bus_error(&e))?;
        Ok(session)
    }

    fn close_session(&self, session: &ObjPath) {
        if let Ok(proxy) = self.proxy(session.as_str(), SS_SESSION) {
            let _ = proxy.call_method("Close", &());
        }
    }

    /// Itens com estes atributos: (destrancados, trancados).
    fn search(
        &self,
        attributes: &[(&str, &str)],
    ) -> Result<(Vec<ObjPath>, Vec<ObjPath>), SecretError> {
        let service = self.proxy(SS_PATH, SS_SERVICE)?;
        service
            .call("SearchItems", &(Self::attributes(attributes),))
            .map_err(|e| bus_error(&e))
    }

    /// Destranca `objects`, com diálogo só se `unlock` permitir.
    fn unlock(&self, objects: Vec<ObjPath>, unlock: Unlock) -> Result<Vec<ObjPath>, SecretError> {
        let service = self.proxy(SS_PATH, SS_SERVICE)?;
        let (unlocked, prompt): (Vec<ObjPath>, ObjPath) = service
            .call("Unlock", &(objects,))
            .map_err(|e| bus_error(&e))?;
        if is_none_path(&prompt) {
            return Ok(unlocked);
        }
        let result = self.prompt(&prompt, unlock)?;
        Ok(Vec::<ObjPath>::try_from(result).unwrap_or_default())
    }

    /// Executa um prompt do serviço e espera `Completed` até o prazo. Sem permissão de diálogo,
    /// o prompt é dispensado e o objeto conta como trancado.
    fn prompt(
        &self,
        path: &ObjPath,
        unlock: Unlock,
    ) -> Result<zbus::zvariant::OwnedValue, SecretError> {
        let proxy = self.proxy(path.as_str(), SS_PROMPT)?;
        let Unlock::Prompt(timeout) = unlock else {
            let _ = proxy.call_method("Dismiss", &());
            return Err(SecretError::Locked);
        };
        let mut signals = proxy
            .receive_signal("Completed")
            .map_err(|e| bus_error(&e))?;
        proxy
            .call_method("Prompt", &("",))
            .map_err(|e| bus_error(&e))?;
        // O iterador bloqueia sem prazo: espera numa thread e recebe com prazo aqui.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("toolbox-ss-prompt".into())
            .spawn(move || {
                let completed = signals.next().and_then(|message| {
                    message
                        .body()
                        .deserialize::<(bool, zbus::zvariant::OwnedValue)>()
                        .ok()
                });
                let _ = tx.send(completed);
            })
            .map_err(|e| SecretError::Io(e.kind().to_string()))?;
        match rx.recv_timeout(timeout) {
            Ok(Some((false, result))) => Ok(result),
            Ok(Some((true, _))) => Err(SecretError::Dismissed),
            Ok(None) => Err(SecretError::Io(
                "Secret Service: prompt sem resposta".into(),
            )),
            Err(_) => {
                // Prazo: dispensa o diálogo, o que também libera a thread de espera.
                let _ = proxy.call_method("Dismiss", &());
                Err(SecretError::Dismissed)
            }
        }
    }

    /// Valor do primeiro item com estes atributos.
    pub fn lookup(
        &self,
        attributes: &[(&str, &str)],
        unlock: Unlock,
    ) -> Result<Option<Secret>, SecretError> {
        let (mut items, locked) = self.search(attributes)?;
        if items.is_empty() && !locked.is_empty() {
            items = self.unlock(locked, unlock)?;
        }
        let Some(item) = items.into_iter().next() else {
            return Ok(None);
        };
        let session = self.open_session()?;
        let result = self.proxy(item.as_str(), SS_ITEM).and_then(|proxy| {
            proxy
                .call::<_, _, WireSecret>("GetSecret", &(&session,))
                .map_err(|e| bus_error(&e))
        });
        self.close_session(&session);
        let (_, params, value, _) = result?;
        wipe(params);
        match String::from_utf8(value) {
            Ok(text) => Ok(Some(Secret::new(text))),
            Err(e) => {
                wipe(e.into_bytes());
                Err(SecretError::Io("Secret Service: valor não é UTF-8".into()))
            }
        }
    }

    /// Grava (ou substitui) o item com estes atributos na coleção padrão.
    pub fn store(
        &self,
        label: &str,
        attributes: &[(&str, &str)],
        value: &Secret,
        unlock: Unlock,
    ) -> Result<(), SecretError> {
        use zbus::zvariant::Value;
        let service = self.proxy(SS_PATH, SS_SERVICE)?;
        let collection: ObjPath = service
            .call("ReadAlias", &("default",))
            .map_err(|e| bus_error(&e))?;
        if is_none_path(&collection) {
            return Err(SecretError::NoCollection);
        }
        let unlocked = self.unlock(vec![collection.clone()], unlock)?;
        if !unlocked.contains(&collection) {
            return Err(SecretError::Locked);
        }
        let attrs: std::collections::HashMap<String, String> = Self::attributes(attributes)
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let mut properties: std::collections::HashMap<&str, Value<'_>> =
            std::collections::HashMap::new();
        properties.insert("org.freedesktop.Secret.Item.Label", Value::from(label));
        properties.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attrs));
        let session = self.open_session()?;
        let mut bytes = Vec::with_capacity(value.expose().len());
        bytes.extend_from_slice(value.expose().as_bytes());
        let secret = (
            session.clone(),
            Vec::<u8>::new(),
            bytes,
            "text/plain; charset=utf8",
        );
        let result = self
            .proxy(collection.as_str(), SS_COLLECTION)
            .and_then(|proxy| {
                proxy
                    .call::<_, _, (ObjPath, ObjPath)>("CreateItem", &(properties, &secret, true))
                    .map_err(|e| bus_error(&e))
            });
        wipe(secret.2);
        self.close_session(&session);
        let (_, prompt) = result?;
        if !is_none_path(&prompt) {
            self.prompt(&prompt, unlock)?;
        }
        Ok(())
    }

    /// Apaga todos os itens com estes atributos; devolve quantos.
    pub fn delete(
        &self,
        attributes: &[(&str, &str)],
        unlock: Unlock,
    ) -> Result<usize, SecretError> {
        let (mut items, locked) = self.search(attributes)?;
        if !locked.is_empty() {
            items.extend(self.unlock(locked, unlock)?);
        }
        let mut count = 0;
        for item in items {
            let prompt: ObjPath = self
                .proxy(item.as_str(), SS_ITEM)?
                .call("Delete", &())
                .map_err(|e| bus_error(&e))?;
            if !is_none_path(&prompt) {
                self.prompt(&prompt, unlock)?;
            }
            count += 1;
        }
        Ok(count)
    }
}

impl serde::Serialize for Secret {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Secret::new)
    }
}

impl Clone for Secret {
    fn clone(&self) -> Self {
        Secret::new(self.0.clone())
    }
}

impl PartialEq for Secret {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Secret {}

/// Tenta `primary`; se ele estiver indisponível ou não tiver o nome, usa `fallback`.
/// Permissão insegura ou arquivo inválido param a cadeia (o usuário precisa saber).
#[derive(Debug)]
pub struct Fallback<A, B> {
    pub primary: A,
    pub fallback: B,
}

impl<A: SecretSource, B: SecretSource> SecretSource for Fallback<A, B> {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        match self.primary.get(name) {
            Ok(Some(secret)) => Ok(Some(secret)),
            Ok(None) | Err(SecretError::Unavailable) => self.fallback.get(name),
            Err(other) => Err(other),
        }
    }
}

/// Fonte padrão: Secret Service (quando existir) e depois o arquivo 0600.
pub fn default_source() -> Option<Fallback<SecretService, FileSecrets>> {
    Some(Fallback {
        primary: SecretService,
        fallback: FileSecrets::new(FileSecrets::default_path()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn file(mode: u32, text: &str) -> (tempfile::TempDir, FileSecrets) {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("secrets.toml");
        fs::write(&path, text).expect("arquivo");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("chmod");
        (dir, FileSecrets::new(path))
    }

    #[test]
    fn reads_named_secret_from_0600_file() {
        let (_dir, source) = file(0o600, "openai = \"sk-teste-123\"\ngroq = \"g\"\n");
        let secret = source.get("openai").expect("leitura").expect("existe");
        assert_eq!(secret.expose(), "sk-teste-123");
        assert_eq!(format!("{secret:?}"), "Secret(***)");
        assert!(source.get("outro").expect("leitura").is_none());
    }

    #[test]
    fn refuses_open_permissions_without_leaking_values() {
        let (_dir, source) = file(0o644, "openai = \"sk-vazaria\"\n");
        let err = source.get("openai").expect_err("0644 é recusado");
        assert!(matches!(err, SecretError::InsecurePermissions(_)));
        assert!(!err.to_string().contains("sk-vazaria"));
        let (_dir, source) = file(0o640, "a = \"b\"\n");
        assert!(source.get("a").is_err());
    }

    #[test]
    fn check_reports_mode_without_reading_content() {
        let (_dir, ok) = file(0o600, "openai = \"k\"\n");
        assert_eq!(ok.check().expect("seguro"), Some(0o600));
        let (_dir, open) = file(0o640, "openai = \"k\"\n");
        assert!(matches!(
            open.check(),
            Err(SecretError::InsecurePermissions(_))
        ));
        let none = FileSecrets::new("/nao/existe/secrets.toml".into());
        assert_eq!(none.check().expect("ausente"), None);
    }

    #[test]
    fn invalid_file_or_value_never_echoes_content() {
        let (_dir, source) = file(0o600, "openai = sk-sem-aspas\n");
        let err = source.get("openai").expect_err("toml inválido");
        assert!(matches!(err, SecretError::Invalid(_)));
        assert!(!format!("{err} {err:?}").contains("sk-sem-aspas"));
        let (_dir, source) = file(0o600, "openai = 42\n");
        assert!(matches!(source.get("openai"), Err(SecretError::Invalid(_))));
    }

    #[test]
    fn missing_file_is_none_and_symlink_is_refused() {
        let dir = tempfile::tempdir().expect("tmp");
        let missing = FileSecrets::new(dir.path().join("nao-existe.toml"));
        assert!(missing.get("x").expect("ausente não é erro").is_none());
        let (keep, real) = file(0o600, "x = \"y\"\n");
        let link = dir.path().join("link.toml");
        std::os::unix::fs::symlink(real.path(), &link).expect("link");
        assert!(matches!(
            FileSecrets::new(link).get("x"),
            Err(SecretError::InsecurePermissions(_))
        ));
        drop(keep);
    }

    #[test]
    fn read_validates_the_open_descriptor() {
        let dir = tempfile::tempdir().expect("tmp");
        // FIFO no lugar do arquivo: `O_NONBLOCK` + `fstat` recusam sem travar.
        let fifo = dir.path().join("fifo.toml");
        let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).expect("caminho");
        // SAFETY: `c` é uma string C válida durante a chamada.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
        assert!(matches!(
            FileSecrets::new(fifo).get("x"),
            Err(SecretError::InsecurePermissions(_))
        ));
        // Link direto: `O_NOFOLLOW` recusa mesmo sem a checagem de metadados.
        let (keep, real) = file(0o600, "x = \"y\"\n");
        let link = dir.path().join("link.toml");
        std::os::unix::fs::symlink(real.path(), &link).expect("link");
        assert!(matches!(
            FileSecrets::new(link).read(),
            Err(SecretError::InsecurePermissions(_))
        ));
        drop(keep);
        // Grande demais.
        let (_dir, big) = file(0o600, &"#".repeat(MAX_SECRETS_BYTES as usize + 1));
        assert!(matches!(big.get("x"), Err(SecretError::Invalid(_))));
        // Fora do UTF-8.
        let (_dir, bad) = file(0o600, "");
        fs::write(bad.path(), b"x = \"\xff\"\n").expect("bytes");
        assert!(matches!(bad.get("x"), Err(SecretError::Invalid(_))));
        // Tabelas e listas também são zeradas sem pânico.
        let (_dir, nested) = file(0o600, "a = [\"1\", 2]\nx = \"y\"\n[b]\nc = \"d\"\n");
        assert_eq!(
            nested.get("x").expect("lê").map(|s| s.expose().to_owned()),
            Some("y".into())
        );
        assert!(matches!(nested.get("b"), Err(SecretError::Invalid(_))));
    }

    #[test]
    fn fallback_skips_unavailable_secret_service() {
        let (_dir, file) = file(0o600, "openai = \"k\"\n");
        let chain = Fallback {
            primary: SecretService,
            fallback: file,
        };
        assert_eq!(
            chain
                .get("openai")
                .expect("arquivo")
                .map(|s| s.expose().to_owned()),
            Some("k".into())
        );
        assert!(chain.get("nada").expect("ok").is_none());
        let (_dir2, open) = super::tests::file(0o666, "openai = \"k\"\n");
        let chain = Fallback {
            primary: SecretService,
            fallback: open,
        };
        assert!(chain.get("openai").is_err());
    }

    /// Secret Service falso, servido numa conexão D-Bus ponto a ponto (par de sockets Unix):
    /// o cliente real conversa com ele sem barramento de sessão nem carteira do usuário.
    mod fake_service {
        use super::super::*;
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};
        use zbus::object_server::SignalEmitter;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

        const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";
        const SLOTS: usize = 4;

        #[derive(Debug, Default)]
        pub struct Item {
            pub attributes: HashMap<String, String>,
            pub value: Vec<u8>,
            pub locked: bool,
        }

        #[derive(Debug, Default)]
        pub struct State {
            pub items: Vec<Option<Item>>,
            pub collection_locked: bool,
            pub prompts: usize,
            /// Atraso de `SearchItems` (serviço travado).
            pub stall: Option<std::time::Duration>,
        }

        pub type Shared = Arc<Mutex<State>>;

        fn path(s: &str) -> OwnedObjectPath {
            OwnedObjectPath::try_from(s.to_owned()).expect("caminho")
        }

        fn item_path(i: usize) -> OwnedObjectPath {
            path(&format!("{COLLECTION}/{i}"))
        }

        struct Service(Shared);

        #[zbus::interface(name = "org.freedesktop.Secret.Service")]
        impl Service {
            fn open_session(
                &self,
                algorithm: &str,
                _input: Value<'_>,
            ) -> zbus::fdo::Result<(OwnedValue, OwnedObjectPath)> {
                if algorithm != "plain" {
                    return Err(zbus::fdo::Error::NotSupported("só plain".into()));
                }
                Ok((
                    OwnedValue::from(0u8),
                    path("/org/freedesktop/secrets/session/1"),
                ))
            }

            async fn search_items(
                &self,
                attributes: HashMap<String, String>,
            ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
                let stall = self.0.lock().expect("estado").stall;
                if let Some(stall) = stall {
                    async_io::Timer::after(stall).await;
                }
                let state = self.0.lock().expect("estado");
                let (mut open, mut locked) = (Vec::new(), Vec::new());
                for (i, item) in state.items.iter().enumerate() {
                    let Some(item) = item else { continue };
                    if attributes
                        .iter()
                        .all(|(k, v)| item.attributes.get(k) == Some(v))
                    {
                        if item.locked {
                            locked.push(item_path(i))
                        } else {
                            open.push(item_path(i))
                        }
                    }
                }
                (open, locked)
            }

            fn unlock(
                &self,
                objects: Vec<OwnedObjectPath>,
            ) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
                let state = self.0.lock().expect("estado");
                let any_locked = objects.iter().any(|o| {
                    if o.as_str() == COLLECTION {
                        state.collection_locked
                    } else {
                        state.items.iter().enumerate().any(|(i, it)| {
                            item_path(i) == *o && it.as_ref().is_some_and(|it| it.locked)
                        })
                    }
                });
                if any_locked {
                    (Vec::new(), path("/org/freedesktop/secrets/prompt/1"))
                } else {
                    (objects, path("/"))
                }
            }

            fn read_alias(&self, name: &str) -> OwnedObjectPath {
                path(if name == "default" { COLLECTION } else { "/" })
            }
        }

        struct Collection(Shared);

        #[zbus::interface(name = "org.freedesktop.Secret.Collection")]
        impl Collection {
            fn create_item(
                &self,
                properties: HashMap<String, OwnedValue>,
                secret: (OwnedObjectPath, Vec<u8>, Vec<u8>, String),
                replace: bool,
            ) -> zbus::fdo::Result<(OwnedObjectPath, OwnedObjectPath)> {
                let mut state = self.0.lock().expect("estado");
                if state.collection_locked {
                    return Err(zbus::fdo::Error::Failed("trancada".into()));
                }
                let attributes: HashMap<String, String> = properties
                    .get("org.freedesktop.Secret.Item.Attributes")
                    .and_then(|v| HashMap::<String, String>::try_from(v.try_clone().ok()?).ok())
                    .ok_or_else(|| zbus::fdo::Error::InvalidArgs("sem atributos".into()))?;
                let existing = state
                    .items
                    .iter()
                    .position(|it| it.as_ref().is_some_and(|it| it.attributes == attributes));
                let index = match (replace, existing) {
                    (true, Some(i)) => i,
                    _ => state
                        .items
                        .iter()
                        .position(Option::is_none)
                        .unwrap_or(state.items.len()),
                };
                if index >= SLOTS {
                    return Err(zbus::fdo::Error::LimitsExceeded("cheio".into()));
                }
                if index == state.items.len() {
                    state.items.push(None);
                }
                state.items[index] = Some(Item {
                    attributes,
                    value: secret.2,
                    locked: false,
                });
                Ok((item_path(index), path("/")))
            }
        }

        struct ItemObject(Shared, usize);

        #[zbus::interface(name = "org.freedesktop.Secret.Item")]
        impl ItemObject {
            fn get_secret(
                &self,
                session: OwnedObjectPath,
            ) -> zbus::fdo::Result<(OwnedObjectPath, Vec<u8>, Vec<u8>, String)> {
                let state = self.0.lock().expect("estado");
                match state.items.get(self.1).and_then(Option::as_ref) {
                    Some(item) if !item.locked => {
                        Ok((session, Vec::new(), item.value.clone(), "text/plain".into()))
                    }
                    _ => Err(zbus::fdo::Error::Failed("trancado ou inexistente".into())),
                }
            }

            fn delete(&self) -> OwnedObjectPath {
                if let Some(slot) = self.0.lock().expect("estado").items.get_mut(self.1) {
                    *slot = None;
                }
                path("/")
            }
        }

        struct Session;

        #[zbus::interface(name = "org.freedesktop.Secret.Session")]
        impl Session {
            fn close(&self) {}
        }

        struct Prompt(Shared);

        #[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
        impl Prompt {
            async fn prompt(
                &self,
                _window: &str,
                #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
            ) -> zbus::fdo::Result<()> {
                let unlocked: Vec<OwnedObjectPath> = {
                    let mut state = self.0.lock().expect("estado");
                    state.prompts += 1;
                    state.collection_locked = false;
                    state
                        .items
                        .iter_mut()
                        .enumerate()
                        .filter_map(|(i, it)| {
                            it.as_mut().map(|it| {
                                it.locked = false;
                                item_path(i)
                            })
                        })
                        .collect()
                };
                Self::completed(&emitter, false, Value::from(unlocked)).await?;
                Ok(())
            }

            fn dismiss(&self) {}

            #[zbus(signal)]
            async fn completed(
                emitter: &SignalEmitter<'_>,
                dismissed: bool,
                result: Value<'_>,
            ) -> zbus::Result<()>;
        }

        /// Sobe o serviço falso; devolve o cliente, o estado e a conexão do servidor (viva).
        pub fn start(state: State) -> (SecretServiceClient, Shared, zbus::blocking::Connection) {
            start_with(state, None)
        }

        /// Como [`start`], com prazo por chamada no cliente.
        pub fn start_with(
            state: State,
            method_timeout: Option<std::time::Duration>,
        ) -> (SecretServiceClient, Shared, zbus::blocking::Connection) {
            let shared: Shared = Arc::new(Mutex::new(state));
            let (a, b) = std::os::unix::net::UnixStream::pair().expect("par");
            let server_state = Arc::clone(&shared);
            let server = std::thread::spawn(move || {
                let mut builder = zbus::blocking::connection::Builder::async_io_unix_stream(a)
                    .server(zbus::Guid::generate())
                    .expect("guid")
                    .p2p()
                    .serve_at(
                        "/org/freedesktop/secrets",
                        Service(Arc::clone(&server_state)),
                    )
                    .expect("service")
                    .serve_at(COLLECTION, Collection(Arc::clone(&server_state)))
                    .expect("collection")
                    .serve_at("/org/freedesktop/secrets/session/1", Session)
                    .expect("session")
                    .serve_at(
                        "/org/freedesktop/secrets/prompt/1",
                        Prompt(Arc::clone(&server_state)),
                    )
                    .expect("prompt");
                for i in 0..SLOTS {
                    builder = builder
                        .serve_at(item_path(i), ItemObject(Arc::clone(&server_state), i))
                        .expect("item");
                }
                builder.build().expect("servidor")
            });
            let mut client = zbus::blocking::connection::Builder::async_io_unix_stream(b).p2p();
            if let Some(timeout) = method_timeout {
                client = client.method_timeout(timeout);
            }
            let client = client.build().expect("cliente");
            let server = server.join().expect("thread do servidor");
            (SecretServiceClient::with_connection(client), shared, server)
        }
    }

    #[test]
    fn secret_service_client_stores_looks_up_and_deletes() {
        let (client, state, _server) = fake_service::start(fake_service::State::default());
        let attrs = [("toolbox-kind", "teste")];
        assert!(
            client
                .lookup(&attrs, Unlock::Never)
                .expect("busca")
                .is_none()
        );
        client
            .store(
                "rótulo",
                &attrs,
                &Secret::new("valor-1".into()),
                Unlock::Never,
            )
            .expect("grava");
        // Substitui o item com os mesmos atributos.
        client
            .store(
                "rótulo",
                &attrs,
                &Secret::new("valor-2".into()),
                Unlock::Never,
            )
            .expect("substitui");
        {
            let s = state.lock().expect("estado");
            assert_eq!(s.items.iter().flatten().count(), 1);
            let item = s.items.iter().flatten().next().expect("item");
            assert_eq!(
                item.attributes.get("application").map(String::as_str),
                Some("toolbox")
            );
        }
        let got = client
            .lookup(&attrs, Unlock::Never)
            .expect("busca")
            .expect("existe");
        assert_eq!(got.expose(), "valor-2");
        // Outro atributo não casa.
        assert!(
            client
                .lookup(&[("toolbox-kind", "outro")], Unlock::Never)
                .expect("busca")
                .is_none()
        );
        assert_eq!(client.delete(&attrs, Unlock::Never).expect("apaga"), 1);
        assert!(
            client
                .lookup(&attrs, Unlock::Never)
                .expect("busca")
                .is_none()
        );
    }

    #[test]
    fn stalled_service_fails_within_the_method_timeout() {
        // Serviço pendurado: com o prazo do daemon, a busca falha em vez de prender a thread.
        let (client, _state, _server) = fake_service::start_with(
            fake_service::State {
                stall: Some(std::time::Duration::from_secs(10)),
                ..Default::default()
            },
            Connect::BACKGROUND.method_timeout,
        );
        let start = std::time::Instant::now();
        let err = client
            .lookup(&[("toolbox-kind", "teste")], Unlock::Never)
            .expect_err("prazo");
        assert!(matches!(err, SecretError::Io(_)), "{err:?}");
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            Connect::BACKGROUND.method_timeout,
            Some(std::time::Duration::from_secs(2))
        );
        const { assert!(!Connect::BACKGROUND.auto_start && Connect::INTERACTIVE.auto_start) };
    }

    #[test]
    fn locked_wallet_needs_permission_to_prompt() {
        let mut item_attrs = std::collections::HashMap::new();
        item_attrs.insert("application".to_owned(), "toolbox".to_owned());
        item_attrs.insert("toolbox-kind".to_owned(), "teste".to_owned());
        let (client, state, _server) = fake_service::start(fake_service::State {
            items: vec![Some(fake_service::Item {
                attributes: item_attrs,
                value: b"guardado".to_vec(),
                locked: true,
            })],
            collection_locked: true,
            prompts: 0,
            stall: None,
        });
        let attrs = [("toolbox-kind", "teste")];
        // Daemon: nunca mostra diálogo.
        assert_eq!(
            client.lookup(&attrs, Unlock::Never).err(),
            Some(SecretError::Locked)
        );
        assert_eq!(
            client
                .store("r", &attrs, &Secret::new("x".into()), Unlock::Never)
                .err(),
            Some(SecretError::Locked)
        );
        assert_eq!(state.lock().expect("estado").prompts, 0);
        // CLI: mostra o diálogo e segue depois do desbloqueio.
        let got = client
            .lookup(&attrs, Unlock::Prompt(std::time::Duration::from_secs(5)))
            .expect("desbloqueia")
            .expect("existe");
        assert_eq!(got.expose(), "guardado");
        assert_eq!(state.lock().expect("estado").prompts, 1);
    }
}
