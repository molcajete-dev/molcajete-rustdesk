use std::sync::atomic::{AtomicBool, Ordering};

use crate::session::SessionRestrictions;
use crate::upstream::{FileTransferMode, PresentMode, UpstreamConfig};

const READ_ONLY_COMMANDS: &[&str] = &["auth", "tfa", "po", "kf", "au", "ds", "kr"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientCommandAction {
    Forward,
    Drop,
}

/// Enforces `molcajete` gateway restrictions and connection-level capabilities
/// in both directions on the RustDesk WebSocket and `/files/*` HTTP endpoints.
#[derive(Debug)]
pub struct SessionPolicy {
    pub restriction_read_only: bool,
    pub disable_copy: bool,
    pub disable_paste: bool,
    pub cfg_audio: bool,
    pub cfg_file_transfer: FileTransferMode,
    pub present_mode: PresentMode,

    upstream_keyboard: AtomicBool,
    upstream_clipboard: AtomicBool,
    upstream_audio: AtomicBool,
    upstream_file: AtomicBool,
}

impl SessionPolicy {
    pub fn new(cfg: &UpstreamConfig, restrictions: &SessionRestrictions) -> Self {
        Self {
            restriction_read_only: restrictions.read_only,
            disable_copy: restrictions.disable_copy,
            disable_paste: restrictions.disable_paste,
            cfg_audio: cfg.audio,
            cfg_file_transfer: cfg.file_transfer,
            present_mode: cfg.present_mode,

            upstream_keyboard: AtomicBool::new(true),
            upstream_clipboard: AtomicBool::new(true),
            upstream_audio: AtomicBool::new(true),
            upstream_file: AtomicBool::new(true),
        }
    }

    pub fn set_upstream_keyboard(&self, enabled: bool) {
        self.upstream_keyboard.store(enabled, Ordering::Release);
    }

    pub fn set_upstream_clipboard(&self, enabled: bool) {
        self.upstream_clipboard.store(enabled, Ordering::Release);
    }

    pub fn set_upstream_audio(&self, enabled: bool) {
        self.upstream_audio.store(enabled, Ordering::Release);
    }

    pub fn set_upstream_file(&self, enabled: bool) {
        self.upstream_file.store(enabled, Ordering::Release);
    }

    pub fn effective_read_only(&self) -> bool {
        self.restriction_read_only || !self.upstream_keyboard.load(Ordering::Acquire)
    }

    pub fn effective_audio(&self) -> bool {
        self.cfg_audio && self.upstream_audio.load(Ordering::Acquire)
    }

    pub fn allow_copy(&self) -> bool {
        !self.disable_copy && self.upstream_clipboard.load(Ordering::Acquire)
    }

    pub fn allow_paste(&self) -> bool {
        !self.effective_read_only()
            && !self.disable_paste
            && self.upstream_clipboard.load(Ordering::Acquire)
    }

    pub fn allow_download(&self) -> bool {
        matches!(
            self.cfg_file_transfer,
            FileTransferMode::Both | FileTransferMode::Download
        ) && self.upstream_file.load(Ordering::Acquire)
    }

    pub fn allow_upload(&self) -> bool {
        !self.effective_read_only()
            && matches!(
                self.cfg_file_transfer,
                FileTransferMode::Both | FileTransferMode::Upload
            )
            && self.upstream_file.load(Ordering::Acquire)
    }

    pub fn can_list_files(&self) -> bool {
        self.allow_download() || self.allow_upload()
    }

    pub fn filter_client_text(&self, text: &str) -> ClientCommandAction {
        let (cmd, rest) = text.split_once(',').unwrap_or((text, ""));
        let cmd = cmd.trim();

        if self.effective_read_only() && !READ_ONLY_COMMANDS.contains(&cmd) {
            return ClientCommandAction::Drop;
        }

        match cmd {
            "au" if !self.effective_audio() && rest.trim() == "1" => ClientCommandAction::Drop,
            "c" if !self.allow_paste() => ClientCommandAction::Drop,
            _ => ClientCommandAction::Forward,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::config::ServerDefaults;

    fn sample_cfg() -> UpstreamConfig {
        let mut p = HashMap::new();
        p.insert("target".into(), "127.0.0.1".into());
        p.insert("audio".into(), "true".into());
        p.insert("file-transfer".into(), "both".into());
        UpstreamConfig::from_parameters(&p, &ServerDefaults::default(), "conn-1").unwrap()
    }

    #[test]
    fn read_only_blocks_input_paste_and_upload_while_keeping_download() {
        let cfg = sample_cfg();
        let policy = SessionPolicy::new(
            &cfg,
            &SessionRestrictions {
                read_only: true,
                disable_copy: false,
                disable_paste: false,
            },
        );
        assert!(policy.effective_read_only());
        assert!(!policy.allow_upload());
        assert!(policy.allow_download());
        assert_eq!(
            policy.filter_client_text("m,10,20"),
            ClientCommandAction::Drop
        );
        assert_eq!(
            policy.filter_client_text("kc,27,1"),
            ClientCommandAction::Drop
        );
        assert_eq!(
            policy.filter_client_text("c,secret"),
            ClientCommandAction::Drop
        );
        assert_eq!(policy.filter_client_text("cad"), ClientCommandAction::Drop);
        assert_eq!(
            policy.filter_client_text("auth,pw"),
            ClientCommandAction::Forward
        );
        assert_eq!(
            policy.filter_client_text("tfa,123456"),
            ClientCommandAction::Forward
        );
        assert_eq!(
            policy.filter_client_text("kf"),
            ClientCommandAction::Forward
        );
        assert_eq!(
            policy.filter_client_text("po,1"),
            ClientCommandAction::Forward
        );
    }

    #[test]
    fn disable_copy_paste_and_audio_are_enforced() {
        let mut p = HashMap::new();
        p.insert("target".into(), "127.0.0.1".into());
        p.insert("audio".into(), "false".into());
        p.insert("file-transfer".into(), "none".into());
        let cfg =
            UpstreamConfig::from_parameters(&p, &ServerDefaults::default(), "conn-1").unwrap();
        let policy = SessionPolicy::new(
            &cfg,
            &SessionRestrictions {
                read_only: false,
                disable_copy: true,
                disable_paste: true,
            },
        );
        assert!(!policy.allow_copy());
        assert!(!policy.allow_paste());
        assert!(!policy.effective_audio());
        assert!(!policy.can_list_files());
        assert_eq!(
            policy.filter_client_text("c,paste"),
            ClientCommandAction::Drop
        );
        assert_eq!(policy.filter_client_text("au,1"), ClientCommandAction::Drop);
        assert_eq!(
            policy.filter_client_text("au,0"),
            ClientCommandAction::Forward
        );
        assert_eq!(
            policy.filter_client_text("m,5,5"),
            ClientCommandAction::Forward
        );
    }
}
