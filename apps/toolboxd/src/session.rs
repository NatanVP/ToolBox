//! Acompanha a sessão gráfica pelo D-Bus de sistema, sem polling.

use std::{collections::HashMap, sync::mpsc::Sender, time::Duration};

use toolbox_core::DaemonEvent;
use zbus::{
    MatchRule, Message,
    blocking::{Connection, MessageIterator, Proxy, connection::Builder, fdo::DBusProxy},
    message::Type,
    names::BusName,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const LOCKED_HINT: &str = "LockedHint";

pub fn system_connection() -> zbus::Result<Connection> {
    Builder::system()?
        .method_timeout(Duration::from_secs(2))
        .build()
}

/// Assina os sinais antes de ler o estado inicial. Na ausência de logind, registra uma vez e
/// devolve o estado ativo. O laço do daemon recebe as transições posteriores pela mesma fila.
pub fn start(
    connect: impl FnOnce() -> zbus::Result<Connection>,
    tx: &Sender<DaemonEvent>,
) -> Vec<DaemonEvent> {
    let result = (|| -> zbus::Result<_> {
        let conn = connect()?;
        let owner = DBusProxy::new(&conn)?.get_name_owner(BusName::try_from(LOGIND)?)?;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender(owner.as_str())?
            .path_namespace(MANAGER_PATH)?
            .build();
        let mut signals = MessageIterator::for_match_rule(rule, &conn, Some(64))?;

        // No serviço systemd --user o PID não pertence à sessão gráfica. "auto" resolve
        // a sessão do chamador ou a sessão gráfica principal do mesmo usuário.
        let path: OwnedObjectPath = Proxy::new(&conn, owner.as_str(), MANAGER_PATH, MANAGER)?
            .call("GetSession", &("auto",))?;
        let locked_hint = || get_bool(&conn, owner.as_str(), path.as_str(), SESSION, LOCKED_HINT);
        let locked = locked_hint()?;
        let sleeping = get_bool(
            &conn,
            owner.as_str(),
            MANAGER_PATH,
            MANAGER,
            "PreparingForSleep",
        )?;
        let initial = [
            locked.then_some(DaemonEvent::SessionLocked),
            sleeping.then_some(DaemonEvent::Sleeping),
        ]
        .into_iter()
        .flatten()
        .collect();

        let tx = tx.clone();
        std::thread::Builder::new()
            .name("toolbox-logind".into())
            .spawn(move || {
                for signal in &mut signals {
                    let event = signal.and_then(|msg| {
                        event_for(&msg, path.as_str(), || {
                            get_bool(&conn, owner.as_str(), path.as_str(), SESSION, LOCKED_HINT)
                        })
                    });
                    match event {
                        Ok(Some(ev)) => {
                            if tx.send(ev).is_err() {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
                unavailable(&tx);
            })?;
        Ok(initial)
    })();
    match result {
        Ok(initial) => initial,
        Err(_) => {
            unavailable(tx);
            Vec::new()
        }
    }
}

fn unavailable(tx: &Sender<DaemonEvent>) {
    let _ = tx.send(DaemonEvent::IntegrationError {
        source: "logind",
        message: "monitoramento de bloqueio e suspensão indisponível".into(),
    });
}

fn get_bool(
    conn: &Connection,
    owner: &str,
    path: &str,
    interface: &str,
    property: &str,
) -> zbus::Result<bool> {
    let reply = conn.call_method(
        Some(owner),
        path,
        Some(PROPERTIES),
        "Get",
        &(interface, property),
    )?;
    Ok(reply.body().deserialize::<OwnedValue>()?.try_into()?)
}

fn lock_event(locked: bool) -> DaemonEvent {
    if locked {
        DaemonEvent::SessionLocked
    } else {
        DaemonEvent::SessionUnlocked
    }
}

fn event_for(
    message: &Message,
    session_path: &str,
    locked_hint: impl FnOnce() -> zbus::Result<bool>,
) -> zbus::Result<Option<DaemonEvent>> {
    let header = message.header();
    let path = header.path().map(|p| p.as_str());
    let interface = header.interface().map(|i| i.as_str());
    let member = header.member().map(|m| m.as_str());
    let event = match (path, interface, member) {
        (Some(MANAGER_PATH), Some(MANAGER), Some("PrepareForSleep")) => {
            let (sleeping,): (bool,) = message.body().deserialize()?;
            Some(if sleeping {
                DaemonEvent::Sleeping
            } else {
                DaemonEvent::Woke
            })
        }
        (Some(path), Some(SESSION), Some("Lock")) if path == session_path => {
            Some(DaemonEvent::SessionLocked)
        }
        (Some(path), Some(SESSION), Some("Unlock")) if path == session_path => {
            // Unlock é um pedido. Com a tela ainda bloqueada, aguardar o LockedHint do desktop.
            (!locked_hint()?).then_some(DaemonEvent::SessionUnlocked)
        }
        (Some(path), Some(PROPERTIES), Some("PropertiesChanged")) if path == session_path => {
            let body = message.body();
            let (interface, changes, invalidated): (&str, HashMap<&str, Value<'_>>, Vec<&str>) =
                body.deserialize()?;
            if interface != SESSION {
                None
            } else if let Some(Value::Bool(locked)) = changes.get(LOCKED_HINT) {
                Some(lock_event(*locked))
            } else if invalidated.contains(&LOCKED_HINT) {
                Some(lock_event(locked_hint()?))
            } else {
                None
            }
        }
        _ => None,
    };
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::{Effect, State};
    use toolbox_core::{Config, SideButton};

    #[test]
    fn session_signals_use_current_path_and_confirm_unlock() {
        let path = "/org/freedesktop/login1/session/_42";
        let lock = Message::signal(path, SESSION, "Lock")
            .unwrap()
            .build(&())
            .unwrap();
        let other = Message::signal("/org/freedesktop/login1/session/_43", SESSION, "Lock")
            .unwrap()
            .build(&())
            .unwrap();
        let unlock = Message::signal(path, SESSION, "Unlock")
            .unwrap()
            .build(&())
            .unwrap();
        assert_eq!(
            event_for(&other, path, || panic!("sessão errada")).unwrap(),
            None
        );
        assert_eq!(
            event_for(&lock, path, || panic!("Lock não consulta a propriedade")).unwrap(),
            Some(DaemonEvent::SessionLocked)
        );
        assert_eq!(event_for(&unlock, path, || Ok(true)).unwrap(), None);
        assert_eq!(
            event_for(&unlock, path, || Ok(false)).unwrap(),
            Some(DaemonEvent::SessionUnlocked)
        );

        for (locked, expected) in [
            (true, DaemonEvent::SessionLocked),
            (false, DaemonEvent::SessionUnlocked),
        ] {
            let msg = Message::signal(path, PROPERTIES, "PropertiesChanged")
                .unwrap()
                .build(&(
                    SESSION,
                    HashMap::from([("LockedHint", Value::Bool(locked))]),
                    Vec::<&str>::new(),
                ))
                .unwrap();
            assert_eq!(
                event_for(&msg, path, || panic!("o valor veio no sinal")).unwrap(),
                Some(expected)
            );
        }
    }

    #[test]
    fn logind_sleep_signals_carry_both_transitions() {
        for (preparing, expected) in [(true, DaemonEvent::Sleeping), (false, DaemonEvent::Woke)] {
            let msg = Message::signal(MANAGER_PATH, MANAGER, "PrepareForSleep")
                .unwrap()
                .build(&(preparing,))
                .unwrap();
            assert_eq!(
                event_for(&msg, "/irrelevante", || panic!("só sinal de suspensão")).unwrap(),
                Some(expected)
            );
        }
    }

    #[test]
    fn no_logind_logs_once_and_runs() {
        let (tx, rx) = std::sync::mpsc::channel();
        let initial = start(
            || Builder::address("unix:path=/dev/null/toolbox-test-no-bus")?.build(),
            &tx,
        );
        assert!(initial.is_empty());
        let warning = rx.try_recv().unwrap();
        assert!(matches!(
            warning,
            DaemonEvent::IntegrationError {
                source: "logind",
                ..
            }
        ));
        assert!(rx.try_recv().is_err());
        let (mut state, _) = State::new(Config::default());
        assert!(state.handle(warning).is_empty());
        assert!(matches!(
            state
                .handle(DaemonEvent::LongStart(SideButton::Back))
                .as_slice(),
            [Effect::OpenMenu { held: true, .. }]
        ));
    }
}
