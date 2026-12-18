//! Lines are `uid:pbkdf2-sha256:iterations:salt:hash`, with salt and hash in hex.

#![cfg_attr(not(test), no_std)]
extern crate alloc;

use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub const SALT_LEN: usize = 16;
pub const HASH_LEN: usize = 32;
pub const ITERATIONS: u32 = 100_000;
const ALGORITHM: &str = "pbkdf2-sha256";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    iterations: u32,
    salt: [u8; SALT_LEN],
    hash: [u8; HASH_LEN],
}

impl Key {
    pub fn new(secret: &[u8], salt: [u8; SALT_LEN], iterations: u32) -> Self {
        Self {
            iterations,
            salt,
            hash: derive(secret, &salt, iterations),
        }
    }

    pub fn matches(&self, secret: &[u8]) -> bool {
        derive(secret, &self.salt, self.iterations)
            .ct_eq(&self.hash)
            .into()
    }
}

fn derive(secret: &[u8], salt: &[u8], iterations: u32) -> [u8; HASH_LEN] {
    let mut hash = [0; HASH_LEN];
    pbkdf2::pbkdf2_hmac::<Sha256>(secret, salt, iterations, &mut hash);
    hash
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KeyDb {
    keys: BTreeMap<u32, Key>,
}

impl KeyDb {
    pub fn parse(text: &[u8]) -> Result<Self, Malformed> {
        let text = core::str::from_utf8(text).map_err(|_| Malformed)?;
        let mut keys = BTreeMap::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let (uid, key) = parse_line(line).ok_or(Malformed)?;
            if keys.insert(uid, key).is_some() {
                return Err(Malformed);
            }
        }
        Ok(Self { keys })
    }

    pub fn serialize(&self) -> Vec<u8> {
        let mut out = String::new();
        for (uid, key) in &self.keys {
            out += &format!(
                "{}:{}:{}:{}:{}\n",
                uid,
                ALGORITHM,
                key.iterations,
                hex(&key.salt),
                hex(&key.hash)
            );
        }
        out.into_bytes()
    }

    pub fn get(&self, uid: u32) -> Option<Key> {
        self.keys.get(&uid).copied()
    }

    pub fn insert(&mut self, uid: u32, key: Key) {
        self.keys.insert(uid, key);
    }

    pub fn uids(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.keys().copied()
    }
}

fn parse_line(line: &str) -> Option<(u32, Key)> {
    let mut fields = line.split(':');
    let uid = fields.next()?.parse().ok()?;
    if fields.next()? != ALGORITHM {
        return None;
    }
    let iterations = fields.next()?.parse().ok().filter(|&n| n > 0)?;
    let salt = unhex(fields.next()?)?;
    let hash = unhex(fields.next()?)?;
    if fields.next().is_some() {
        return None;
    }
    Some((
        uid,
        Key {
            iterations,
            salt,
            hash,
        },
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.is_ascii() {
        return None;
    }
    let mut out = [0; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(secret: &str) -> Key {
        Key::new(secret.as_bytes(), [7; SALT_LEN], 10)
    }

    #[test]
    fn matches_only_its_secret() {
        let key = key("hunter2");
        assert!(key.matches(b"hunter2"));
        assert!(!key.matches(b"hunter3"));
        assert!(!key.matches(b""));
    }

    #[test]
    fn salt_changes_the_hash() {
        let other = Key::new(b"hunter2", [8; SALT_LEN], 10);
        assert_ne!(key("hunter2"), other);
    }

    #[test]
    fn known_vector() {
        // RFC 7914, section 11: PBKDF2-HMAC-SHA256("passwd", "salt", 1).
        let hash = derive(b"passwd", b"salt", 1);
        assert_eq!(hex(&hash[..16]), "55ac046e56e3089fec1691c22544b605");
    }

    #[test]
    fn round_trips_through_text() {
        let mut db = KeyDb::default();
        db.insert(1000, key("a"));
        db.insert(0, key("b"));
        let text = db.serialize();
        assert!(text.starts_with(b"0:pbkdf2-sha256:10:"));
        let parsed = KeyDb::parse(&text).unwrap();
        assert_eq!(parsed, db);
        assert!(parsed.get(1000).unwrap().matches(b"a"));
        assert_eq!(parsed.uids().collect::<Vec<_>>(), [0, 1000]);
    }

    #[test]
    fn rejects_malformed_lines() {
        let line = String::from_utf8(
            KeyDb {
                keys: [(5, key("x"))].into(),
            }
            .serialize(),
        )
        .unwrap();
        for bad in [
            line.replace("pbkdf2-sha256", "md5"),
            line.replace(":10:", ":0:"),
            line.replacen("5:", "x:", 1),
            line.trim_end().to_owned() + ":extra\n",
            line.clone() + &line,
            line[..line.len() - 3].to_owned(),
        ] {
            assert_eq!(KeyDb::parse(bad.as_bytes()), Err(Malformed), "{bad}");
        }
        assert_eq!(KeyDb::parse(b""), Ok(KeyDb::default()));
    }
}
