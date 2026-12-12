#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode, header::AUTHORIZATION};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use crypto_box::SecretKey as BoxSecretKey;
use ed25519_dalek::{SigningKey, VerifyingKey};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use prost::Message as _;
use rand::RngCore;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_util::codec::Framed;
use tower::ServiceExt;

use molcajete_rustdesk::codec::{AddrMangle, RustDeskCodec};
use molcajete_rustdesk::config::ServerDefaults;
use molcajete_rustdesk::crypto::{
    KX_PARAMS_DOMAIN, KxTranscript, StreamCipherState, encode_zstd_raw_frame, hash_password,
    open_symmetric_key, sign_attached,
};
use molcajete_rustdesk::proto::message::{
    AudioFormat, AudioFrame, Clipboard, ClipboardFormat, CursorData, CursorPosition, DisplayInfo,
    EncodedVideoFrame, EncodedVideoFrames, FileDirectory, FileEntry, FileResponse,
    FileTransferBlock, FileTransferDone, FileTransferError, FileType, Hash as PeerHash,
    LoginResponse, Message, Misc, PeerInfo, SignedId, VideoFrame, file_action, file_response,
    login_request, login_response, message, misc, video_frame,
};
use molcajete_rustdesk::proto::rendezvous::{
    IdPk, KeyExchange, KxParams, PunchHoleResponse, RelayResponse, RendezvousMessage,
    relay_response, rendezvous_message,
};
use molcajete_rustdesk::server::{AppState, build_router};

#[derive(Clone, Copy, PartialEq, Eq)]
enum MockApproveMode {
    Password,
    Click,
    Both,
}

#[derive(Clone)]
struct MockHostState {
    peer_id: String,
    approve_mode: MockApproveMode,
    permanent_password: Option<String>,
    totp_code: Option<String>,
    enable_trusted_devices: bool,
    issued_tokens: Arc<Mutex<HashSet<Vec<u8>>>>,
    host_signing_key: Option<SigningKey>,
    click_accept_delay: Option<Duration>,
    emit_media_on_login: bool,
    emit_initial_dir_on_file_transfer: bool,
    recorded_msgs: Arc<Mutex<Vec<Message>>>,
    seen_trusted_tokens: Arc<Mutex<Vec<Vec<u8>>>>,
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl MockHostState {
    fn new(peer_id: &str, approve_mode: MockApproveMode) -> Arc<Self> {
        let mut files = HashMap::new();
        files.insert(
            "hello.txt".to_string(),
            b"hello-from-rustdesk-host".to_vec(),
        );
        Arc::new(Self {
            peer_id: peer_id.to_string(),
            approve_mode,
            permanent_password: None,
            totp_code: None,
            enable_trusted_devices: true,
            issued_tokens: Arc::new(Mutex::new(HashSet::new())),
            host_signing_key: None,
            click_accept_delay: None,
            emit_media_on_login: true,
            emit_initial_dir_on_file_transfer: false,
            recorded_msgs: Arc::new(Mutex::new(Vec::new())),
            seen_trusted_tokens: Arc::new(Mutex::new(Vec::new())),
            files: Arc::new(Mutex::new(files)),
        })
    }
}

async fn spawn_mock_direct_host(state: Arc<MockHostState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                handle_mock_peer_conn(stream, st, false).await;
            });
        }
    });
    addr
}

async fn spawn_mock_e2ee_host(state: Arc<MockHostState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                handle_mock_peer_conn(stream, st, true).await;
            });
        }
    });
    addr
}

async fn spawn_mock_hbbr(host_state: Arc<MockHostState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let st = Arc::clone(&host_state);
            tokio::spawn(async move {
                let mut framed = Framed::new(stream, RustDeskCodec::new());
                let Some(Ok(bytes)) = framed.next().await else {
                    return;
                };
                let msg = RendezvousMessage::decode(bytes).unwrap();
                assert!(matches!(
                    msg.union,
                    Some(rendezvous_message::Union::RequestRelay(_))
                ));
                let tcp = framed.into_inner();
                let secure = st.host_signing_key.is_some();
                handle_mock_peer_conn(tcp, st, secure).await;
            });
        }
    });
    addr
}

async fn spawn_mock_hbbs(
    rs_sk: SigningKey,
    host_sk: SigningKey,
    host_addr: SocketAddr,
    hbbr_addr: SocketAddr,
    require_token_encryption: bool,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let rs_sk = rs_sk.clone();
            let host_sk = host_sk.clone();
            tokio::spawn(async move {
                let mut framed = Framed::new(stream, RustDeskCodec::new());
                let mut eph_sk_bytes = [0u8; 32];
                rand::rng().fill_bytes(&mut eph_sk_bytes);
                let eph_sk = BoxSecretKey::from(eph_sk_bytes);
                let mut eph_pk = *eph_sk.public_key().as_bytes();
                eph_pk[31] |= 0x80;

                let signed_key = sign_attached(&eph_pk, &rs_sk);
                let mut params_payload = KX_PARAMS_DOMAIN.to_vec();
                params_payload.extend_from_slice(
                    &KxParams {
                        pk: eph_pk.to_vec(),
                        version: 1,
                    }
                    .encode_to_vec(),
                );
                let kx_msg = RendezvousMessage {
                    union: Some(rendezvous_message::Union::KeyExchange(KeyExchange {
                        keys: vec![signed_key],
                        version: 1,
                        signed_params: sign_attached(&params_payload, &rs_sk),
                    })),
                };
                let _ = framed.send(Bytes::from(kx_msg.encode_to_vec())).await;

                let mut cipher: Option<StreamCipherState> = None;
                loop {
                    let Some(Ok(frame)) = framed.next().await else {
                        break;
                    };
                    let raw = match cipher.as_mut() {
                        Some(c) => c.decrypt(&frame).unwrap(),
                        None => frame.to_vec(),
                    };
                    let msg = RendezvousMessage::decode(raw.as_slice()).unwrap();
                    match msg.union {
                        Some(rendezvous_message::Union::KeyExchange(ex)) => {
                            let sym =
                                open_symmetric_key(&ex.keys[1], &ex.keys[0], &eph_sk).unwrap();
                            cipher = Some(
                                StreamCipherState::from_negotiated(
                                    sym,
                                    false,
                                    &KxTranscript {
                                        initiator_pk: &ex.keys[0],
                                        responder_pk: &eph_pk,
                                        advertised: 1,
                                        picked: ex.version,
                                    },
                                )
                                .unwrap(),
                            );
                        }
                        Some(rendezvous_message::Union::PunchHoleRequest(req)) => {
                            if require_token_encryption {
                                assert!(cipher.is_some(), "expected encrypted hbbs channel");
                            }
                            let id_pk = IdPk {
                                id: req.id.clone(),
                                pk: host_sk.verifying_key().to_bytes().to_vec(),
                                dtls_fingerprint: String::new(),
                                kx_version: 1,
                            }
                            .encode_to_vec();
                            let resp = RendezvousMessage {
                                union: Some(rendezvous_message::Union::PunchHoleResponse(
                                    PunchHoleResponse {
                                        socket_addr: AddrMangle::encode(host_addr),
                                        pk: sign_attached(&id_pk, &rs_sk),
                                        failure: 0,
                                        relay_server: hbbr_addr.to_string(),
                                        union: None,
                                        other_failure: String::new(),
                                        feedback: 0,
                                        is_udp: false,
                                        upnp_port: 0,
                                        socket_addr_v6: Vec::new(),
                                        webrtc_sdp_answer: String::new(),
                                    },
                                )),
                            };
                            let mut out = resp.encode_to_vec();
                            if let Some(c) = cipher.as_mut() {
                                out = c.encrypt(&out).unwrap();
                            }
                            let _ = framed.send(Bytes::from(out)).await;
                            break;
                        }
                        Some(rendezvous_message::Union::RequestRelay(req)) => {
                            let id_pk = IdPk {
                                id: req.id.clone(),
                                pk: host_sk.verifying_key().to_bytes().to_vec(),
                                dtls_fingerprint: String::new(),
                                kx_version: 1,
                            }
                            .encode_to_vec();
                            let resp = RendezvousMessage {
                                union: Some(rendezvous_message::Union::RelayResponse(
                                    RelayResponse {
                                        socket_addr: Vec::new(),
                                        uuid: req.uuid,
                                        relay_server: hbbr_addr.to_string(),
                                        union: Some(relay_response::Union::Pk(sign_attached(
                                            &id_pk, &rs_sk,
                                        ))),
                                        refuse_reason: String::new(),
                                        version: "1.4.0".into(),
                                        feedback: 0,
                                        socket_addr_v6: Vec::new(),
                                        upnp_port: 0,
                                        webrtc_sdp_answer: String::new(),
                                    },
                                )),
                            };
                            let mut out = resp.encode_to_vec();
                            if let Some(c) = cipher.as_mut() {
                                out = c.encrypt(&out).unwrap();
                            }
                            let _ = framed.send(Bytes::from(out)).await;
                            break;
                        }
                        _ => break,
                    }
                }
            });
        }
    });
    addr
}

async fn send_mock_msg(
    framed: &mut Framed<tokio::net::TcpStream, RustDeskCodec>,
    cipher: &mut Option<StreamCipherState>,
    msg: &Message,
) -> Result<(), std::io::Error> {
    let mut raw = msg.encode_to_vec();
    if let Some(c) = cipher.as_mut() {
        raw = c.encrypt(&raw).unwrap();
    }
    framed.send(Bytes::from(raw)).await
}

async fn emit_mock_media(
    framed: &mut Framed<tokio::net::TcpStream, RustDeskCodec>,
    cipher: &mut Option<StreamCipherState>,
) {
    let vf = Message {
        union: Some(message::Union::VideoFrame(VideoFrame {
            union: Some(video_frame::Union::Vp9s(EncodedVideoFrames {
                frames: vec![EncodedVideoFrame {
                    data: vec![0xAA, 0xBB, 0xCC, 0xDD],
                    key: true,
                    pts: 1000,
                }],
            })),
            display: 1,
        })),
    };
    let _ = send_mock_msg(framed, cipher, &vf).await;

    let af_fmt = Message {
        union: Some(message::Union::Misc(Misc {
            union: Some(misc::Union::AudioFormat(AudioFormat {
                sample_rate: 48000,
                channels: 2,
            })),
        })),
    };
    let _ = send_mock_msg(framed, cipher, &af_fmt).await;

    let af = Message {
        union: Some(message::Union::AudioFrame(AudioFrame {
            data: vec![0x11, 0x22, 0x33],
        })),
    };
    let _ = send_mock_msg(framed, cipher, &af).await;

    let rgba = vec![0xFFu8; 4 * 2 * 2];
    let cd = Message {
        union: Some(message::Union::CursorData(CursorData {
            id: 42,
            hotx: 1,
            hoty: 1,
            width: 2,
            height: 2,
            colors: encode_zstd_raw_frame(&rgba),
        })),
    };
    let _ = send_mock_msg(framed, cipher, &cd).await;

    let cp = Message {
        union: Some(message::Union::CursorPosition(CursorPosition {
            x: 1930,
            y: 120,
        })),
    };
    let _ = send_mock_msg(framed, cipher, &cp).await;

    let clip = Message {
        union: Some(message::Union::Clipboard(Clipboard {
            compress: true,
            content: encode_zstd_raw_frame(b"secret-from-host"),
            width: 0,
            height: 0,
            format: ClipboardFormat::Text as i32,
            special_name: String::new(),
        })),
    };
    let _ = send_mock_msg(framed, cipher, &clip).await;
}

async fn handle_mock_peer_conn(
    stream: tokio::net::TcpStream,
    state: Arc<MockHostState>,
    secure: bool,
) {
    let mut framed = Framed::new(stream, RustDeskCodec::new());
    let mut cipher: Option<StreamCipherState> = None;

    if secure {
        let host_sk = state.host_signing_key.as_ref().unwrap();
        let mut eph_sk_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut eph_sk_bytes);
        let eph_sk = BoxSecretKey::from(eph_sk_bytes);
        let eph_pk = *eph_sk.public_key().as_bytes();
        let id_pk = IdPk {
            id: state.peer_id.clone(),
            pk: eph_pk.to_vec(),
            dtls_fingerprint: String::new(),
            kx_version: 1,
        }
        .encode_to_vec();
        let signed_id = Message {
            union: Some(message::Union::SignedId(SignedId {
                id: sign_attached(&id_pk, host_sk),
            })),
        };
        let _ = framed.send(Bytes::from(signed_id.encode_to_vec())).await;

        let Some(Ok(pk_bytes)) = framed.next().await else {
            return;
        };
        let pk_msg = Message::decode(pk_bytes).unwrap();
        let Some(message::Union::PublicKey(pk)) = pk_msg.union else {
            return;
        };
        let sym = open_symmetric_key(&pk.symmetric_value, &pk.asymmetric_value, &eph_sk).unwrap();
        cipher = Some(
            StreamCipherState::from_negotiated(
                sym,
                false,
                &KxTranscript {
                    initiator_pk: &pk.asymmetric_value,
                    responder_pk: &eph_pk,
                    advertised: 1,
                    picked: pk.kx_version,
                },
            )
            .unwrap(),
        );
    } else {
        // Plaintext path: consume the empty Message sent by client.
        let _ = framed.next().await;
    }

    let salt = "mock-salt".to_string();
    let challenge = "mock-chal".to_string();
    let hash_msg = Message {
        union: Some(message::Union::Hash(PeerHash {
            salt: salt.clone(),
            challenge: challenge.clone(),
        })),
    };
    if send_mock_msg(&mut framed, &mut cipher, &hash_msg)
        .await
        .is_err()
    {
        return;
    }

    let mut authorized = false;
    let mut is_file_transfer = false;
    let mut awaiting_2fa = false;
    let mut active_upload: Option<(i32, String, Vec<u8>)> = None;

    let build_peer_info = |token: Vec<u8>| Message {
        union: Some(message::Union::LoginResponse(LoginResponse {
            union: Some(login_response::Union::PeerInfo(PeerInfo {
                username: "alice".into(),
                hostname: "workstation-1".into(),
                platform: "Linux".into(),
                displays: vec![
                    DisplayInfo {
                        x: 0,
                        y: 0,
                        width: 1920,
                        height: 1080,
                        name: "Primary".into(),
                        online: true,
                        cursor_embedded: false,
                        original_resolution: None,
                        scale: 1.0,
                    },
                    DisplayInfo {
                        x: 1920,
                        y: 100,
                        width: 1280,
                        height: 720,
                        name: "Secondary".into(),
                        online: true,
                        cursor_embedded: false,
                        original_resolution: None,
                        scale: 1.0,
                    },
                ],
                current_display: 1,
                sas_enabled: false,
                version: "1.4.0".into(),
                features: None,
                encoding: None,
                resolutions: None,
                platform_additions: String::new(),
            })),
            enable_trusted_devices: state.enable_trusted_devices,
            trusted_device_v2_supported: true,
            trusted_device_v2_token: token,
        })),
    };

    let click_sleep = tokio::time::sleep(
        state
            .click_accept_delay
            .unwrap_or(Duration::from_secs(3600)),
    );
    tokio::pin!(click_sleep);
    let mut click_armed = false;

    loop {
        tokio::select! {
            _ = &mut click_sleep, if click_armed && !authorized => {
                click_armed = false;
                authorized = true;
                let ok = build_peer_info(Vec::new());
                let _ = send_mock_msg(&mut framed, &mut cipher, &ok).await;
                if state.emit_media_on_login && !is_file_transfer {
                    emit_mock_media(&mut framed, &mut cipher).await;
                }
            }
            item = framed.next() => {
                let Some(Ok(frame)) = item else {
                    break;
                };
                let raw = match cipher.as_mut() {
                    Some(c) => c.decrypt(&frame).unwrap(),
                    None => frame.to_vec(),
                };
                let msg = Message::decode(raw.as_slice()).unwrap();
                state.recorded_msgs.lock().await.push(msg.clone());

                match msg.union {
                    Some(message::Union::LoginRequest(lr)) if !authorized => {
                        is_file_transfer = matches!(lr.union, Some(login_request::Union::FileTransfer(_)));
                        if !lr.trusted_device_v2_token.is_empty() {
                            state.seen_trusted_tokens.lock().await.push(lr.trusted_device_v2_token.clone());
                        }
                        if state.approve_mode == MockApproveMode::Click {
                            let err = Message {
                                union: Some(message::Union::LoginResponse(LoginResponse {
                                    union: Some(login_response::Union::Error("No Password Access".into())),
                                    ..Default::default()
                                })),
                            };
                            let _ = send_mock_msg(&mut framed, &mut cipher, &err).await;
                            if let Some(delay) = state.click_accept_delay {
                                click_sleep
                                    .as_mut()
                                    .reset(tokio::time::Instant::now() + delay);
                                click_armed = true;
                            }
                            continue;
                        }

                        if lr.password.is_empty() {
                            if state.approve_mode == MockApproveMode::Both
                                && let Some(delay) = state.click_accept_delay
                            {
                                click_sleep
                                    .as_mut()
                                    .reset(tokio::time::Instant::now() + delay);
                                click_armed = true;
                            }
                            continue;
                        }

                        let pw_ok = state.permanent_password.as_deref().is_some_and(|expected| {
                            hash_password(expected, &salt, &challenge) == lr.password
                        });
                        if !pw_ok {
                            let err = Message {
                                union: Some(message::Union::LoginResponse(LoginResponse {
                                    union: Some(login_response::Union::Error("Wrong Password".into())),
                                    ..Default::default()
                                })),
                            };
                            let _ = send_mock_msg(&mut framed, &mut cipher, &err).await;
                            continue;
                        }

                        let token_valid = !lr.trusted_device_v2_token.is_empty()
                            && state.issued_tokens.lock().await.contains(&lr.trusted_device_v2_token);

                        if state.totp_code.is_some() && !token_valid {
                            awaiting_2fa = true;
                            let err = Message {
                                union: Some(message::Union::LoginResponse(LoginResponse {
                                    union: Some(login_response::Union::Error("2FA Required".into())),
                                    trusted_device_v2_supported: true,
                                    enable_trusted_devices: state.enable_trusted_devices,
                                    ..Default::default()
                                })),
                            };
                            let _ = send_mock_msg(&mut framed, &mut cipher, &err).await;
                            continue;
                        }

                        authorized = true;
                        let ok = build_peer_info(Vec::new());
                        let _ = send_mock_msg(&mut framed, &mut cipher, &ok).await;
                        if state.emit_media_on_login && !is_file_transfer {
                            emit_mock_media(&mut framed, &mut cipher).await;
                        }
                        if state.emit_initial_dir_on_file_transfer && is_file_transfer {
                            let initial_dir = Message {
                                union: Some(message::Union::FileResponse(FileResponse {
                                    union: Some(file_response::Union::Dir(FileDirectory {
                                        id: 0,
                                        path: "/home/rustdesk".to_string(),
                                        entries: vec![FileEntry {
                                            entry_type: FileType::Dir as i32,
                                            name: "Downloads".to_string(),
                                            is_hidden: false,
                                            size: 0,
                                            modified_time: 1_700_000_000,
                                        }],
                                    })),
                                })),
                            };
                            let _ = send_mock_msg(&mut framed, &mut cipher, &initial_dir).await;
                        }
                    }
                    Some(message::Union::Auth2fa(tfa)) if awaiting_2fa && !authorized => {
                        if state.totp_code.as_deref() == Some(tfa.code.as_str()) {
                            awaiting_2fa = false;
                            authorized = true;
                            let mut issued = Vec::new();
                            if tfa.trust_this_device && state.enable_trusted_devices {
                                issued = vec![0x7Au8; 32];
                                state.issued_tokens.lock().await.insert(issued.clone());
                            }
                            let ok = build_peer_info(issued);
                            let _ = send_mock_msg(&mut framed, &mut cipher, &ok).await;
                            if state.emit_media_on_login && !is_file_transfer {
                                emit_mock_media(&mut framed, &mut cipher).await;
                            }
                        } else {
                            let err = Message {
                                union: Some(message::Union::LoginResponse(LoginResponse {
                                    union: Some(login_response::Union::Error("Wrong 2FA Code".into())),
                                    ..Default::default()
                                })),
                            };
                            let _ = send_mock_msg(&mut framed, &mut cipher, &err).await;
                        }
                    }
                    Some(message::Union::TestDelay(mut t)) => {
                        if t.from_client {
                            t.last_delay = 5;
                            let _ = send_mock_msg(&mut framed, &mut cipher, &Message {
                                union: Some(message::Union::TestDelay(t)),
                            }).await;
                        }
                    }
                    Some(message::Union::FileAction(fa)) if authorized && is_file_transfer => {
                        match fa.union {
                            Some(file_action::Union::ReadDir(rd)) => {
                                let files = state.files.lock().await;
                                let entries = files
                                    .iter()
                                    .map(|(name, data)| FileEntry {
                                        entry_type: FileType::File as i32,
                                        name: name.clone(),
                                        is_hidden: false,
                                        size: data.len() as u64,
                                        modified_time: 1_700_000_000,
                                    })
                                    .collect();
                                let resp = Message {
                                    union: Some(message::Union::FileResponse(FileResponse {
                                        union: Some(file_response::Union::Dir(FileDirectory {
                                            id: 0,
                                            path: rd.path,
                                            entries,
                                        })),
                                    })),
                                };
                                let _ = send_mock_msg(&mut framed, &mut cipher, &resp).await;
                            }
                            Some(file_action::Union::Send(s)) => {
                                let name = s.path.rsplit('/').next().unwrap_or(&s.path).to_string();
                                let data = state.files.lock().await.get(&name).cloned();
                                match data {
                                    Some(bytes) => {
                                        let blk = Message {
                                            union: Some(message::Union::FileResponse(FileResponse {
                                                union: Some(file_response::Union::Block(FileTransferBlock {
                                                    id: s.id,
                                                    file_num: 0,
                                                    data: encode_zstd_raw_frame(&bytes),
                                                    compressed: true,
                                                    blk_id: 0,
                                                })),
                                            })),
                                        };
                                        let _ = send_mock_msg(&mut framed, &mut cipher, &blk).await;
                                        let done = Message {
                                            union: Some(message::Union::FileResponse(FileResponse {
                                                union: Some(file_response::Union::Done(FileTransferDone {
                                                    id: s.id,
                                                    file_num: 0,
                                                })),
                                            })),
                                        };
                                        let _ = send_mock_msg(&mut framed, &mut cipher, &done).await;
                                    }
                                    None => {
                                        let err = Message {
                                            union: Some(message::Union::FileResponse(FileResponse {
                                                union: Some(file_response::Union::Error(FileTransferError {
                                                    id: s.id,
                                                    error: "file not found".into(),
                                                    file_num: 0,
                                                })),
                                            })),
                                        };
                                        let _ = send_mock_msg(&mut framed, &mut cipher, &err).await;
                                    }
                                }
                            }
                            Some(file_action::Union::Receive(r)) => {
                                let name = r
                                    .files
                                    .first()
                                    .map(|f| f.name.as_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| {
                                        r.path.rsplit(['/', '\\']).next().unwrap_or(&r.path)
                                    })
                                    .to_string();
                                active_upload = Some((r.id, name, Vec::new()));
                            }
                            _ => {}
                        }
                    }
                    Some(message::Union::FileResponse(fr)) if authorized && is_file_transfer => {
                        match fr.union {
                            Some(file_response::Union::Block(blk)) => {
                                if let Some((id, _, buf)) = active_upload.as_mut()
                                    && *id == blk.id
                                {
                                    buf.extend_from_slice(&blk.data);
                                }
                            }
                            Some(file_response::Union::Done(d)) => {
                                if let Some((id, name, buf)) = active_upload.take()
                                    && id == d.id
                                {
                                    state.files.lock().await.insert(name, buf);
                                    let done = Message {
                                        union: Some(message::Union::FileResponse(FileResponse {
                                            union: Some(file_response::Union::Done(FileTransferDone {
                                                id,
                                                file_num: 0,
                                            })),
                                        })),
                                    };
                                    let _ = send_mock_msg(&mut framed, &mut cipher, &done).await;
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(message::Union::Misc(m)) => {
                        if matches!(m.union, Some(misc::Union::CloseReason(_))) {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn spawn_plugin_server(secret: &str) -> (SocketAddr, Arc<AppState>) {
    let state = AppState::new(Some(secret.to_string()), ServerDefaults::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(Arc::clone(&state));
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, state)
}

async fn post_json(
    app: &axum::Router,
    secret: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method("POST")
        .uri(path)
        .header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {secret}")).unwrap(),
        )
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test]
async fn manifest_auth_and_embedded_web_assets_work() {
    let state = AppState::new(Some("top-secret".into()), ServerDefaults::default());
    let app = build_router(state);

    let unauth = app
        .clone()
        .oneshot(Request::get("/manifest.json").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let wrong = app
        .clone()
        .oneshot(
            Request::get("/manifest.json")
                .header(AUTHORIZATION, "Bearer wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .clone()
        .oneshot(
            Request::get("/manifest.json")
                .header(AUTHORIZATION, "Bearer top-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body = ok.into_body().collect().await.unwrap().to_bytes();
    let manifest: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(manifest["apiVersion"], 1);
    assert_eq!(manifest["id"], "rustdesk");
    assert_eq!(manifest["protocols"][0]["id"], "rustdesk");

    for asset in [
        "/client/index.html",
        "/client/client.js",
        "/client/worker.js",
        "/client/audio.js",
    ] {
        let r = app
            .clone()
            .oneshot(Request::get(asset).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK, "missing asset {asset}");
    }
}

#[tokio::test]
async fn direct_ip_unattended_media_cursor_clipboard_and_input_flow() {
    let host = MockHostState::new("192.168.1.50", MockApproveMode::Password);
    let mut host_mut = (*host).clone();
    host_mut.permanent_password = Some("hunter2".into());
    let host = Arc::new(host_mut);
    let host_addr = spawn_mock_direct_host(Arc::clone(&host)).await;

    let (plugin_addr, state) = spawn_plugin_server("sec-1").await;
    let router = build_router(state);

    let (status, sess) = post_json(
        &router,
        "sec-1",
        "/internal/sessions",
        json!({
            "sessionId": "s-direct-1",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-direct",
                "name": "Direct PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": host_addr.to_string(),
                    "password": "hunter2"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = sess["token"].as_str().unwrap();

    let (mut ws, _) = connect_async(format!("ws://{plugin_addr}/ws?session={token}"))
        .await
        .unwrap();

    let mut saw_hello = false;
    let mut saw_video = false;
    let mut saw_audio = false;
    let mut saw_cursor = false;
    let mut saw_cursor_pos = false;
    let mut saw_clip = false;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline
        && !(saw_hello && saw_video && saw_audio && saw_cursor && saw_cursor_pos && saw_clip)
    {
        let item = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        match item.unwrap().unwrap() {
            TungMsg::Text(t) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                match v["t"].as_str() {
                    Some("hello") => {
                        assert_eq!(v["w"], 1280);
                        assert_eq!(v["h"], 720);
                        assert_eq!(v["displays"]["selected"], 1);
                        saw_hello = true;
                    }
                    Some("cursor_pos") => {
                        // Display 1 origin is (1920, 100); host sent (1930, 120) -> relative (10, 20)
                        assert_eq!(v["x"], 10);
                        assert_eq!(v["y"], 20);
                        saw_cursor_pos = true;
                    }
                    Some("clip") => {
                        assert_eq!(v["d"], "secret-from-host");
                        saw_clip = true;
                    }
                    _ => {}
                }
            }
            TungMsg::Binary(b) => match b[0] {
                0x01 => {
                    assert_eq!(b[1], 1); // VP9
                    assert_eq!(b[2], 1); // keyframe
                    assert_eq!(&b[16..], &[0xAA, 0xBB, 0xCC, 0xDD]);
                    saw_video = true;
                }
                0x02 => {
                    assert_eq!(&b[1..], &[0x11, 0x22, 0x33]);
                    saw_audio = true;
                }
                0x03 => {
                    assert_eq!(b.len(), 17 + 16);
                    saw_cursor = true;
                }
                _ => {}
            },
            _ => {}
        }
    }
    assert!(saw_hello && saw_video && saw_audio && saw_cursor && saw_cursor_pos && saw_clip);

    // Send mouse move, key down without key up, and disconnect -> verify origin offset and kr release
    ws.send(TungMsg::Text("m,50,60".into())).await.unwrap();
    ws.send(TungMsg::Text("kc,29,1".into())).await.unwrap();
    ws.send(TungMsg::Text("c,hello-remote".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    ws.close(None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let recorded = host.recorded_msgs.lock().await;
    let has_offset_mouse = recorded.iter().any(|m| {
        matches!(
            m.union,
            Some(message::Union::MouseEvent(ref me)) if me.x == 1970 && me.y == 160
        )
    });
    let has_released_shift = recorded.iter().any(|m| {
        matches!(
            m.union,
            Some(message::Union::KeyEvent(ref ke)) if !ke.down
                && matches!(ke.union, Some(molcajete_rustdesk::proto::message::key_event::Union::ControlKey(29)))
        )
    });
    let has_clip_paste = recorded.iter().any(|m| {
        matches!(
            m.union,
            Some(message::Union::Clipboard(ref cb)) if cb.content == b"hello-remote"
        )
    });
    assert!(
        has_offset_mouse,
        "expected mouse event offset by display 1 origin"
    );
    assert!(
        has_released_shift,
        "expected held modifier release on disconnect"
    );
    assert!(has_clip_paste, "expected clipboard paste forwarded");
}

#[tokio::test]
async fn peer_id_hbbs_hbbr_with_e2ee_v1_punch_and_force_relay() {
    let rs_sk = SigningKey::from_bytes(&[11u8; 32]);
    let host_sk = SigningKey::from_bytes(&[22u8; 32]);
    let rs_pub_b64 = STANDARD.encode(VerifyingKey::from(&rs_sk).as_bytes());

    let mut host = (*MockHostState::new("987654321", MockApproveMode::Password)).clone();
    host.permanent_password = Some("pw-e2ee".into());
    host.host_signing_key = Some(host_sk.clone());
    let host = Arc::new(host);

    let host_addr = spawn_mock_e2ee_host(Arc::clone(&host)).await;
    let hbbr_addr = spawn_mock_hbbr(Arc::clone(&host)).await;
    let hbbs_addr = spawn_mock_hbbs(rs_sk, host_sk, host_addr, hbbr_addr, true).await;

    let (plugin_addr, state) = spawn_plugin_server("sec-2").await;
    let router = build_router(state);

    // 1) Hole-punch direct path over encrypted hbbs + Peer SignedId/PublicKey v1
    let (status, sess) = post_json(
        &router,
        "sec-2",
        "/internal/sessions",
        json!({
            "sessionId": "s-id-punch",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-id-punch",
                "name": "ID Punch",
                "protocol": "rustdesk",
                "parameters": {
                    "target": "987 654 321",
                    "rendezvous-server": hbbs_addr.to_string(),
                    "server-public-key": rs_pub_b64,
                    "access-token": "my-relay-key",
                    "password": "pw-e2ee"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token = sess["token"].as_str().unwrap();
    let (mut ws, _) = connect_async(format!("ws://{plugin_addr}/ws?session={token}"))
        .await
        .unwrap();
    let first_text = loop {
        match tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            TungMsg::Text(t) => break t,
            _ => continue,
        }
    };
    let hello: Value = serde_json::from_str(&first_text).unwrap();
    assert_eq!(hello["t"], "hello");
    ws.close(None).await.unwrap();

    // 2) Forced relay path via hbbr
    let (status, sess2) = post_json(
        &router,
        "sec-2",
        "/internal/sessions",
        json!({
            "sessionId": "s-id-relay",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-id-relay",
                "name": "ID Relay",
                "protocol": "rustdesk",
                "parameters": {
                    "target": "987654321",
                    "rendezvous-server": hbbs_addr.to_string(),
                    "server-public-key": rs_pub_b64,
                    "access-token": "my-relay-key",
                    "force-relay": "true",
                    "password": "pw-e2ee"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token2 = sess2["token"].as_str().unwrap();
    let (mut ws2, _) = connect_async(format!("ws://{plugin_addr}/ws?session={token2}"))
        .await
        .unwrap();
    let first_text2 = loop {
        match tokio::time::timeout(Duration::from_secs(3), ws2.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            TungMsg::Text(t) => break t,
            _ => continue,
        }
    };
    let hello2: Value = serde_json::from_str(&first_text2).unwrap();
    assert_eq!(hello2["t"], "hello");
    ws2.close(None).await.unwrap();
}

#[tokio::test]
async fn setup_action_enrolls_trusted_device_and_subsequent_session_skips_2fa() {
    let mut host = (*MockHostState::new("127.0.0.1", MockApproveMode::Password)).clone();
    host.permanent_password = Some("pw-2fa".into());
    host.totp_code = Some("654321".into());
    let host = Arc::new(host);
    let host_addr = spawn_mock_direct_host(Arc::clone(&host)).await;

    let (plugin_addr, state) = spawn_plugin_server("sec-3").await;
    let router = build_router(state);

    let (status, res) = post_json(
        &router,
        "sec-3",
        "/internal/actions/enroll-trusted-device",
        json!({
            "protocol": "rustdesk",
            "parameters": {
                "target": host_addr.to_string(),
                "password": "pw-2fa",
                "totp-code": "654321"
            },
            "input": null,
            "continuation": null
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(res["status"], "completed", "{res}");
    let set_params = res["setParameters"].as_object().unwrap();
    let tok = set_params["trusted-device-token"].as_str().unwrap();
    let hwid = set_params["client-hwid"].as_str().unwrap();
    let cid = set_params["client-id"].as_str().unwrap();
    assert!(!tok.is_empty());
    assert!(!hwid.is_empty());
    assert!(!cid.is_empty());
    assert_eq!(set_params["totp-code"], "");

    // Now start a live session without totp-code using the enrolled secrets.
    let (status, sess) = post_json(
        &router,
        "sec-3",
        "/internal/sessions",
        json!({
            "sessionId": "s-trusted",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-trusted",
                "name": "Trusted PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": host_addr.to_string(),
                    "password": "pw-2fa",
                    "trusted-device-token": tok,
                    "client-hwid": hwid,
                    "client-id": cid
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ws_tok = sess["token"].as_str().unwrap();
    let (mut ws, _) = connect_async(format!("ws://{plugin_addr}/ws?session={ws_tok}"))
        .await
        .unwrap();

    let first_text = loop {
        match tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
        {
            TungMsg::Text(t) => break t,
            _ => continue,
        }
    };
    let hello: Value = serde_json::from_str(&first_text).unwrap();
    assert_eq!(hello["t"], "hello");
    assert!(!host.seen_trusted_tokens.lock().await.is_empty());
    ws.close(None).await.unwrap();
}

#[tokio::test]
async fn interactive_click_approval_and_runtime_password_and_2fa_work() {
    let (plugin_addr, state) = spawn_plugin_server("sec-4").await;
    let router = build_router(state);

    // 1) Click-only host: both setup action test-connection (pending -> completed) and live WS click wait
    let mut click_host = (*MockHostState::new("127.0.0.1", MockApproveMode::Click)).clone();
    click_host.click_accept_delay = Some(Duration::from_millis(250));
    let click_addr = spawn_mock_direct_host(Arc::new(click_host)).await;

    let (status, action1) = post_json(
        &router,
        "sec-4",
        "/internal/actions/test-connection",
        json!({
            "protocol": "rustdesk",
            "parameters": { "target": click_addr.to_string() },
            "input": null,
            "continuation": null
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(action1["status"], "pending");
    let cont = action1["continuation"].as_str().unwrap().to_string();

    let mut completed = false;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (_, polled) = post_json(
            &router,
            "sec-4",
            "/internal/actions/test-connection",
            json!({
                "protocol": "rustdesk",
                "parameters": { "target": click_addr.to_string() },
                "input": null,
                "continuation": cont
            }),
        )
        .await;
        if polled["status"] == "completed" {
            completed = true;
            break;
        }
    }
    assert!(
        completed,
        "expected pending click test-connection to complete"
    );

    let (_, sess_click) = post_json(
        &router,
        "sec-4",
        "/internal/sessions",
        json!({
            "sessionId": "s-click",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-click",
                "name": "Click PC",
                "protocol": "rustdesk",
                "parameters": { "target": click_addr.to_string() }
            }
        }),
    )
    .await;
    let (mut ws_click, _) = connect_async(format!(
        "ws://{plugin_addr}/ws?session={}",
        sess_click["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let mut saw_click_prompt = false;
    let mut saw_click_hello = false;
    for _ in 0..10 {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws_click.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let TungMsg::Text(t) = msg {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["t"] == "auth_required" && v["mode"] == "click_only" {
                saw_click_prompt = true;
            } else if v["t"] == "hello" {
                saw_click_hello = true;
                break;
            }
        }
    }
    assert!(saw_click_prompt && saw_click_hello);
    ws_click.close(None).await.unwrap();

    // 2) Both mode without saved password: prompt -> wrong pw -> correct pw -> hello
    let mut both_host = (*MockHostState::new("127.0.0.1", MockApproveMode::Both)).clone();
    both_host.permanent_password = Some("temp123".into());
    let both_addr = spawn_mock_direct_host(Arc::new(both_host)).await;

    let (_, sess_both) = post_json(
        &router,
        "sec-4",
        "/internal/sessions",
        json!({
            "sessionId": "s-both",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-both",
                "name": "Both PC",
                "protocol": "rustdesk",
                "parameters": { "target": both_addr.to_string() }
            }
        }),
    )
    .await;
    let (mut ws_both, _) = connect_async(format!(
        "ws://{plugin_addr}/ws?session={}",
        sess_both["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let first: Value = match ws_both.next().await.unwrap().unwrap() {
        TungMsg::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(first["t"], "auth_required");
    assert_eq!(first["mode"], "password_or_click");

    ws_both
        .send(TungMsg::Text("auth,badpw".into()))
        .await
        .unwrap();
    let retry: Value = match ws_both.next().await.unwrap().unwrap() {
        TungMsg::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(retry["t"], "auth_required");
    assert_eq!(retry["error"], "Wrong Password");

    ws_both
        .send(TungMsg::Text("auth,temp123".into()))
        .await
        .unwrap();
    let ok_msg: Value = loop {
        if let TungMsg::Text(t) = ws_both.next().await.unwrap().unwrap() {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["t"] == "hello" {
                break v;
            }
        }
    };
    assert_eq!(ok_msg["t"], "hello");
    ws_both.close(None).await.unwrap();

    // 3) Live 2FA prompt without trusted token
    let mut tfa_host = (*MockHostState::new("127.0.0.1", MockApproveMode::Password)).clone();
    tfa_host.permanent_password = Some("pw-only".into());
    tfa_host.totp_code = Some("998877".into());
    let tfa_addr = spawn_mock_direct_host(Arc::new(tfa_host)).await;

    let (_, sess_tfa) = post_json(
        &router,
        "sec-4",
        "/internal/sessions",
        json!({
            "sessionId": "s-tfa",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-tfa",
                "name": "2FA PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": tfa_addr.to_string(),
                    "password": "pw-only"
                }
            }
        }),
    )
    .await;
    let (mut ws_tfa, _) = connect_async(format!(
        "ws://{plugin_addr}/ws?session={}",
        sess_tfa["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    let tfa_prompt: Value = match ws_tfa.next().await.unwrap().unwrap() {
        TungMsg::Text(t) => serde_json::from_str(&t).unwrap(),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(tfa_prompt["t"], "auth_required");
    assert_eq!(tfa_prompt["mode"], "2fa");

    ws_tfa
        .send(TungMsg::Text("tfa,998877".into()))
        .await
        .unwrap();
    let ok_tfa: Value = loop {
        if let TungMsg::Text(t) = ws_tfa.next().await.unwrap().unwrap() {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["t"] == "hello" {
                break v;
            }
        }
    };
    assert_eq!(ok_tfa["t"], "hello");
    ws_tfa.close(None).await.unwrap();
}

#[tokio::test]
async fn policy_and_file_transfer_endpoints_work_end_to_end() {
    let mut host = (*MockHostState::new("127.0.0.1", MockApproveMode::Password)).clone();
    host.permanent_password = Some("file-pw".into());
    let host = Arc::new(host);
    let host_addr = spawn_mock_direct_host(Arc::clone(&host)).await;

    let (plugin_addr, state) = spawn_plugin_server("sec-5").await;
    let router = build_router(state);

    // Restricted read-only + disableCopy + disablePaste session blocks mutations and clipboard
    let (_, ro_sess) = post_json(
        &router,
        "sec-5",
        "/internal/sessions",
        json!({
            "sessionId": "s-ro",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-ro",
                "name": "RO PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": host_addr.to_string(),
                    "password": "file-pw"
                }
            },
            "restrictions": {
                "readOnly": true,
                "disableCopy": true,
                "disablePaste": true
            }
        }),
    )
    .await;
    let ro_tok = ro_sess["token"].as_str().unwrap();
    let (mut ws_ro, _) = connect_async(format!("ws://{plugin_addr}/ws?session={ro_tok}"))
        .await
        .unwrap();
    let hello: Value = loop {
        if let TungMsg::Text(t) = ws_ro.next().await.unwrap().unwrap() {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["t"] == "hello" {
                break v;
            }
            assert_ne!(v["t"], "clip", "disableCopy must suppress host clipboard");
        }
    };
    assert_eq!(hello["readOnly"], true);
    assert_eq!(hello["files"]["upload"], false);
    assert_eq!(hello["files"]["download"], true);

    ws_ro.send(TungMsg::Text("m,10,10".into())).await.unwrap();
    ws_ro
        .send(TungMsg::Text("c,blocked-paste".into()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let upload_blocked = router
        .clone()
        .oneshot(
            Request::put(format!(
                "/files/upload?session={ro_tok}&path=&name=blocked.txt"
            ))
            .body(Body::from("nope"))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_blocked.status(), StatusCode::FORBIDDEN);
    ws_ro.close(None).await.unwrap();

    // Full-access session exercises list, download (zstd compressed), and upload
    let (_, rw_sess) = post_json(
        &router,
        "sec-5",
        "/internal/sessions",
        json!({
            "sessionId": "s-rw",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-rw",
                "name": "RW PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": host_addr.to_string(),
                    "password": "file-pw"
                }
            }
        }),
    )
    .await;
    let rw_tok = rw_sess["token"].as_str().unwrap();

    let list_resp = router
        .clone()
        .oneshot(
            Request::get(format!("/files/list?session={rw_tok}&path="))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value =
        serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(list_json["entries"][0]["name"], "hello.txt");

    let dl_resp = router
        .clone()
        .oneshot(
            Request::get(format!("/files/download?session={rw_tok}&path=hello.txt"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let dl_bytes = dl_resp.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&dl_bytes[..], b"hello-from-rustdesk-host");

    let ul_resp = router
        .clone()
        .oneshot(
            Request::put(format!(
                "/files/upload?session={rw_tok}&path=&name=uploaded.bin"
            ))
            .body(Body::from("uploaded-payload-123"))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ul_resp.status(), StatusCode::OK);
    assert_eq!(
        host.files
            .lock()
            .await
            .get("uploaded.bin")
            .map(Vec::as_slice),
        Some(&b"uploaded-payload-123"[..])
    );
}

#[tokio::test]
async fn direct_ip_hostname_sends_resolved_numeric_socket_addr_in_login_username() {
    let mut host = (*MockHostState::new("127.0.0.1", MockApproveMode::Password)).clone();
    host.permanent_password = Some("host-pw".into());
    let host = Arc::new(host);
    let host_addr = spawn_mock_direct_host(Arc::clone(&host)).await;

    let (plugin_addr, state) = spawn_plugin_server("sec-dns").await;
    let router = build_router(state);

    let (status, sess) = post_json(
        &router,
        "sec-dns",
        "/internal/sessions",
        json!({
            "sessionId": "s-hostname",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-hostname",
                "name": "Localhost Target",
                "protocol": "rustdesk",
                "parameters": {
                    "target": format!("localhost:{}", host_addr.port()),
                    "password": "host-pw"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let tok = sess["token"].as_str().unwrap();

    let (mut ws, _) = connect_async(format!("ws://{plugin_addr}/ws?session={tok}"))
        .await
        .unwrap();
    loop {
        if let TungMsg::Text(t) = ws.next().await.unwrap().unwrap() {
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["t"] == "hello" {
                break;
            }
        }
    }
    ws.close(None).await.unwrap();

    let recorded = host.recorded_msgs.lock().await;
    let login = recorded
        .iter()
        .find_map(|m| match &m.union {
            Some(message::Union::LoginRequest(lr)) => Some(lr),
            _ => None,
        })
        .expect("LoginRequest recorded");
    let parsed: SocketAddr = login
        .username
        .parse()
        .expect("LoginRequest.username must be numeric SocketAddr");
    assert_eq!(parsed.port(), host_addr.port());
}

#[tokio::test]
async fn oss_hbbs_uses_server_public_key_as_licence_without_key_exchange_stall() {
    let mut host = (*MockHostState::new("oss-peer-1", MockApproveMode::Password)).clone();
    host.permanent_password = Some("oss-pw".into());
    let host_sk = SigningKey::from_bytes(&[0x31u8; 32]);
    let rs_sk = SigningKey::from_bytes(&[0x41u8; 32]);
    let expected_key_b64 = STANDARD.encode(rs_sk.verifying_key().to_bytes());
    host.host_signing_key = Some(host_sk.clone());
    let host = Arc::new(host);
    let host_addr = spawn_mock_e2ee_host(Arc::clone(&host)).await;

    let seen_licences = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_licences_srv = Arc::clone(&seen_licences);
    let rs_sk_srv = rs_sk.clone();
    let host_sk_srv = host_sk.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hbbs_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = Arc::clone(&seen_licences_srv);
            let rs_sk = rs_sk_srv.clone();
            let host_sk = host_sk_srv.clone();
            tokio::spawn(async move {
                let mut framed = Framed::new(stream, RustDeskCodec::new());
                // OSS hbbs does not push KeyExchange on connect; wait for PunchHoleRequest directly.
                let Some(Ok(frame)) = framed.next().await else {
                    return;
                };
                let msg = RendezvousMessage::decode(frame).unwrap();
                if let Some(rendezvous_message::Union::PunchHoleRequest(req)) = msg.union {
                    seen.lock().await.push(req.licence_key);
                    let id_pk = IdPk {
                        id: req.id,
                        pk: host_sk.verifying_key().to_bytes().to_vec(),
                        dtls_fingerprint: String::new(),
                        kx_version: 1,
                    }
                    .encode_to_vec();
                    let resp = RendezvousMessage {
                        union: Some(rendezvous_message::Union::PunchHoleResponse(
                            PunchHoleResponse {
                                socket_addr: AddrMangle::encode(host_addr),
                                pk: sign_attached(&id_pk, &rs_sk),
                                failure: 0,
                                relay_server: String::new(),
                                union: None,
                                other_failure: String::new(),
                                feedback: 0,
                                is_udp: false,
                                upnp_port: 0,
                                socket_addr_v6: Vec::new(),
                                webrtc_sdp_answer: String::new(),
                            },
                        )),
                    };
                    let _ = framed.send(Bytes::from(resp.encode_to_vec())).await;
                }
            });
        }
    });

    let (_, state) = spawn_plugin_server("sec-oss").await;
    let router = build_router(state);
    let started = std::time::Instant::now();
    let (status, resp) = post_json(
        &router,
        "sec-oss",
        "/internal/actions/test-connection",
        json!({
            "protocol": "rustdesk",
            "parameters": {
                "target": "oss-peer-1",
                "rendezvous-server": hbbs_addr.to_string(),
                "server-public-key": expected_key_b64,
                "password": "oss-pw"
            }
        }),
    )
    .await;
    let elapsed = started.elapsed();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(resp["status"], "completed", "response: {resp}");
    assert!(
        elapsed < Duration::from_secs(3),
        "OSS hbbs took too long ({elapsed:?}), likely stalled waiting for KeyExchange"
    );
    assert_eq!(seen_licences.lock().await.as_slice(), &[expected_key_b64]);
}

#[tokio::test]
async fn file_client_consumes_unsolicited_initial_dir_and_uploads_single_file_path() {
    let mut host = (*MockHostState::new("127.0.0.1", MockApproveMode::Password)).clone();
    host.permanent_password = Some("file-pw".into());
    host.emit_initial_dir_on_file_transfer = true;
    let host = Arc::new(host);
    let host_addr = spawn_mock_direct_host(Arc::clone(&host)).await;

    let (_, state) = spawn_plugin_server("sec-ft").await;
    let router = build_router(state);

    let (_, sess) = post_json(
        &router,
        "sec-ft",
        "/internal/sessions",
        json!({
            "sessionId": "s-ft-unsolicited",
            "user": { "id": "u1", "username": "alice" },
            "connection": {
                "id": "conn-ft",
                "name": "FT PC",
                "protocol": "rustdesk",
                "parameters": {
                    "target": host_addr.to_string(),
                    "password": "file-pw"
                }
            }
        }),
    )
    .await;
    let tok = sess["token"].as_str().unwrap();

    // First listing with empty path consumes the unsolicited initial directory.
    let initial_resp = router
        .clone()
        .oneshot(
            Request::get(format!("/files/list?session={tok}&path="))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(initial_resp.status(), StatusCode::OK);
    let initial_json: Value =
        serde_json::from_slice(&initial_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(initial_json["path"], "/home/rustdesk");
    assert_eq!(initial_json["entries"][0]["name"], "Downloads");

    // Subsequent listing sends ReadDir and receives the requested directory.
    let sub_resp = router
        .clone()
        .oneshot(
            Request::get(format!(
                "/files/list?session={tok}&path=/home/rustdesk/Downloads"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sub_resp.status(), StatusCode::OK);
    let sub_json: Value =
        serde_json::from_slice(&sub_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(sub_json["path"], "/home/rustdesk/Downloads");
    assert_eq!(sub_json["entries"][0]["name"], "hello.txt");

    // Single-file upload sets FileTransferReceiveRequest.path to the target file and keeps FileEntry.name empty.
    let ul_resp = router
        .clone()
        .oneshot(
            Request::put(format!(
                "/files/upload?session={tok}&path=/home/rustdesk/Downloads&name=single.txt"
            ))
            .body(Body::from("single-file-body"))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ul_resp.status(), StatusCode::OK);

    let recorded = host.recorded_msgs.lock().await;
    let mut saw_file_transfer_login = false;
    let mut saw_receive = false;
    for msg in recorded.iter() {
        match &msg.union {
            Some(message::Union::LoginRequest(lr))
                if matches!(lr.union, Some(login_request::Union::FileTransfer(_))) =>
            {
                saw_file_transfer_login = true;
                assert!(
                    lr.option.is_none(),
                    "FileTransfer login should not send Remote option"
                );
            }
            Some(message::Union::FileAction(fa)) => {
                if let Some(file_action::Union::Receive(r)) = &fa.union {
                    saw_receive = true;
                    assert_eq!(r.path, "/home/rustdesk/Downloads/single.txt");
                    assert_eq!(r.files.len(), 1);
                    assert_eq!(r.files[0].name, "");
                }
            }
            _ => {}
        }
    }
    assert!(saw_file_transfer_login);
    assert!(saw_receive);
    assert_eq!(
        host.files.lock().await.get("single.txt").map(Vec::as_slice),
        Some(&b"single-file-body"[..])
    );
}
