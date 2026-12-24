//! Two named objects per data directory: a mutex the running runtime holds, so there is only ever
//! one and anyone can see that it is gone, and an event that asks it to stop cleanly.

use crate::{home_id, Result};
use std::{path::Path, ptr::null};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE},
    System::Threading::{CreateEventW, CreateMutexW, ResetEvent, SetEvent, WaitForSingleObject, INFINITE},
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
struct Object(HANDLE);
// Kernel handles are valid in every thread of the process.
unsafe impl Send for Object {}
unsafe impl Sync for Object {}
impl Drop for Object {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
/// The name earlier versions' supervisor used, so an old and a new runtime exclude each other.
fn mutex(home: &Path) -> Result<(Object, bool)> {
    let name = wide(&format!("Local\\TodoCue-TodoCue-Runtime-{}", home_id(home)));
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if handle.is_null() { Err(std::io::Error::last_os_error().to_string()) } else { Ok((Object(handle), existed)) }
}

/// Held for as long as the runtime runs.
pub struct RunGuard(#[allow(dead_code)] Object);
impl RunGuard {
    /// `None`: another runtime holds this data directory.
    pub fn take(home: &Path) -> Result<Option<Self>> {
        // Existing is enough to be running: the old supervisor owned it, the new one keeps it open.
        let (object, existed) = mutex(home)?;
        Ok((!existed).then_some(Self(object)))
    }
}
/// Whether a runtime, old or new, is running on this data directory.
pub fn running(home: &Path) -> bool {
    // Not being allowed to look means someone else made it.
    mutex(home).map_or(true, |(_, existed)| existed)
}

pub struct StopSignal(Object);
impl StopSignal {
    fn open(home: &Path) -> Result<Self> {
        let name = wide(&format!("Local\\TodoCue-Stop-{}", home_id(home)));
        let handle = unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) };
        if handle.is_null() { Err(std::io::Error::last_os_error().to_string()) } else { Ok(Self(Object(handle))) }
    }
    /// For the runtime: a request left over from before it started does not count.
    pub fn listen(home: &Path) -> Result<Self> {
        let signal = Self::open(home)?;
        unsafe { ResetEvent(signal.0 .0) };
        Ok(signal)
    }
    pub fn wait(&self) {
        unsafe { WaitForSingleObject(self.0 .0, INFINITE) };
    }
    pub fn send(home: &Path) -> Result<Self> {
        let signal = Self::open(home)?;
        unsafe { SetEvent(signal.0 .0) };
        Ok(signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_runtime_per_directory_and_it_can_be_asked_to_stop() {
        let home = std::env::temp_dir().join(format!("todocue-signal-{}", std::process::id()));
        assert!(!running(&home));
        let guard = RunGuard::take(&home).unwrap().expect("free");
        assert!(running(&home) && RunGuard::take(&home).unwrap().is_none());
        let stop = StopSignal::listen(&home).unwrap();
        let sent = StopSignal::send(&home).unwrap();
        stop.wait();
        drop((guard, sent));
        assert!(!running(&home));
    }
}
