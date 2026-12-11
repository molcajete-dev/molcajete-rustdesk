#[derive(Clone, PartialEq, ::prost::Message)]
pub struct EncodedVideoFrame {
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
    #[prost(bool, tag = "2")]
    pub key: bool,
    #[prost(int64, tag = "3")]
    pub pts: i64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct EncodedVideoFrames {
    #[prost(message, repeated, tag = "1")]
    pub frames: Vec<EncodedVideoFrame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Chroma {
    I420 = 0,
    I444 = 1,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct VideoFrame {
    #[prost(oneof = "video_frame::Union", tags = "6, 10, 11, 12, 13")]
    pub union: Option<video_frame::Union>,
    #[prost(int32, tag = "14")]
    pub display: i32,
}

pub mod video_frame {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "6")]
        Vp9s(super::EncodedVideoFrames),
        #[prost(message, tag = "10")]
        H264s(super::EncodedVideoFrames),
        #[prost(message, tag = "11")]
        H265s(super::EncodedVideoFrames),
        #[prost(message, tag = "12")]
        Vp8s(super::EncodedVideoFrames),
        #[prost(message, tag = "13")]
        Av1s(super::EncodedVideoFrames),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Resolution {
    #[prost(int32, tag = "1")]
    pub width: i32,
    #[prost(int32, tag = "2")]
    pub height: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SupportedResolutions {
    #[prost(message, repeated, tag = "1")]
    pub resolutions: Vec<Resolution>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DisplayInfo {
    #[prost(sint32, tag = "1")]
    pub x: i32,
    #[prost(sint32, tag = "2")]
    pub y: i32,
    #[prost(int32, tag = "3")]
    pub width: i32,
    #[prost(int32, tag = "4")]
    pub height: i32,
    #[prost(string, tag = "5")]
    pub name: String,
    #[prost(bool, tag = "6")]
    pub online: bool,
    #[prost(bool, tag = "7")]
    pub cursor_embedded: bool,
    #[prost(message, optional, tag = "8")]
    pub original_resolution: Option<Resolution>,
    #[prost(double, tag = "9")]
    pub scale: f64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransfer {
    #[prost(string, tag = "1")]
    pub dir: String,
    #[prost(bool, tag = "2")]
    pub show_hidden: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct OSLogin {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(string, tag = "2")]
    pub password: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct LoginRequest {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(bytes = "vec", tag = "2")]
    pub password: Vec<u8>,
    #[prost(string, tag = "4")]
    pub my_id: String,
    #[prost(string, tag = "5")]
    pub my_name: String,
    #[prost(message, optional, tag = "6")]
    pub option: Option<OptionMessage>,
    #[prost(oneof = "login_request::Union", tags = "7")]
    pub union: Option<login_request::Union>,
    #[prost(bool, tag = "9")]
    pub video_ack_required: bool,
    #[prost(uint64, tag = "10")]
    pub session_id: u64,
    #[prost(string, tag = "11")]
    pub version: String,
    #[prost(message, optional, tag = "12")]
    pub os_login: Option<OSLogin>,
    #[prost(string, tag = "13")]
    pub my_platform: String,
    #[prost(bytes = "vec", tag = "14")]
    pub hwid: Vec<u8>,
    #[prost(string, tag = "17")]
    pub avatar: String,
    #[prost(bytes = "vec", tag = "18")]
    pub trusted_device_v2_token: Vec<u8>,
    #[prost(bool, tag = "19")]
    pub trusted_device_v2_supported: bool,
}

pub mod login_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "7")]
        FileTransfer(super::FileTransfer),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Auth2FA {
    #[prost(string, tag = "1")]
    pub code: String,
    #[prost(bytes = "vec", tag = "2")]
    pub hwid: Vec<u8>,
    #[prost(bool, tag = "3")]
    pub trust_this_device: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Features {
    #[prost(bool, tag = "1")]
    pub privacy_mode: bool,
    #[prost(bool, tag = "2")]
    pub terminal: bool,
    #[prost(bool, tag = "3")]
    pub port_forward_mux: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CodecAbility {
    #[prost(bool, tag = "1")]
    pub vp8: bool,
    #[prost(bool, tag = "2")]
    pub vp9: bool,
    #[prost(bool, tag = "3")]
    pub av1: bool,
    #[prost(bool, tag = "4")]
    pub h264: bool,
    #[prost(bool, tag = "5")]
    pub h265: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SupportedEncoding {
    #[prost(bool, tag = "1")]
    pub h264: bool,
    #[prost(bool, tag = "2")]
    pub h265: bool,
    #[prost(bool, tag = "3")]
    pub vp8: bool,
    #[prost(bool, tag = "4")]
    pub av1: bool,
    #[prost(message, optional, tag = "5")]
    pub i444: Option<CodecAbility>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PeerInfo {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(string, tag = "2")]
    pub hostname: String,
    #[prost(string, tag = "3")]
    pub platform: String,
    #[prost(message, repeated, tag = "4")]
    pub displays: Vec<DisplayInfo>,
    #[prost(int32, tag = "5")]
    pub current_display: i32,
    #[prost(bool, tag = "6")]
    pub sas_enabled: bool,
    #[prost(string, tag = "7")]
    pub version: String,
    #[prost(message, optional, tag = "9")]
    pub features: Option<Features>,
    #[prost(message, optional, tag = "10")]
    pub encoding: Option<SupportedEncoding>,
    #[prost(message, optional, tag = "11")]
    pub resolutions: Option<SupportedResolutions>,
    #[prost(string, tag = "12")]
    pub platform_additions: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct LoginResponse {
    #[prost(oneof = "login_response::Union", tags = "1, 2")]
    pub union: Option<login_response::Union>,
    #[prost(bool, tag = "3")]
    pub enable_trusted_devices: bool,
    #[prost(bool, tag = "4")]
    pub trusted_device_v2_supported: bool,
    #[prost(bytes = "vec", tag = "5")]
    pub trusted_device_v2_token: Vec<u8>,
}

pub mod login_response {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(string, tag = "1")]
        Error(String),
        #[prost(message, tag = "2")]
        PeerInfo(super::PeerInfo),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MouseEvent {
    #[prost(int32, tag = "1")]
    pub mask: i32,
    #[prost(sint32, tag = "2")]
    pub x: i32,
    #[prost(sint32, tag = "3")]
    pub y: i32,
    #[prost(enumeration = "ControlKey", repeated, tag = "4")]
    pub modifiers: Vec<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum KeyboardMode {
    Legacy = 0,
    Map = 1,
    Translate = 2,
    Auto = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ControlKey {
    Unknown = 0,
    Alt = 1,
    Backspace = 2,
    CapsLock = 3,
    Control = 4,
    Delete = 5,
    DownArrow = 6,
    End = 7,
    Escape = 8,
    F1 = 9,
    F10 = 10,
    F11 = 11,
    F12 = 12,
    F2 = 13,
    F3 = 14,
    F4 = 15,
    F5 = 16,
    F6 = 17,
    F7 = 18,
    F8 = 19,
    F9 = 20,
    Home = 21,
    LeftArrow = 22,
    Meta = 23,
    Option = 24,
    PageDown = 25,
    PageUp = 26,
    Return = 27,
    RightArrow = 28,
    Shift = 29,
    Space = 30,
    Tab = 31,
    UpArrow = 32,
    Numpad0 = 33,
    Numpad1 = 34,
    Numpad2 = 35,
    Numpad3 = 36,
    Numpad4 = 37,
    Numpad5 = 38,
    Numpad6 = 39,
    Numpad7 = 40,
    Numpad8 = 41,
    Numpad9 = 42,
    Pause = 46,
    Kana = 47,
    Hangul = 48,
    Hanja = 51,
    Kanji = 52,
    Snapshot = 57,
    Insert = 58,
    Scroll = 62,
    NumLock = 63,
    RWin = 64,
    Apps = 65,
    Multiply = 66,
    Add = 67,
    Subtract = 68,
    Decimal = 69,
    Divide = 70,
    Equals = 71,
    NumpadEnter = 72,
    RShift = 73,
    RControl = 74,
    RAlt = 75,
    CtrlAltDel = 100,
    LockScreen = 101,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct KeyEvent {
    #[prost(bool, tag = "1")]
    pub down: bool,
    #[prost(bool, tag = "2")]
    pub press: bool,
    #[prost(oneof = "key_event::Union", tags = "3, 4, 5, 6")]
    pub union: Option<key_event::Union>,
    #[prost(enumeration = "ControlKey", repeated, tag = "8")]
    pub modifiers: Vec<i32>,
    #[prost(enumeration = "KeyboardMode", tag = "9")]
    pub mode: i32,
}

pub mod key_event {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(enumeration = "super::ControlKey", tag = "3")]
        ControlKey(i32),
        #[prost(uint32, tag = "4")]
        Chr(u32),
        #[prost(uint32, tag = "5")]
        Unicode(u32),
        #[prost(string, tag = "6")]
        Seq(String),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CursorData {
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(sint32, tag = "2")]
    pub hotx: i32,
    #[prost(sint32, tag = "3")]
    pub hoty: i32,
    #[prost(int32, tag = "4")]
    pub width: i32,
    #[prost(int32, tag = "5")]
    pub height: i32,
    #[prost(bytes = "vec", tag = "6")]
    pub colors: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CursorPosition {
    #[prost(sint32, tag = "1")]
    pub x: i32,
    #[prost(sint32, tag = "2")]
    pub y: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Hash {
    #[prost(string, tag = "1")]
    pub salt: String,
    #[prost(string, tag = "2")]
    pub challenge: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ClipboardFormat {
    Text = 0,
    Rtf = 1,
    Html = 2,
    ImageRgba = 21,
    ImagePng = 22,
    ImageSvg = 23,
    Special = 31,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Clipboard {
    #[prost(bool, tag = "1")]
    pub compress: bool,
    #[prost(bytes = "vec", tag = "2")]
    pub content: Vec<u8>,
    #[prost(int32, tag = "3")]
    pub width: i32,
    #[prost(int32, tag = "4")]
    pub height: i32,
    #[prost(enumeration = "ClipboardFormat", tag = "5")]
    pub format: i32,
    #[prost(string, tag = "6")]
    pub special_name: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MultiClipboards {
    #[prost(message, repeated, tag = "1")]
    pub clipboards: Vec<Clipboard>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum FileType {
    Dir = 0,
    DirLink = 2,
    DirDrive = 3,
    File = 4,
    FileLink = 5,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileEntry {
    #[prost(enumeration = "FileType", tag = "1")]
    pub entry_type: i32,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(bool, tag = "3")]
    pub is_hidden: bool,
    #[prost(uint64, tag = "4")]
    pub size: u64,
    #[prost(uint64, tag = "5")]
    pub modified_time: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileDirectory {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, repeated, tag = "3")]
    pub entries: Vec<FileEntry>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ReadDir {
    #[prost(string, tag = "1")]
    pub path: String,
    #[prost(bool, tag = "2")]
    pub include_hidden: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferSendRequest {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(bool, tag = "3")]
    pub include_hidden: bool,
    #[prost(int32, tag = "4")]
    pub file_num: i32,
    #[prost(int32, tag = "5")]
    pub file_type: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferSendConfirmRequest {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(sint32, tag = "2")]
    pub file_num: i32,
    #[prost(oneof = "file_transfer_send_confirm_request::Union", tags = "3, 4")]
    pub union: Option<file_transfer_send_confirm_request::Union>,
}

pub mod file_transfer_send_confirm_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(bool, tag = "3")]
        Skip(bool),
        #[prost(uint32, tag = "4")]
        OffsetBlk(u32),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferReceiveRequest {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(string, tag = "2")]
    pub path: String,
    #[prost(message, repeated, tag = "3")]
    pub files: Vec<FileEntry>,
    #[prost(int32, tag = "4")]
    pub file_num: i32,
    #[prost(uint64, tag = "5")]
    pub total_size: u64,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferCancel {
    #[prost(int32, tag = "1")]
    pub id: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileAction {
    #[prost(oneof = "file_action::Union", tags = "1, 2, 3, 8, 9")]
    pub union: Option<file_action::Union>,
}

pub mod file_action {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "1")]
        ReadDir(super::ReadDir),
        #[prost(message, tag = "2")]
        Send(super::FileTransferSendRequest),
        #[prost(message, tag = "3")]
        Receive(super::FileTransferReceiveRequest),
        #[prost(message, tag = "8")]
        Cancel(super::FileTransferCancel),
        #[prost(message, tag = "9")]
        SendConfirm(super::FileTransferSendConfirmRequest),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferDigest {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(sint32, tag = "2")]
    pub file_num: i32,
    #[prost(uint64, tag = "3")]
    pub last_modified: u64,
    #[prost(uint64, tag = "4")]
    pub file_size: u64,
    #[prost(bool, tag = "5")]
    pub is_upload: bool,
    #[prost(bool, tag = "6")]
    pub is_identical: bool,
    #[prost(uint64, tag = "7")]
    pub transferred_size: u64,
    #[prost(bool, tag = "8")]
    pub is_resume: bool,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferBlock {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(sint32, tag = "2")]
    pub file_num: i32,
    #[prost(bytes = "vec", tag = "3")]
    pub data: Vec<u8>,
    #[prost(bool, tag = "4")]
    pub compressed: bool,
    #[prost(uint32, tag = "5")]
    pub blk_id: u32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferError {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(string, tag = "2")]
    pub error: String,
    #[prost(sint32, tag = "3")]
    pub file_num: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileTransferDone {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(sint32, tag = "2")]
    pub file_num: i32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileResponse {
    #[prost(oneof = "file_response::Union", tags = "1, 2, 3, 4, 5")]
    pub union: Option<file_response::Union>,
}

pub mod file_response {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "1")]
        Dir(super::FileDirectory),
        #[prost(message, tag = "2")]
        Block(super::FileTransferBlock),
        #[prost(message, tag = "3")]
        Error(super::FileTransferError),
        #[prost(message, tag = "4")]
        Done(super::FileTransferDone),
        #[prost(message, tag = "5")]
        Digest(super::FileTransferDigest),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SwitchDisplay {
    #[prost(int32, tag = "1")]
    pub display: i32,
    #[prost(sint32, tag = "2")]
    pub x: i32,
    #[prost(sint32, tag = "3")]
    pub y: i32,
    #[prost(int32, tag = "4")]
    pub width: i32,
    #[prost(int32, tag = "5")]
    pub height: i32,
    #[prost(bool, tag = "6")]
    pub cursor_embedded: bool,
    #[prost(message, optional, tag = "7")]
    pub resolutions: Option<SupportedResolutions>,
    #[prost(message, optional, tag = "8")]
    pub original_resolution: Option<Resolution>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PermissionInfo {
    #[prost(enumeration = "permission_info::Permission", tag = "1")]
    pub permission: i32,
    #[prost(bool, tag = "2")]
    pub enabled: bool,
}

pub mod permission_info {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
    #[repr(i32)]
    pub enum Permission {
        Keyboard = 0,
        Clipboard = 2,
        Audio = 3,
        File = 4,
        Restart = 5,
        Recording = 6,
        BlockInput = 7,
        PrivacyMode = 8,
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SupportedDecoding {
    #[prost(int32, tag = "1")]
    pub ability_vp9: i32,
    #[prost(int32, tag = "2")]
    pub ability_h264: i32,
    #[prost(int32, tag = "3")]
    pub ability_h265: i32,
    #[prost(enumeration = "supported_decoding::PreferCodec", tag = "4")]
    pub prefer: i32,
    #[prost(int32, tag = "5")]
    pub ability_vp8: i32,
    #[prost(int32, tag = "6")]
    pub ability_av1: i32,
    #[prost(message, optional, tag = "7")]
    pub i444: Option<CodecAbility>,
    #[prost(enumeration = "Chroma", tag = "8")]
    pub prefer_chroma: i32,
}

pub mod supported_decoding {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
    #[repr(i32)]
    pub enum PreferCodec {
        Auto = 0,
        Vp9 = 1,
        H264 = 2,
        H265 = 3,
        Vp8 = 4,
        Av1 = 5,
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct OptionMessage {
    #[prost(enumeration = "option_message::ImageQuality", tag = "1")]
    pub image_quality: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "2")]
    pub lock_after_session_end: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "3")]
    pub show_remote_cursor: i32,
    #[prost(int32, tag = "6")]
    pub custom_image_quality: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "7")]
    pub disable_audio: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "8")]
    pub disable_clipboard: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "9")]
    pub enable_file_transfer: i32,
    #[prost(message, optional, tag = "10")]
    pub supported_decoding: Option<SupportedDecoding>,
    #[prost(int32, tag = "11")]
    pub custom_fps: i32,
    #[prost(enumeration = "option_message::BoolOption", tag = "12")]
    pub disable_keyboard: i32,
}

pub mod option_message {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
    #[repr(i32)]
    pub enum BoolOption {
        NotSet = 0,
        No = 1,
        Yes = 2,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
    #[repr(i32)]
    pub enum ImageQuality {
        NotSet = 0,
        Low = 2,
        Balanced = 3,
        Best = 4,
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TestDelay {
    #[prost(int64, tag = "1")]
    pub time: i64,
    #[prost(bool, tag = "2")]
    pub from_client: bool,
    #[prost(uint32, tag = "3")]
    pub last_delay: u32,
    #[prost(uint32, tag = "4")]
    pub target_bitrate: u32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PublicKey {
    #[prost(bytes = "vec", tag = "1")]
    pub asymmetric_value: Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub symmetric_value: Vec<u8>,
    #[prost(uint32, tag = "3")]
    pub kx_version: u32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SignedId {
    #[prost(bytes = "vec", tag = "1")]
    pub id: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct AudioFormat {
    #[prost(uint32, tag = "1")]
    pub sample_rate: u32,
    #[prost(uint32, tag = "2")]
    pub channels: u32,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct AudioFrame {
    #[prost(bytes = "vec", tag = "1")]
    pub data: Vec<u8>,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MessageBox {
    #[prost(string, tag = "1")]
    pub msgtype: String,
    #[prost(string, tag = "2")]
    pub title: String,
    #[prost(string, tag = "3")]
    pub text: String,
    #[prost(string, tag = "4")]
    pub link: String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Misc {
    #[prost(oneof = "misc::Union", tags = "5, 6, 7, 8, 9, 10, 12, 31, 34")]
    pub union: Option<misc::Union>,
}

pub mod misc {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "5")]
        SwitchDisplay(super::SwitchDisplay),
        #[prost(message, tag = "6")]
        PermissionInfo(super::PermissionInfo),
        #[prost(message, tag = "7")]
        Option(super::OptionMessage),
        #[prost(message, tag = "8")]
        AudioFormat(super::AudioFormat),
        #[prost(string, tag = "9")]
        CloseReason(String),
        #[prost(bool, tag = "10")]
        RefreshVideo(bool),
        #[prost(bool, tag = "12")]
        VideoReceived(bool),
        #[prost(int32, tag = "31")]
        RefreshVideoDisplay(i32),
        #[prost(message, tag = "34")]
        SupportedEncoding(super::SupportedEncoding),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Message {
    #[prost(
        oneof = "message::Union",
        tags = "3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 25, 27, 28"
    )]
    pub union: Option<message::Union>,
}

#[allow(clippy::module_inception)]
pub mod message {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Union {
        #[prost(message, tag = "3")]
        SignedId(super::SignedId),
        #[prost(message, tag = "4")]
        PublicKey(super::PublicKey),
        #[prost(message, tag = "5")]
        TestDelay(super::TestDelay),
        #[prost(message, tag = "6")]
        VideoFrame(super::VideoFrame),
        #[prost(message, tag = "7")]
        LoginRequest(super::LoginRequest),
        #[prost(message, tag = "8")]
        LoginResponse(super::LoginResponse),
        #[prost(message, tag = "9")]
        Hash(super::Hash),
        #[prost(message, tag = "10")]
        MouseEvent(super::MouseEvent),
        #[prost(message, tag = "11")]
        AudioFrame(super::AudioFrame),
        #[prost(message, tag = "12")]
        CursorData(super::CursorData),
        #[prost(message, tag = "13")]
        CursorPosition(super::CursorPosition),
        #[prost(uint64, tag = "14")]
        CursorId(u64),
        #[prost(message, tag = "15")]
        KeyEvent(super::KeyEvent),
        #[prost(message, tag = "16")]
        Clipboard(super::Clipboard),
        #[prost(message, tag = "17")]
        FileAction(super::FileAction),
        #[prost(message, tag = "18")]
        FileResponse(super::FileResponse),
        #[prost(message, tag = "19")]
        Misc(super::Misc),
        #[prost(message, tag = "21")]
        MessageBox(super::MessageBox),
        #[prost(message, tag = "25")]
        PeerInfo(super::PeerInfo),
        #[prost(message, tag = "27")]
        Auth2fa(super::Auth2FA),
        #[prost(message, tag = "28")]
        MultiClipboards(super::MultiClipboards),
    }
}
