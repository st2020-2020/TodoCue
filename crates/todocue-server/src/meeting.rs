//! Whether a camera or microphone is in use, as a hint that the person is in a meeting. Windows
//! keeps it per app in the registry: a start time without a stop time. Elsewhere: never.

#[cfg(windows)]
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Meeting {
    #[cfg(windows)]
    seen: Mutex<Option<(Instant, bool)>>,
}

impl Meeting {
    #[cfg(not(windows))]
    pub fn now(&self) -> bool {
        false
    }
    #[cfg(windows)]
    pub fn now(&self) -> bool {
        let mut seen = self.seen.lock().unwrap();
        if let Some((_, value)) = seen.filter(|(at, _)| at.elapsed() < Duration::from_secs(20)) {
            return value;
        }
        let value = ["webcam", "microphone"].into_iter().any(in_use);
        *seen = Some((Instant::now(), value));
        value
    }
}

#[cfg(windows)]
fn in_use(device: &str) -> bool {
    const STORE: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";
    let any = |path: &str| {
        let Ok(store) = windows_registry::CURRENT_USER.open(path) else { return false };
        let Ok(apps) = store.keys() else { return false };
        apps.into_iter().any(|app| {
            store.open(&app).is_ok_and(|app| {
                app.get_u64("LastUsedTimeStart").is_ok_and(|start| start > 0)
                    && app.get_u64("LastUsedTimeStop").is_ok_and(|stop| stop == 0)
            })
        })
    };
    any(&format!(r"{STORE}\{device}")) || any(&format!(r"{STORE}\{device}\NonPackaged"))
}
