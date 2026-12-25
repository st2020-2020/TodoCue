use sha2::{Digest, Sha256};
use std::fmt::Write;

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes
}
/// Lowercase, without the look-alikes i, l, o and u.
fn token<const N: usize>() -> String {
    letters(&random::<N>())
}
fn letters(bytes: &[u8]) -> String {
    bytes.iter().map(|b| ALPHABET[(b % 32) as usize] as char).collect()
}
/// The same on every computer: each one generates the instances of a synced series by itself.
pub fn occurrence(series: &str, date: &str) -> String {
    format!("t_{}", letters(&Sha256::digest(format!("{series}:{date}"))[..14]))
}
pub fn task() -> String {
    format!("t_{}", token::<14>())
}
pub fn series() -> String {
    format!("s_{}", token::<14>())
}
pub fn reminder() -> String {
    format!("r_{}", token::<14>())
}
pub fn secret() -> String {
    token::<40>()
}
pub fn ticket() -> String {
    hex(&random::<32>())
}
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}
pub fn uuid() -> String {
    let mut b = random::<16>();
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let h = hex(&b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}
