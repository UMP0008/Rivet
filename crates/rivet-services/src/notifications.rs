use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::mpsc;
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::RequestNameFlags;
use zbus::interface;
use zbus::zvariant::OwnedValue;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingNotification {
    pub id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub timeout_ms: i32,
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
    tx: mpsc::Sender<IncomingNotification>,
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
        _actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = self.alloc.allocate(replaces_id);
        let _ = self
            .tx
            .send(IncomingNotification {
                id,
                app_name,
                app_icon,
                summary,
                body,
                timeout_ms: expire_timeout,
            })
            .await;
        id
    }

    fn close_notification(&self, _id: u32) {}

    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into()]
    }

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
    tx: mpsc::Sender<IncomingNotification>,
) -> NotificationServerStatus {
    let service = NotificationsDbus {
        alloc: NotificationIdAllocator::new(),
        tx,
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
        Ok(zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner) =>
        {
            // Keep D-Bus connection alive in background task.
            tokio::spawn(async move {
                let _keep_alive = conn;
                std::future::pending::<()>().await;
            });
            NotificationServerStatus::PrimaryOwned
        }
        Ok(reply) => NotificationServerStatus::CoexistenceFallback(format!(
            "org.freedesktop.Notifications already owned ({reply:?}); use rivetctl notify or --replace-notifications"
        )),
        Err(err) => NotificationServerStatus::CoexistenceFallback(format!(
            "could not claim org.freedesktop.Notifications: {err}"
        )),
    }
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
}
