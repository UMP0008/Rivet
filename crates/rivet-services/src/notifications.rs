use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::mpsc;
use zbus::Connection;
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::zvariant::OwnedValue;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationUrgency {
    Low,
    #[default]
    Normal,
    Critical,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingNotification {
    pub id: u32,
    pub replaces_id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub desktop_entry: Option<String>,
    pub image_path: Option<String>,
    pub summary: String,
    pub body: String,
    /// Action pairs `(action_key, label)` from `org.freedesktop.Notifications.Notify`.
    pub actions: Vec<(String, String)>,
    pub urgency: NotificationUrgency,
    pub timeout_ms: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationReply {
    ActionInvoked { id: u32, action_key: String },
    Closed { id: u32, reason: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    Notify(IncomingNotification),
    Close(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationServerStatus {
    PrimaryOwned,
    CoexistenceFallback(String),
}

pub struct NotificationIdAllocator {
    next: AtomicU32,
}

impl Default for NotificationIdAllocator {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationIdAllocator {
    pub fn new() -> Self {
        Self {
            next: AtomicU32::new(1),
        }
    }

    pub fn allocate(&self, replaces_id: u32) -> u32 {
        if replaces_id != 0 {
            replaces_id
        } else {
            let id = self.next.fetch_add(1, Ordering::Relaxed);
            if id == 0 {
                self.next.fetch_add(1, Ordering::Relaxed)
            } else {
                id
            }
        }
    }
}

struct NotificationsDbus {
    alloc: NotificationIdAllocator,
    tx: mpsc::Sender<NotificationEvent>,
}

fn parse_hints(
    hints: &HashMap<String, OwnedValue>,
) -> (NotificationUrgency, Option<String>, Option<String>) {
    let urgency = hints
        .get("urgency")
        .and_then(|v| {
            u8::try_from(v)
                .ok()
                .or_else(|| i32::try_from(v).ok().map(|n| n.clamp(0, 2) as u8))
                .or_else(|| u32::try_from(v).ok().map(|n| n.min(2) as u8))
        })
        .map(|lvl| match lvl {
            0 => NotificationUrgency::Low,
            2 => NotificationUrgency::Critical,
            _ => NotificationUrgency::Normal,
        })
        .unwrap_or(NotificationUrgency::Normal);

    let desktop_entry = hints
        .get("desktop-entry")
        .and_then(|v| <&str>::try_from(v).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let image_path = hints
        .get("image-path")
        .or_else(|| hints.get("image_path"))
        .and_then(|v| <&str>::try_from(v).ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    (urgency, desktop_entry, image_path)
}

/// Strips simple notification markup (`<b>`, `<i>`, `<u>`, `<a ...>`, `<br>`) and decodes common
/// XML/HTML entities so notification cards always display crisp plain text.
pub fn sanitize_notification_text(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for tc in chars.by_ref() {
                if tc == '>' {
                    closed = true;
                    break;
                }
                tag.push(tc);
                if tag.len() > 64 {
                    break;
                }
            }
            if closed {
                let lower = tag.trim().to_ascii_lowercase();
                if lower == "br" || lower == "br/" || lower == "br /" {
                    stripped.push(' ');
                }
            } else {
                stripped.push('<');
                stripped.push_str(&tag);
            }
        } else {
            stripped.push(c);
        }
    }

    let decoded = stripped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    // Collapse runs of whitespace/newlines into single spaces for clean card typography.
    let mut out = String::with_capacity(decoded.len());
    let mut prev_ws = false;
    for ch in decoded.chars() {
        if ch.is_whitespace() {
            if !prev_ws && !out.is_empty() {
                out.push(' ');
            }
            prev_ws = true;
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out.trim_end().to_string()
}

fn parse_action_pairs(raw: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for [key, label] in raw.as_chunks::<2>().0 {
        let key = key.trim();
        let label = label.trim();
        if !key.is_empty() && !label.is_empty() && key != "default" {
            out.push((key.to_string(), label.to_string()));
        }
        if out.len() >= 3 {
            break;
        }
    }
    out
}

#[interface(name = "org.freedesktop.Notifications")]
impl NotificationsDbus {
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = self.alloc.allocate(replaces_id);
        let (urgency, desktop_entry, image_path) = parse_hints(&hints);
        let parsed_actions = parse_action_pairs(&actions);
        let _ = self
            .tx
            .send(NotificationEvent::Notify(IncomingNotification {
                id,
                replaces_id,
                app_name,
                app_icon,
                desktop_entry,
                image_path,
                summary: sanitize_notification_text(&summary),
                body: sanitize_notification_text(&body),
                actions: parsed_actions,
                urgency,
                timeout_ms: expire_timeout,
            }))
            .await;
        id
    }

    async fn close_notification(&self, id: u32) {
        if id != 0 {
            let _ = self.tx.send(NotificationEvent::Close(id)).await;
        }
    }

    fn get_capabilities(&self) -> Vec<String> {
        vec![
            "actions".into(),
            "body".into(),
            "body-markup".into(),
            "persistence".into(),
        ]
    }

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "Rivet".into(),
            "Rivet".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

pub async fn spawn_notification_server(
    replace_existing: bool,
    tx: mpsc::Sender<NotificationEvent>,
    mut reply_rx: mpsc::Receiver<NotificationReply>,
) -> NotificationServerStatus {
    let service = NotificationsDbus {
        alloc: NotificationIdAllocator::new(),
        tx: tx.clone(),
    };

    let flags = if replace_existing {
        RequestNameFlags::AllowReplacement
            | RequestNameFlags::ReplaceExisting
            | RequestNameFlags::DoNotQueue
    } else {
        RequestNameFlags::DoNotQueue.into()
    };

    let builder = match ConnectionBuilder::session() {
        Ok(b) => b,
        Err(err) => {
            return NotificationServerStatus::CoexistenceFallback(format!(
                "session D-Bus unavailable: {err}"
            ));
        }
    };

    let builder = match builder.serve_at("/org/freedesktop/Notifications", service) {
        Ok(b) => b,
        Err(err) => {
            return NotificationServerStatus::CoexistenceFallback(format!(
                "could not register notification object: {err}"
            ));
        }
    };

    let conn = match builder.build().await {
        Ok(c) => c,
        Err(err) => {
            return NotificationServerStatus::CoexistenceFallback(format!(
                "could not connect to session D-Bus: {err}"
            ));
        }
    };

    match conn
        .request_name_with_flags("org.freedesktop.Notifications", flags)
        .await
    {
        Ok(
            zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner,
        ) => {
            // Keep D-Bus connection alive and emit ActionInvoked / NotificationClosed signals.
            tokio::spawn(async move {
                let iface_ref = conn
                    .object_server()
                    .interface::<_, NotificationsDbus>("/org/freedesktop/Notifications")
                    .await
                    .ok();
                while let Some(reply) = reply_rx.recv().await {
                    let Some(ref iface) = iface_ref else {
                        continue;
                    };
                    let emitter = iface.signal_emitter();
                    match reply {
                        NotificationReply::ActionInvoked { id, action_key } => {
                            let _ =
                                NotificationsDbus::action_invoked(emitter, id, &action_key).await;
                        }
                        NotificationReply::Closed { id, reason } => {
                            let _ =
                                NotificationsDbus::notification_closed(emitter, id, reason).await;
                        }
                    }
                }
                let _keep_alive = conn;
                std::future::pending::<()>().await;
            });
            NotificationServerStatus::PrimaryOwned
        }
        Ok(reply) => {
            spawn_notification_monitor(tx);
            NotificationServerStatus::CoexistenceFallback(format!(
                "monitoring org.freedesktop.Notifications alongside existing daemon ({reply:?})"
            ))
        }
        Err(err) => {
            spawn_notification_monitor(tx);
            NotificationServerStatus::CoexistenceFallback(format!(
                "monitoring org.freedesktop.Notifications (name claim returned: {err})"
            ))
        }
    }
}

/// Passive D-Bus monitor fallback used when another shell already owns `org.freedesktop.Notifications`.
/// Wakes strictly on real `Notify` / `CloseNotification` calls (0.0% idle CPU).
fn spawn_notification_monitor(tx: mpsc::Sender<NotificationEvent>) {
    tokio::spawn(async move {
        let Ok(conn) = Connection::session().await else {
            return;
        };
        let rules = [
            "type='method_call',interface='org.freedesktop.Notifications',member='Notify'",
            "type='method_call',interface='org.freedesktop.Notifications',member='CloseNotification'",
        ];
        let res = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus.Monitoring"),
                "BecomeMonitor",
                &(&rules[..], 0u32),
            )
            .await;
        if res.is_err() {
            return;
        }

        let alloc = NotificationIdAllocator::new();
        let mut stream = zbus::MessageStream::from(&conn);
        while let Some(Ok(msg)) = stream.next().await {
            let member = msg.header().member().map(|m| m.as_str().to_string());
            if member.as_deref() == Some("CloseNotification") {
                if let Ok(id) = msg.body().deserialize::<u32>()
                    && id != 0
                {
                    let _ = tx.send(NotificationEvent::Close(id)).await;
                }
                continue;
            }
            type NotifyArgs = (
                String,
                u32,
                String,
                String,
                String,
                Vec<String>,
                HashMap<String, OwnedValue>,
                i32,
            );
            let Ok((
                app_name,
                replaces_id,
                app_icon,
                summary,
                body,
                actions,
                hints,
                expire_timeout,
            )) = msg.body().deserialize::<NotifyArgs>()
            else {
                continue;
            };
            let id = alloc.allocate(replaces_id);
            let (urgency, desktop_entry, image_path) = parse_hints(&hints);
            let _ = tx
                .send(NotificationEvent::Notify(IncomingNotification {
                    id,
                    replaces_id,
                    app_name,
                    app_icon,
                    desktop_entry,
                    image_path,
                    summary: sanitize_notification_text(&summary),
                    body: sanitize_notification_text(&body),
                    actions: parse_action_pairs(&actions),
                    urgency,
                    timeout_ms: expire_timeout,
                }))
                .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocates_nonzero_ids_and_reuses_explicit_replace_id() {
        let alloc = NotificationIdAllocator::new();
        assert_eq!(alloc.allocate(0), 1);
        assert_eq!(alloc.allocate(0), 2);
        assert_eq!(alloc.allocate(42), 42);
    }

    #[test]
    fn sanitizes_html_markup_and_entities() {
        assert_eq!(
            sanitize_notification_text(
                "<b>Hello</b> &amp; <i>welcome</i><br/>to &quot;Rivet&quot;\n  now"
            ),
            "Hello & welcome to \"Rivet\" now"
        );
    }
}
