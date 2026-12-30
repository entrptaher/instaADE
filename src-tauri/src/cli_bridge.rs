//! A CLI asks for one verified account over a private local channel. Give the
//! child instabox a loopback API for that command only. It never receives the
//! desktop's access or refresh token. Changing the dropdown cannot retarget it.
use crate::{
    accounts::Accounts,
    api::Client,
    cli_shared::{Answer, Request},
};
use anyhow::{Result, ensure};
use axum::{
    Router,
    body::{Body, HttpBody},
    extract::Request as HttpRequest,
    http::{StatusCode, header},
    response::Response,
};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
};

#[cfg(test)]
pub(crate) async fn listen(dir: &Path, accounts: Arc<Accounts>) -> Result<()> {
    listen_ready(dir, accounts, None).await
}

pub(crate) async fn listen_ready(
    dir: &Path,
    accounts: Arc<Accounts>,
    ready: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<()> {
    use std::fs;
    ensure!(dir.is_absolute(), "Missing config folder");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    // Only one desktop may answer for this CLI home, including when both
    // Preview and a release are open.
    let _owner = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("desktop.lock"))?;
    _owner.try_lock()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        let meta = fs::symlink_metadata(dir)?;
        // SAFETY: geteuid takes no arguments.
        let uid = unsafe { libc::geteuid() };
        ensure!(
            meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0,
            "Unsafe CLI folder"
        );
        let path = dir.join("desktop.sock");
        if let Ok(m) = fs::symlink_metadata(&path) {
            ensure!(
                m.file_type().is_socket() && m.uid() == uid,
                "Unexpected file at desktop socket"
            );
            fs::remove_file(&path)?;
        }
        let listener = tokio::net::UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        loop {
            let (stream, _) = listener.accept().await?;
            if stream.peer_cred().is_ok_and(|cred| cred.uid() == uid) {
                serve(stream, accounts.clone(), ());
            }
        }
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let endpoint = crate::cli_shared::Endpoint {
            port: listener.local_addr()?.port(),
            nonce: uuid::Uuid::new_v4().to_string(),
        };
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec(&endpoint)?)?;
        file.persist(dir.join("desktop.json"))?;
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        loop {
            let (stream, _) = listener.accept().await?;
            serve(stream, accounts.clone(), endpoint.nonce.clone());
        }
    }
}

#[cfg(unix)]
type Proof = ();
#[cfg(windows)]
type Proof = String;

fn serve(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    accounts: Arc<Accounts>,
    proof: Proof,
) {
    tokio::spawn(async move {
        let _ = connection(stream, accounts, proof).await;
    });
}

async fn connection(
    mut stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    accounts: Arc<Accounts>,
    _proof: Proof,
) -> Result<()> {
    let mut line = String::new();
    let mut input = BufReader::new((&mut stream).take(1024));
    tokio::time::timeout(Duration::from_secs(3), input.read_line(&mut line)).await??;
    let request: Request = serde_json::from_str(&line)?;
    #[cfg(windows)]
    ensure!(request.nonce == _proof, "Invalid CLI nonce");
    let rows = accounts.cli_accounts();
    let mut relay = None;
    let answer = if let Some(user) = request.user {
        let mut matches = rows.into_iter().filter(|(a, _)| a.user_id == user);
        if let Some((_, Some(client))) = matches.next()
            && matches.next().is_none()
        {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = listener.local_addr()?.port();
            let key = format!("ibk_{}", uuid::Uuid::new_v4().simple());
            relay = Some((listener, key.clone(), client, user));
            Answer::Connected { port, key }
        } else {
            Answer::Unavailable
        }
    } else {
        Answer::Accounts(rows.into_iter().map(|(a, _)| a).collect())
    };
    let mut bytes = serde_json::to_vec(&answer)?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    if let Some((listener, key, client, user)) = relay {
        let router = router(client, key, move || {
            accounts
                .cli_accounts()
                .iter()
                .any(|(a, _)| a.user_id == user && a.signed_in)
        });
        // The CLI parent holds the control stream for the child's lifetime.
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = stream.read_u8().await;
            })
            .await;
    }
    Ok(())
}

fn router(
    client: Client,
    key: String,
    valid: impl Fn() -> bool + Clone + Send + Sync + 'static,
) -> Router {
    Router::new().fallback(move |req: HttpRequest| {
        let (client, key, valid) = (client.clone(), key.clone(), valid.clone());
        async move {
            if req.headers().contains_key(header::ORIGIN)
                || req.headers().get("x-api-key").and_then(|v| v.to_str().ok()) != Some(&key)
                || !valid()
            {
                return Err(StatusCode::FORBIDDEN);
            }
            forward(client, req).await
        }
    })
}

async fn forward(client: Client, req: HttpRequest) -> Result<Response, StatusCode> {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path();
    let mut segments = path.split('/');
    if segments.next() != Some("")
        || segments.next() != Some("v1")
        || path.contains(['%', '\\'])
        || path.split('/').any(|s| matches!(s, "." | ".."))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Sandbox workflows only. No login, account management, key issuance or
    // access to arbitrary URLs, even for a caller with the local session key.
    match segments.next() {
        Some("machines" | "snapshots" | "operations" | "templates" | "usage") => {}
        Some("me" | "orgs") if parts.method == "GET" && segments.next().is_none() => {}
        _ => return Err(StatusCode::FORBIDDEN),
    }
    let url = client.cli_url(path, parts.uri.query());
    let mut out = client
        .cli_request(parts.method, url)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    for h in [
        "content-type",
        "range",
        "idempotency-key",
        "x-confirm-delete",
        "if-match",
        "accept",
        "content-length",
    ] {
        if let Some(v) = parts.headers.get(h) {
            out = out.header(h, v);
        }
    }
    if !body.is_end_stream() {
        out = out.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let reply = out.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    if reply.status().is_redirection() {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let mut response = Response::builder().status(reply.status());
    for h in [
        "content-type",
        "content-range",
        "retry-after",
        "x-request-id",
        "etag",
    ] {
        if let Some(v) = reply.headers().get(h) {
            response = response.header(h, v);
        }
    }
    response
        .body(Body::from_stream(reply.bytes_stream()))
        .map_err(|_| StatusCode::BAD_GATEWAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_is_scoped_to_the_session_and_only_sandbox_routes() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = Client::new(
            "http://127.0.0.1:1/".parse().unwrap(),
            Arc::new(crate::accounts::JustApproved("unused".into())),
        );
        let service = router(client, "test-local".into(), || true);
        let handle = tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });
        let browser = reqwest::Client::new();
        for (path, key) in [
            ("me", "other"),
            ("auth/logout", "test-local"),
            ("keys", "test-local"),
            ("orgs/a/keys", "test-local"),
        ] {
            let status = browser
                .get(format!("http://127.0.0.1:{port}/v1/{path}"))
                .header("x-api-key", key)
                .send()
                .await
                .unwrap()
                .status();
            assert_eq!(status, 403);
        }
        let status = browser
            .get(format!("http://127.0.0.1:{port}/v1/me"))
            .header("x-api-key", "test-local")
            .header("origin", "http://localhost")
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status, 403);
        handle.abort();
    }
}
