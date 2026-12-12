use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail};
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::crypto::decompress_zstd;
use crate::proto::message::{
    FileAction, FileDirectory, FileEntry, FileResponse, FileTransferBlock, FileTransferDone,
    FileTransferReceiveRequest, FileTransferSendConfirmRequest, FileTransferSendRequest, FileType,
    Message, ReadDir, file_action, file_response, file_transfer_send_confirm_request,
    login_response, message, misc,
};
use crate::proto::rendezvous::ConnType;
use crate::server::AppState;
use crate::session::ActiveSession;
use crate::upstream::{
    PeerStream, UpstreamConfig, build_login_request, close_peer_gracefully, connect_peer,
    read_initial_hash,
};

const FILE_OP_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_CHUNK_BYTES: usize = 128 * 1024;
const MAX_DOWNLOAD_BYTES: usize = 256 * 1024 * 1024;
const MAX_BLOCK_DECOMPRESS_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct ListingEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Debug, Serialize)]
pub struct FileListing {
    pub path: String,
    pub entries: Vec<ListingEntry>,
}

/// Persistent `ConnType::FileTransfer` upstream channel owned by an [`ActiveSession`].
#[derive(Debug)]
pub struct FileClient {
    peer: PeerStream,
    next_id: i32,
    initial_dir_consumed: bool,
}

impl std::fmt::Debug for PeerStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PeerStream")
            .field("secured", &self.is_secured())
            .finish()
    }
}

impl FileClient {
    async fn connect(
        cfg: &UpstreamConfig,
        password: Option<&str>,
        read_only: bool,
    ) -> anyhow::Result<Self> {
        let (mut peer, _) = connect_peer(cfg, ConnType::FileTransfer).await?;
        let hash = read_initial_hash(&mut peer, cfg).await?;
        let login = build_login_request(
            cfg,
            &hash,
            password,
            true,
            read_only,
            ConnType::FileTransfer,
            peer.remote_addr(),
        );
        peer.send_proto(&login).await?;

        let deadline = tokio::time::Instant::now() + FILE_OP_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let _ = close_peer_gracefully(&mut peer).await;
                bail!("timed out authenticating file transfer channel");
            }
            let Some(msg) = peer.recv_proto_timeout::<Message>(remaining).await? else {
                bail!("RustDesk host closed file transfer connection during login");
            };
            match msg.union {
                Some(message::Union::LoginResponse(lr)) => match lr.union {
                    Some(login_response::Union::PeerInfo(_)) => {
                        return Ok(Self {
                            peer,
                            next_id: 1,
                            initial_dir_consumed: false,
                        });
                    }
                    Some(login_response::Union::Error(err)) if err == "No Password Access" => {
                        continue;
                    }
                    Some(login_response::Union::Error(err)) => {
                        let _ = close_peer_gracefully(&mut peer).await;
                        bail!("{err}");
                    }
                    None => {}
                },
                Some(message::Union::TestDelay(t)) if !t.from_client => {
                    peer.send_proto(&Message {
                        union: Some(message::Union::TestDelay(t)),
                    })
                    .await?;
                }
                Some(message::Union::Misc(m)) => {
                    if let Some(misc::Union::CloseReason(reason)) = m.union {
                        bail!(
                            "{}",
                            if reason.is_empty() {
                                "file transfer channel closed by peer"
                            } else {
                                &reason
                            }
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn alloc_id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub async fn list_dir(&mut self, path: &str) -> anyhow::Result<FileListing> {
        // Real RustDesk immediately pushes an unsolicited FileResponse::Dir for the
        // host's default directory right after LoginResponse(PeerInfo) on a FileTransfer
        // channel. Consume it if the caller is asking for the default root ("").
        if !self.initial_dir_consumed && path.is_empty() {
            let probe_deadline = tokio::time::Instant::now() + Duration::from_millis(400);
            loop {
                let remaining =
                    probe_deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let msg = match tokio::time::timeout(remaining, self.peer.recv_proto::<Message>())
                    .await
                {
                    Ok(res) => match res? {
                        Some(msg) => msg,
                        None => bail!("file transfer channel closed"),
                    },
                    Err(_) => break,
                };
                match msg.union {
                    Some(message::Union::FileResponse(fr)) => match fr.union {
                        Some(file_response::Union::Dir(dir)) => {
                            self.initial_dir_consumed = true;
                            return Ok(listing_from_dir(dir));
                        }
                        Some(file_response::Union::Error(err)) => {
                            bail!("{}", err.error);
                        }
                        _ => {}
                    },
                    Some(message::Union::TestDelay(t)) if !t.from_client => {
                        self.peer
                            .send_proto(&Message {
                                union: Some(message::Union::TestDelay(t)),
                            })
                            .await?;
                    }
                    _ => {}
                }
            }
        }

        let req = Message {
            union: Some(message::Union::FileAction(FileAction {
                union: Some(file_action::Union::ReadDir(ReadDir {
                    path: path.to_string(),
                    include_hidden: false,
                })),
            })),
        };
        self.peer.send_proto(&req).await?;

        let requested_norm = normalize_remote_path(path);
        let deadline = tokio::time::Instant::now() + FILE_OP_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                bail!("timed out listing remote directory");
            }
            let Some(msg) = self.peer.recv_proto_timeout::<Message>(remaining).await? else {
                bail!("file transfer channel closed");
            };
            match msg.union {
                Some(message::Union::FileResponse(fr)) => match fr.union {
                    Some(file_response::Union::Dir(dir)) => {
                        let dir_norm = normalize_remote_path(&dir.path);
                        if !path.is_empty()
                            && !self.initial_dir_consumed
                            && dir_norm != requested_norm
                        {
                            self.initial_dir_consumed = true;
                            continue;
                        }
                        self.initial_dir_consumed = true;
                        return Ok(listing_from_dir(dir));
                    }
                    Some(file_response::Union::Error(err)) => {
                        bail!("{}", err.error);
                    }
                    _ => {}
                },
                Some(message::Union::TestDelay(t)) if !t.from_client => {
                    self.peer
                        .send_proto(&Message {
                            union: Some(message::Union::TestDelay(t)),
                        })
                        .await?;
                }
                _ => {}
            }
        }
    }

    pub async fn download_file(&mut self, path: &str) -> anyhow::Result<Vec<u8>> {
        let id = self.alloc_id();
        let req = Message {
            union: Some(message::Union::FileAction(FileAction {
                union: Some(file_action::Union::Send(FileTransferSendRequest {
                    id,
                    path: path.to_string(),
                    include_hidden: true,
                    file_num: 0,
                    file_type: 0,
                })),
            })),
        };
        self.peer.send_proto(&req).await?;

        let mut out = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                bail!("timed out downloading file");
            }
            let Some(msg) = self.peer.recv_proto_timeout::<Message>(remaining).await? else {
                bail!("file transfer channel closed during download");
            };
            match msg.union {
                Some(message::Union::FileResponse(fr)) => match fr.union {
                    Some(file_response::Union::Digest(d)) if d.id == id => {
                        let confirm = Message {
                            union: Some(message::Union::FileAction(FileAction {
                                union: Some(file_action::Union::SendConfirm(
                                    FileTransferSendConfirmRequest {
                                        id,
                                        file_num: d.file_num,
                                        union: Some(
                                            file_transfer_send_confirm_request::Union::OffsetBlk(0),
                                        ),
                                    },
                                )),
                            })),
                        };
                        self.peer.send_proto(&confirm).await?;
                    }
                    Some(file_response::Union::Block(blk)) if blk.id == id => {
                        let chunk = if blk.compressed {
                            decompress_zstd(&blk.data, MAX_BLOCK_DECOMPRESS_BYTES)?
                        } else {
                            blk.data
                        };
                        if out.len().saturating_add(chunk.len()) > MAX_DOWNLOAD_BYTES {
                            bail!("downloaded file exceeds {MAX_DOWNLOAD_BYTES} byte limit");
                        }
                        out.extend_from_slice(&chunk);
                    }
                    Some(file_response::Union::Done(d)) if d.id == id => {
                        return Ok(out);
                    }
                    Some(file_response::Union::Error(e)) if e.id == id => {
                        bail!("{}", e.error);
                    }
                    _ => {}
                },
                Some(message::Union::TestDelay(t)) if !t.from_client => {
                    self.peer
                        .send_proto(&Message {
                            union: Some(message::Union::TestDelay(t)),
                        })
                        .await?;
                }
                _ => {}
            }
        }
    }

    pub async fn upload_file(&mut self, dir: &str, name: &str, data: &[u8]) -> anyhow::Result<()> {
        validate_upload_filename(name)?;
        let id = self.alloc_id();
        let target_path = join_remote_path(dir, name);
        let recv_req = Message {
            union: Some(message::Union::FileAction(FileAction {
                union: Some(file_action::Union::Receive(FileTransferReceiveRequest {
                    id,
                    path: target_path,
                    files: vec![FileEntry {
                        entry_type: FileType::File as i32,
                        // `path` already points at the full target file path; RustDesk joins
                        // `entry.name` onto `path` whenever `entry.name` is non-empty.
                        name: String::new(),
                        is_hidden: false,
                        size: data.len() as u64,
                        modified_time: 0,
                    }],
                    file_num: 0,
                    total_size: data.len() as u64,
                })),
            })),
        };
        self.peer.send_proto(&recv_req).await?;

        if data.is_empty() {
            self.send_upload_block(id, 0, Vec::new()).await?;
        } else {
            for (blk_id, chunk) in data.chunks(UPLOAD_CHUNK_BYTES).enumerate() {
                self.send_upload_block(id, blk_id as u32, chunk.to_vec())
                    .await?;
            }
        }

        let done = Message {
            union: Some(message::Union::FileResponse(FileResponse {
                union: Some(file_response::Union::Done(FileTransferDone {
                    id,
                    file_num: 0,
                })),
            })),
        };
        self.peer.send_proto(&done).await?;

        // Wait for peer WriteDone confirmation or error.
        let deadline = tokio::time::Instant::now() + FILE_OP_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            let Some(msg) = self.peer.recv_proto_timeout::<Message>(remaining).await? else {
                bail!("file transfer channel closed during upload");
            };
            match msg.union {
                Some(message::Union::FileResponse(fr)) => match fr.union {
                    Some(file_response::Union::Done(d)) if d.id == id => return Ok(()),
                    Some(file_response::Union::Error(e)) if e.id == id => bail!("{}", e.error),
                    _ => {}
                },
                Some(message::Union::TestDelay(t)) if !t.from_client => {
                    self.peer
                        .send_proto(&Message {
                            union: Some(message::Union::TestDelay(t)),
                        })
                        .await?;
                }
                _ => {}
            }
        }
    }

    async fn send_upload_block(
        &mut self,
        id: i32,
        blk_id: u32,
        data: Vec<u8>,
    ) -> anyhow::Result<()> {
        let blk = Message {
            union: Some(message::Union::FileResponse(FileResponse {
                union: Some(file_response::Union::Block(FileTransferBlock {
                    id,
                    file_num: 0,
                    data,
                    compressed: false,
                    blk_id,
                })),
            })),
        };
        self.peer.send_proto(&blk).await
    }
}

fn normalize_remote_path(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
}

fn listing_from_dir(dir: FileDirectory) -> FileListing {
    let entries = dir
        .entries
        .into_iter()
        .map(|e| {
            let is_dir = matches!(
                FileType::try_from(e.entry_type),
                Ok(FileType::Dir | FileType::DirLink | FileType::DirDrive)
            );
            ListingEntry {
                name: e.name,
                dir: is_dir,
                size: e.size,
                mtime: e.modified_time.saturating_mul(1000),
            }
        })
        .collect();
    FileListing {
        path: dir.path,
        entries,
    }
}

fn validate_upload_filename(name: &str) -> anyhow::Result<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        bail!("invalid upload filename");
    }
    Ok(())
}

fn join_remote_path(dir: &str, name: &str) -> String {
    let trimmed = dir.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        name.to_string()
    } else if dir.contains('\\') && !dir.contains('/') {
        format!("{trimmed}\\{name}")
    } else {
        format!("{trimmed}/{name}")
    }
}

fn filename_from_path(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("download")
}

#[derive(Debug, Deserialize)]
pub struct FileQuery {
    pub session: Option<String>,
    pub path: Option<String>,
    pub name: Option<String>,
}

fn json_error(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        json!({ "error": msg }).to_string(),
    )
        .into_response()
}

async fn resolve_session(
    state: &AppState,
    token: Option<&str>,
) -> Result<Arc<ActiveSession>, Response> {
    let Some(token) = token.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(json_error(
            StatusCode::UNAUTHORIZED,
            "Missing session token",
        ));
    };
    state
        .sessions
        .get_by_token(token)
        .await
        .ok_or_else(|| json_error(StatusCode::UNAUTHORIZED, "Invalid or expired session token"))
}

async fn ensure_file_client<'a>(
    guard: &'a mut Option<FileClient>,
    session: &ActiveSession,
) -> anyhow::Result<&'a mut FileClient> {
    if guard.is_none() {
        let pw = session.effective_password().await;
        let client = FileClient::connect(
            &session.upstream,
            pw.as_deref(),
            session.policy.effective_read_only(),
        )
        .await?;
        *guard = Some(client);
    }
    guard
        .as_mut()
        .ok_or_else(|| anyhow!("file client unavailable"))
}

pub async fn list(State(state): State<Arc<AppState>>, Query(q): Query<FileQuery>) -> Response {
    let session = match resolve_session(&state, q.session.as_deref()).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if !session.policy.can_list_files() {
        return json_error(
            StatusCode::FORBIDDEN,
            "File listing is not permitted for this session",
        );
    }
    let path = q.path.unwrap_or_default();
    let mut guard = session.file_client.lock().await;
    let client = match ensure_file_client(&mut guard, &session).await {
        Ok(c) => c,
        Err(err) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                &format!("Failed to connect RustDesk file channel: {err}"),
            );
        }
    };
    match client.list_dir(&path).await {
        Ok(listing) => (StatusCode::OK, axum::Json(listing)).into_response(),
        Err(err) => {
            *guard = None;
            json_error(StatusCode::BAD_GATEWAY, &err.to_string())
        }
    }
}

pub async fn download(State(state): State<Arc<AppState>>, Query(q): Query<FileQuery>) -> Response {
    let session = match resolve_session(&state, q.session.as_deref()).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if !session.policy.allow_download() {
        return json_error(
            StatusCode::FORBIDDEN,
            "File download is not permitted for this session",
        );
    }
    let Some(path) = q.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Missing path parameter");
    };
    let mut guard = session.file_client.lock().await;
    let client = match ensure_file_client(&mut guard, &session).await {
        Ok(c) => c,
        Err(err) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                &format!("Failed to connect RustDesk file channel: {err}"),
            );
        }
    };
    match client.download_file(path).await {
        Ok(bytes) => {
            let fname = filename_from_path(path).replace(['"', '\\', '\r', '\n'], "_");
            let disp = format!("attachment; filename=\"{fname}\"");
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            if let Ok(val) = HeaderValue::from_str(&disp) {
                resp.headers_mut().insert(CONTENT_DISPOSITION, val);
            }
            resp
        }
        Err(err) => {
            *guard = None;
            json_error(StatusCode::BAD_GATEWAY, &err.to_string())
        }
    }
}

pub async fn upload(
    State(state): State<Arc<AppState>>,
    Query(q): Query<FileQuery>,
    body: Bytes,
) -> Response {
    let session = match resolve_session(&state, q.session.as_deref()).await {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    if !session.policy.allow_upload() {
        return json_error(
            StatusCode::FORBIDDEN,
            "File upload is not permitted for this session",
        );
    }
    let Some(name) = q.name.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return json_error(StatusCode::BAD_REQUEST, "Missing name parameter");
    };
    if let Err(err) = validate_upload_filename(name) {
        return json_error(StatusCode::BAD_REQUEST, &err.to_string());
    }
    let dir = q.path.unwrap_or_default();
    let mut guard = session.file_client.lock().await;
    let client = match ensure_file_client(&mut guard, &session).await {
        Ok(c) => c,
        Err(err) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                &format!("Failed to connect RustDesk file channel: {err}"),
            );
        }
    };
    match client.upload_file(&dir, name, &body).await {
        Ok(()) => (
            StatusCode::OK,
            [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
            json!({ "ok": true, "bytes": body.len() }).to_string(),
        )
            .into_response(),
        Err(err) => {
            *guard = None;
            json_error(StatusCode::BAD_GATEWAY, &err.to_string())
        }
    }
}
