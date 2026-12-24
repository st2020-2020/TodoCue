//! Frames in step with the display.
//!
//! `SetTimer(16)` sounds like 60 frames a second, but the system timer only ticks every 15.6 ms, so
//! most of them come 31 ms apart: about 33 frames, unevenly. Here a thread waits for the compositor
//! instead and asks the bar for one frame per refresh, whatever the display's rate. It sleeps while
//! nothing moves.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Condvar, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Dwm::DwmFlush,
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub const FRAME: u32 = WM_APP + 71;

/// Milliseconds since the first call, from the high-resolution clock. `GetTickCount64` moves in the
/// same 15.6 ms steps as the timer, which would make even perfectly timed frames uneven.
pub fn clock() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The window that wants frames, as an address so it can cross threads.
static WANTED: Mutex<Option<isize>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();
/// A frame was asked for and has not been drawn: a slow computer skips frames instead of queueing
/// them up, and mouse input always gets its turn in between.
static QUEUED: AtomicBool = AtomicBool::new(false);

pub fn start(window: HWND) {
    static THREAD: OnceLock<bool> = OnceLock::new();
    *WANTED.lock().unwrap() = Some(window.0 as isize);
    WAKE.notify_one();
    THREAD.get_or_init(|| {
        std::thread::Builder::new()
            .name("edge-frames".into())
            .spawn(run)
            .is_ok()
    });
}

pub fn stop() {
    *WANTED.lock().unwrap() = None;
}

/// The frame asked for has been drawn.
pub fn drawn() {
    QUEUED.store(false, Ordering::Release);
}

fn run() {
    loop {
        drop(
            WAKE.wait_while(WANTED.lock().unwrap(), |wanted| wanted.is_none())
                .unwrap(),
        );
        let started = Instant::now();
        let waited = unsafe { DwmFlush() }.is_ok();
        // It returns at once when there is nothing to wait for, such as a display that is off.
        if !waited || started.elapsed() < Duration::from_micros(300) {
            std::thread::sleep(Duration::from_millis(4));
        }
        let Some(window) = *WANTED.lock().unwrap() else {
            continue;
        };
        if !QUEUED.swap(true, Ordering::AcqRel)
            && unsafe { PostMessageW(Some(HWND(window as _)), FRAME, WPARAM(0), LPARAM(0)) }
                .is_err()
        {
            drawn();
            stop();
        }
    }
}
