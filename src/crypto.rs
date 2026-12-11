use std::io::Read;

use anyhow::{Context, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use blake2::Blake2bMac;
use blake2::digest::Mac;
use blake2::digest::consts::U32;
use crypto_box::aead::{AeadInPlace, KeyInit};
use crypto_box::{PublicKey as BoxPublicKey, SalsaBox, SecretKey as BoxSecretKey};
use crypto_secretbox::{Nonce, Tag as SecretBoxTag, XSalsa20Poly1305};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::RngCore;
use ruzstd::decoding::StreamingDecoder;
use sha2::{Digest, Sha256};

pub const KX_VERSION_LATEST: u32 = 1;
pub const KX_PARAMS_DOMAIN: &[u8] = b"rdkx-params";
const KX_SPLIT_CONTEXT: &[u8] = b"rdkx-spl";
const KX_SPLIT_INITIATOR: u8 = 1;
const KX_SPLIT_RESPONDER: u8 = 2;

const MAC_BYTES: usize = 16;
const NONCE_BYTES: usize = 24;
const KEY_BYTES: usize = 32;

/// Key-exchange transcript mixed into v1 directional subkeys.
pub struct KxTranscript<'a> {
    pub initiator_pk: &'a [u8],
    pub responder_pk: &'a [u8],
    pub advertised: u32,
    pub picked: u32,
}

/// Parses an Ed25519 public key encoded in Base64 (`id_ed25519.pub`).
pub fn parse_public_key_base64(raw: &str) -> anyhow::Result<VerifyingKey> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("empty server public key");
    }
    let decoded = STANDARD
        .decode(trimmed)
        .or_else(|_| URL_SAFE.decode(trimmed))
        .or_else(|_| URL_SAFE_NO_PAD.decode(trimmed))
        .context("invalid base64 in server public key")?;
    let bytes: [u8; 32] = decoded
        .try_into()
        .map_err(|_| anyhow!("server public key must decode to 32 bytes"))?;
    VerifyingKey::from_bytes(&bytes).context("invalid Ed25519 public key")
}

/// Verifies a libsodium-style attached Ed25519 signature (`[64-byte sig || payload]`).
pub fn verify_attached<'a>(signed: &'a [u8], pk: &VerifyingKey) -> anyhow::Result<&'a [u8]> {
    if signed.len() < 64 {
        bail!("signed payload shorter than 64-byte Ed25519 signature");
    }
    let sig = Signature::from_slice(&signed[..64]).context("invalid Ed25519 signature bytes")?;
    let msg = &signed[64..];
    pk.verify(msg, &sig)
        .map_err(|_| anyhow!("Ed25519 signature mismatch"))?;
    Ok(msg)
}

/// Signs a payload in libsodium's attached signature format (`[64-byte sig || payload]`).
pub fn sign_attached(msg: &[u8], sk: &SigningKey) -> Vec<u8> {
    let sig = sk.sign(msg);
    let mut out = Vec::with_capacity(64 + msg.len());
    out.extend_from_slice(&sig.to_bytes());
    out.extend_from_slice(msg);
    out
}

/// Generates an ephemeral X25519 keypair + random 32-byte symmetric key and seals it
/// with `crypto_box_easy` (`[16-byte Poly1305 tag || 32-byte ciphertext]`).
pub fn create_symmetric_key_msg(their_pk_bytes: [u8; 32]) -> (Vec<u8>, Vec<u8>, [u8; KEY_BYTES]) {
    let mut sk_bytes = [0u8; 32];
    let mut sym_key = [0u8; KEY_BYTES];
    let mut rng = rand::rng();
    rng.fill_bytes(&mut sk_bytes);
    rng.fill_bytes(&mut sym_key);

    let our_sk = BoxSecretKey::from(sk_bytes);
    let our_pk = our_sk.public_key();
    let their_pk = BoxPublicKey::from(their_pk_bytes);
    let salsa_box = SalsaBox::new(&their_pk, &our_sk);

    let mut body = sym_key;
    let nonce = Nonce::from([0u8; NONCE_BYTES]);
    #[allow(clippy::expect_used)]
    let tag = salsa_box
        .encrypt_in_place_detached(&nonce, b"", &mut body)
        .expect("SalsaBox encryption with empty AAD cannot fail");

    let mut sealed = Vec::with_capacity(MAC_BYTES + KEY_BYTES);
    sealed.extend_from_slice(tag.as_slice());
    sealed.extend_from_slice(&body);

    (our_pk.as_bytes().to_vec(), sealed, sym_key)
}

/// Opens a `crypto_box_easy` sealed symmetric key (`[16-byte tag || 32-byte ciphertext]`).
pub fn open_symmetric_key(
    sealed: &[u8],
    their_pk_bytes: &[u8],
    our_sk: &BoxSecretKey,
) -> anyhow::Result<[u8; KEY_BYTES]> {
    let their_pk_arr: [u8; 32] = their_pk_bytes.try_into().map_err(|_| {
        anyhow!(
            "invalid ephemeral public key length {}",
            their_pk_bytes.len()
        )
    })?;
    if sealed.len() != MAC_BYTES + KEY_BYTES {
        bail!("invalid sealed symmetric key length {}", sealed.len());
    }
    let their_pk = BoxPublicKey::from(their_pk_arr);
    let salsa_box = SalsaBox::new(&their_pk, our_sk);
    let nonce = Nonce::from([0u8; NONCE_BYTES]);
    let tag = SecretBoxTag::from_slice(&sealed[..MAC_BYTES]);
    let mut key = [0u8; KEY_BYTES];
    key.copy_from_slice(&sealed[MAC_BYTES..]);
    salsa_box
        .decrypt_in_place_detached(&nonce, b"", &mut key, tag)
        .map_err(|_| anyhow!("failed to decrypt symmetric key from peer"))?;
    Ok(key)
}

/// Symmetric XSalsa20-Poly1305 sending half.
#[derive(Clone)]
pub struct TxCipher {
    cipher: XSalsa20Poly1305,
    seq: u64,
}

impl TxCipher {
    pub fn encrypt(&mut self, plaintext: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| anyhow!("tx nonce sequence overflow"))?;
        let nonce = seq_nonce(self.seq);
        let mut buf = Vec::with_capacity(MAC_BYTES + plaintext.len());
        buf.resize(MAC_BYTES, 0);
        buf.extend_from_slice(plaintext);
        let tag = self
            .cipher
            .encrypt_in_place_detached(&nonce, b"", &mut buf[MAC_BYTES..])
            .map_err(|_| anyhow!("stream encryption failed"))?;
        buf[..MAC_BYTES].copy_from_slice(tag.as_slice());
        Ok(buf)
    }
}

/// Symmetric XSalsa20-Poly1305 receiving half.
#[derive(Clone)]
pub struct RxCipher {
    cipher: XSalsa20Poly1305,
    seq: u64,
}

impl RxCipher {
    /// Decrypts libsodium `crypto_secretbox_easy` wire format (`[16-byte MAC || ciphertext]`).
    /// Matches `hbb_common::tcp::Encrypt::dec` by returning frames of length `<= 1` unchanged.
    pub fn decrypt(&mut self, frame: &[u8]) -> anyhow::Result<Vec<u8>> {
        if frame.len() <= 1 {
            return Ok(frame.to_vec());
        }
        if frame.len() < MAC_BYTES {
            bail!("encrypted frame shorter than 16-byte Poly1305 tag");
        }
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| anyhow!("rx nonce sequence overflow"))?;
        let nonce = seq_nonce(self.seq);
        let tag = SecretBoxTag::from_slice(&frame[..MAC_BYTES]);
        let mut out = frame[MAC_BYTES..].to_vec();
        self.cipher
            .decrypt_in_place_detached(&nonce, b"", &mut out, tag)
            .map_err(|_| anyhow!("stream decryption failed (MAC mismatch)"))?;
        Ok(out)
    }
}

/// Symmetric XSalsa20-Poly1305 stream cipher matching `hbb_common::tcp::Encrypt`.
#[derive(Clone)]
pub struct StreamCipherState {
    tx: TxCipher,
    rx: RxCipher,
}

impl StreamCipherState {
    pub fn new_v0(key: [u8; KEY_BYTES]) -> Self {
        let cipher = XSalsa20Poly1305::new(&key.into());
        Self {
            tx: TxCipher {
                cipher: cipher.clone(),
                seq: 0,
            },
            rx: RxCipher { cipher, seq: 0 },
        }
    }

    pub fn new_v1(
        key: [u8; KEY_BYTES],
        is_initiator: bool,
        transcript: &KxTranscript<'_>,
    ) -> anyhow::Result<Self> {
        let initiator = derive_subkey(&key, KX_SPLIT_INITIATOR, transcript)?;
        let responder = derive_subkey(&key, KX_SPLIT_RESPONDER, transcript)?;
        let (tx_key, rx_key) = if is_initiator {
            (initiator, responder)
        } else {
            (responder, initiator)
        };
        Ok(Self {
            tx: TxCipher {
                cipher: XSalsa20Poly1305::new(&tx_key.into()),
                seq: 0,
            },
            rx: RxCipher {
                cipher: XSalsa20Poly1305::new(&rx_key.into()),
                seq: 0,
            },
        })
    }

    pub fn from_negotiated(
        key: [u8; KEY_BYTES],
        is_initiator: bool,
        transcript: &KxTranscript<'_>,
    ) -> anyhow::Result<Self> {
        if transcript.picked >= 1 {
            Self::new_v1(key, is_initiator, transcript)
        } else {
            Ok(Self::new_v0(key))
        }
    }

    pub fn into_split(self) -> (TxCipher, RxCipher) {
        (self.tx, self.rx)
    }

    pub fn encrypt(&mut self, plaintext: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.tx.encrypt(plaintext)
    }

    pub fn decrypt(&mut self, frame: &[u8]) -> anyhow::Result<Vec<u8>> {
        self.rx.decrypt(frame)
    }
}

fn seq_nonce(seq: u64) -> Nonce {
    let mut nonce = [0u8; NONCE_BYTES];
    nonce[..8].copy_from_slice(&seq.to_le_bytes());
    nonce.into()
}

fn derive_subkey(
    key: &[u8; KEY_BYTES],
    direction: u8,
    t: &KxTranscript<'_>,
) -> anyhow::Result<[u8; KEY_BYTES]> {
    if t.initiator_pk.len() != 32 || t.responder_pk.len() != 32 {
        bail!("key exchange transcript has a public key of invalid length");
    }
    let mut mac = <Blake2bMac<U32> as Mac>::new_from_slice(key)
        .map_err(|_| anyhow!("failed to initialize BLAKE2b-256 MAC"))?;
    for part in [
        KX_SPLIT_CONTEXT,
        &[direction],
        &t.advertised.to_le_bytes(),
        &t.picked.to_le_bytes(),
        t.initiator_pk,
        t.responder_pk,
    ] {
        mac.update(part);
    }
    let out = mac.finalize().into_bytes();
    let mut subkey = [0u8; KEY_BYTES];
    subkey.copy_from_slice(&out);
    Ok(subkey)
}

/// Computes RustDesk's `LoginRequest.password` proof:
/// `SHA256(SHA256(password || salt) || challenge)`.
pub fn hash_password(password: &str, salt: &str, challenge: &str) -> Vec<u8> {
    let mut h1 = Sha256::new();
    h1.update(password.as_bytes());
    h1.update(salt.as_bytes());
    let h1_digest = h1.finalize();

    let mut h2 = Sha256::new();
    h2.update(h1_digest);
    h2.update(challenge.as_bytes());
    h2.finalize().to_vec()
}

/// Bounded zstd decompression for `CursorData`, `Clipboard`, and `FileTransferBlock`.
pub fn decompress_zstd(data: &[u8], max_bytes: usize) -> anyhow::Result<Vec<u8>> {
    let mut decoder = StreamingDecoder::new(data).context("initializing zstd decoder")?;
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut out)
        .context("decompressing zstd payload")?;
    if out.len() > max_bytes {
        bail!("decompressed zstd payload exceeds limit ({max_bytes} bytes)");
    }
    Ok(out)
}

/// Generates an uncompressed zstd frame (raw block) for tests without C zstd bindings.
pub fn encode_zstd_raw_frame(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + data.len());
    // Magic number
    out.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
    // Frame header descriptor: Single_Segment_flag=1 (0x20), FCS_Field_Size=2 (4 bytes, 0x80)
    out.push(0xA0);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    let mut offset = 0usize;
    if data.is_empty() {
        // Empty last raw block: Last_Block=1, Block_Type=0 (Raw), Block_Size=0
        out.extend_from_slice(&[0x01, 0x00, 0x00]);
        return out;
    }
    while offset < data.len() {
        let chunk_len = (data.len() - offset).min(65535);
        let is_last = offset + chunk_len == data.len();
        let header = ((chunk_len as u32) << 3) | u32::from(is_last);
        out.push((header & 0xFF) as u8);
        out.push(((header >> 8) & 0xFF) as u8);
        out.push(((header >> 16) & 0xFF) as u8);
        out.extend_from_slice(&data[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ed25519_attached_signature_round_trip() {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = sk.verifying_key();
        let b64 = STANDARD.encode(pk.as_bytes());
        let parsed = parse_public_key_base64(&b64).unwrap();
        assert_eq!(parsed.as_bytes(), pk.as_bytes());

        let signed = sign_attached(b"hello-rustdesk", &sk);
        assert_eq!(
            verify_attached(&signed, &parsed).unwrap(),
            b"hello-rustdesk"
        );

        let mut tampered = signed.clone();
        tampered[65] ^= 1;
        assert!(verify_attached(&tampered, &parsed).is_err());
    }

    #[test]
    fn salsa_box_seal_and_open_uses_prefix_mac() {
        let mut responder_sk_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut responder_sk_bytes);
        let responder_sk = BoxSecretKey::from(responder_sk_bytes);
        let responder_pk = *responder_sk.public_key().as_bytes();

        let (init_pk, sealed, key) = create_symmetric_key_msg(responder_pk);
        assert_eq!(init_pk.len(), 32);
        assert_eq!(sealed.len(), 48);

        let opened = open_symmetric_key(&sealed, &init_pk, &responder_sk).unwrap();
        assert_eq!(opened, key);
    }

    #[test]
    fn stream_cipher_v0_and_v1_round_trip() {
        let key = [0x42u8; 32];
        let mut init_v0 = StreamCipherState::new_v0(key);
        let mut resp_v0 = StreamCipherState::new_v0(key);
        let enc = init_v0.encrypt(b"ping").unwrap();
        assert_eq!(resp_v0.decrypt(&enc).unwrap(), b"ping");

        let t = KxTranscript {
            initiator_pk: &[1u8; 32],
            responder_pk: &[2u8; 32],
            advertised: 1,
            picked: 1,
        };
        let mut init_v1 = StreamCipherState::new_v1(key, true, &t).unwrap();
        let mut resp_v1 = StreamCipherState::new_v1(key, false, &t).unwrap();
        let enc1 = init_v1.encrypt(b"hello-from-init").unwrap();
        assert_eq!(resp_v1.decrypt(&enc1).unwrap(), b"hello-from-init");
        // Initiator cannot decrypt its own outbound direction key (use a clone so rx_seq stays 0)
        assert!(init_v1.clone().decrypt(&enc1).is_err());

        let enc2 = resp_v1.encrypt(b"hello-from-resp").unwrap();
        assert_eq!(init_v1.decrypt(&enc2).unwrap(), b"hello-from-resp");
    }

    #[test]
    fn password_hash_matches_double_sha256() {
        let out = hash_password("secret", "s1", "c1");
        let inner = Sha256::digest(b"secrets1");
        let mut outer = Sha256::new();
        outer.update(inner);
        outer.update(b"c1");
        assert_eq!(out, outer.finalize().to_vec());
    }

    #[test]
    fn zstd_decompression_enforces_limit() {
        let raw = vec![0x5Au8; 256];
        let compressed = encode_zstd_raw_frame(&raw);
        assert_eq!(decompress_zstd(&compressed, 256).unwrap(), raw);
        assert!(decompress_zstd(&compressed, 128).is_err());
    }
}
