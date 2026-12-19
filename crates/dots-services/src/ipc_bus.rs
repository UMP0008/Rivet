use dots_core::ipc::{IpcRequest, IpcResponse, decode_line, encode_line};
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

const PROBE_TIMEOUT: Duration = Duration::from_millis(150);

pub enum BindOutcome {
    Bound(IpcServer),
    AlreadyRunning,
}

pub struct IpcServer {
    listener: UnixListener,
    path: PathBuf,
}

impl IpcServer {
    pub async fn bind_or_detect_running(path: &Path) -> io::Result<BindOutcome> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }

        if path.exists() {
            if let Ok(Ok(IpcResponse::Pong)) =
                tokio::time::timeout(PROBE_TIMEOUT, send_request(path, &IpcRequest::Ping)).await
            {
                return Ok(BindOutcome::AlreadyRunning);
            }
            let _ = fs::remove_file(path);
        }

        let listener = UnixListener::bind(path)?;
        Ok(BindOutcome::Bound(Self {
            listener,
            path: path.to_path_buf(),
        }))
    }

    pub async fn serve<F, Fut>(self, handler: F) -> io::Result<()>
    where
        F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = IpcResponse> + Send,
    {
        let handler = std::sync::Arc::new(handler);
        loop {
            let (stream, _) = self.listener.accept().await?;
            let handler = handler.clone();
            tokio::spawn(async move {
                let _ = handle_connection(stream, handler).await;
            });
        }
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

async fn handle_connection<F, Fut>(stream: UnixStream, handler: std::sync::Arc<F>) -> io::Result<()>
where
    F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = IpcResponse> + Send,
{
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        return Ok(());
    }

    let response = match decode_line::<IpcRequest>(&line) {
        Ok(req) => handler(req).await,
        Err(err) => IpcResponse::Error {
            message: format!("invalid request: {err}"),
        },
    };

    let encoded = encode_line(&response).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes()).await?;
    writer.flush().await
}

pub async fn send_request(path: &Path, req: &IpcRequest) -> io::Result<IpcResponse> {
    let stream = UnixStream::connect(path).await?;
    let (reader, mut writer) = stream.into_split();
    let encoded = encode_line(req).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes()).await?;
    writer.flush().await?;

    let mut reader = BufReader::new(reader);
    let mut line = String::new();
    let n = reader.read_line(&mut line).await?;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "dots-shell closed IPC socket without response",
        ));
    }

    decode_line::<IpcResponse>(&line)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

pub fn default_socket_path() -> PathBuf {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("dots/shell.sock");
    }
    std::env::temp_dir().join("dots-shell.sock")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dots_core::ipc::{IpcRequest, IpcResponse};

    #[tokio::test]
    async fn recovers_stale_socket_and_detects_live_instance() {
        let dir = std::env::temp_dir().join(format!("dots-ipc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("shell.sock");

        {
            let _dead = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        }
        assert!(sock.exists());

        let BindOutcome::Bound(server) = IpcServer::bind_or_detect_running(&sock).await.unwrap()
        else {
            panic!("expected stale socket recovery");
        };
        let handle = tokio::spawn(server.serve(|req| async move {
            match req {
                IpcRequest::Ping => IpcResponse::Pong,
                _ => IpcResponse::Ok,
            }
        }));

        let second = IpcServer::bind_or_detect_running(&sock).await.unwrap();
        assert!(matches!(second, BindOutcome::AlreadyRunning));

        let resp = send_request(&sock, &IpcRequest::Ping).await.unwrap();
        assert_eq!(resp, IpcResponse::Pong);

        handle.abort();
        let _ = std::fs::remove_dir_all(dir);
    }
}
