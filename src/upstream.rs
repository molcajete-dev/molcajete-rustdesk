use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use bytes::{Bytes, BytesMut};
use ed25519_dalek::VerifyingKey;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_util::codec::Framed;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::codec::{AddrMangle, RustDeskCodec};
use crate::config::ServerDefaults;
use crate::crypto::{
    KX_PARAMS_DOMAIN, KxTranscript, RxCipher, StreamCipherState, TxCipher,
    create_symmetric_key_msg, hash_password, parse_public_key_base64, verify_attached,
};
use crate::manifest::SelectOption;
use crate::proto::message::option_message::{BoolOption, ImageQuality};
use crate::proto::message::supported_decoding::PreferCodec;
use crate::proto::message::{
    Auth2FA, Hash as PeerHash, LoginRequest, LoginResponse, Message, OptionMessage, PublicKey,
    SupportedDecoding, TestDelay, login_request, login_response, message, misc,
};
use crate::proto::rendezvous::{
    ConnType, IdPk, KeyExchange, KxParams, NatType, PunchHoleRequest, RelayResponse,
    RendezvousMessage, RequestRelay, punch_hole_response, relay_response, rendezvous_message,
};

pub const DEFAULT_DIRECT_PORT: u16 = 21118;
pub const DEFAULT_RENDEZVOUS_PORT: u16 = 21116;
pub const DEFAULT_RELAY_PORT: u16 = 21117;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HBBS_KX_PROBE_TIMEOUT: Duration = Duration::from_millis(250);
const PUNCH_DIRECT_TIMEOUT: Duration = Duration::from_secs(3);
const ACTION_JOB_TTL: Duration = Duration::from_secs(180);
const CLIENT_VERSION: &str = "1.4.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionMode {
    Auto,
    Id,
    Direct,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetEndpoint {
    Direct {
        connect_addr: String,
        login_username: String,
    },
    PeerId {
        peer_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalMode {
    Auto,
    Click,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecPreference {
    Auto,
    H264,
    Hevc,
    Vp9,
    Av1,
    Vp8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreference {
    Balanced,
    Best,
    Low,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PresentMode {
    Auto,
    Canvas,
}

impl PresentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PresentMode::Auto => "auto",
            PresentMode::Canvas => "canvas",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTransferMode {
    Both,
    Download,
    Upload,
    None,
}

#[derive(Debug, thiserror::Error)]
pub enum UpstreamConfigError {
    #[error("missing target parameter")]
    MissingTarget,
    #[error("missing rendezvous-server for Peer ID connection")]
    MissingRendezvousServer,
    #[error("invalid direct-port parameter")]
    InvalidDirectPort,
    #[error("invalid server-public-key: {0}")]
    InvalidPublicKey(String),
    #[error("invalid trusted-device-token hex")]
    InvalidTrustedToken,
    #[error("invalid client-hwid hex")]
    InvalidClientHwid,
}

#[derive(Debug, Clone)]
pub struct UpstreamConfig {
    pub endpoint: TargetEndpoint,
    pub password: Option<String>,
    pub rendezvous_server: Option<String>,
    pub relay_server: Option<String>,
    pub server_public_key: Option<VerifyingKey>,
    pub server_public_key_raw: Option<String>,
    pub access_token: Option<String>,
    pub approval_mode: ApprovalMode,
    pub force_relay: bool,
    pub codec: CodecPreference,
    pub quality: QualityPreference,
    pub fps: u32,
    pub present_mode: PresentMode,
    pub audio: bool,
    pub file_transfer: FileTransferMode,
    pub trusted_device_token: Option<Vec<u8>>,
    pub client_hwid: Vec<u8>,
    pub client_id: String,
    pub totp_code: Option<String>,
}

impl UpstreamConfig {
    pub fn from_parameters(
        params: &HashMap<String, String>,
        defaults: &ServerDefaults,
        connection_id: &str,
    ) -> Result<Self, UpstreamConfigError> {
        let raw_target = params
            .get("target")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or(UpstreamConfigError::MissingTarget)?;

        let direct_port = match params.get("direct-port").map(|s| s.trim()) {
            None | Some("") => DEFAULT_DIRECT_PORT,
            Some(v) => v
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or(UpstreamConfigError::InvalidDirectPort)?,
        };

        let mode = match params
            .get("connection-mode")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("id") => ConnectionMode::Id,
            Some("direct") => ConnectionMode::Direct,
            _ => ConnectionMode::Auto,
        };

        let endpoint = resolve_target(&raw_target, mode, direct_port);

        let rendezvous_raw = non_empty_param(params.get("rendezvous-server"))
            .or_else(|| defaults.rendezvous_server.clone());
        let rendezvous_server = rendezvous_raw.map(|h| ensure_port(&h, DEFAULT_RENDEZVOUS_PORT));

        if matches!(endpoint, TargetEndpoint::PeerId { .. }) && rendezvous_server.is_none() {
            return Err(UpstreamConfigError::MissingRendezvousServer);
        }

        let relay_server = non_empty_param(params.get("relay-server"))
            .or_else(|| defaults.relay_server.clone())
            .map(|h| ensure_port(&h, DEFAULT_RELAY_PORT));

        let server_public_key_raw = non_empty_param(params.get("server-public-key"))
            .or_else(|| defaults.server_public_key.clone());
        let server_public_key = match server_public_key_raw.as_deref() {
            Some(raw) => Some(
                parse_public_key_base64(raw)
                    .map_err(|e| UpstreamConfigError::InvalidPublicKey(e.to_string()))?,
            ),
            None => None,
        };

        let password = params.get("password").filter(|s| !s.is_empty()).cloned();
        let access_token = non_empty_param(params.get("access-token"));
        let approval_mode = match params
            .get("approval-mode")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("click") => ApprovalMode::Click,
            _ => ApprovalMode::Auto,
        };
        let force_relay = parse_bool(params.get("force-relay"), false);

        let codec = match params
            .get("codec")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("h264") => CodecPreference::H264,
            Some("hevc" | "h265") => CodecPreference::Hevc,
            Some("vp9") => CodecPreference::Vp9,
            Some("av1") => CodecPreference::Av1,
            Some("vp8") => CodecPreference::Vp8,
            _ => CodecPreference::Auto,
        };
        let quality = match params
            .get("quality")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("best") => QualityPreference::Best,
            Some("low") => QualityPreference::Low,
            _ => QualityPreference::Balanced,
        };
        let fps = params
            .get("fps")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .map(|v| v.clamp(10, 120))
            .unwrap_or(30);
        let present_mode = match params
            .get("present-mode")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("canvas") => PresentMode::Canvas,
            _ => PresentMode::Auto,
        };
        let audio = parse_bool(params.get("audio"), true);
        let file_transfer = match params
            .get("file-transfer")
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("download") => FileTransferMode::Download,
            Some("upload") => FileTransferMode::Upload,
            Some("none" | "disabled") => FileTransferMode::None,
            _ => FileTransferMode::Both,
        };

        let trusted_device_token = match non_empty_param(params.get("trusted-device-token")) {
            Some(hex_str) => {
                Some(hex::decode(hex_str).map_err(|_| UpstreamConfigError::InvalidTrustedToken)?)
            }
            None => None,
        };

        let client_hwid = match non_empty_param(params.get("client-hwid")) {
            Some(hex_str) => {
                let bytes =
                    hex::decode(hex_str).map_err(|_| UpstreamConfigError::InvalidClientHwid)?;
                if bytes.is_empty() {
                    default_hwid(connection_id)
                } else {
                    bytes
                }
            }
            None => default_hwid(connection_id),
        };

        let client_id = non_empty_param(params.get("client-id"))
            .unwrap_or_else(|| default_client_id(connection_id));

        let totp_code = non_empty_param(params.get("totp-code"));

        Ok(Self {
            endpoint,
            password,
            rendezvous_server,
            relay_server,
            server_public_key,
            server_public_key_raw,
            access_token,
            approval_mode,
            force_relay,
            codec,
            quality,
            fps,
            present_mode,
            audio,
            file_transfer,
            trusted_device_token,
            client_hwid,
            client_id,
            totp_code,
        })
    }

    pub fn login_username(&self) -> &str {
        match &self.endpoint {
            TargetEndpoint::Direct { login_username, .. } => login_username,
            TargetEndpoint::PeerId { peer_id } => peer_id,
        }
    }

    pub fn login_username_for(&self, remote_addr: Option<SocketAddr>) -> String {
        match &self.endpoint {
            TargetEndpoint::Direct { login_username, .. } => {
                if login_username.parse::<SocketAddr>().is_ok() {
                    login_username.clone()
                } else if let Some(addr) = remote_addr {
                    addr.to_string()
                } else {
                    login_username.clone()
                }
            }
            TargetEndpoint::PeerId { peer_id } => peer_id.clone(),
        }
    }

    pub fn hbbs_licence_key(&self) -> &str {
        self.access_token
            .as_deref()
            .or(self.server_public_key_raw.as_deref())
            .unwrap_or("")
    }

    pub fn peer_id_label(&self) -> &str {
        match &self.endpoint {
            TargetEndpoint::Direct { connect_addr, .. } => connect_addr,
            TargetEndpoint::PeerId { peer_id } => peer_id,
        }
    }

    pub fn is_direct(&self) -> bool {
        matches!(self.endpoint, TargetEndpoint::Direct { .. })
    }

    pub fn initial_password(&self) -> Option<&str> {
        if self.approval_mode == ApprovalMode::Click {
            None
        } else {
            self.password.as_deref()
        }
    }
}

fn non_empty_param(v: Option<&String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_bool(val: Option<&String>, default: bool) -> bool {
    match val.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("true" | "1" | "yes" | "on") => true,
        Some("false" | "0" | "no" | "off") => false,
        _ => default,
    }
}

fn default_hwid(connection_id: &str) -> Vec<u8> {
    let digest = Sha256::digest(format!("hwid:{connection_id}").as_bytes());
    digest[..16].to_vec()
}

fn default_client_id(connection_id: &str) -> String {
    let digest = Sha256::digest(format!("client:{connection_id}").as_bytes());
    format!("mcj-{}", &hex::encode(digest)[..12])
}

fn resolve_target(raw: &str, mode: ConnectionMode, default_port: u16) -> TargetEndpoint {
    let stripped_id: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let is_direct = match mode {
        ConnectionMode::Direct => true,
        ConnectionMode::Id => false,
        ConnectionMode::Auto => {
            raw.parse::<IpAddr>().is_ok()
                || raw.parse::<SocketAddr>().is_ok()
                || raw.contains(':')
                || raw.contains('.')
        }
    };

    if is_direct {
        let connect_addr = ensure_port(raw.trim(), default_port);
        TargetEndpoint::Direct {
            login_username: connect_addr.clone(),
            connect_addr,
        }
    } else {
        TargetEndpoint::PeerId {
            peer_id: stripped_id,
        }
    }
}

pub fn ensure_port(host: &str, default_port: u16) -> String {
    let trimmed = host.trim();
    if trimmed.parse::<SocketAddr>().is_ok() {
        return trimmed.to_string();
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(_) => format!("{trimmed}:{default_port}"),
            IpAddr::V6(_) => format!("[{trimmed}]:{default_port}"),
        };
    }
    if let Some((_, port_part)) = trimmed.rsplit_once(':')
        && !trimmed.starts_with('[')
        && port_part.parse::<u16>().is_ok()
    {
        return trimmed.to_string();
    }
    if trimmed.starts_with('[') && trimmed.contains("]:") {
        return trimmed.to_string();
    }
    format!("{trimmed}:{default_port}")
}

/// Framed RustDesk TCP connection supporting transparent NaCl stream encryption.
pub struct PeerStream {
    framed: Framed<TcpStream, RustDeskCodec>,
    cipher: Option<StreamCipherState>,
    remote_addr: Option<SocketAddr>,
}

pub struct PeerWriter {
    sink: SplitSink<Framed<TcpStream, RustDeskCodec>, Bytes>,
    cipher: Option<TxCipher>,
}

pub struct PeerReader {
    stream: SplitStream<Framed<TcpStream, RustDeskCodec>>,
    cipher: Option<RxCipher>,
}

impl PeerStream {
    pub fn from_tcp(stream: TcpStream) -> Self {
        let remote_addr = stream.peer_addr().ok();
        let _ = stream.set_nodelay(true);
        Self {
            framed: Framed::new(stream, RustDeskCodec::new()),
            cipher: None,
            remote_addr,
        }
    }

    pub fn remote_addr(&self) -> Option<SocketAddr> {
        self.remote_addr
    }

    pub fn set_cipher(&mut self, cipher: StreamCipherState) {
        self.cipher = Some(cipher);
    }

    pub fn is_secured(&self) -> bool {
        self.cipher.is_some()
    }

    pub async fn send_proto<M: prost::Message>(&mut self, msg: &M) -> anyhow::Result<()> {
        let mut bytes = msg.encode_to_vec();
        if let Some(cipher) = self.cipher.as_mut() {
            bytes = cipher.encrypt(&bytes)?;
        }
        self.framed
            .send(Bytes::from(bytes))
            .await
            .context("sending RustDesk frame")?;
        Ok(())
    }

    pub async fn recv_raw(&mut self) -> anyhow::Result<Option<BytesMut>> {
        let Some(frame) = self.framed.next().await else {
            return Ok(None);
        };
        let mut bytes = frame.context("reading RustDesk frame")?;
        if let Some(cipher) = self.cipher.as_mut() {
            let plain = cipher.decrypt(&bytes)?;
            bytes.clear();
            bytes.extend_from_slice(&plain);
        }
        Ok(Some(bytes))
    }

    pub async fn recv_proto<M: prost::Message + Default>(&mut self) -> anyhow::Result<Option<M>> {
        let Some(bytes) = self.recv_raw().await? else {
            return Ok(None);
        };
        let decoded = M::decode(bytes).context("decoding RustDesk protobuf frame")?;
        Ok(Some(decoded))
    }

    pub async fn recv_proto_timeout<M: prost::Message + Default>(
        &mut self,
        timeout: Duration,
    ) -> anyhow::Result<Option<M>> {
        match tokio::time::timeout(timeout, self.recv_proto()).await {
            Ok(res) => res,
            Err(_) => bail!("timed out waiting for RustDesk peer response"),
        }
    }

    pub fn into_split(self) -> (PeerWriter, PeerReader) {
        let (sink, stream) = self.framed.split();
        let (tx, rx) = match self.cipher {
            Some(c) => {
                let (t, r) = c.into_split();
                (Some(t), Some(r))
            }
            None => (None, None),
        };
        (
            PeerWriter { sink, cipher: tx },
            PeerReader { stream, cipher: rx },
        )
    }
}

impl PeerWriter {
    pub async fn send_msg(&mut self, msg: &Message) -> anyhow::Result<()> {
        let mut bytes = msg.encode_to_vec();
        if let Some(cipher) = self.cipher.as_mut() {
            bytes = cipher.encrypt(&bytes)?;
        }
        self.sink
            .send(Bytes::from(bytes))
            .await
            .context("sending message to RustDesk peer")?;
        Ok(())
    }
}

impl PeerReader {
    pub async fn recv_msg(&mut self) -> anyhow::Result<Option<Message>> {
        let Some(frame) = self.stream.next().await else {
            return Ok(None);
        };
        let bytes = frame.context("reading message from RustDesk peer")?;
        let msg = if let Some(cipher) = self.cipher.as_mut() {
            let plain = cipher.decrypt(&bytes)?;
            Message::decode(plain.as_slice()).context("decoding encrypted RustDesk Message")?
        } else {
            Message::decode(bytes).context("decoding RustDesk Message")?
        };
        Ok(Some(msg))
    }
}

/// Connects to the RustDesk peer using Direct IP or `hbbs`/`hbbr` rendezvous/relay
/// and completes the optional Ed25519 + X25519 + XSalsa20-Poly1305 handshake.
pub async fn connect_peer(
    cfg: &UpstreamConfig,
    conn_type: ConnType,
) -> anyhow::Result<(PeerStream, bool)> {
    match &cfg.endpoint {
        TargetEndpoint::Direct { connect_addr, .. } => {
            let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(connect_addr))
                .await
                .with_context(|| format!("timed out connecting to {connect_addr}"))?
                .with_context(|| format!("failed to connect to {connect_addr}"))?;
            let mut peer = PeerStream::from_tcp(tcp);
            // Send empty Message matching RustDesk Client::secure_connection plaintext path;
            // direct_server expects no SignedId and responds immediately with Hash.
            peer.send_proto(&Message::default()).await?;
            Ok((peer, true))
        }
        TargetEndpoint::PeerId { peer_id } => {
            let rendezvous = cfg
                .rendezvous_server
                .as_deref()
                .ok_or(UpstreamConfigError::MissingRendezvousServer)?;
            connect_via_rendezvous(peer_id, rendezvous, cfg, conn_type).await
        }
    }
}

async fn connect_via_rendezvous(
    peer_id: &str,
    rendezvous_server: &str,
    cfg: &UpstreamConfig,
    conn_type: ConnType,
) -> anyhow::Result<(PeerStream, bool)> {
    let hbbs_tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(rendezvous_server))
        .await
        .with_context(|| format!("timed out connecting to hbbs {rendezvous_server}"))?
        .with_context(|| format!("failed to connect to hbbs {rendezvous_server}"))?;
    let mut hbbs = PeerStream::from_tcp(hbbs_tcp);

    let access_token = cfg.access_token.as_deref().unwrap_or("");
    let licence_key = cfg.hbbs_licence_key();
    if let Some(rs_pk) = cfg.server_public_key.as_ref() {
        maybe_secure_hbbs(&mut hbbs, rs_pk).await?;
    }

    let punch_req = RendezvousMessage {
        union: Some(rendezvous_message::Union::PunchHoleRequest(
            PunchHoleRequest {
                id: peer_id.to_string(),
                nat_type: NatType::UnknownNat as i32,
                licence_key: licence_key.to_string(),
                conn_type: conn_type as i32,
                token: access_token.to_string(),
                version: CLIENT_VERSION.to_string(),
                udp_port: 0,
                force_relay: cfg.force_relay,
                upnp_port: 0,
                socket_addr_v6: Vec::new(),
                switch_code: String::new(),
                webrtc_sdp_offer: String::new(),
            },
        )),
    };
    hbbs.send_proto(&punch_req).await?;

    let mut signed_id_pk = Vec::new();
    let mut relay_server;
    let mut direct_addr: Option<SocketAddr> = None;
    let mut relay_uuid: Option<String> = None;

    let resp = recv_non_kx_rendezvous(&mut hbbs, CONNECT_TIMEOUT)
        .await?
        .ok_or_else(|| anyhow!("hbbs closed connection before answering PunchHoleRequest"))?;

    match resp.union {
        Some(rendezvous_message::Union::PunchHoleResponse(ph)) => {
            if ph.socket_addr.is_empty() {
                if !ph.other_failure.is_empty() {
                    bail!("{}", ph.other_failure);
                }
                let reason = match punch_hole_response::Failure::try_from(ph.failure) {
                    Ok(punch_hole_response::Failure::IdNotExist) => "ID does not exist",
                    Ok(punch_hole_response::Failure::Offline) => "Remote desktop is offline",
                    Ok(punch_hole_response::Failure::LicenseMismatch) => "Key mismatch",
                    Ok(punch_hole_response::Failure::LicenseOveruse) => "Key overuse",
                    Err(_) => "Peer unreachable",
                };
                bail!("{reason}");
            }
            signed_id_pk = ph.pk;
            relay_server = ph.relay_server;
            if !cfg.force_relay {
                let decoded = AddrMangle::decode(&ph.socket_addr);
                if decoded.port() > 0 {
                    direct_addr = Some(decoded);
                }
            }
        }
        Some(rendezvous_message::Union::RelayResponse(rr)) => {
            if !rr.refuse_reason.is_empty() {
                bail!("{}", rr.refuse_reason);
            }
            relay_uuid = Some(rr.uuid);
            relay_server = rr.relay_server;
            if let Some(relay_response::Union::Pk(pk)) = rr.union {
                signed_id_pk = pk;
            }
        }
        other => bail!("unexpected hbbs response to PunchHoleRequest: {other:?}"),
    }

    drop(hbbs);

    let mut direct = false;
    let mut peer_stream = None;

    if let Some(addr) = direct_addr {
        match tokio::time::timeout(PUNCH_DIRECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(tcp)) => {
                debug!(peer_id, %addr, "connected directly to RustDesk peer");
                direct = true;
                peer_stream = Some(PeerStream::from_tcp(tcp));
            }
            Ok(Err(err)) => {
                debug!(peer_id, %addr, error = %err, "direct hole-punch TCP failed; falling back to hbbr");
            }
            Err(_) => {
                debug!(peer_id, %addr, "direct hole-punch TCP timed out; falling back to hbbr");
            }
        }
    }

    if peer_stream.is_none() {
        let chosen_relay = cfg
            .relay_server
            .as_deref()
            .or_else(|| (!relay_server.is_empty()).then_some(relay_server.as_str()))
            .map(|s| ensure_port(s, DEFAULT_RELAY_PORT))
            .unwrap_or_else(|| default_relay_from_hbbs(rendezvous_server));

        let uuid = match relay_uuid {
            Some(u) if !u.is_empty() => u,
            _ => {
                let secure_relay = cfg.server_public_key.is_some() && !signed_id_pk.is_empty();
                let (u, rr_relay, rr_pk) = request_relay_over_hbbs(
                    rendezvous_server,
                    peer_id,
                    &chosen_relay,
                    secure_relay,
                    licence_key,
                    access_token,
                    conn_type,
                    cfg.server_public_key.as_ref(),
                )
                .await?;
                if signed_id_pk.is_empty() && !rr_pk.is_empty() {
                    signed_id_pk = rr_pk;
                }
                if !rr_relay.is_empty() && cfg.relay_server.is_none() {
                    relay_server = rr_relay;
                }
                u
            }
        };

        let final_relay = cfg
            .relay_server
            .as_deref()
            .map(|s| ensure_port(s, DEFAULT_RELAY_PORT))
            .or_else(|| {
                (!relay_server.is_empty()).then(|| ensure_port(&relay_server, DEFAULT_RELAY_PORT))
            })
            .unwrap_or(chosen_relay);

        let hbbr_tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&final_relay))
            .await
            .with_context(|| format!("timed out connecting to hbbr {final_relay}"))?
            .with_context(|| format!("failed to connect to hbbr {final_relay}"))?;
        let mut hbbr = PeerStream::from_tcp(hbbr_tcp);
        let relay_msg = RendezvousMessage {
            union: Some(rendezvous_message::Union::RequestRelay(RequestRelay {
                licence_key: licence_key.to_string(),
                id: peer_id.to_string(),
                uuid,
                conn_type: conn_type as i32,
                ..Default::default()
            })),
        };
        hbbr.send_proto(&relay_msg).await?;
        peer_stream = Some(hbbr);
    }

    let mut peer = peer_stream.ok_or_else(|| anyhow!("no RustDesk peer transport established"))?;
    secure_peer_connection(
        &mut peer,
        peer_id,
        &signed_id_pk,
        cfg.server_public_key.as_ref(),
    )
    .await?;

    Ok((peer, direct))
}

fn default_relay_from_hbbs(hbbs: &str) -> String {
    if let Ok(addr) = hbbs.parse::<SocketAddr>() {
        return SocketAddr::new(addr.ip(), DEFAULT_RELAY_PORT).to_string();
    }
    let host = hbbs.rsplit_once(':').map(|(h, _)| h).unwrap_or(hbbs);
    ensure_port(host, DEFAULT_RELAY_PORT)
}

async fn maybe_secure_hbbs(hbbs: &mut PeerStream, rs_pk: &VerifyingKey) -> anyhow::Result<()> {
    let msg = match tokio::time::timeout(
        HBBS_KX_PROBE_TIMEOUT,
        hbbs.recv_proto::<RendezvousMessage>(),
    )
    .await
    {
        Ok(res) => match res? {
            Some(m) => m,
            None => bail!("hbbs closed before KeyExchange"),
        },
        Err(_) => return Ok(()),
    };
    let Some(rendezvous_message::Union::KeyExchange(ex)) = msg.union else {
        bail!("expected KeyExchange from hbbs");
    };
    if ex.keys.len() != 1 {
        bail!("invalid hbbs KeyExchange key count");
    }
    let verified = verify_attached(&ex.keys[0], rs_pk)?;
    let their_pk: [u8; 32] = verified
        .try_into()
        .map_err(|_| anyhow!("invalid hbbs ephemeral public key length"))?;

    if their_pk[31] & 0x80 != 0 || !ex.signed_params.is_empty() {
        let signed = verify_attached(&ex.signed_params, rs_pk)?;
        let raw_params = signed
            .strip_prefix(KX_PARAMS_DOMAIN)
            .ok_or_else(|| anyhow!("missing KxParams domain prefix"))?;
        let params = KxParams::decode(raw_params).context("decoding KxParams")?;
        if params.pk.as_slice() != their_pk || params.version != ex.version {
            bail!("hbbs KeyExchange signed parameters mismatch");
        }
    }

    let (our_pk, sealed_key, sym_key) = create_symmetric_key_msg(their_pk);
    let picked = ex.version.min(crate::crypto::KX_VERSION_LATEST);
    let reply = RendezvousMessage {
        union: Some(rendezvous_message::Union::KeyExchange(KeyExchange {
            keys: vec![our_pk.clone(), sealed_key],
            version: picked,
            signed_params: Vec::new(),
        })),
    };
    hbbs.send_proto(&reply).await?;
    let cipher = StreamCipherState::from_negotiated(
        sym_key,
        true,
        &KxTranscript {
            initiator_pk: &our_pk,
            responder_pk: &their_pk,
            advertised: ex.version,
            picked,
        },
    )?;
    hbbs.set_cipher(cipher);
    Ok(())
}

async fn recv_non_kx_rendezvous(
    hbbs: &mut PeerStream,
    timeout: Duration,
) -> anyhow::Result<Option<RendezvousMessage>> {
    for _ in 0..3 {
        let Some(msg) = hbbs
            .recv_proto_timeout::<RendezvousMessage>(timeout)
            .await?
        else {
            return Ok(None);
        };
        if matches!(msg.union, Some(rendezvous_message::Union::KeyExchange(_))) {
            continue;
        }
        return Ok(Some(msg));
    }
    bail!("hbbs sent too many KeyExchange frames")
}

#[allow(clippy::too_many_arguments)]
async fn request_relay_over_hbbs(
    rendezvous_server: &str,
    peer_id: &str,
    relay_server: &str,
    secure: bool,
    licence_key: &str,
    access_token: &str,
    conn_type: ConnType,
    server_pk: Option<&VerifyingKey>,
) -> anyhow::Result<(String, String, Vec<u8>)> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(rendezvous_server))
        .await
        .with_context(|| format!("timed out connecting to hbbs {rendezvous_server} for relay"))?
        .with_context(|| format!("failed to connect to hbbs {rendezvous_server} for relay"))?;
    let mut hbbs = PeerStream::from_tcp(tcp);
    if let Some(rs_pk) = server_pk {
        maybe_secure_hbbs(&mut hbbs, rs_pk).await?;
    }

    let uuid = Uuid::new_v4().to_string();
    let req = RendezvousMessage {
        union: Some(rendezvous_message::Union::RequestRelay(RequestRelay {
            id: peer_id.to_string(),
            uuid: uuid.clone(),
            socket_addr: Vec::new(),
            relay_server: relay_server.to_string(),
            secure,
            licence_key: licence_key.to_string(),
            conn_type: conn_type as i32,
            token: access_token.to_string(),
            switch_code: String::new(),
        })),
    };
    hbbs.send_proto(&req).await?;

    let resp = recv_non_kx_rendezvous(&mut hbbs, CONNECT_TIMEOUT)
        .await?
        .ok_or_else(|| anyhow!("hbbs closed before RelayResponse"))?;
    let Some(rendezvous_message::Union::RelayResponse(RelayResponse {
        refuse_reason,
        relay_server: resp_relay,
        union,
        ..
    })) = resp.union
    else {
        bail!("expected RelayResponse from hbbs");
    };
    if !refuse_reason.is_empty() {
        bail!("{refuse_reason}");
    }
    let pk = match union {
        Some(relay_response::Union::Pk(pk)) => pk,
        _ => Vec::new(),
    };
    Ok((uuid, resp_relay, pk))
}

async fn secure_peer_connection(
    peer: &mut PeerStream,
    peer_id: &str,
    signed_id_pk: &[u8],
    rs_pk: Option<&VerifyingKey>,
) -> anyhow::Result<()> {
    let Some(rs_pk) = rs_pk else {
        peer.send_proto(&Message::default()).await?;
        return Ok(());
    };
    if signed_id_pk.is_empty() {
        peer.send_proto(&Message::default()).await?;
        return Ok(());
    }

    let id_pk_bytes =
        verify_attached(signed_id_pk, rs_pk).context("verifying hbbs signed peer identity")?;
    let id_pk = IdPk::decode(id_pk_bytes).context("decoding hbbs IdPk")?;
    if id_pk.id != peer_id {
        bail!("peer ID mismatch in hbbs IdPk");
    }
    let peer_sign_bytes: [u8; 32] = id_pk
        .pk
        .try_into()
        .map_err(|_| anyhow!("invalid peer Ed25519 key length"))?;
    let peer_sign_pk =
        VerifyingKey::from_bytes(&peer_sign_bytes).context("invalid peer Ed25519 key")?;

    let Some(msg) = peer.recv_proto_timeout::<Message>(CONNECT_TIMEOUT).await? else {
        bail!("peer closed connection during SignedId handshake");
    };
    let Some(message::Union::SignedId(signed_id)) = msg.union else {
        bail!("expected SignedId from RustDesk peer");
    };
    complete_signed_id_exchange(peer, peer_id, &signed_id.id, &peer_sign_pk).await
}

async fn complete_signed_id_exchange(
    peer: &mut PeerStream,
    expected_peer_id: &str,
    signed_id: &[u8],
    peer_sign_pk: &VerifyingKey,
) -> anyhow::Result<()> {
    let raw_id_pk =
        verify_attached(signed_id, peer_sign_pk).context("verifying peer SignedId signature")?;
    let id_pk = IdPk::decode(raw_id_pk).context("decoding peer IdPk")?;
    if id_pk.id != expected_peer_id {
        bail!("peer ID mismatch in SignedId");
    }
    let their_box_pk: [u8; 32] = id_pk
        .pk
        .try_into()
        .map_err(|_| anyhow!("invalid peer X25519 public key length"))?;

    let (our_pk, sealed, sym_key) = create_symmetric_key_msg(their_box_pk);
    let picked = id_pk.kx_version.min(crate::crypto::KX_VERSION_LATEST);
    let reply = Message {
        union: Some(message::Union::PublicKey(PublicKey {
            asymmetric_value: our_pk.clone(),
            symmetric_value: sealed,
            kx_version: picked,
        })),
    };
    peer.send_proto(&reply).await?;
    let cipher = StreamCipherState::from_negotiated(
        sym_key,
        true,
        &KxTranscript {
            initiator_pk: &our_pk,
            responder_pk: &their_box_pk,
            advertised: id_pk.kx_version,
            picked,
        },
    )?;
    peer.set_cipher(cipher);
    Ok(())
}

/// Reads the initial `Hash` message from a newly connected RustDesk peer.
/// If a Direct IP peer unexpectedly sends `SignedId` first and `rs_pk` is present,
/// upgrades the stream transparently before returning `Hash`.
pub async fn read_initial_hash(
    peer: &mut PeerStream,
    cfg: &UpstreamConfig,
) -> anyhow::Result<PeerHash> {
    for _ in 0..2 {
        let Some(msg) = peer.recv_proto_timeout::<Message>(CONNECT_TIMEOUT).await? else {
            bail!("peer closed connection before sending Hash");
        };
        match msg.union {
            Some(message::Union::Hash(h)) => return Ok(h),
            Some(message::Union::SignedId(si)) => {
                if let Some(rs_pk) = cfg.server_public_key.as_ref() {
                    complete_signed_id_exchange(peer, cfg.login_username(), &si.id, rs_pk).await?;
                } else {
                    peer.send_proto(&Message {
                        union: Some(message::Union::PublicKey(PublicKey::default())),
                    })
                    .await?;
                }
            }
            Some(message::Union::LoginResponse(lr)) => {
                if let Some(login_response::Union::Error(err)) = lr.union {
                    bail!("{err}");
                }
                bail!("unexpected LoginResponse before Hash");
            }
            other => bail!("unexpected initial message from peer: {other:?}"),
        }
    }
    bail!("peer did not send Hash after handshake")
}

pub fn build_login_request(
    cfg: &UpstreamConfig,
    hash: &PeerHash,
    password_override: Option<&str>,
    include_trusted_token: bool,
    read_only: bool,
    conn_type: ConnType,
    remote_addr: Option<SocketAddr>,
) -> Message {
    let password_bytes = match password_override.or_else(|| cfg.initial_password()) {
        Some(pw) if !pw.is_empty() => hash_password(pw, &hash.salt, &hash.challenge),
        _ => Vec::new(),
    };

    let trusted_token = if include_trusted_token {
        cfg.trusted_device_token.clone().unwrap_or_default()
    } else {
        Vec::new()
    };

    let prefer = match cfg.codec {
        CodecPreference::Auto => PreferCodec::Auto,
        CodecPreference::Vp9 => PreferCodec::Vp9,
        CodecPreference::H264 => PreferCodec::H264,
        CodecPreference::Hevc => PreferCodec::H265,
        CodecPreference::Vp8 => PreferCodec::Vp8,
        CodecPreference::Av1 => PreferCodec::Av1,
    };

    let image_quality = match cfg.quality {
        QualityPreference::Low => ImageQuality::Low,
        QualityPreference::Balanced => ImageQuality::Balanced,
        QualityPreference::Best => ImageQuality::Best,
    };

    let option = OptionMessage {
        image_quality: image_quality as i32,
        show_remote_cursor: BoolOption::No as i32,
        disable_audio: if cfg.audio {
            BoolOption::No as i32
        } else {
            BoolOption::Yes as i32
        },
        disable_clipboard: BoolOption::No as i32,
        enable_file_transfer: if cfg.file_transfer == FileTransferMode::None {
            BoolOption::No as i32
        } else {
            BoolOption::Yes as i32
        },
        supported_decoding: Some(SupportedDecoding {
            ability_vp9: 1,
            ability_h264: 1,
            ability_h265: 1,
            prefer: prefer as i32,
            ability_vp8: 1,
            ability_av1: 1,
            i444: None,
            prefer_chroma: 0,
        }),
        custom_fps: cfg.fps as i32,
        disable_keyboard: if read_only {
            BoolOption::Yes as i32
        } else {
            BoolOption::No as i32
        },
        ..Default::default()
    };

    let union = if conn_type == ConnType::FileTransfer {
        Some(login_request::Union::FileTransfer(
            crate::proto::message::FileTransfer {
                dir: String::new(),
                show_hidden: false,
            },
        ))
    } else {
        None
    };

    let version = if conn_type == ConnType::FileTransfer {
        // 1.1.9 disables overwrite_detection digest gating while keeping full directory/block transfer.
        "1.1.9".to_string()
    } else {
        CLIENT_VERSION.to_string()
    };

    Message {
        union: Some(message::Union::LoginRequest(LoginRequest {
            username: cfg.login_username_for(remote_addr),
            password: password_bytes,
            my_id: cfg.client_id.clone(),
            my_name: "molcajete".to_string(),
            option: if conn_type == ConnType::FileTransfer {
                None
            } else {
                Some(option)
            },
            union,
            video_ack_required: false,
            session_id: 0,
            version,
            os_login: None,
            my_platform: "Linux".to_string(),
            hwid: cfg.client_hwid.clone(),
            avatar: String::new(),
            trusted_device_v2_token: trusted_token,
            trusted_device_v2_supported: true,
        })),
    }
}

/// Gateway setup action request (`POST /internal/actions/{action_id}`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub protocol: String,
    #[serde(default)]
    pub parameters: HashMap<String, String>,
    #[allow(dead_code)]
    pub input: Option<String>,
    pub continuation: Option<String>,
}

/// Gateway setup action response (`POST /internal/actions/{action_id}`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResponse {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_parameters: Option<HashMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field_options: Option<HashMap<String, Vec<SelectOption>>>,
}

impl ActionResponse {
    pub fn completed(
        message: impl Into<String>,
        set_parameters: Option<HashMap<String, String>>,
    ) -> Self {
        Self {
            status: "completed",
            message: Some(message.into()),
            code: None,
            continuation: None,
            poll_interval_ms: None,
            set_parameters,
            field_options: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            status: "failed",
            message: Some(message.into()),
            code: None,
            continuation: None,
            poll_interval_ms: None,
            set_parameters: None,
            field_options: None,
        }
    }

    pub fn pending(message: impl Into<String>, continuation: String, poll_ms: u64) -> Self {
        Self {
            status: "pending",
            message: Some(message.into()),
            code: None,
            continuation: Some(continuation),
            poll_interval_ms: Some(poll_ms),
            set_parameters: None,
            field_options: None,
        }
    }
}

#[derive(Debug)]
enum ActionJobState {
    Pending {
        message: String,
        created_at: Instant,
    },
    Completed {
        message: String,
        set_parameters: Option<HashMap<String, String>>,
        created_at: Instant,
    },
    Failed {
        message: String,
        created_at: Instant,
    },
}

#[derive(Clone, Default)]
pub struct PendingActionStore {
    jobs: Arc<Mutex<HashMap<String, ActionJobState>>>,
}

impl PendingActionStore {
    pub async fn reap_expired(&self) {
        let mut jobs = self.jobs.lock().await;
        let now = Instant::now();
        jobs.retain(|_, state| {
            let created = match state {
                ActionJobState::Pending { created_at, .. }
                | ActionJobState::Completed { created_at, .. }
                | ActionJobState::Failed { created_at, .. } => *created_at,
            };
            now.duration_since(created) < ACTION_JOB_TTL
        });
    }

    pub async fn handle_test_connection(
        &self,
        req: &ActionRequest,
        defaults: &ServerDefaults,
    ) -> ActionResponse {
        if let Some(job_id) = req.continuation.as_deref() {
            return self.poll(job_id).await;
        }

        let cfg = match UpstreamConfig::from_parameters(&req.parameters, defaults, "setup-test") {
            Ok(c) => c,
            Err(err) => return ActionResponse::failed(err.to_string()),
        };

        let mut peer = match connect_peer(&cfg, ConnType::DefaultConn).await {
            Ok((p, _)) => p,
            Err(err) => return ActionResponse::failed(format!("Connection failed: {err}")),
        };
        let hash = match read_initial_hash(&mut peer, &cfg).await {
            Ok(h) => h,
            Err(err) => return ActionResponse::failed(format!("Handshake failed: {err}")),
        };

        let login = build_login_request(
            &cfg,
            &hash,
            None,
            true,
            true,
            ConnType::DefaultConn,
            peer.remote_addr(),
        );
        if let Err(err) = peer.send_proto(&login).await {
            return ActionResponse::failed(format!("Failed to send login request: {err}"));
        }

        // Wait briefly for an immediate response (password accepted/rejected, 2FA required, etc.).
        let immediate =
            tokio::time::timeout(Duration::from_secs(2), wait_for_login_outcome(&mut peer)).await;

        let target_label = cfg.peer_id_label().to_string();
        let no_initial_password = cfg.initial_password().is_none();
        let start_pending_click_job = |peer: PeerStream| async move {
            let job_id = Uuid::new_v4().to_string();
            let waiting_msg =
                format!("Waiting for remote user to click Accept on {target_label}...");
            {
                let mut jobs = self.jobs.lock().await;
                jobs.insert(
                    job_id.clone(),
                    ActionJobState::Pending {
                        message: waiting_msg.clone(),
                        created_at: Instant::now(),
                    },
                );
            }

            let jobs_ref = self.jobs.clone();
            let job_bg = job_id.clone();
            tokio::spawn(async move {
                let outcome = wait_for_click_approval(peer).await;
                let mut jobs = jobs_ref.lock().await;
                if let Some(slot) = jobs.get_mut(&job_bg) {
                    *slot = match outcome {
                        Ok(pi) => ActionJobState::Completed {
                            message: format!(
                                "Remote user accepted connection to {} ({}).",
                                pi.hostname, pi.platform
                            ),
                            set_parameters: None,
                            created_at: Instant::now(),
                        },
                        Err(err) => ActionJobState::Failed {
                            message: format!("Approval failed: {err}"),
                            created_at: Instant::now(),
                        },
                    };
                }
            });

            ActionResponse::pending(waiting_msg, job_id, 1500)
        };

        match immediate {
            Ok(Ok(LoginOutcome::Accepted(pi))) => {
                let _ = close_peer_gracefully(&mut peer).await;
                ActionResponse::completed(
                    format!(
                        "Connected to {} ({}, {}).",
                        pi.hostname, pi.platform, pi.username
                    ),
                    None,
                )
            }
            Ok(Ok(LoginOutcome::Requires2fa)) => {
                let _ = close_peer_gracefully(&mut peer).await;
                ActionResponse::failed(
                    "Password verified, but host requires 2FA. Enter a 6-digit 2FA code in Security and click 'Enroll trusted device (2FA)'.",
                )
            }
            Ok(Ok(LoginOutcome::ClickWaiting)) => start_pending_click_job(peer).await,
            Err(_) if no_initial_password => start_pending_click_job(peer).await,
            Ok(Ok(LoginOutcome::Error(err))) => {
                let _ = close_peer_gracefully(&mut peer).await;
                ActionResponse::failed(err)
            }
            Ok(Err(err)) => ActionResponse::failed(err.to_string()),
            Err(_) => {
                let _ = close_peer_gracefully(&mut peer).await;
                ActionResponse::failed("Timed out waiting for login response from RustDesk host.")
            }
        }
    }

    async fn poll(&self, job_id: &str) -> ActionResponse {
        let mut jobs = self.jobs.lock().await;
        match jobs.get(job_id) {
            None => ActionResponse::failed("Connection test job expired or was not found."),
            Some(ActionJobState::Pending { message, .. }) => {
                ActionResponse::pending(message.clone(), job_id.to_string(), 1500)
            }
            Some(ActionJobState::Completed { .. }) => {
                let Some(ActionJobState::Completed {
                    message,
                    set_parameters,
                    ..
                }) = jobs.remove(job_id)
                else {
                    return ActionResponse::failed("Job state unavailable.");
                };
                ActionResponse::completed(message, set_parameters)
            }
            Some(ActionJobState::Failed { .. }) => {
                let Some(ActionJobState::Failed { message, .. }) = jobs.remove(job_id) else {
                    return ActionResponse::failed("Job state unavailable.");
                };
                ActionResponse::failed(message)
            }
        }
    }
}

pub async fn handle_enroll_trusted_device(
    req: &ActionRequest,
    defaults: &ServerDefaults,
) -> ActionResponse {
    let mut cfg = match UpstreamConfig::from_parameters(&req.parameters, defaults, "enroll") {
        Ok(c) => c,
        Err(err) => return ActionResponse::failed(err.to_string()),
    };

    if cfg.password.as_deref().unwrap_or("").is_empty() {
        return ActionResponse::failed(
            "Enter the permanent password before enrolling a trusted device.",
        );
    }

    // Generate or reuse durable per-connection identity for trusted-device binding.
    if non_empty_param(req.parameters.get("client-hwid")).is_none() {
        let mut hwid = [0u8; 16];
        rand::rng().fill_bytes(&mut hwid);
        cfg.client_hwid = hwid.to_vec();
    }
    if non_empty_param(req.parameters.get("client-id")).is_none() {
        let id_suffix = Uuid::new_v4().simple().to_string();
        cfg.client_id = format!("mcj-{}", &id_suffix[..12]);
    }

    let mut peer = match connect_peer(&cfg, ConnType::DefaultConn).await {
        Ok((p, _)) => p,
        Err(err) => return ActionResponse::failed(format!("Connection failed: {err}")),
    };
    let hash = match read_initial_hash(&mut peer, &cfg).await {
        Ok(h) => h,
        Err(err) => return ActionResponse::failed(format!("Handshake failed: {err}")),
    };

    // Omit any stale token so fresh enrollment happens if totp-code is provided.
    let include_token = cfg.totp_code.is_none();
    let login = build_login_request(
        &cfg,
        &hash,
        cfg.password.as_deref(),
        include_token,
        true,
        ConnType::DefaultConn,
        peer.remote_addr(),
    );
    if let Err(err) = peer.send_proto(&login).await {
        return ActionResponse::failed(format!("Failed to send login request: {err}"));
    }

    let resp = match wait_for_login_response(&mut peer, Duration::from_secs(10)).await {
        Ok(r) => r,
        Err(err) => return ActionResponse::failed(err.to_string()),
    };

    let final_resp = match resp.union {
        Some(login_response::Union::PeerInfo(_)) => resp,
        Some(login_response::Union::Error(ref err)) if err == "2FA Required" => {
            let Some(code) = cfg.totp_code.as_deref() else {
                let _ = close_peer_gracefully(&mut peer).await;
                return ActionResponse::failed(
                    "Host requires 2FA. Enter the 6-digit 2FA code in the Security section and run this action again.",
                );
            };
            let auth_2fa = Message {
                union: Some(message::Union::Auth2fa(Auth2FA {
                    code: code.to_string(),
                    hwid: cfg.client_hwid.clone(),
                    trust_this_device: true,
                })),
            };
            if let Err(err) = peer.send_proto(&auth_2fa).await {
                return ActionResponse::failed(format!("Failed to send 2FA code: {err}"));
            }
            match wait_for_login_response(&mut peer, Duration::from_secs(10)).await {
                Ok(r) => r,
                Err(err) => return ActionResponse::failed(err.to_string()),
            }
        }
        Some(login_response::Union::Error(err)) => {
            let _ = close_peer_gracefully(&mut peer).await;
            return ActionResponse::failed(err);
        }
        None => {
            let _ = close_peer_gracefully(&mut peer).await;
            return ActionResponse::failed("Empty LoginResponse from RustDesk host.");
        }
    };

    let _ = close_peer_gracefully(&mut peer).await;

    match final_resp.union {
        Some(login_response::Union::PeerInfo(pi)) => {
            let mut set_params = HashMap::from([
                ("client-hwid".to_string(), hex::encode(&cfg.client_hwid)),
                ("client-id".to_string(), cfg.client_id.clone()),
                ("totp-code".to_string(), String::new()),
            ]);
            let token_hex = hex::encode(&final_resp.trusted_device_v2_token);
            if !token_hex.is_empty() {
                set_params.insert("trusted-device-token".to_string(), token_hex);
            }
            let msg = if final_resp.trusted_device_v2_token.is_empty() {
                format!(
                    "Authenticated with {} ({}), but host did not issue a trusted-device v2 token (check 'Enable trusted devices' on the host).",
                    pi.hostname, pi.platform
                )
            } else {
                format!(
                    "Enrolled trusted device for {} ({}). Click Save / Create to store encrypted credentials.",
                    pi.hostname, pi.platform
                )
            };
            ActionResponse::completed(msg, Some(set_params))
        }
        Some(login_response::Union::Error(err)) => ActionResponse::failed(err),
        None => ActionResponse::failed("Empty LoginResponse after 2FA."),
    }
}

enum LoginOutcome {
    Accepted(crate::proto::message::PeerInfo),
    Requires2fa,
    ClickWaiting,
    Error(String),
}

async fn wait_for_login_outcome(peer: &mut PeerStream) -> anyhow::Result<LoginOutcome> {
    loop {
        let Some(msg) = peer.recv_proto::<Message>().await? else {
            bail!("RustDesk host closed connection");
        };
        match msg.union {
            Some(message::Union::LoginResponse(lr)) => match lr.union {
                Some(login_response::Union::PeerInfo(pi)) => return Ok(LoginOutcome::Accepted(pi)),
                Some(login_response::Union::Error(err)) if err == "2FA Required" => {
                    return Ok(LoginOutcome::Requires2fa);
                }
                Some(login_response::Union::Error(err)) if err == "No Password Access" => {
                    return Ok(LoginOutcome::ClickWaiting);
                }
                Some(login_response::Union::Error(err)) => return Ok(LoginOutcome::Error(err)),
                None => bail!("empty LoginResponse"),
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
                            "Remote peer closed connection"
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

async fn wait_for_login_response(
    peer: &mut PeerStream,
    timeout: Duration,
) -> anyhow::Result<LoginResponse> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            bail!("timed out waiting for LoginResponse");
        }
        let Some(msg) = peer.recv_proto_timeout::<Message>(remaining).await? else {
            bail!("RustDesk host closed connection during login");
        };
        match msg.union {
            Some(message::Union::LoginResponse(lr)) => return Ok(lr),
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
                            "Remote peer closed connection"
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

async fn wait_for_click_approval(
    mut peer: PeerStream,
) -> anyhow::Result<crate::proto::message::PeerInfo> {
    let mut keepalive = tokio::time::interval(Duration::from_secs(10));
    keepalive.tick().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    let started = Instant::now();

    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                let _ = close_peer_gracefully(&mut peer).await;
                bail!("Timed out after 180s waiting for remote click approval");
            }
            _ = keepalive.tick() => {
                let ping = Message {
                    union: Some(message::Union::TestDelay(TestDelay {
                        time: started.elapsed().as_millis() as i64,
                        from_client: true,
                        last_delay: 0,
                        target_bitrate: 0,
                    })),
                };
                peer.send_proto(&ping).await?;
            }
            res = peer.recv_proto::<Message>() => {
                let Some(msg) = res? else {
                    bail!("Remote user rejected or closed the connection");
                };
                match msg.union {
                    Some(message::Union::LoginResponse(lr)) => match lr.union {
                        Some(login_response::Union::PeerInfo(pi)) => {
                            let _ = close_peer_gracefully(&mut peer).await;
                            return Ok(pi);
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
                            let msg = if reason.is_empty() {
                                "Remote user declined the connection".to_string()
                            } else {
                                reason
                            };
                            bail!("{msg}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

pub async fn close_peer_gracefully(peer: &mut PeerStream) -> anyhow::Result<()> {
    let msg = Message {
        union: Some(message::Union::Misc(crate::proto::message::Misc {
            union: Some(misc::Union::CloseReason(String::new())),
        })),
    };
    if let Err(err) = peer.send_proto(&msg).await {
        warn!(error = %err, "failed to send CloseReason to RustDesk peer");
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn target_auto_detects_peer_id_vs_direct_ip() {
        let mut p = HashMap::new();
        p.insert("target".into(), "123 456 789".into());
        p.insert("rendezvous-server".into(), "hbbs.example.com".into());
        let cfg = UpstreamConfig::from_parameters(&p, &ServerDefaults::default(), "c1").unwrap();
        assert_eq!(
            cfg.endpoint,
            TargetEndpoint::PeerId {
                peer_id: "123456789".into()
            }
        );
        assert_eq!(
            cfg.rendezvous_server.as_deref(),
            Some("hbbs.example.com:21116")
        );

        let mut p2 = HashMap::new();
        p2.insert("target".into(), "192.168.1.50".into());
        let cfg2 = UpstreamConfig::from_parameters(&p2, &ServerDefaults::default(), "c2").unwrap();
        assert_eq!(
            cfg2.endpoint,
            TargetEndpoint::Direct {
                connect_addr: "192.168.1.50:21118".into(),
                login_username: "192.168.1.50:21118".into(),
            }
        );
    }

    #[test]
    fn ensures_ports_for_ipv4_ipv6_and_hostnames() {
        assert_eq!(ensure_port("10.0.0.1", 21116), "10.0.0.1:21116");
        assert_eq!(ensure_port("10.0.0.1:21120", 21116), "10.0.0.1:21120");
        assert_eq!(ensure_port("::1", 21118), "[::1]:21118");
        assert_eq!(ensure_port("[::1]:21199", 21118), "[::1]:21199");
        assert_eq!(ensure_port("hbbs.local", 21116), "hbbs.local:21116");
    }
}
