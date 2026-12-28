//! A data directory's id: twelve hex digits of its normalized path. It names the task, the
//! registration and the links in notifications, so it must never change.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub fn home_id(home: &Path) -> String {
    let hash = Sha256::digest(key(home).as_bytes());
    hash[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}
pub fn same_path(a: &Path, b: &Path) -> bool {
    key(a) == key(b)
}
fn key(path: &Path) -> String {
    normalize(path).to_string_lossy().to_lowercase()
}

/// Separators and dot segments resolved by text alone: the directory need not exist.
pub fn normalize(path: &Path) -> PathBuf {
    let text = path.to_string_lossy().replace('/', "\\");
    let bytes = text.as_bytes();
    let split = if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        Some((text[..3].to_string(), text[3..].to_string()))
    } else if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        Some((text[..4].to_string(), text[4..].to_string()))
    } else {
        text.strip_prefix(r"\\").and_then(|unc| {
            let mut parts = unc.split('\\').filter(|part| !part.is_empty());
            let (server, share) = (parts.next()?, parts.next()?);
            Some((format!(r"\\{server}\{share}\"), parts.collect::<Vec<_>>().join("\\")))
        })
    };
    let Some((root, tail)) = split else { return path.into() };
    let mut parts: Vec<&str> = Vec::new();
    for part in tail.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    PathBuf::from(format!("{root}{}", parts.join("\\")))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same values as apps/desktop/src-tauri/src/windows_home.rs and the Node versions before.
    #[test]
    fn ids_are_the_ones_every_earlier_version_used() {
        for (home, id) in [
            (r"C:\Users\User\.todocue", "b135982fc11b"),
            (r"C:\Custom data", "c2a4d1e3040d"),
            ("C:/Custom data", "c2a4d1e3040d"),
            ("C:\\Custom data\\", "c2a4d1e3040d"),
            (r"C:\other\..\Custom data", "c2a4d1e3040d"),
            (r"C:\", "3dc8472eaebe"),
            (r"C:\foo\bar\..\..\..", "3dc8472eaebe"),
            (r"\\server\share\foo\..\", "af69ebc65f06"),
            (r"\\server\share\..\..\after", "190d11be5e27"),
            (r"\\?\C:\foo\..\..", "284a6a0bf182"),
            (r"\\?\UNC\server\share\..\..", "3e01337bba34"),
            (r"\\.\pipe\foo\..", "58cf6af39b15"),
        ] {
            assert_eq!(home_id(Path::new(home)), id, "{home}");
        }
    }
}
