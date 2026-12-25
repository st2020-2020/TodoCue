//! What leaves the computer is unreadable without the passphrase: `vault.json` holds the salt and a
//! test that a passphrase is the right one, every other file is AES-256-GCM over gzip. A file's own
//! path is part of what is authenticated, so one cannot be passed off as another. The same files as
//! `packages/server/src/sync/vault.ts`.

use super::{Problem, Reason, Result};
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use std::io::{Read, Write};
use todocue_core::ids;

const FORMAT: i64 = 1;
const MAGIC: &[u8; 4] = b"TCS1";
const NONCE: usize = 12;
const TAG: usize = 16;
const CHECK: &[u8] = b"TodoCue";
/// 32768 rounds of 8 blocks.
const LOG_N: u8 = 15;
/// Nothing here is anywhere near this large; a file that is did not come from TodoCue.
const MAX_PLAIN: u64 = 256 * 1024 * 1024;

/// `key` is what the passphrase turned into: 32 bytes to encrypt with, 32 for names.
#[derive(Clone)]
pub struct Vault {
    pub id: String,
    pub key: [u8; 64],
}

impl Vault {
    /// The vault and its `vault.json`.
    pub fn create(passphrase: &str) -> Result<(Self, Vec<u8>)> {
        let salt: [u8; 16] = ids::random();
        let vault = Self { id: ids::uuid(), key: derive(passphrase, &salt, LOG_N, 8, 1)? };
        let kdf = json!({ "name": "scrypt", "N": 1 << LOG_N, "r": 8, "p": 1, "salt": STANDARD.encode(salt) });
        let file = json!({ "format": FORMAT, "id": vault.id, "kdf": kdf, "check": STANDARD.encode(vault.seal("vault.json", CHECK)) });
        Ok((vault, format!("{file:#}\n").into_bytes()))
    }

    pub fn open(file: &[u8], passphrase: &str) -> Result<Self> {
        let damaged = || Problem::new(Reason::Other, "vault.json is damaged");
        let saved: Value = serde_json::from_slice(file).map_err(|_| damaged())?;
        let format = saved["format"].as_i64().ok_or_else(damaged)?;
        let kdf = &saved["kdf"];
        if format > FORMAT || kdf["name"] != "scrypt" {
            return Err(Problem::new(Reason::Newer, format!("format {format}")));
        }
        let number = |name: &str| kdf[name].as_u64().filter(|n| *n > 0).ok_or_else(damaged);
        let bytes = |value: &Value| value.as_str().and_then(|text| STANDARD.decode(text).ok()).ok_or_else(damaged);
        let (n, r, p) = (number("N")?, number("r")?, number("p")?);
        if !n.is_power_of_two() || n > 1 << 20 || r > 32 || p > 16 {
            return Err(damaged());
        }
        let key = derive(passphrase, &bytes(&kdf["salt"])?, n.trailing_zeros() as u8, r as u32, p as u32)?;
        let vault = Self { id: saved["id"].as_str().ok_or_else(damaged)?.into(), key };
        if vault.unseal("vault.json", &bytes(&saved["check"])?).as_deref() != Some(CHECK) {
            return Err(Problem::new(Reason::Passphrase, "wrong passphrase"));
        }
        Ok(vault)
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(&self.key[..32]).expect("32 bytes")
    }
    pub fn seal(&self, path: &str, plain: &[u8]) -> Vec<u8> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        let packed = gzip.write_all(plain).and_then(|()| gzip.finish()).expect("writing to memory");
        let nonce: [u8; NONCE] = ids::random();
        let payload = Payload { msg: &packed, aad: path.as_bytes() };
        let sealed = self.cipher().encrypt(&Nonce::from(nonce), payload).expect("shorter than the cipher's limit");
        [MAGIC.as_slice(), &nonce, &sealed].concat()
    }
    /// `None` when it is not (yet) a whole file sealed with this passphrase.
    pub fn unseal(&self, path: &str, sealed: &[u8]) -> Option<Vec<u8>> {
        let rest = sealed.strip_prefix(MAGIC.as_slice()).filter(|rest| rest.len() >= NONCE + TAG)?;
        let (nonce, body) = rest.split_at(NONCE);
        let packed = self.cipher().decrypt(Nonce::from_slice(nonce), Payload { msg: body, aad: path.as_bytes() }).ok()?;
        let mut plain = Vec::new();
        GzDecoder::new(packed.as_slice()).take(MAX_PLAIN).read_to_end(&mut plain).ok()?;
        Some(plain)
    }
    /// An attachment's name says nothing about it, but is the same on every computer.
    pub fn file_name(&self, sha256: &str) -> String {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.key[32..]).expect("any length");
        mac.update(sha256.as_bytes());
        ids::hex(&mac.finalize().into_bytes())[..40].into()
    }
}

fn derive(passphrase: &str, salt: &[u8], log_n: u8, r: u32, p: u32) -> Result<[u8; 64]> {
    let mut key = [0; 64];
    let params = scrypt::Params::new(log_n, r, p, key.len()).map_err(|error| Problem::new(Reason::Other, error.to_string()))?;
    scrypt::scrypt(passphrase.as_bytes(), salt, &params, &mut key).map_err(|error| Problem::new(Reason::Other, error.to_string()))?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_with_its_passphrase_and_under_its_own_path() {
        let (vault, file) = Vault::create("窗前明月光 2027").unwrap();
        let again = Vault::open(&file, "窗前明月光 2027").unwrap();
        let sealed = vault.seal("devices/a.all", "内容".as_bytes());
        assert_eq!(again.unseal("devices/a.all", &sealed).as_deref(), Some("内容".as_bytes()));
        assert_eq!(again.unseal("devices/b.all", &sealed), None);
        assert_eq!(again.unseal("devices/a.all", &sealed[..sealed.len() - 1]), None);
        assert_eq!(again.unseal("devices/a.all", b"TCS1"), None);
        assert_eq!(again.file_name("abc"), vault.file_name("abc"));
        assert_eq!(Vault::open(&file, "别的口令").err().unwrap().reason, Reason::Passphrase);
        let newer = String::from_utf8(file).unwrap().replace("\"format\": 1", "\"format\": 2");
        assert_eq!(Vault::open(newer.as_bytes(), "窗前明月光 2027").err().unwrap().reason, Reason::Newer);
    }

    /// Made by `packages/server/src/sync/vault.ts`.
    #[test]
    fn reads_what_the_other_runtime_wrote() {
        let (file, sealed) = (include_str!("fixtures/vault.json"), include_str!("fixtures/sealed.txt"));
        let vault = Vault::open(file.as_bytes(), "窗前明月光 2027").unwrap();
        let sealed = STANDARD.decode(sealed.trim()).unwrap();
        assert_eq!(vault.unseal("devices/a.all", &sealed).as_deref(), Some("来自另一台电脑".as_bytes()));
        assert_eq!(vault.file_name("abc"), include_str!("fixtures/name.txt").trim());
    }
}
