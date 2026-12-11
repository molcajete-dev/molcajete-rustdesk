use std::collections::BTreeMap;

use serde::Serialize;

/// Gateway external protocol plugin manifest (`apiVersion: 1`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub protocols: Vec<ProtocolManifest>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolManifest {
    pub id: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    pub fields: Vec<FieldManifest>,
    pub secret_parameters: Vec<&'static str>,
    pub capabilities: CapabilitiesManifest,
    pub setup_actions: Vec<SetupActionManifest>,
    pub client: ClientManifest,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldManifest {
    pub name: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'static str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub descriptions: BTreeMap<&'static str, &'static str>,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_value: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_required: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_secret: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SelectOption>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesManifest {
    pub recording: bool,
    pub sharing: bool,
    pub tickets: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupActionManifest {
    pub id: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    pub description: &'static str,
    pub descriptions: BTreeMap<&'static str, &'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientManifest {
    pub entry_path: &'static str,
    pub iframe_allow: Vec<&'static str>,
}

fn i18n(en: &'static str, ko: &'static str) -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([("en", en), ("ko", ko)])
}

fn opt(value: &str, en: &str, ko: &str) -> SelectOption {
    SelectOption {
        value: value.to_string(),
        label: en.to_string(),
        labels: BTreeMap::from([
            ("en".to_string(), en.to_string()),
            ("ko".to_string(), ko.to_string()),
        ]),
    }
}

/// Build the static `apiVersion: 1` plugin manifest exposed at `GET /manifest.json`.
pub fn build_manifest() -> PluginManifest {
    PluginManifest {
        api_version: 1,
        id: "rustdesk",
        name: "RustDesk",
        version: env!("CARGO_PKG_VERSION"),
        protocols: vec![ProtocolManifest {
            id: "rustdesk",
            label: "RustDesk",
            labels: i18n("RustDesk", "RustDesk"),
            fields: vec![
                FieldManifest {
                    name: "target",
                    label: "Peer ID or host",
                    labels: i18n("Peer ID or host", "Peer ID 또는 호스트 주소"),
                    description: Some(
                        "RustDesk 9-digit Peer ID (via hbbs/hbbr) or IP/hostname for direct TCP.",
                    ),
                    descriptions: i18n(
                        "RustDesk 9-digit Peer ID (via hbbs/hbbr) or IP/hostname for direct TCP.",
                        "RustDesk 9자리 Peer ID (hbbs/hbbr 경유) 또는 직접 접속용 IP/호스트 이름입니다.",
                    ),
                    kind: "text",
                    section: None,
                    placeholder: Some("123 456 789 or 192.168.1.50:21118"),
                    default_value: None,
                    is_required: true,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "connection-mode",
                    label: "Connection mode",
                    labels: i18n("Connection mode", "연결 방식"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: None,
                    placeholder: None,
                    default_value: Some("auto"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt(
                            "auto",
                            "Auto-detect Peer ID vs Direct IP",
                            "자동 감지 (Peer ID / 직접 IP)",
                        ),
                        opt("id", "Peer ID via hbbs/hbbr", "Peer ID (hbbs/hbbr 경유)"),
                        opt("direct", "Direct IP TCP", "직접 IP TCP"),
                    ],
                },
                FieldManifest {
                    name: "direct-port",
                    label: "Direct TCP port",
                    labels: i18n("Direct TCP port", "직접 접속 TCP 포트"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "number",
                    section: None,
                    placeholder: Some("21118"),
                    default_value: Some("21118"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "password",
                    label: "Password",
                    labels: i18n("Password", "비밀번호"),
                    description: Some(
                        "Permanent password for unattended access, or leave empty for click approval / interactive prompt.",
                    ),
                    descriptions: i18n(
                        "Permanent password for unattended access, or leave empty for click approval / interactive prompt.",
                        "무인 접속용 고정 비밀번호를 입력하거나, 클릭 승인·실시간 입력을 사용하려면 비워 두세요.",
                    ),
                    kind: "password",
                    section: None,
                    placeholder: None,
                    default_value: Some(""),
                    is_required: false,
                    is_secret: true,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "rendezvous-server",
                    label: "ID / Rendezvous server (hbbs)",
                    labels: i18n("ID / Rendezvous server (hbbs)", "ID / 랑데부 서버 (hbbs)"),
                    description: Some(
                        "Host[:port] (default port 21116). Optional if configured on the plugin server.",
                    ),
                    descriptions: i18n(
                        "Host[:port] (default port 21116). Optional if configured on the plugin server.",
                        "호스트[:포트] (기본 21116). 플러그인 서버 기본값이 있으면 비워 둘 수 있습니다.",
                    ),
                    kind: "text",
                    section: None,
                    placeholder: Some("hbbs.example.com:21116"),
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "relay-server",
                    label: "Relay server (hbbr)",
                    labels: i18n("Relay server (hbbr)", "릴레이 서버 (hbbr)"),
                    description: Some(
                        "Optional override; defaults to the relay reported by hbbs (:21117).",
                    ),
                    descriptions: i18n(
                        "Optional override; defaults to the relay reported by hbbs (:21117).",
                        "선택 사항입니다. 비워 두면 hbbs가 안내하는 릴레이(:21117)를 사용합니다.",
                    ),
                    kind: "text",
                    section: None,
                    placeholder: Some("hbbr.example.com:21117"),
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "server-public-key",
                    label: "Server public key",
                    labels: i18n("Server public key", "서버 공개 키"),
                    description: Some(
                        "Base64 Ed25519 key (id_ed25519.pub) for peer E2EE verification.",
                    ),
                    descriptions: i18n(
                        "Base64 Ed25519 key (id_ed25519.pub) for peer E2EE verification.",
                        "피어 종단간 암호화 검증에 사용하는 Base64 Ed25519 공개 키(id_ed25519.pub)입니다.",
                    ),
                    kind: "text",
                    section: Some("security"),
                    placeholder: Some("Base64 id_ed25519.pub"),
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "access-token",
                    label: "Relay access key",
                    labels: i18n("Relay access key", "릴레이 액세스 키"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "password",
                    section: Some("security"),
                    placeholder: None,
                    default_value: Some(""),
                    is_required: false,
                    is_secret: true,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "approval-mode",
                    label: "Approval mode",
                    labels: i18n("Approval mode", "접속 승인 방식"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("security"),
                    placeholder: None,
                    default_value: Some("auto"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt(
                            "auto",
                            "Use saved password, else request approval",
                            "저장된 비밀번호 우선 (없으면 승인 요청)",
                        ),
                        opt(
                            "click",
                            "Always request remote click approval",
                            "항상 원격 사용자 클릭 승인 요청",
                        ),
                    ],
                },
                FieldManifest {
                    name: "force-relay",
                    label: "Force relay",
                    labels: i18n("Force relay", "릴레이 강제 사용"),
                    description: Some(
                        "Skip direct hole-punch attempts and connect directly via hbbr.",
                    ),
                    descriptions: i18n(
                        "Skip direct hole-punch attempts and connect directly via hbbr.",
                        "직접 홀펀칭을 건너뛰고 항상 hbbr 릴레이 서버를 통해 연결합니다.",
                    ),
                    kind: "switch",
                    section: Some("security"),
                    placeholder: None,
                    default_value: Some("false"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "totp-code",
                    label: "2FA code (one-time enrollment)",
                    labels: i18n(
                        "2FA code (one-time enrollment)",
                        "2FA 코드 (신뢰 기기 등록용)",
                    ),
                    description: Some(
                        "One-time 6-digit 2FA code used only when clicking 'Enroll trusted device'. Cleared automatically after enrollment.",
                    ),
                    descriptions: i18n(
                        "One-time 6-digit 2FA code used only when clicking 'Enroll trusted device'. Cleared automatically after enrollment.",
                        "'신뢰 기기 등록 (2FA)' 실행 시에만 사용하는 일회성 6자리 TOTP 코드입니다. 등록 후 자동으로 비워집니다.",
                    ),
                    kind: "text",
                    section: Some("security"),
                    placeholder: Some("123456"),
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "codec",
                    label: "Preferred video codec",
                    labels: i18n("Preferred video codec", "선호 비디오 코덱"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("auto"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt("auto", "Auto", "자동"),
                        opt("h264", "H.264", "H.264"),
                        opt("hevc", "H.265 / HEVC", "H.265 / HEVC"),
                        opt("vp9", "VP9", "VP9"),
                        opt("av1", "AV1", "AV1"),
                        opt("vp8", "VP8", "VP8"),
                    ],
                },
                FieldManifest {
                    name: "quality",
                    label: "Image quality",
                    labels: i18n("Image quality", "화질"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("balanced"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt("balanced", "Balanced", "균형"),
                        opt("best", "Best", "최고 화질"),
                        opt("low", "Low bandwidth", "저대역폭"),
                    ],
                },
                FieldManifest {
                    name: "fps",
                    label: "Target frame rate",
                    labels: i18n("Target frame rate", "목표 프레임 레이트"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("30"),
                    is_required: false,
                    is_secret: false,
                    options: vec![opt("30", "30 fps", "30 fps"), opt("60", "60 fps", "60 fps")],
                },
                FieldManifest {
                    name: "present-mode",
                    label: "Video presenter",
                    labels: i18n("Video presenter", "비디오 렌더링 방식"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("auto"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt(
                            "auto",
                            "Auto (MediaStreamTrackGenerator -> Canvas)",
                            "자동 (MediaStreamTrackGenerator -> Canvas)",
                        ),
                        opt("canvas", "OffscreenCanvas 2D", "OffscreenCanvas 2D"),
                    ],
                },
                FieldManifest {
                    name: "audio",
                    label: "Enable audio",
                    labels: i18n("Enable audio", "오디오 사용"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "switch",
                    section: Some("input"),
                    placeholder: None,
                    default_value: Some("true"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "file-transfer",
                    label: "File transfer",
                    labels: i18n("File transfer", "파일 전송"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("input"),
                    placeholder: None,
                    default_value: Some("both"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt("both", "Upload & download", "업로드 및 다운로드 모두 허용"),
                        opt("download", "Download only", "다운로드만 허용"),
                        opt("upload", "Upload only", "업로드만 허용"),
                        opt("none", "Disabled", "사용 안 함"),
                    ],
                },
            ],
            secret_parameters: vec![
                "password",
                "access-token",
                "trusted-device-token",
                "client-hwid",
                "client-id",
            ],
            capabilities: CapabilitiesManifest {
                recording: false,
                sharing: false,
                tickets: true,
            },
            setup_actions: vec![
                SetupActionManifest {
                    id: "test-connection",
                    label: "Test connection",
                    labels: i18n("Test connection", "연결 테스트"),
                    description: "Verify reachability, relay/encryption settings, and authentication (waits for click approval if no password is set).",
                    descriptions: i18n(
                        "Verify reachability, relay/encryption settings, and authentication (waits for click approval if no password is set).",
                        "연결 가능 여부, 릴레이/암호화 설정 및 인증을 확인합니다 (비밀번호가 없으면 클릭 승인을 대기합니다).",
                    ),
                },
                SetupActionManifest {
                    id: "enroll-trusted-device",
                    label: "Enroll trusted device (2FA)",
                    labels: i18n("Enroll trusted device (2FA)", "신뢰 기기 등록 (2FA)"),
                    description: "Authenticate once with Password + 2FA code to save a trusted-device token in encrypted gateway secrets, then save the connection.",
                    descriptions: i18n(
                        "Authenticate once with Password + 2FA code to save a trusted-device token in encrypted gateway secrets, then save the connection.",
                        "비밀번호와 2FA 코드로 1회 인증해 신뢰 기기 토큰을 발급받고 게이트웨이에 암호화 저장합니다. 완료 후 연결을 저장하세요.",
                    ),
                },
            ],
            client: ClientManifest {
                entry_path: "/client/index.html",
                iframe_allow: vec![
                    "fullscreen",
                    "autoplay",
                    "clipboard-read",
                    "clipboard-write",
                ],
            },
        }],
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn manifest_uses_valid_gateway_fields_and_secrets() {
        let m = build_manifest();
        assert_eq!(m.api_version, 1);
        assert_eq!(m.id, "rustdesk");
        let proto = &m.protocols[0];
        assert_eq!(proto.id, "rustdesk");
        let kinds = HashSet::from([
            "text",
            "password",
            "number",
            "multiline",
            "switch",
            "select",
        ]);
        let sections = HashSet::from(["security", "display", "visual-effects", "input"]);
        for f in &proto.fields {
            assert!(kinds.contains(f.kind), "invalid kind {}", f.kind);
            if let Some(sec) = f.section {
                assert!(sections.contains(sec), "invalid section {sec}");
            }
        }
        assert!(proto.secret_parameters.contains(&"trusted-device-token"));
        assert!(proto.secret_parameters.contains(&"password"));
        assert_eq!(proto.setup_actions.len(), 2);
    }
}
