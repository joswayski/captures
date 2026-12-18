use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use dbus::{Path, blocking::Connection, blocking::stdintf::org_freedesktop_dbus::Properties};

const QUERY_TIMEOUT: Duration = Duration::from_millis(250);
const SCREEN_SAVER_REPROBE_INTERVAL: Duration = Duration::from_secs(5);
const LOGIN1_DESTINATION: &str = "org.freedesktop.login1";
const LOGIN1_MANAGER_PATH: &str = "/org/freedesktop/login1";
const LOGIN1_MANAGER_INTERFACE: &str = "org.freedesktop.login1.Manager";
const LOGIN1_SESSION_INTERFACE: &str = "org.freedesktop.login1.Session";
const DBUS_DESTINATION: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_INTERFACE: &str = "org.freedesktop.DBus";
const SCREEN_SAVER_SERVICES: [(&str, &str, &str); 5] = [
    (
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    ),
    (
        "org.gnome.ScreenSaver",
        "/org/gnome/ScreenSaver",
        "org.gnome.ScreenSaver",
    ),
    (
        "org.cinnamon.ScreenSaver",
        "/org/cinnamon/ScreenSaver",
        "org.cinnamon.ScreenSaver",
    ),
    (
        "org.mate.ScreenSaver",
        "/org/mate/ScreenSaver",
        "org.mate.ScreenSaver",
    ),
    (
        "org.xfce.ScreenSaver",
        "/org/xfce/ScreenSaver",
        "org.xfce.ScreenSaver",
    ),
];

#[derive(Default)]
struct CachedDbus {
    system: Option<Connection>,
    login1_session_path: Option<Path<'static>>,
    login1_absent_until: Option<Instant>,
    session: Option<Connection>,
    screen_saver_index: Option<usize>,
    screen_saver_absent_until: Option<Instant>,
}

static CACHED_DBUS: Mutex<CachedDbus> = Mutex::new(CachedDbus {
    system: None,
    login1_session_path: None,
    login1_absent_until: None,
    session: None,
    screen_saver_index: None,
    screen_saver_absent_until: None,
});

pub(super) fn capture_session_available() -> bool {
    let mut cache = CACHED_DBUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let login1 = login1_session_state(&mut cache);
    // Short-circuit the session-bus screensaver RPC when login1 already
    // reports an inactive or locked session.
    if login1.is_some_and(|(active, locked)| !active || locked) {
        return false;
    }
    session_allows_capture(login1, screen_saver_locked(&mut cache))
}

fn resolve_login1_session_path(connection: &Connection) -> Option<Path<'static>> {
    let manager = connection.with_proxy(LOGIN1_DESTINATION, LOGIN1_MANAGER_PATH, QUERY_TIMEOUT);
    let session_by_id: Option<(Path<'static>,)> =
        std::env::var("XDG_SESSION_ID").ok().and_then(|session_id| {
            manager
                .method_call(LOGIN1_MANAGER_INTERFACE, "GetSession", (session_id,))
                .ok()
        });
    let (session_path,) = session_by_id.or_else(|| {
        manager
            .method_call(
                LOGIN1_MANAGER_INTERFACE,
                "GetSessionByPID",
                (std::process::id(),),
            )
            .ok()
    })?;
    Some(session_path)
}

fn query_login1_session(
    connection: &Connection,
    session_path: &Path<'static>,
) -> Option<(bool, bool)> {
    let session = connection.with_proxy(LOGIN1_DESTINATION, session_path.clone(), QUERY_TIMEOUT);
    // Read Active and LockedHint in a single Properties.GetAll round trip
    // instead of two sequential D-Bus RPCs on every 250 ms session watch tick.
    let props = session.get_all(LOGIN1_SESSION_INTERFACE).ok()?;
    let active = *dbus::arg::prop_cast::<bool>(&props, "Active")?;
    if !active {
        return Some((false, false));
    }
    let locked = *dbus::arg::prop_cast::<bool>(&props, "LockedHint")?;
    Some((active, locked))
}

fn login1_session_state(cache: &mut CachedDbus) -> Option<(bool, bool)> {
    if cache.login1_session_path.is_none()
        && cache
            .login1_absent_until
            .is_some_and(|until| Instant::now() < until)
    {
        return None;
    }
    for _ in 0..2 {
        let had_cached = cache.system.is_some() && cache.login1_session_path.is_some();
        let connection = match cache.system.as_ref() {
            Some(connection) => connection,
            None => match Connection::new_system() {
                Ok(connection) => cache.system.insert(connection),
                Err(_) => {
                    cache.login1_absent_until =
                        Some(Instant::now() + SCREEN_SAVER_REPROBE_INTERVAL);
                    return None;
                }
            },
        };
        let session_path = match cache.login1_session_path.as_ref() {
            Some(path) => path,
            None => {
                let Some(path) = resolve_login1_session_path(connection) else {
                    cache.login1_absent_until =
                        Some(Instant::now() + SCREEN_SAVER_REPROBE_INTERVAL);
                    return None;
                };
                cache.login1_absent_until = None;
                cache.login1_session_path.insert(path)
            }
        };
        if let Some(state) = query_login1_session(connection, session_path) {
            return Some(state);
        }
        cache.login1_session_path = None;
        cache.system = None;
        if !had_cached {
            cache.login1_absent_until = Some(Instant::now() + SCREEN_SAVER_REPROBE_INTERVAL);
            return None;
        }
    }
    None
}

fn query_screen_saver(connection: &Connection, index: usize) -> Option<bool> {
    let (name, path, interface) = SCREEN_SAVER_SERVICES[index];
    let proxy = connection.with_proxy(name, path, QUERY_TIMEOUT);
    let (active,): (bool,) = proxy.method_call(interface, "GetActive", ()).ok()?;
    Some(active)
}

fn probe_screen_saver(connection: &Connection) -> Result<Option<(usize, bool)>, dbus::Error> {
    let bus = connection.with_proxy(DBUS_DESTINATION, DBUS_PATH, QUERY_TIMEOUT);
    for (index, (name, path, interface)) in SCREEN_SAVER_SERVICES.iter().enumerate() {
        let (has_owner,): (bool,) = bus.method_call(DBUS_INTERFACE, "NameHasOwner", (*name,))?;
        if !has_owner {
            continue;
        }
        let proxy = connection.with_proxy(*name, *path, QUERY_TIMEOUT);
        if let Ok((active,)) = proxy.method_call::<(bool,), _, _, _>(*interface, "GetActive", ()) {
            return Ok(Some((index, active)));
        }
    }
    Ok(None)
}

fn screen_saver_locked(cache: &mut CachedDbus) -> Option<bool> {
    if cache.screen_saver_index.is_none()
        && cache
            .screen_saver_absent_until
            .is_some_and(|until| Instant::now() < until)
    {
        return None;
    }
    for _ in 0..2 {
        let had_connection = cache.session.is_some();
        let connection = match cache.session.as_ref() {
            Some(connection) => connection,
            None => cache.session.insert(Connection::new_session().ok()?),
        };
        if let Some(index) = cache.screen_saver_index {
            if let Some(active) = query_screen_saver(connection, index) {
                return Some(active);
            }
            cache.screen_saver_index = None;
        }
        match probe_screen_saver(connection) {
            Ok(Some((index, active))) => {
                cache.screen_saver_index = Some(index);
                cache.screen_saver_absent_until = None;
                return Some(active);
            }
            Ok(None) => {
                // Bus is healthy, just no screensaver service is owned on this desktop.
                cache.screen_saver_absent_until =
                    Some(Instant::now() + SCREEN_SAVER_REPROBE_INTERVAL);
                return None;
            }
            Err(_) => {
                cache.screen_saver_absent_until = None;
                if !had_connection {
                    return None;
                }
                // Reconnect once in case the cached session bus closed.
                cache.session = None;
            }
        }
    }
    None
}

fn session_allows_capture(
    login1_state: Option<(bool, bool)>,
    screen_saver_locked: Option<bool>,
) -> bool {
    if login1_state.is_some_and(|(active, locked)| !active || locked)
        || screen_saver_locked == Some(true)
    {
        return false;
    }

    login1_state.is_some() || screen_saver_locked.is_some()
}

#[cfg(test)]
mod tests {
    use super::session_allows_capture;

    #[test]
    fn capture_requires_a_known_active_unlocked_session() {
        assert!(session_allows_capture(Some((true, false)), None));
        assert!(session_allows_capture(None, Some(false)));
        assert!(session_allows_capture(Some((true, false)), Some(false)));
        assert!(!session_allows_capture(Some((false, false)), Some(false)));
        assert!(!session_allows_capture(Some((true, true)), Some(false)));
        assert!(!session_allows_capture(Some((true, false)), Some(true)));
        assert!(!session_allows_capture(None, None));
    }
}
