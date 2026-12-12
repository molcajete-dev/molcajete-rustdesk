use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message as AxumMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::crypto::{decompress_zstd, hash_password};
use crate::policy::ClientCommandAction;
use crate::proto::message::permission_info::Permission;
use crate::proto::message::{
    Auth2FA, Clipboard, ClipboardFormat, ControlKey, KeyEvent, KeyboardMode, Message, Misc,
    MouseEvent, SwitchDisplay, TestDelay, key_event, login_response, message, misc, video_frame,
};
use crate::proto::rendezvous::ConnType;
use crate::server::AppState;
use crate::session::ActiveSession;
use crate::upstream::{
    PeerWriter, UpstreamConfig, build_login_request, connect_peer, read_initial_hash,
};

const MAX_WS_BYTES: usize = 64 << 20;
const STATS_INTERVAL: Duration = Duration::from_secs(5);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const MAX_CURSOR_SIZE: i32 = 512;
const MAX_CLIPBOARD_BYTES: usize = 4 * 1024 * 1024;

const CLOSE_SESSION_ENDED: u16 = 4410;
const CLOSE_UPSTREAM_FAILED: u16 = 4402;
const CLOSE_REPLACED: u16 = 4409;

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub session: Option<String>,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let Some(token) = query
        .session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (StatusCode::UNAUTHORIZED, "Missing session token").into_response();
    };

    let Some(session) = state.sessions.get_by_token(token).await else {
        return (StatusCode::UNAUTHORIZED, "Invalid or expired session token").into_response();
    };

    ws.max_message_size(MAX_WS_BYTES)
        .on_upgrade(move |socket| handle_ws(socket, session))
}

struct SessionMetricsGuard {
    started: Instant,
    outcome: &'static str,
}

impl SessionMetricsGuard {
    fn new() -> Self {
        metrics::gauge!("molcajete_rustdesk_sessions_active").increment(1.0);
        Self {
            started: Instant::now(),
            outcome: "closed",
        }
    }

    fn set_outcome(&mut self, outcome: &'static str) {
        self.outcome = outcome;
    }
}

impl Drop for SessionMetricsGuard {
    fn drop(&mut self) {
        metrics::gauge!("molcajete_rustdesk_sessions_active").decrement(1.0);
        metrics::histogram!(
            "molcajete_rustdesk_session_duration_seconds",
            "outcome" => self.outcome
        )
        .record(self.started.elapsed().as_secs_f64());
    }
}

async fn handle_ws(socket: WebSocket, session: Arc<ActiveSession>) {
    let (ws_id, ws_cancel) = session.attach_ws().await;
    let session_id = session.session_id.clone();
    let mut metrics_guard = SessionMetricsGuard::new();
    info!(
        session_id = %session_id,
        user = %session.username,
        connection_id = %session.connection_id,
        target = %session.upstream.peer_id_label(),
        "Browser WebSocket connected to molcajete-rustdesk"
    );

    let (mut browser_tx, mut browser_rx) = socket.split();

    let connect_started = Instant::now();
    let mut peer = match connect_peer(&session.upstream, ConnType::DefaultConn).await {
        Ok((peer, direct)) => {
            metrics::histogram!(
                "molcajete_rustdesk_upstream_connect_seconds",
                "outcome" => "ok",
                "direct" => if direct { "true" } else { "false" }
            )
            .record(connect_started.elapsed().as_secs_f64());
            peer
        }
        Err(err) => {
            metrics::histogram!(
                "molcajete_rustdesk_upstream_connect_seconds",
                "outcome" => "error",
                "direct" => "false"
            )
            .record(connect_started.elapsed().as_secs_f64());
            metrics_guard.set_outcome("upstream_failed");
            warn!(session_id = %session_id, error = %err, "Failed to connect upstream RustDesk peer");
            send_close_and_detach(
                &mut browser_tx,
                &session,
                ws_id,
                CLOSE_UPSTREAM_FAILED,
                &err.to_string(),
            )
            .await;
            return;
        }
    };

    let hash = match read_initial_hash(&mut peer, &session.upstream).await {
        Ok(h) => h,
        Err(err) => {
            metrics_guard.set_outcome("handshake_failed");
            warn!(session_id = %session_id, error = %err, "RustDesk peer handshake failed");
            send_close_and_detach(
                &mut browser_tx,
                &session,
                ws_id,
                CLOSE_UPSTREAM_FAILED,
                &err.to_string(),
            )
            .await;
            return;
        }
    };

    let remote_addr = peer.remote_addr();
    let mut candidate_password = session.effective_password().await;
    let initial_login = build_login_request(
        &session.upstream,
        &hash,
        candidate_password.as_deref(),
        true,
        session.policy.effective_read_only(),
        ConnType::DefaultConn,
        remote_addr,
    );
    if let Err(err) = peer.send_proto(&initial_login).await {
        metrics_guard.set_outcome("upstream_failed");
        send_close_and_detach(
            &mut browser_tx,
            &session,
            ws_id,
            CLOSE_UPSTREAM_FAILED,
            &err.to_string(),
        )
        .await;
        return;
    }

    let (mut up_tx, mut up_rx) = peer.into_split();
    let (to_browser_tx, mut to_browser_rx) = mpsc::channel::<AxumMsg>(256);

    let browser_writer = tokio::spawn(async move {
        while let Some(msg) = to_browser_rx.recv().await {
            if browser_tx.send(msg).await.is_err() {
                break;
            }
        }
        let _ = browser_tx.close().await;
    });

    if candidate_password.is_none()
        || session.upstream.approval_mode == crate::upstream::ApprovalMode::Click
    {
        let can_pw = session.upstream.approval_mode != crate::upstream::ApprovalMode::Click;
        let _ = to_browser_tx
            .send(AxumMsg::Text(
                json!({
                    "t": "auth_required",
                    "mode": if can_pw { "password_or_click" } else { "click_only" },
                    "canPassword": can_pw,
                    "waitingApproval": true,
                })
                .to_string()
                .into(),
            ))
            .await;
    }

    let bytes_to_browser = Arc::new(AtomicU64::new(0));
    let bytes_to_host = Arc::new(AtomicU64::new(0));
    let mut latest_rtt_ms: Option<f64> = None;
    let mut authorized = false;
    let mut browser_wants_audio = true;
    let mut display_origin = (0i32, 0i32);
    let mut video_seq = 0u32;
    let mut held_keys = HeldKeys::default();
    let started = Instant::now();

    let mut keepalive_tick = tokio::time::interval(KEEPALIVE_INTERVAL);
    keepalive_tick.tick().await;
    let mut stats_tick = tokio::time::interval(STATS_INTERVAL);
    stats_tick.tick().await;

    let mut close_frame: Option<CloseFrame> = None;

    loop {
        tokio::select! {
            _ = ws_cancel.cancelled() => {
                let is_replaced = !session.cancel.is_cancelled();
                if is_replaced {
                    metrics_guard.set_outcome("replaced");
                    close_frame = Some(CloseFrame {
                        code: CLOSE_REPLACED,
                        reason: "Replaced by another connection".into(),
                    });
                } else {
                    metrics_guard.set_outcome("terminated");
                    close_frame = Some(CloseFrame {
                        code: CLOSE_SESSION_ENDED,
                        reason: "Session ended".into(),
                    });
                }
                let _ = release_held_keys(&mut held_keys, &mut up_tx).await;
                let _ = send_close_reason(&mut up_tx).await;
                break;
            }
            _ = keepalive_tick.tick() => {
                let ping = Message {
                    union: Some(message::Union::TestDelay(TestDelay {
                        time: started.elapsed().as_millis() as i64,
                        from_client: true,
                        last_delay: 0,
                        target_bitrate: 0,
                    })),
                };
                if up_tx.send_msg(&ping).await.is_err() {
                    metrics_guard.set_outcome("upstream_closed");
                    break;
                }
            }
            _ = stats_tick.tick() => {
                let payload = json!({
                    "t": "molcajete_stats",
                    "rttMs": latest_rtt_ms,
                    "bytesToBrowser": bytes_to_browser.load(Ordering::Relaxed),
                    "bytesToHost": bytes_to_host.load(Ordering::Relaxed),
                })
                .to_string();
                let _ = to_browser_tx.try_send(AxumMsg::Text(payload.into()));
            }
            up_item = up_rx.recv_msg() => {
                match up_item {
                    Ok(Some(msg)) => {
                        match handle_upstream_msg(
                            msg,
                            &session,
                            &mut authorized,
                            &candidate_password,
                            &mut browser_wants_audio,
                            &mut display_origin,
                            &mut video_seq,
                            &mut latest_rtt_ms,
                            started,
                            &bytes_to_browser,
                            &mut up_tx,
                            &to_browser_tx,
                        ).await {
                            UpstreamAction::Continue => {}
                            UpstreamAction::Close(frame) => {
                                if !authorized {
                                    metrics_guard.set_outcome("auth_failed");
                                }
                                close_frame = Some(frame);
                                break;
                            }
                        }
                    }
                    Ok(None) => {
                        metrics_guard.set_outcome("upstream_closed");
                        close_frame = Some(CloseFrame {
                            code: if authorized { 1000 } else { CLOSE_UPSTREAM_FAILED },
                            reason: if authorized {
                                "Remote host disconnected".into()
                            } else {
                                "Connection rejected or closed by remote host".into()
                            },
                        });
                        break;
                    }
                    Err(err) => {
                        metrics_guard.set_outcome("upstream_error");
                        warn!(session_id = %session_id, error = %err, "Upstream RustDesk read error");
                        close_frame = Some(CloseFrame {
                            code: CLOSE_UPSTREAM_FAILED,
                            reason: truncate_reason(&err.to_string()).into(),
                        });
                        break;
                    }
                }
            }
            ws_item = browser_rx.next() => {
                match ws_item {
                    Some(Ok(AxumMsg::Text(text))) => {
                        session.touch().await;
                        bytes_to_host.fetch_add(text.len() as u64, Ordering::Relaxed);
                        if !handle_browser_text(
                            &text,
                            &session,
                            &session.upstream,
                            remote_addr,
                            &hash,
                            authorized,
                            &mut candidate_password,
                            &mut browser_wants_audio,
                            display_origin,
                            &mut held_keys,
                            &mut up_tx,
                        ).await {
                            break;
                        }
                    }
                    Some(Ok(AxumMsg::Binary(_))) => {
                        session.touch().await;
                    }
                    Some(Ok(AxumMsg::Close(_))) | None => {
                        let _ = release_held_keys(&mut held_keys, &mut up_tx).await;
                        let _ = send_close_reason(&mut up_tx).await;
                        break;
                    }
                    Some(Ok(AxumMsg::Ping(_) | AxumMsg::Pong(_))) => {
                        session.touch().await;
                    }
                    Some(Err(err)) => {
                        debug!(session_id = %session_id, error = %err, "Browser WS error");
                        let _ = release_held_keys(&mut held_keys, &mut up_tx).await;
                        let _ = send_close_reason(&mut up_tx).await;
                        break;
                    }
                }
            }
        }
    }

    if let Some(frame) = close_frame {
        let _ = to_browser_tx.send(AxumMsg::Close(Some(frame))).await;
    }
    drop(to_browser_tx);
    let _ = browser_writer.await;
    session.detach_ws(ws_id).await;
    info!(session_id = %session_id, "RustDesk WebSocket session closed");
}

enum UpstreamAction {
    Continue,
    Close(CloseFrame),
}

#[allow(clippy::too_many_arguments)]
async fn handle_upstream_msg(
    msg: Message,
    session: &ActiveSession,
    authorized: &mut bool,
    candidate_password: &Option<String>,
    browser_wants_audio: &mut bool,
    display_origin: &mut (i32, i32),
    video_seq: &mut u32,
    latest_rtt_ms: &mut Option<f64>,
    started: Instant,
    bytes_to_browser: &AtomicU64,
    up_tx: &mut PeerWriter,
    to_browser_tx: &mpsc::Sender<AxumMsg>,
) -> UpstreamAction {
    match msg.union {
        Some(message::Union::LoginResponse(lr)) => match lr.union {
            Some(login_response::Union::PeerInfo(pi)) => {
                *authorized = true;
                session
                    .set_verified_password(candidate_password.clone())
                    .await;
                let selected = pi.current_display;
                let (orig_x, orig_y, width, height) = pi
                    .displays
                    .get(selected.max(0) as usize)
                    .or_else(|| pi.displays.first())
                    .map(|d| (d.x, d.y, d.width, d.height))
                    .unwrap_or((0, 0, 1280, 720));
                *display_origin = (orig_x, orig_y);

                let displays: Vec<_> = pi
                    .displays
                    .iter()
                    .enumerate()
                    .map(|(idx, d)| {
                        json!({
                            "id": idx,
                            "name": if d.name.is_empty() { format!("Display {}", idx + 1) } else { d.name.clone() },
                            "width": d.width,
                            "height": d.height,
                        })
                    })
                    .collect();

                let hello = json!({
                    "t": "hello",
                    "w": width,
                    "h": height,
                    "os": pi.platform,
                    "hostname": pi.hostname,
                    "audio": session.policy.effective_audio(),
                    "readOnly": session.policy.effective_read_only(),
                    "files": {
                        "upload": session.policy.allow_upload(),
                        "download": session.policy.allow_download(),
                    },
                    "displays": {
                        "selected": selected,
                        "available": displays,
                    },
                    "molcajete": {
                        "disableCopy": session.policy.disable_copy,
                        "disablePaste": session.policy.disable_paste,
                        "presentMode": session.policy.present_mode,
                    }
                })
                .to_string();
                let _ = send_text_counted(to_browser_tx, bytes_to_browser, hello).await;
                UpstreamAction::Continue
            }
            Some(login_response::Union::Error(err)) => {
                let auth_prompt = match err.as_str() {
                    "No Password Access" => Some(json!({
                        "t": "auth_required",
                        "mode": "click_only",
                        "canPassword": false,
                        "waitingApproval": true,
                    })),
                    "Empty Password" | "Wrong Password" => Some(json!({
                        "t": "auth_required",
                        "mode": "password",
                        "canPassword": true,
                        "waitingApproval": true,
                        "error": err,
                    })),
                    "2FA Required" | "Wrong 2FA Code" => Some(json!({
                        "t": "auth_required",
                        "mode": "2fa",
                        "canPassword": false,
                        "waitingApproval": false,
                        "error": if err == "2FA Required" { serde_json::Value::Null } else { json!(err) },
                    })),
                    _ => None,
                };
                if let Some(prompt) = auth_prompt {
                    let _ = send_text_counted(to_browser_tx, bytes_to_browser, prompt.to_string())
                        .await;
                    UpstreamAction::Continue
                } else {
                    UpstreamAction::Close(CloseFrame {
                        code: CLOSE_UPSTREAM_FAILED,
                        reason: truncate_reason(&err).into(),
                    })
                }
            }
            None => UpstreamAction::Continue,
        },
        Some(message::Union::TestDelay(t)) => {
            if t.from_client {
                let now_ms = started.elapsed().as_millis() as i64;
                if now_ms >= t.time {
                    *latest_rtt_ms = Some((now_ms - t.time) as f64);
                }
            } else {
                if t.last_delay > 0 {
                    *latest_rtt_ms = Some(t.last_delay as f64);
                }
                let _ = up_tx
                    .send_msg(&Message {
                        union: Some(message::Union::TestDelay(t)),
                    })
                    .await;
            }
            UpstreamAction::Continue
        }
        Some(message::Union::VideoFrame(vf)) if *authorized => {
            let display = vf.display.clamp(0, i32::from(u8::MAX)) as u8;
            let (codec_id, frames) = match vf.union {
                Some(video_frame::Union::Vp9s(v)) => (1u8, v.frames),
                Some(video_frame::Union::H264s(v)) => (2u8, v.frames),
                Some(video_frame::Union::H265s(v)) => (3u8, v.frames),
                Some(video_frame::Union::Vp8s(v)) => (4u8, v.frames),
                Some(video_frame::Union::Av1s(v)) => (5u8, v.frames),
                None => return UpstreamAction::Continue,
            };
            for frame in frames {
                *video_seq = video_seq.wrapping_add(1);
                let mut pkt = Vec::with_capacity(16 + frame.data.len());
                pkt.push(0x01);
                pkt.push(codec_id);
                pkt.push(u8::from(frame.key));
                pkt.push(display);
                pkt.extend_from_slice(&video_seq.to_be_bytes());
                pkt.extend_from_slice(&frame.pts.to_be_bytes());
                pkt.extend_from_slice(&frame.data);
                let _ = send_bin_counted(to_browser_tx, bytes_to_browser, pkt).await;
            }
            UpstreamAction::Continue
        }
        Some(message::Union::AudioFrame(af)) if *authorized => {
            if session.policy.effective_audio() && *browser_wants_audio && !af.data.is_empty() {
                let mut pkt = Vec::with_capacity(1 + af.data.len());
                pkt.push(0x02);
                pkt.extend_from_slice(&af.data);
                let _ = send_bin_counted(to_browser_tx, bytes_to_browser, pkt).await;
            }
            UpstreamAction::Continue
        }
        Some(message::Union::CursorData(cd)) if *authorized => {
            if (1..=MAX_CURSOR_SIZE).contains(&cd.width)
                && (1..=MAX_CURSOR_SIZE).contains(&cd.height)
                && (0..cd.width).contains(&cd.hotx)
                && (0..cd.height).contains(&cd.hoty)
            {
                let expected = (cd.width as usize) * (cd.height as usize) * 4;
                if let Ok(rgba) = decompress_zstd(&cd.colors, expected)
                    && rgba.len() == expected
                {
                    let mut pkt = Vec::with_capacity(17 + rgba.len());
                    pkt.push(0x03);
                    pkt.extend_from_slice(&cd.id.to_be_bytes());
                    pkt.extend_from_slice(&(cd.hotx as i16).to_be_bytes());
                    pkt.extend_from_slice(&(cd.hoty as i16).to_be_bytes());
                    pkt.extend_from_slice(&(cd.width as u16).to_be_bytes());
                    pkt.extend_from_slice(&(cd.height as u16).to_be_bytes());
                    pkt.extend_from_slice(&rgba);
                    let _ = send_bin_counted(to_browser_tx, bytes_to_browser, pkt).await;
                }
            }
            UpstreamAction::Continue
        }
        Some(message::Union::CursorId(id)) if *authorized => {
            let msg = json!({ "t": "cursor_id", "id": id.to_string() }).to_string();
            let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
            UpstreamAction::Continue
        }
        Some(message::Union::CursorPosition(cp)) if *authorized => {
            let msg = json!({
                "t": "cursor_pos",
                "x": cp.x - display_origin.0,
                "y": cp.y - display_origin.1,
            })
            .to_string();
            let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
            UpstreamAction::Continue
        }
        Some(message::Union::Clipboard(cb)) if *authorized => {
            if session.policy.allow_copy() {
                relay_clipboard(cb, bytes_to_browser, to_browser_tx).await;
            }
            UpstreamAction::Continue
        }
        Some(message::Union::MultiClipboards(mc)) if *authorized => {
            if session.policy.allow_copy() {
                for cb in mc.clipboards {
                    relay_clipboard(cb, bytes_to_browser, to_browser_tx).await;
                }
            }
            UpstreamAction::Continue
        }
        Some(message::Union::Misc(misc_msg)) => match misc_msg.union {
            Some(misc::Union::SwitchDisplay(sd)) if *authorized => {
                *display_origin = (sd.x, sd.y);
                let msg = json!({
                    "t": "display_changed",
                    "display": sd.display,
                    "w": sd.width,
                    "h": sd.height,
                    "cursorEmbedded": sd.cursor_embedded,
                })
                .to_string();
                let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
                UpstreamAction::Continue
            }
            Some(misc::Union::AudioFormat(af)) if *authorized => {
                let msg = json!({
                    "t": "audio_format",
                    "sampleRate": af.sample_rate,
                    "channels": af.channels,
                })
                .to_string();
                let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
                UpstreamAction::Continue
            }
            Some(misc::Union::PermissionInfo(p)) => {
                match Permission::try_from(p.permission) {
                    Ok(Permission::Keyboard) => session.policy.set_upstream_keyboard(p.enabled),
                    Ok(Permission::Clipboard) => session.policy.set_upstream_clipboard(p.enabled),
                    Ok(Permission::Audio) => session.policy.set_upstream_audio(p.enabled),
                    Ok(Permission::File) => session.policy.set_upstream_file(p.enabled),
                    _ => {}
                }
                if *authorized {
                    let msg = json!({
                        "t": "permissions",
                        "readOnly": session.policy.effective_read_only(),
                        "audio": session.policy.effective_audio(),
                        "disableCopy": !session.policy.allow_copy(),
                        "disablePaste": !session.policy.allow_paste(),
                        "files": {
                            "upload": session.policy.allow_upload(),
                            "download": session.policy.allow_download(),
                        }
                    })
                    .to_string();
                    let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
                }
                UpstreamAction::Continue
            }
            Some(misc::Union::CloseReason(reason)) => {
                let code = if *authorized {
                    1000
                } else {
                    CLOSE_UPSTREAM_FAILED
                };
                let text = if reason.is_empty() {
                    if *authorized {
                        "Session ended by remote peer"
                    } else {
                        "Remote user declined or closed the connection"
                    }
                } else {
                    &reason
                };
                UpstreamAction::Close(CloseFrame {
                    code,
                    reason: truncate_reason(text).into(),
                })
            }
            _ => UpstreamAction::Continue,
        },
        _ => UpstreamAction::Continue,
    }
}

async fn relay_clipboard(
    cb: Clipboard,
    bytes_to_browser: &AtomicU64,
    to_browser_tx: &mpsc::Sender<AxumMsg>,
) {
    if cb.format != ClipboardFormat::Text as i32 {
        return;
    }
    let raw = if cb.compress {
        match decompress_zstd(&cb.content, MAX_CLIPBOARD_BYTES) {
            Ok(d) => d,
            Err(_) => return,
        }
    } else {
        cb.content
    };
    if let Ok(text) = String::from_utf8(raw) {
        let msg = json!({ "t": "clip", "d": text }).to_string();
        let _ = send_text_counted(to_browser_tx, bytes_to_browser, msg).await;
    }
}

#[derive(Default)]
struct HeldKeys {
    control_keys: HashSet<i32>,
    chrs: HashSet<u32>,
}

async fn release_held_keys(held: &mut HeldKeys, up_tx: &mut PeerWriter) -> anyhow::Result<()> {
    for ck in held.control_keys.drain() {
        let msg = Message {
            union: Some(message::Union::KeyEvent(KeyEvent {
                down: false,
                press: false,
                union: Some(key_event::Union::ControlKey(ck)),
                modifiers: Vec::new(),
                mode: KeyboardMode::Legacy as i32,
            })),
        };
        up_tx.send_msg(&msg).await?;
    }
    for chr in held.chrs.drain() {
        let msg = Message {
            union: Some(message::Union::KeyEvent(KeyEvent {
                down: false,
                press: false,
                union: Some(key_event::Union::Chr(chr)),
                modifiers: Vec::new(),
                mode: KeyboardMode::Legacy as i32,
            })),
        };
        up_tx.send_msg(&msg).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_browser_text(
    text: &str,
    session: &ActiveSession,
    cfg: &UpstreamConfig,
    remote_addr: Option<std::net::SocketAddr>,
    hash: &crate::proto::message::Hash,
    authorized: bool,
    candidate_password: &mut Option<String>,
    browser_wants_audio: &mut bool,
    display_origin: (i32, i32),
    held_keys: &mut HeldKeys,
    up_tx: &mut PeerWriter,
) -> bool {
    if session.policy.filter_client_text(text) == ClientCommandAction::Drop {
        return true;
    }

    let (cmd, rest) = text.split_once(',').unwrap_or((text, ""));
    match cmd.trim() {
        "auth" => {
            if authorized {
                return true;
            }
            let pw = rest.to_string();
            *candidate_password = (!pw.is_empty()).then(|| pw.clone());
            let mut req = build_login_request(
                cfg,
                hash,
                Some(&pw),
                true,
                session.policy.effective_read_only(),
                ConnType::DefaultConn,
                remote_addr,
            );
            if let Some(message::Union::LoginRequest(ref mut lr)) = req.union {
                lr.password = hash_password(&pw, &hash.salt, &hash.challenge);
            }
            return up_tx.send_msg(&req).await.is_ok();
        }
        "tfa" => {
            if authorized {
                return true;
            }
            let msg = Message {
                union: Some(message::Union::Auth2fa(Auth2FA {
                    code: rest.trim().to_string(),
                    hwid: cfg.client_hwid.clone(),
                    trust_this_device: false,
                })),
            };
            return up_tx.send_msg(&msg).await.is_ok();
        }
        "au" => {
            *browser_wants_audio = rest.trim() != "0";
            return true;
        }
        "po" => return true,
        "kf" => {
            if !authorized {
                return true;
            }
            let msg = Message {
                union: Some(message::Union::Misc(Misc {
                    union: Some(misc::Union::RefreshVideo(true)),
                })),
            };
            return up_tx.send_msg(&msg).await.is_ok();
        }
        "ds" => {
            if !authorized {
                return true;
            }
            if let Ok(display) = rest.trim().parse::<i32>() {
                let msg = Message {
                    union: Some(message::Union::Misc(Misc {
                        union: Some(misc::Union::SwitchDisplay(SwitchDisplay {
                            display,
                            ..Default::default()
                        })),
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "m" if authorized => {
            // m,<x>,<y>[,<mods>]
            let mut parts = rest.split(',');
            if let (Some(xs), Some(ys)) = (parts.next(), parts.next())
                && let (Ok(x), Ok(y)) = (xs.parse::<i32>(), ys.parse::<i32>())
            {
                let modifiers = parse_modifiers(parts.next().unwrap_or(""));
                let msg = Message {
                    union: Some(message::Union::MouseEvent(MouseEvent {
                        mask: 0,
                        x: x.saturating_add(display_origin.0),
                        y: y.saturating_add(display_origin.1),
                        modifiers,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "b" if authorized => {
            // b,<btn_mask>,<down:0|1>,<x>,<y>[,<mods>]
            let mut parts = rest.split(',');
            if let (Some(bs), Some(ds), Some(xs), Some(ys)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
                && let (Ok(btn), Ok(down), Ok(x), Ok(y)) = (
                    bs.parse::<i32>(),
                    ds.parse::<i32>(),
                    xs.parse::<i32>(),
                    ys.parse::<i32>(),
                )
            {
                let evt_type = if down != 0 { 1 } else { 2 };
                let mask = (btn << 3) | evt_type;
                let modifiers = parse_modifiers(parts.next().unwrap_or(""));
                let msg = Message {
                    union: Some(message::Union::MouseEvent(MouseEvent {
                        mask,
                        x: x.saturating_add(display_origin.0),
                        y: y.saturating_add(display_origin.1),
                        modifiers,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "w" if authorized => {
            // w,<dx>,<dy>[,<mods>]
            let mut parts = rest.split(',');
            if let (Some(xs), Some(ys)) = (parts.next(), parts.next())
                && let (Ok(x), Ok(y)) = (xs.parse::<i32>(), ys.parse::<i32>())
            {
                let modifiers = parse_modifiers(parts.next().unwrap_or(""));
                let msg = Message {
                    union: Some(message::Union::MouseEvent(MouseEvent {
                        mask: 3, // MOUSE_TYPE_WHEEL
                        x,
                        y,
                        modifiers,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "kc" if authorized => {
            // kc,<control_key_enum>,<down:0|1>[,<mods>]
            let mut parts = rest.split(',');
            if let (Some(ks), Some(ds)) = (parts.next(), parts.next())
                && let (Ok(ck), Ok(down)) = (ks.parse::<i32>(), ds.parse::<i32>())
            {
                let is_down = down != 0;
                if is_down {
                    held_keys.control_keys.insert(ck);
                } else {
                    held_keys.control_keys.remove(&ck);
                }
                let modifiers = parse_modifiers(parts.next().unwrap_or(""));
                let msg = Message {
                    union: Some(message::Union::KeyEvent(KeyEvent {
                        down: is_down,
                        press: false,
                        union: Some(key_event::Union::ControlKey(ck)),
                        modifiers,
                        mode: KeyboardMode::Legacy as i32,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "kch" if authorized => {
            // kch,<chr_code>,<down:0|1>[,<mods>]
            let mut parts = rest.split(',');
            if let (Some(cs), Some(ds)) = (parts.next(), parts.next())
                && let (Ok(chr), Ok(down)) = (cs.parse::<u32>(), ds.parse::<i32>())
            {
                let is_down = down != 0;
                if is_down {
                    held_keys.chrs.insert(chr);
                } else {
                    held_keys.chrs.remove(&chr);
                }
                let modifiers = parse_modifiers(parts.next().unwrap_or(""));
                let msg = Message {
                    union: Some(message::Union::KeyEvent(KeyEvent {
                        down: is_down,
                        press: false,
                        union: Some(key_event::Union::Chr(chr)),
                        modifiers,
                        mode: KeyboardMode::Legacy as i32,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "kr" if authorized => {
            return release_held_keys(held_keys, up_tx).await.is_ok();
        }
        "ks" if authorized => {
            if !rest.is_empty() {
                let msg = Message {
                    union: Some(message::Union::KeyEvent(KeyEvent {
                        down: false,
                        press: true,
                        union: Some(key_event::Union::Seq(rest.to_string())),
                        modifiers: Vec::new(),
                        mode: KeyboardMode::Legacy as i32,
                    })),
                };
                return up_tx.send_msg(&msg).await.is_ok();
            }
        }
        "cad" if authorized => {
            let msg = Message {
                union: Some(message::Union::KeyEvent(KeyEvent {
                    down: false,
                    press: true,
                    union: Some(key_event::Union::ControlKey(ControlKey::CtrlAltDel as i32)),
                    modifiers: Vec::new(),
                    mode: KeyboardMode::Legacy as i32,
                })),
            };
            return up_tx.send_msg(&msg).await.is_ok();
        }
        "c" if authorized => {
            let msg = Message {
                union: Some(message::Union::Clipboard(Clipboard {
                    compress: false,
                    content: rest.as_bytes().to_vec(),
                    width: 0,
                    height: 0,
                    format: ClipboardFormat::Text as i32,
                    special_name: String::new(),
                })),
            };
            return up_tx.send_msg(&msg).await.is_ok();
        }
        _ => {}
    }
    true
}

fn parse_modifiers(raw: &str) -> Vec<i32> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    raw.split('|')
        .filter_map(|m| match m.trim() {
            "ctrl" => Some(ControlKey::Control as i32),
            "alt" => Some(ControlKey::Alt as i32),
            "shift" => Some(ControlKey::Shift as i32),
            "meta" => Some(ControlKey::Meta as i32),
            _ => None,
        })
        .collect()
}

async fn send_close_reason(up_tx: &mut PeerWriter) -> anyhow::Result<()> {
    up_tx
        .send_msg(&Message {
            union: Some(message::Union::Misc(Misc {
                union: Some(misc::Union::CloseReason(String::new())),
            })),
        })
        .await
}

async fn send_text_counted(
    tx: &mpsc::Sender<AxumMsg>,
    counter: &AtomicU64,
    text: String,
) -> Result<(), ()> {
    counter.fetch_add(text.len() as u64, Ordering::Relaxed);
    tx.send(AxumMsg::Text(text.into())).await.map_err(|_| ())
}

async fn send_bin_counted(
    tx: &mpsc::Sender<AxumMsg>,
    counter: &AtomicU64,
    bytes: Vec<u8>,
) -> Result<(), ()> {
    counter.fetch_add(bytes.len() as u64, Ordering::Relaxed);
    tx.send(AxumMsg::Binary(bytes.into())).await.map_err(|_| ())
}

async fn send_close_and_detach(
    browser_tx: &mut futures_util::stream::SplitSink<WebSocket, AxumMsg>,
    session: &ActiveSession,
    ws_id: u64,
    code: u16,
    reason: &str,
) {
    let _ = browser_tx
        .send(AxumMsg::Close(Some(CloseFrame {
            code,
            reason: truncate_reason(reason).into(),
        })))
        .await;
    session.detach_ws(ws_id).await;
}

fn truncate_reason(reason: &str) -> String {
    reason.chars().take(120).collect()
}
