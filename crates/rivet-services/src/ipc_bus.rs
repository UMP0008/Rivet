use rivet_core::ipc::{IpcRequest, IpcResponse, decode_line, encode_line};
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

const PROBE_TIMEOUT: Duration = Duration::from_millis(150);
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;

pub enum BindOutcome {
    Bound(IpcServer),
    AlreadyRunning,
}

pub struct IpcServer {
    listener: UnixListener,
    path: PathBuf,
    inode: Option<u64>,
}

impl IpcServer {
    pub async fn bind_or_detect_running(path: &Path) -> io::Result<BindOutcome> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }

        match UnixListener::bind(path) {
            Ok(listener) => {
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
                let inode = fs::symlink_metadata(path).ok().map(|m| m.ino());
                return Ok(BindOutcome::Bound(Self {
                    listener,
                    path: path.to_path_buf(),
                    inode,
                }));
            }
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {}
            Err(err) => return Err(err),
        }

        let meta = fs::symlink_metadata(path)?;
        let ft = meta.file_type();
        if !ft.is_socket() && !ft.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("refusing to unlink non-socket path at {}", path.display()),
            ));
        }

        match tokio::time::timeout(PROBE_TIMEOUT, send_request(path, &IpcRequest::Ping)).await {
            Ok(Ok(IpcResponse::Pong)) => Ok(BindOutcome::AlreadyRunning),
            Ok(Err(err))
                if matches!(
                    err.kind(),
                    io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                ) =>
            {
                fs::remove_file(path)?;
                let listener = UnixListener::bind(path)?;
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
                let inode = fs::symlink_metadata(path).ok().map(|m| m.ino());
                Ok(BindOutcome::Bound(Self {
                    listener,
                    path: path.to_path_buf(),
                    inode,
                }))
            }
            Ok(Err(err)) => Err(err),
            Ok(Ok(other)) => Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!(
                    "unexpected IPC probe response at {}: {other:?}",
                    path.display()
                ),
            )),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "existing IPC socket at {} timed out on probe",
                    path.display()
                ),
            )),
        }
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
        if let Some(expected_ino) = self.inode
            && let Ok(meta) = fs::symlink_metadata(&self.path)
            && meta.ino() == expected_ino
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

async fn handle_connection<F, Fut>(stream: UnixStream, handler: std::sync::Arc<F>) -> io::Result<()>
where
    F: Fn(IpcRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = IpcResponse> + Send,
{
    // Enforce same-UID peer authentication via SO_PEERCRED before reading any bytes (fail-closed).
    let cred = stream.peer_cred().map_err(|err| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("IPC peer credential check failed: {err}"),
        )
    })?;
    if cred.uid() != current_uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "IPC peer UID mismatch",
        ));
    }

    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader.take(MAX_IPC_LINE_BYTES));
    let mut line = String::new();
    let read_res = tokio::time::timeout(IPC_READ_TIMEOUT, reader.read_line(&mut line)).await;
    let n = match read_res {
        Ok(Ok(n)) => n,
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "IPC request read timed out",
            ));
        }
    };
    if n == 0 {
        return Ok(());
    }
    if n as u64 >= MAX_IPC_LINE_BYTES && !line.ends_with('\n') {
        let resp = IpcResponse::Error {
            message: "IPC request exceeds maximum allowed size".into(),
        };
        let encoded =
            encode_line(&resp).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        writer.write_all(encoded.as_bytes()).await?;
        return writer.flush().await;
    }

    let response = match decode_line::<IpcRequest>(&line) {
        Ok(req) => handler(req).await,
        Err(err) => IpcResponse::Error {
            message: format!("invalid request: {err}"),
        },
    };

    let encoded =
        encode_line(&response).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes()).await?;
    writer.flush().await
}

pub async fn send_request(path: &Path, req: &IpcRequest) -> io::Result<IpcResponse> {
    let stream = UnixStream::connect(path).await?;
    let (reader, mut writer) = stream.into_split();
    let encoded =
        encode_line(req).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes()).await?;
    writer.flush().await?;

    let mut reader = BufReader::new(reader.take(MAX_IPC_LINE_BYTES));
    let mut line = String::new();
    let n = tokio::time::timeout(IPC_READ_TIMEOUT, reader.read_line(&mut line))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC response read timed out"))??;
    if n == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "rivet-shell closed IPC socket without response",
        ));
    }
    if n as u64 >= MAX_IPC_LINE_BYTES && !line.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC response exceeds maximum allowed size",
        ));
    }

    decode_line::<IpcResponse>(&line).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn current_uid() -> u32 {
    fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(0)
}

fn fallback_socket_path_in(base: &Path) -> PathBuf {
    base.join(format!("rivet-uid-{}", current_uid()))
        .join("shell.sock")
}

pub fn default_socket_path() -> PathBuf {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("rivet/shell.sock");
    }
    fallback_socket_path_in(&std::env::temp_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rivet_core::ipc::{IpcRequest, IpcResponse};

    #[tokio::test]
    async fn refuses_to_unlink_regular_file_at_socket_path() {
        let dir = std::env::temp_dir().join(format!("rivet-ipc-regfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shell.sock");
        std::fs::write(&file, b"keep-me").unwrap();

        let err = IpcServer::bind_or_detect_running(&file).await;
        assert!(err.is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep-me");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fallback_socket_path_uses_dedicated_subdirectory() {
        let path = fallback_socket_path_in(Path::new("/tmp"));
        assert_ne!(path.parent().unwrap(), Path::new("/tmp"));
        assert!(path.ends_with("shell.sock"));
    }

    #[tokio::test]
    async fn recovers_stale_socket_and_detects_live_instance() {
        let dir = std::env::temp_dir().join(format!("rivet-ipc-{}", std::process::id()));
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
