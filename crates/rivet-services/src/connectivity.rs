use futures_util::StreamExt;
use std::collections::HashMap;
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedValue, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectivityEvent {
    WifiConnected { ssid: String },
    WifiDisconnected,
    BluetoothConnected { name: String },
    BluetoothDisconnected { name: String },
}

/// Spawns a single low-RAM system D-Bus watcher for both BlueZ (Bluetooth) and
/// NetworkManager (Wi-Fi) with zero child processes and 0% idle CPU.
pub fn spawn_connectivity_watcher(tx: mpsc::Sender<ConnectivityEvent>) {
    tokio::spawn(async move {
        let Ok(conn) = Connection::system().await else {
            return;
        };

        // Subscribe to BlueZ Device1.PropertiesChanged and NetworkManager StateChanged/PropertiesChanged.
        let rules = [
            zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .ok()
                .and_then(|b| b.member("PropertiesChanged").ok())
                .and_then(|b| b.arg(0, "org.bluez.Device1").ok())
                .map(|b| b.build()),
            zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.DBus.Properties")
                .ok()
                .and_then(|b| b.member("PropertiesChanged").ok())
                .and_then(|b| {
                    b.arg(0, "org.freedesktop.NetworkManager.Device.Wireless")
                        .ok()
                })
                .map(|b| b.build()),
            zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.NetworkManager.Device")
                .ok()
                .and_then(|b| b.member("StateChanged").ok())
                .map(|b| b.build()),
        ];

        if let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await {
            for rule in rules.into_iter().flatten() {
                let _ = dbus.add_match_rule(rule).await;
            }
        }

        let mut last_wifi_ssid = query_active_wifi_ssid(&conn).await;
        let mut stream = zbus::MessageStream::from(&conn);

        while let Some(Ok(msg)) = stream.next().await {
            let hdr = msg.header();
            let iface = hdr.interface().map(|i| i.as_str()).unwrap_or_default();
            let member = hdr.member().map(|m| m.as_str()).unwrap_or_default();

            if iface == "org.freedesktop.DBus.Properties" && member == "PropertiesChanged" {
                let Ok((changed_iface, changed_props, _invalidated)) =
                    msg.body()
                        .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                else {
                    continue;
                };

                if changed_iface == "org.bluez.Device1"
                    && let Some(conn_val) = changed_props.get("Connected")
                    && let Value::Bool(connected) = &**conn_val
                {
                    let dev_path = hdr.path().map(|p| p.as_str()).unwrap_or_default();
                    let name = query_bluez_device_name(&conn, dev_path)
                        .await
                        .unwrap_or_else(|| "Bluetooth".into());
                    let ev = if *connected {
                        ConnectivityEvent::BluetoothConnected { name }
                    } else {
                        ConnectivityEvent::BluetoothDisconnected { name }
                    };
                    let _ = tx.send(ev).await;
                } else if changed_iface == "org.freedesktop.NetworkManager.Device.Wireless" {
                    check_wifi_transition(&conn, &mut last_wifi_ssid, &tx).await;
                }
            } else if iface == "org.freedesktop.NetworkManager.Device" && member == "StateChanged" {
                check_wifi_transition(&conn, &mut last_wifi_ssid, &tx).await;
            }
        }
    });
}

async fn check_wifi_transition(
    conn: &Connection,
    last_ssid: &mut Option<String>,
    tx: &mpsc::Sender<ConnectivityEvent>,
) {
    let cur = query_active_wifi_ssid(conn).await;
    if cur != *last_ssid {
        match cur {
            Some(ref ssid) => {
                let _ = tx
                    .send(ConnectivityEvent::WifiConnected { ssid: ssid.clone() })
                    .await;
            }
            None => {
                let _ = tx.send(ConnectivityEvent::WifiDisconnected).await;
            }
        }
        *last_ssid = cur;
    }
}

async fn query_bluez_device_name(conn: &Connection, path: &str) -> Option<String> {
    let dest = BusName::try_from("org.bluez").ok()?;
    let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(conn)
        .destination(dest)
        .ok()?
        .path(path)
        .ok()?
        .interface("org.bluez.Device1")
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;
    if let Ok(alias) = proxy.get_property::<String>("Alias").await
        && !alias.trim().is_empty()
    {
        return Some(alias);
    }
    proxy.get_property::<String>("Name").await.ok()
}

async fn query_active_wifi_ssid(conn: &Connection) -> Option<String> {
    let nm_dest = BusName::try_from("org.freedesktop.NetworkManager").ok()?;
    let nm: zbus::Proxy<'_> = zbus::proxy::Builder::new(conn)
        .destination(nm_dest.clone())
        .ok()?
        .path("/org/freedesktop/NetworkManager")
        .ok()?
        .interface("org.freedesktop.NetworkManager")
        .ok()?
        .cache_properties(CacheProperties::No)
        .build()
        .await
        .ok()?;

    let active_paths: Vec<zbus::zvariant::OwnedObjectPath> =
        nm.get_property("ActiveConnections").await.ok()?;

    for path in active_paths {
        let Ok(ac): zbus::Result<zbus::Proxy<'_>> = zbus::proxy::Builder::new(conn)
            .destination(nm_dest.clone())
            .ok()?
            .path(path.as_str())
            .ok()?
            .interface("org.freedesktop.NetworkManager.Connection.Active")
            .ok()?
            .cache_properties(CacheProperties::No)
            .build()
            .await
        else {
            continue;
        };
        let conn_type = ac.get_property::<String>("Type").await.unwrap_or_default();
        if conn_type != "802-11-wireless" {
            continue;
        }
        // State 2 = NM_ACTIVE_CONNECTION_STATE_ACTIVATED
        let state = ac.get_property::<u32>("State").await.unwrap_or(0);
        if state != 2 {
            continue;
        }
        if let Ok(id) = ac.get_property::<String>("Id").await
            && !id.trim().is_empty()
        {
            return Some(id);
        }
    }
    None
}
