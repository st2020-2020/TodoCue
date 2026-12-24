use serde::Serialize;
use tauri::{AppHandle, WebviewWindow};

#[cfg(any(windows, test))]
const RELEASES: &str = "https://github.com/st2020-2020/TodoCue/releases";
#[cfg(any(windows, test))]
const LATEST: &str = "https://api.github.com/repos/st2020-2020/TodoCue/releases/latest";

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateCheck {
    latest_version: String,
    available: bool,
    notes: String,
    /// The release has an installer for this computer and its checksum.
    installable: bool,
}

#[cfg(any(windows, test))]
fn stable_version(version: &str) -> Result<[u64; 3], &'static str> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next().ok_or("invalid-release")?;
        *number = part.parse::<u64>().map_err(|_| "invalid-release")?;
        if part != number.to_string() {
            return Err("invalid-release");
        }
    }
    if parts.next().is_some() {
        return Err("invalid-release");
    }
    Ok(numbers)
}

#[cfg(any(windows, test))]
#[derive(Default, serde::Deserialize)]
#[serde(default)]
struct Asset {
    name: String,
    browser_download_url: String,
}
#[cfg(any(windows, test))]
#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// The installer for this computer and the list its checksum is on. Both must lie where this very
/// release keeps its files. The small installer is enough: the WebView it leaves out is running.
#[cfg(any(windows, test))]
fn package(release: &Release, arch: &str) -> Option<[(String, String); 2]> {
    let version = release.tag_name.strip_prefix('v')?;
    let find = |name: String| {
        let url = format!("{RELEASES}/download/{}/{name}", release.tag_name);
        release.assets.iter().any(|asset| asset.name == name && asset.browser_download_url == url).then_some((name, url))
    };
    let installer = ["-online", ""].into_iter().find_map(|kind| find(format!("TodoCue-{version}-Windows-{arch}{kind}-setup.exe")))?;
    Some([installer, find("SHA256SUMS".into())?])
}
/// `<sha256>  <name>` per line, as sha256sum writes them.
#[cfg(any(windows, test))]
fn checksum(sums: &str, name: &str) -> Option<String> {
    let mut found = sums.lines().filter_map(|line| {
        let (sum, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then(|| sum.to_ascii_lowercase())
    });
    let sum = found.next().filter(|sum| sum.len() == 64 && sum.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    found.next().is_none().then_some(sum)
}
#[cfg(any(windows, test))]
const ARCH: &str = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };

#[cfg(any(windows, test))]
fn parse_release(bytes: &[u8], current: &str) -> Result<UpdateCheck, &'static str> {
    let release: Release = serde_json::from_slice(bytes).map_err(|_| "invalid-release")?;
    if release.draft
        || release.prerelease
        || release.html_url != format!("{RELEASES}/tag/{}", release.tag_name)
    {
        return Err("invalid-release");
    }
    let version = release
        .tag_name
        .strip_prefix('v')
        .ok_or("invalid-release")?;
    let latest = stable_version(version)?;
    let installed = stable_version(current)?;
    Ok(UpdateCheck {
        installable: latest > installed && package(&release, ARCH).is_some(),
        latest_version: version.to_owned(),
        available: latest > installed,
        notes: if latest < installed {
            String::new()
        } else {
            release
                .body
                .unwrap_or_default()
                .trim()
                .chars()
                .take(8000)
                .collect()
        },
    })
}

#[tauri::command]
pub(crate) async fn check_for_updates(window: WebviewWindow) -> Result<UpdateCheck, &'static str> {
    if window.label() != "panel" {
        return Err("unsupported");
    }
    #[cfg(not(windows))]
    return Err("unsupported");
    #[cfg(windows)]
    {
        parse_release(&latest_release().await?, env!("CARGO_PKG_VERSION"))
    }
}

#[cfg(windows)]
async fn latest_release() -> Result<Vec<u8>, &'static str> {
    let client = client(false, std::time::Duration::from_secs(12))?;
    let request = client
        .get(LATEST)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json");
    let mut bytes = Vec::new();
    fetch(request, 512 * 1024, |chunk, _| {
        bytes.extend_from_slice(chunk);
        Ok(())
    })
    .await
    .map_err(|error| match error {
        "too-large" => "invalid-release",
        "missing" => "no-release",
        other => other,
    })?;
    Ok(bytes)
}

/// GitHub hands downloads to its own storage; nothing else is followed.
#[cfg(any(windows, test))]
fn trusted(url: &url::Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}
#[cfg(windows)]
fn client(downloads: bool, timeout: std::time::Duration) -> Result<reqwest::Client, &'static str> {
    let follow = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() < 5 && trusted(attempt.url()) { attempt.follow() } else { attempt.stop() }
    });
    reqwest::Client::builder()
        .https_only(true)
        .redirect(if downloads { follow } else { reqwest::redirect::Policy::none() })
        .connect_timeout(std::time::Duration::from_secs(12))
        .timeout(timeout)
        .user_agent("TodoCue-Desktop")
        .build()
        .map_err(|_| "unavailable")
}

/// Hands on what arrives, piece by piece, with the length the server announced.
#[cfg(any(windows, test))]
async fn fetch(request: reqwest::RequestBuilder, limit: u64, mut take: impl FnMut(&[u8], Option<u64>) -> Result<(), &'static str>) -> Result<(), &'static str> {
    let mut response = request.send().await.map_err(|_| "unavailable")?;
    match response.status() {
        reqwest::StatusCode::OK => {}
        reqwest::StatusCode::NOT_FOUND => return Err("missing"),
        _ => return Err("unavailable"),
    }
    let total = response.content_length();
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| "unavailable")? {
        received += chunk.len() as u64;
        if received > limit {
            return Err("too-large");
        }
        take(&chunk, total)?;
    }
    if total.is_some_and(|total| total != received) { Err("unavailable") } else { Ok(()) }
}

#[cfg(any(windows, test))]
fn digest(file: &std::path::Path) -> std::io::Result<String> {
    use sha2::Digest;
    let mut hash = sha2::Sha256::new();
    std::io::copy(&mut std::fs::File::open(file)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Writes a download beside its name and only gives it that name once its checksum is right.
#[cfg(any(windows, test))]
async fn save(request: reqwest::RequestBuilder, file: &std::path::Path, sum: &str, mut progress: impl FnMut(u64, Option<u64>)) -> Result<(), &'static str> {
    use std::io::Write;
    const LIMIT: u64 = 400 * 1024 * 1024;
    let partial = file.with_extension("part");
    let result = async {
        let mut out = std::fs::File::create(&partial).map_err(|_| "disk")?;
        let mut received = 0;
        fetch(request, LIMIT, |chunk, total| {
            out.write_all(chunk).map_err(|_| "disk")?;
            received += chunk.len() as u64;
            progress(received, total);
            Ok(())
        })
        .await?;
        out.sync_all().map_err(|_| "disk")?;
        drop(out);
        if digest(&partial).map_err(|_| "disk")? != sum {
            return Err("checksum");
        }
        std::fs::rename(&partial, file).map_err(|_| "disk")
    }
    .await;
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// The installer that passed its check, waiting to be started.
#[cfg(windows)]
static READY: std::sync::Mutex<Option<(std::path::PathBuf, String)>> = std::sync::Mutex::new(None);

/// Download the installer of `version` and compare it with the checksum published beside it. Sends
/// `update:progress` with `{ received, total }` on the way.
#[tauri::command]
pub(crate) async fn download_update(app: AppHandle, window: WebviewWindow, version: String) -> Result<(), &'static str> {
    if window.label() != "panel" {
        return Err("unsupported");
    }
    #[cfg(not(windows))]
    {
        let _ = (app, version);
        Err("unsupported")
    }
    #[cfg(windows)]
    {
        use std::{sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
        use tauri::Emitter;
        static BUSY: AtomicBool = AtomicBool::new(false);
        if BUSY.swap(true, Ordering::SeqCst) {
            return Err("busy");
        }
        let result = async {
            *READY.lock().unwrap() = None;
            // Read again rather than trust what the page remembers.
            let release: Release = serde_json::from_slice(&latest_release().await?).map_err(|_| "invalid-release")?;
            if release.draft || release.prerelease || release.tag_name != format!("v{version}") || stable_version(&version)? <= stable_version(env!("CARGO_PKG_VERSION"))? {
                return Err("invalid-release");
            }
            let [(name, url), (_, sums)] = package(&release, ARCH).ok_or("invalid-release")?;
            let client = client(true, Duration::from_secs(30 * 60))?;
            let mut list = Vec::new();
            fetch(client.get(sums), 64 * 1024, |chunk, _| {
                list.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
            let sum = checksum(&String::from_utf8_lossy(&list), &name).ok_or("checksum")?;
            let folder = std::env::temp_dir().join("TodoCue-update");
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).map_err(|_| "disk")?;
            let file = folder.join(name);
            let mut told = Instant::now() - Duration::from_secs(1);
            save(client.get(url), &file, &sum, |received, total| {
                if told.elapsed() > Duration::from_millis(120) || Some(received) == total {
                    told = Instant::now();
                    let _ = app.emit_to("panel", "update:progress", serde_json::json!({ "received": received, "total": total }));
                }
            })
            .await?;
            *READY.lock().unwrap() = Some((file, sum));
            Ok(())
        }
        .await;
        BUSY.store(false, Ordering::SeqCst);
        result
    }
}

/// Start the downloaded installer and make way for it. It shows only its progress, stops and starts
/// the background runtime itself, and opens TodoCue again when it is done.
#[tauri::command]
pub(crate) fn install_update(app: AppHandle, window: WebviewWindow) -> Result<(), &'static str> {
    if window.label() != "panel" {
        return Err("unsupported");
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("unsupported")
    }
    #[cfg(windows)]
    {
        let (file, sum) = READY.lock().unwrap().take().ok_or("not-ready")?;
        // It has been lying in a folder other programs can write to.
        if digest(&file).map_err(|_| "disk")? != sum {
            return Err("checksum");
        }
        std::process::Command::new(&file).args(["/P", "/R", "/UPDATE"]).spawn().map_err(|_| "installer")?;
        app.exit(0);
        Ok(())
    }
}

#[tauri::command]
pub(crate) fn open_release_page(window: WebviewWindow) -> Result<(), &'static str> {
    if window.label() != "panel" {
        return Err("unsupported");
    }
    #[cfg(not(windows))]
    return Err("unsupported");
    #[cfg(windows)]
    {
        use windows::{
            core::{w, HSTRING, PCWSTR},
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        };
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(RELEASES),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize > 32 {
            Ok(())
        } else {
            Err("browser-unavailable")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn release(tag: &str) -> Value {
        json!({
            "tag_name": tag, "html_url": format!("{RELEASES}/tag/{tag}"),
            "draft": false, "prerelease": false, "body": "  What's new  "
        })
    }

    fn check(value: Value) -> Result<UpdateCheck, &'static str> {
        parse_release(&serde_json::to_vec(&value).unwrap(), "0.9.12")
    }

    #[test]
    fn asks_and_trusts_the_same_repository() {
        let repository = RELEASES.strip_prefix("https://github.com/").unwrap();
        assert_eq!(LATEST, format!("https://api.github.com/repos/{repository}/latest"));
    }

    #[test]
    fn compares_numeric_versions_and_never_offers_older_builds() {
        let newer = check(release("v0.10.0")).unwrap();
        assert!(newer.available);
        assert_eq!(newer.latest_version, "0.10.0");
        assert_eq!(newer.notes, "What's new");
        assert!(!check(release("v0.9.12")).unwrap().available);
        let older = check(release("v0.9.9")).unwrap();
        assert!(!older.available);
        assert!(older.notes.is_empty());
    }

    #[test]
    fn rejects_noncanonical_versions_drafts_and_untrusted_sources() {
        for tag in [
            "1.0.0",
            "v1.2",
            "v1.0.0-rc",
            "v1.0.0+meta",
            "v01.0.0",
            "v+1.2.3",
            "v1.0.0/../url",
        ] {
            assert!(check(release(tag)).is_err(), "{tag}");
        }
        for field in ["draft", "prerelease"] {
            let mut candidate = release("v1.0.0");
            candidate[field] = json!(true);
            assert!(check(candidate).is_err());
        }
        let mut candidate = release("v1.0.0");
        candidate["html_url"] = json!("https://github.com/other/TodoCue/releases/tag/v1.0.0");
        assert!(check(candidate).is_err());
        assert!(check(json!({})).is_err());
    }

    #[test]
    fn takes_an_installer_only_from_the_release_itself_and_with_a_checksum() {
        let asset = |name: &str, base: &str| json!({ "name": name, "browser_download_url": format!("{base}/{name}") });
        let base = format!("{RELEASES}/download/v1.2.0");
        let (small, full) = (format!("TodoCue-1.2.0-Windows-{ARCH}-online-setup.exe"), format!("TodoCue-1.2.0-Windows-{ARCH}-setup.exe"));
        let chosen = |assets: Value| {
            let mut candidate = release("v1.2.0");
            candidate["assets"] = assets;
            let parsed: Release = serde_json::from_value(candidate.clone()).unwrap();
            let name = package(&parsed, ARCH).map(|[(name, url), (_, sums)]| {
                assert!(url.starts_with(&base) && sums == format!("{base}/SHA256SUMS"));
                name
            });
            assert_eq!(check(candidate).unwrap().installable, name.is_some());
            name
        };
        let sums = asset("SHA256SUMS", &base);
        assert_eq!(chosen(json!([asset(&full, &base), asset(&small, &base), sums])), Some(small.clone()));
        assert_eq!(chosen(json!([asset(&full, &base), sums])), Some(full.clone()));
        assert_eq!(chosen(json!([asset(&full, &base)])), None, "no checksum");
        assert_eq!(chosen(json!([asset(&full, "https://example.com"), sums])), None, "somewhere else");
        assert_eq!(chosen(json!([asset("TodoCue-1.2.0-Windows-mips-setup.exe", &base), sums])), None, "another computer");

        let sum = "ab".repeat(32);
        assert_eq!(checksum(&format!("{}  other.exe\n{}  {full}\n", "0".repeat(64), sum.to_uppercase()), &full), Some(sum.clone()));
        assert_eq!(checksum(&format!("{sum} *{full}\r\n"), &full), Some(sum.clone()));
        for bad in [format!("{sum}  {full}\n{sum}  {full}"), format!("abc  {full}"), String::new()] {
            assert_eq!(checksum(&bad, &full), None, "{bad}");
        }
        let url = |text: &str| url::Url::parse(text).unwrap();
        assert!(trusted(&url("https://release-assets.githubusercontent.com/x")) && trusted(&url("https://github.com/x")));
        assert!(!trusted(&url("http://github.com/x")) && !trusted(&url("https://githubusercontent.com.evil.org/x")));
    }

    #[test]
    fn a_download_counts_only_when_it_is_whole_and_unchanged() {
        use std::io::{Read, Write};
        let body = vec![7u8; 300_000];
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/setup.exe", listener.local_addr().unwrap());
        let sent = body.clone();
        std::thread::spawn(move || {
            for (turn, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", sent.len());
                // The third one breaks off half way.
                let _ = stream.write_all(if turn == 2 { &sent[..100_000] } else { &sent });
            }
        });
        let folder = std::env::temp_dir().join(format!("todocue-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("setup.exe");
        let right = { use sha2::Digest; format!("{:x}", sha2::Sha256::digest(&body)) };
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut seen = (0, None);
        tauri::async_runtime::block_on(async {
            save(client.get(&address), &file, &right, |received, total| seen = (received, total)).await.unwrap();
            assert_eq!((seen, digest(&file).unwrap()), ((300_000, Some(300_000)), right.clone()));
            std::fs::remove_file(&file).unwrap();
            assert_eq!(save(client.get(&address), &file, &"0".repeat(64), |_, _| {}).await, Err("checksum"));
            assert_eq!(save(client.get(&address), &file, &right, |_, _| {}).await, Err("unavailable"));
        });
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing half done is left");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn limits_unicode_notes_and_does_not_forward_asset_urls() {
        let mut candidate = release("v1.0.0");
        candidate["body"] = json!("新".repeat(8100));
        candidate["assets"] = json!([{ "browser_download_url": "https://other.invalid" }]);
        let response = serde_json::to_value(check(candidate).unwrap()).unwrap();
        assert_eq!(
            response,
            json!({ "latestVersion": "1.0.0", "available": true, "notes": "新".repeat(8000), "installable": false })
        );
    }
}
