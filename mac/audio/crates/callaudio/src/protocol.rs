//! Frames exchanged with the phone-side helper (android/helper):
//! `type (1 byte) | length (2 bytes, little-endian) | payload`.
//! Audio is 16 kHz mono 16-bit little-endian PCM in 20 ms frames.

use std::io::{self, Read, Write};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};

pub const VERSION: u32 = 1;
pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_MS: u32 = 20;
pub const FRAME_SAMPLES: usize = (SAMPLE_RATE / 1000 * FRAME_MS) as usize;

pub const HELLO: u8 = b'H';
pub const DOWNLINK: u8 = b'D';
pub const UPLINK: u8 = b'U';
pub const ERROR: u8 = b'E';
pub const STATUS: u8 = b'S';
/// Phone to Mac: `1` when a call's audio goes live, `0` when it ends.
pub const CALL: u8 = b'C';
pub const ROUTE: u8 = b'R';
pub const QUIT: u8 = b'Q';

const MAX_PAYLOAD: usize = u16::MAX as usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Hello(String),
    /// The caller's voice.
    Downlink(Vec<u8>),
    /// Whether a call's audio is live on the phone.
    Call(bool),
    Route(String),
    Error(String),
    Status(String),
    Other(u8),
}

/// Which side sent a frame. Part of every nonce, so a frame can't be bounced back to its sender.
pub const PHONE_TO_MAC: u8 = 1;
pub const MAC_TO_PHONE: u8 = 2;

/// One direction of a session. The key is new for every session and the nonce is
/// `direction | 000 | counter`, never sent: replayed, dropped or reordered frames fail to decrypt.
pub struct SecureStream {
    cipher: Aes256Gcm,
    direction: u8,
    counter: u64,
}

impl SecureStream {
    pub fn new(key: &[u8; 32], direction: u8) -> Self {
        Self {
            cipher: Aes256Gcm::new(key.into()),
            direction,
            counter: 0,
        }
    }

    fn next_nonce(&mut self) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[0] = self.direction;
        nonce[4..].copy_from_slice(&self.counter.to_be_bytes());
        self.counter += 1;
        nonce
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// `length (4 bytes, big-endian) | AES-256-GCM(type | length | payload)`.
pub fn write_secure_frame(
    out: &mut (impl Write + ?Sized),
    stream: &mut SecureStream,
    kind: u8,
    payload: &[u8],
) -> io::Result<()> {
    let length = u16::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame payload too long"))?;
    let mut plain = Vec::with_capacity(payload.len() + 3);
    plain.push(kind);
    plain.extend_from_slice(&length.to_le_bytes());
    plain.extend_from_slice(payload);
    let nonce = stream.next_nonce();
    let encrypted = stream
        .cipher
        .encrypt(Nonce::from_slice(&nonce), plain.as_ref())
        .map_err(|_| invalid("couldn't encrypt audio frame"))?;
    let mut frame = (encrypted.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&encrypted);
    out.write_all(&frame)?;
    out.flush()
}

/// Returns `None` when the connection closed cleanly between frames. Invalid or altered
/// frames end the stream instead of being passed into the call audio path.
pub fn read_secure_frame(
    input: &mut impl Read,
    stream: &mut SecureStream,
) -> io::Result<Option<Frame>> {
    let mut len = [0u8; 4];
    match input.read(&mut len[..1])? {
        0 => return Ok(None),
        _ => input.read_exact(&mut len[1..])?,
    }
    let len = u32::from_be_bytes(len) as usize;
    if !(16 + 3..=16 + 3 + MAX_PAYLOAD).contains(&len) {
        return Err(invalid("invalid encrypted audio frame length"));
    }
    let mut encrypted = vec![0u8; len];
    input.read_exact(&mut encrypted)?;
    let nonce = stream.next_nonce();
    let plain = stream
        .cipher
        .decrypt(Nonce::from_slice(&nonce), encrypted.as_ref())
        .map_err(|_| invalid("audio frame authentication failed"))?;
    if plain.len() < 3 || plain.len() != u16::from_le_bytes([plain[1], plain[2]]) as usize + 3 {
        return Err(invalid("invalid decrypted audio frame length"));
    }
    Ok(Some(decode_frame(plain[0], plain[3..].to_vec())))
}

fn decode_frame(kind: u8, payload: Vec<u8>) -> Frame {
    let text = || String::from_utf8_lossy(&payload).into_owned();
    match kind {
        HELLO => Frame::Hello(text()),
        DOWNLINK => Frame::Downlink(payload),
        CALL => Frame::Call(payload.first() == Some(&b'1')),
        ROUTE => Frame::Route(text()),
        ERROR => Frame::Error(text()),
        STATUS => Frame::Status(text()),
        other => Frame::Other(other),
    }
}

/// Checks the helper's `PhoneBridge VERSION SAMPLE_RATE FRAME_MS` greeting.
pub fn check_hello(hello: &str) -> Result<(), String> {
    let expected = format!("PhoneBridge {VERSION} {SAMPLE_RATE} {FRAME_MS}");
    let normalized = hello.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized == expected {
        Ok(())
    } else if normalized.starts_with("PhoneBridge ") {
        Err(format!(
            "the phone helper speaks a different protocol ({normalized})"
        ))
    } else {
        Err(format!(
            "unexpected greeting from the phone helper: {hello:?}"
        ))
    }
}

pub fn pcm16_to_f32(bytes: &[u8]) -> Vec<f32> {
    let (pairs, _odd_byte) = bytes.as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32768.0)
        .collect()
}

pub fn f32_to_pcm16(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| ((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let key = [0x5a; 32];
        let mut out = SecureStream::new(&key, PHONE_TO_MAC);
        let mut seen = SecureStream::new(&key, PHONE_TO_MAC);
        let mut wire = Vec::new();
        write_secure_frame(&mut wire, &mut out, HELLO, b"PhoneBridge 1 16000 20").unwrap();
        write_secure_frame(&mut wire, &mut out, DOWNLINK, &[1, 2, 3, 4]).unwrap();
        write_secure_frame(&mut wire, &mut out, ERROR, "uplink: nope".as_bytes()).unwrap();
        write_secure_frame(&mut wire, &mut out, CALL, b"1").unwrap();
        write_secure_frame(&mut wire, &mut out, CALL, b"0").unwrap();
        let mut reader = wire.as_slice();
        assert_eq!(
            read_secure_frame(&mut reader, &mut seen).unwrap(),
            Some(Frame::Hello("PhoneBridge 1 16000 20".into()))
        );
        assert_eq!(
            read_secure_frame(&mut reader, &mut seen).unwrap(),
            Some(Frame::Downlink(vec![1, 2, 3, 4]))
        );
        assert_eq!(
            read_secure_frame(&mut reader, &mut seen).unwrap(),
            Some(Frame::Error("uplink: nope".into()))
        );
        assert_eq!(read_secure_frame(&mut reader, &mut seen).unwrap(), Some(Frame::Call(true)));
        assert_eq!(read_secure_frame(&mut reader, &mut seen).unwrap(), Some(Frame::Call(false)));
        assert_eq!(read_secure_frame(&mut reader, &mut seen).unwrap(), None);
    }

    #[test]
    fn truncated_frame_is_an_error() {
        let key = [0x5a; 32];
        let mut wire = Vec::new();
        write_secure_frame(&mut wire, &mut SecureStream::new(&key, PHONE_TO_MAC), DOWNLINK, &[1]).unwrap();
        wire.pop();
        let mut seen = SecureStream::new(&key, PHONE_TO_MAC);
        assert!(read_secure_frame(&mut wire.as_slice(), &mut seen).is_err());
    }

    #[test]
    fn hello_must_match() {
        assert!(check_hello("PhoneBridge 1 16000 20").is_ok());
        assert!(check_hello("PhoneBridge 2 16000 20").is_err());
        assert!(check_hello("hello").is_err());
    }

    #[test]
    fn pcm_conversion_round_trips_and_clips() {
        let samples = [0.0, 0.5, -0.5, 1.5, -1.5];
        let back = pcm16_to_f32(&f32_to_pcm16(&samples));
        assert!((back[1] - 0.5).abs() < 1e-3);
        assert!((back[2] + 0.5).abs() < 1e-3);
        assert!(back[3] <= 1.0 && back[3] > 0.99);
        assert!(back[4] >= -1.0 && back[4] < -0.99);
        assert_eq!(f32_to_pcm16(&[0.0]).len(), 2);
    }

    #[test]
    fn altered_replayed_reflected_and_foreign_frames_are_refused() {
        let key = [0x5a; 32];
        let mut wire = Vec::new();
        write_secure_frame(&mut wire, &mut SecureStream::new(&key, PHONE_TO_MAC), DOWNLINK, &[7]).unwrap();
        let read = |wire: &[u8], stream: &mut SecureStream| read_secure_frame(&mut &wire[..], stream);
        let mut seen = SecureStream::new(&key, PHONE_TO_MAC);
        assert_eq!(read(&wire, &mut seen).unwrap(), Some(Frame::Downlink(vec![7])));
        assert!(read(&wire, &mut seen).is_err(), "replay");
        assert!(read(&wire, &mut SecureStream::new(&key, MAC_TO_PHONE)).is_err(), "reflection");
        assert!(read(&wire, &mut SecureStream::new(&[1; 32], PHONE_TO_MAC)).is_err(), "wrong key");
        *wire.last_mut().unwrap() ^= 1;
        assert!(read(&wire, &mut SecureStream::new(&key, PHONE_TO_MAC)).is_err(), "altered");
    }
}
