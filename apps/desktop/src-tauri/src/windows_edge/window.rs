use super::{
    dib::Dib,
    glow::{Cast, REACH},
    model::{px, Bounds, Point},
    pacer,
    paint::{Frame, Renderer, Scene},
    raster::{Canvas, MARGIN},
};
use crate::notch_display::Selection;
use tauri::AppHandle;
use windows::{
    core::w,
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
            Gdi::{IntersectRect, MonitorFromPoint, HMONITOR, MONITOR_DEFAULTTONEAREST},
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VK_LBUTTON,
            },
            WindowsAndMessaging::*,
        },
    },
};

pub struct Screen {
    pub handle: HMONITOR,
    pub display: Selection,
    pub primary: bool,
    pub work: Bounds,
    pub scale: f64,
}

pub fn screens(app: &AppHandle) -> Vec<Screen> {
    let primary = app.primary_monitor().ok().flatten();
    app.available_monitors()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(index, monitor)| {
            let area = monitor.work_area();
            let work = Bounds {
                left: area.position.x,
                top: area.position.y,
                width: area.size.width as i32,
                height: area.size.height as i32,
            };
            if work.width <= 0 || work.height <= 0 {
                return None;
            }
            let name = monitor
                .name()
                .cloned()
                .unwrap_or_else(|| format!("Display {}", index + 1));
            Some(Screen {
                handle: at(Point(
                    work.left + work.width / 2,
                    work.top + work.height / 2,
                )),
                display: Selection {
                    id: name.clone(),
                    name,
                },
                primary: primary
                    .as_ref()
                    .is_some_and(|item| item.position() == monitor.position()),
                work,
                scale: monitor.scale_factor(),
            })
        })
        .collect()
}

pub fn at(point: Point) -> HMONITOR {
    unsafe {
        MonitorFromPoint(
            POINT {
                x: point.0,
                y: point.1,
            },
            MONITOR_DEFAULTTONEAREST,
        )
    }
}

pub fn pointer() -> Option<Point> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok()?;
    Some(Point(point.x, point.y))
}

pub fn message_pointer() -> Point {
    let position = unsafe { GetMessagePos() };
    Point(position as i16 as i32, (position >> 16) as i16 as i32)
}

pub fn left_pressed() -> bool {
    unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0 }
}

/// How a bitmap gets into its window. Giving a layered window another size makes the compositor
/// build a new surface, which costs two to three times as much as new pixels, and a capsule that
/// unfolds has another size in every frame. So while the size is changing the window keeps some
/// room to spare, and gets its exact size once that has settled.
#[derive(Default)]
struct Layer {
    room: Option<Dib>,
    last: (i32, i32),
}

impl Layer {
    fn put(&mut self, window: HWND, source: &mut Dib, at: Point, opacity: f32) -> bool {
        let (width, height) = (source.width, source.height);
        let changing = self.last != (0, 0) && self.last != (width, height);
        self.last = (width, height);
        if !changing {
            self.room = None;
            return source.present(window, at.0, at.1, opacity);
        }
        let (wide, high) = self
            .room
            .as_ref()
            .map_or((0, 0), |room| (room.width, room.height));
        let fit = |length: i32| (length + 191) / 192 * 192;
        let Some(room) = Dib::sized(&mut self.room, wide.max(fit(width)), high.max(fit(height)))
        else {
            return false;
        };
        let stride = room.width as usize;
        let (width, height) = (width as usize, height as usize);
        let pixels = source.pixels();
        for (index, row) in room.pixels().chunks_exact_mut(stride).enumerate() {
            if index < height {
                row[..width].copy_from_slice(&pixels[index * width..(index + 1) * width]);
                row[width..].fill(0);
            } else {
                row.fill(0);
            }
        }
        room.present(window, at.0, at.1, opacity)
    }
}

#[derive(Default)]
pub struct Popup {
    pub hwnd: HWND,
    pub frame: Option<Frame>,
    renderer: Renderer,
    shadow: HWND,
    shadow_bitmap: Option<Dib>,
    glow: HWND,
    glow_bitmap: Option<Dib>,
    cast: Option<Cast>,
    body_layer: Layer,
    shadow_layer: Layer,
    glow_layer: Layer,
    timer: u32,
    /// The window in use when last looked, and since when.
    front: HWND,
    front_since: u64,
}

/// How long after another window comes to the front it may still be putting itself on top.
const SETTLING_MS: u64 = 2500;

const TIMER: usize = 1;
/// An interval for `schedule`: one frame per refresh of the display.
pub const EVERY_FRAME: u32 = 1;

impl Popup {
    pub fn create(&mut self) -> windows::core::Result<()> {
        if !self.hwnd.is_invalid() {
            return Ok(());
        }
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class_name = w!("TodoCue.NativeEdge");
            RegisterClassW(&WNDCLASSW {
                style: CS_DBLCLKS,
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
                lpfnWndProc: Some(procedure),
                lpszClassName: class_name,
                ..Default::default()
            });
            let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST;
            self.hwnd = CreateWindowExW(
                style,
                class_name,
                w!("TodoCue"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;
            // Neither takes the mouse.
            for backdrop in [&mut self.shadow, &mut self.glow] {
                *backdrop = CreateWindowExW(
                    style | WS_EX_TRANSPARENT,
                    class_name,
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    Some(instance),
                    None,
                )
                .unwrap_or_default();
            }
        }
        Ok(())
    }

    pub fn capture(&self, enabled: bool) {
        unsafe {
            if enabled {
                let _ = SetCapture(self.hwnd);
            } else if GetCapture() == self.hwnd && !self.hwnd.is_invalid() {
                let _ = ReleaseCapture();
            }
        }
    }

    pub fn schedule(&mut self, interval: u32) {
        if self.hwnd.is_invalid() || self.timer == interval {
            return;
        }
        if self.timer == EVERY_FRAME {
            pacer::stop();
        }
        unsafe {
            if interval == EVERY_FRAME {
                let _ = KillTimer(Some(self.hwnd), TIMER);
                pacer::start(self.hwnd);
            } else if interval == 0 {
                let _ = KillTimer(Some(self.hwnd), TIMER);
            } else if SetTimer(Some(self.hwnd), TIMER, interval, None) == 0 {
                return;
            }
        }
        self.timer = interval;
    }

    pub fn hide(&mut self, interval: u32) {
        if self.frame.take().is_some() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                for backdrop in [self.shadow, self.glow] {
                    if !backdrop.is_invalid() {
                        let _ = ShowWindow(backdrop, SW_HIDE);
                    }
                }
            }
            self.renderer = Renderer::default();
            self.shadow_bitmap = None;
            self.glow_bitmap = None;
            self.cast = None;
            self.body_layer = Layer::default();
            self.shadow_layer = Layer::default();
            self.glow_layer = Layer::default();
        }
        self.schedule(interval);
    }

    pub fn destroy(&mut self) {
        self.hide(0);
        super::drop::refuse(self.hwnd);
        for handle in [&mut self.hwnd, &mut self.shadow, &mut self.glow] {
            if !handle.is_invalid() {
                unsafe {
                    let _ = DestroyWindow(*handle);
                }
                *handle = HWND::default();
            }
        }
    }

    fn shade(&mut self, frame: Frame) -> bool {
        if self.shadow.is_invalid() {
            return false;
        }
        let bounds = frame.bounds;
        let margin = px(MARGIN, frame.scale);
        let width = bounds.width + 2 * margin;
        let height = bounds.height + 2 * margin;
        let reuse =
            self.shadow_bitmap.is_some() && self.frame.is_some_and(|old| old.same_shadow(frame));
        let Some(bitmap) = Dib::sized(&mut self.shadow_bitmap, width, height) else {
            return false;
        };
        if !reuse {
            Canvas::new(bitmap.pixels(), width, height, frame.scale)
                .shadow(frame.shape.radius, margin);
        }
        let at = Point(bounds.left - margin, bounds.top - margin);
        self.shadow_layer
            .put(self.shadow, bitmap, at, frame.presence)
    }

    /// The light around the capsule: drawn when its form changes, only dimmed when it breathes.
    fn shine(&mut self, frame: Frame) {
        if self.glow.is_invalid() {
            return;
        }
        if !frame.light.glow.visible() {
            if self.cast.take().is_some() {
                self.glow_bitmap = None;
                self.glow_layer = Layer::default();
                unsafe {
                    let _ = ShowWindow(self.glow, SW_HIDE);
                }
            }
            return;
        }
        let bounds = frame.bounds;
        let margin = px(REACH, frame.scale);
        let (width, height) = (bounds.width + 2 * margin, bounds.height + 2 * margin);
        let cast = Cast::new(width, height, frame.shape, frame.light);
        let shown = self.cast.is_some();
        let Some(bitmap) = Dib::sized(&mut self.glow_bitmap, width, height) else {
            return;
        };
        if self.cast != Some(cast) {
            cast.paint(&mut Canvas::new(
                bitmap.pixels(),
                width,
                height,
                frame.scale,
            ));
        }
        let alpha = cast.alpha(frame.light) * frame.presence;
        let at = Point(bounds.left - margin, bounds.top - margin);
        if self.glow_layer.put(self.glow, bitmap, at, alpha) {
            self.cast = Some(cast);
            if !shown {
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE;
                unsafe {
                    let _ = SetWindowPos(self.glow, Some(self.hwnd), 0, 0, 0, 0, flags);
                }
            }
        }
    }

    /// Stay above other programs. Being topmost is not for good: any program may take it away, and
    /// one that is topmost as well and opens later lies above. So the flag is looked at every time,
    /// and what lies on the capsule whenever another window has come to the front. Not all the time:
    /// a menu or a list of input candidates may pass over it.
    pub fn keep_on_top(&mut self, front: HWND, now: u64) {
        if self.frame.is_none() {
            return;
        }
        if front != self.front {
            self.front = front;
            self.front_since = now;
        }
        let topmost = unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        if !topmost || now.saturating_sub(self.front_since) < SETTLING_MS && covered(self.hwnd) {
            self.raise();
        }
    }

    fn raise(&self) {
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
        let mut above = HWND_TOPMOST;
        // The capsule, its light, and its shadow, from the top down.
        for window in [self.hwnd, self.glow, self.shadow] {
            if !window.is_invalid() {
                unsafe {
                    let _ = SetWindowPos(window, Some(above), 0, 0, 0, 0, flags);
                }
                above = window;
            }
        }
    }

    pub fn show(&mut self, frame: Frame, scene: Scene, dirty: bool) {
        if !dirty && self.frame == Some(frame) {
            return;
        }
        let bounds = frame.bounds;
        let refresh = dirty || !self.frame.is_some_and(|old| old.same_content(frame));
        let presented = self
            .renderer
            .render(frame, scene, refresh)
            .is_some_and(|bitmap| {
                let at = Point(bounds.left, bounds.top);
                self.body_layer.put(self.hwnd, bitmap, at, frame.presence)
            });
        if !presented {
            self.hide(1000);
            return;
        }
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE;
        if self.frame.is_none()
            && unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags) }.is_err()
        {
            return;
        }
        if !self.shadow.is_invalid()
            && !self
                .frame
                .is_some_and(|old| {
                    old.bounds == bounds
                        && old.same_shadow(frame)
                        && old.presence == frame.presence
                })
        {
            let visible = self.shade(frame);
            unsafe {
                if !visible {
                    let _ = ShowWindow(self.shadow, SW_HIDE);
                } else if self.frame.is_none() || !IsWindowVisible(self.shadow).as_bool() {
                    // Below the light, if there is any.
                    let above = if self.cast.is_some() { self.glow } else { self.hwnd };
                    let _ = SetWindowPos(self.shadow, Some(above), 0, 0, 0, 0, flags);
                }
            }
        }
        self.shine(frame);
        self.frame = Some(frame);
    }
}

pub fn front() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// Whether a window of another program lies on this one. What lets the mouse through, such as a
/// pointer effect, does not count.
fn covered(window: HWND) -> bool {
    let mut own = RECT::default();
    if unsafe { GetWindowRect(window, &mut own) }.is_err() {
        return false;
    }
    let mut cursor = window;
    for _ in 0..512 {
        let Ok(above) = (unsafe { GetWindow(cursor, GW_HWNDPREV) }) else {
            return false;
        };
        cursor = above;
        let mut process = 0;
        let (mut rect, mut shared, mut cloaked) = (RECT::default(), RECT::default(), 0u32);
        let lies_on = unsafe {
            GetWindowThreadProcessId(above, Some(&mut process));
            let _ = DwmGetWindowAttribute(above, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            process != std::process::id()
                && IsWindowVisible(above).as_bool()
                && cloaked == 0
                && GetWindowLongPtrW(above, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 == 0
                && GetWindowRect(above, &mut rect).is_ok()
                && IntersectRect(&mut shared, &own, &rect).as_bool()
        };
        if lies_on {
            return true;
        }
    }
    false
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    word: WPARAM,
    param: LPARAM,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDBLCLK => return LRESULT(0),
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => return LRESULT(0),
        WM_TIMER if word.0 != TIMER => {}
        pacer::FRAME => {
            if !cfg!(test) {
                super::dispatch(hwnd, WM_TIMER, TIMER);
            }
            pacer::drawn();
            return LRESULT(0);
        }
        WM_TIMER
        | WM_MOUSEMOVE
        | WM_LBUTTONDOWN
        | WM_LBUTTONUP
        | WM_RBUTTONUP
        | WM_CAPTURECHANGED
        | WM_CANCELMODE
        | WM_DISPLAYCHANGE
        | WM_SETTINGCHANGE
        | WM_DPICHANGED
        | WM_TIMECHANGE
        | WM_POWERBROADCAST
        | super::editor::SUBMIT
        | super::editor::CANCEL
        | super::editor::TAB
        | super::editor::CHANGE
        | super::editor::BLUR => {
            if !cfg!(test) && super::dispatch(hwnd, message, word.0) {
                return LRESULT(0);
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, word, param) }
}

#[test]
fn hidden_popup_tracks_free_positions_then_glides_to_a_rotated_dock() {
    use super::{
        model::{Grip, Mode},
        motion::{Landing, Shape},
    };
    use crate::notch_display::Placement;
    use windows::Win32::Foundation::RECT;

    let mut popup = Popup::default();
    popup.create().unwrap();
    let mut bitmap = None;
    let mut present = |bounds: Bounds| {
        let body = Dib::sized(&mut bitmap, bounds.width, bounds.height).unwrap();
        assert!(body.present(popup.hwnd, bounds.left, bounds.top, 1.));
        let mut actual = RECT::default();
        unsafe { GetWindowRect(popup.hwnd, &mut actual) }.unwrap();
        assert_eq!((actual.left, actual.top), (bounds.left, bounds.top));
        assert_eq!(actual.right - actual.left, bounds.width);
        assert_eq!(actual.bottom - actual.top, bounds.height);
    };
    let work = Bounds {
        left: 0,
        top: 0,
        width: 1000,
        height: 800,
    };
    let grip = Grip::new(Point(500, 24), Bounds::default(), Placement::Top, 1.);
    let pointer = Point(162, 320);
    for position in [Point(500, 24), Point(462, 380), Point(620, 256), pointer] {
        present(grip.floating(position, 1.));
    }
    let dock = grip.release(work, pointer, 1.);
    assert_eq!(dock.side, Placement::Left);
    let target = Shape::new(Mode::Bar, dock.side, 0, false);
    let destination = target.bounds(work, dock, 1.);
    let landing = Landing::new(
        grip.side,
        pointer,
        grip.floating(pointer, 1.),
        destination,
        0,
    );
    for tick in (0..320).step_by(16) {
        present(landing.frame(tick, target).unwrap().1);
    }
    present(destination);
    assert!(!unsafe { IsWindowVisible(popup.hwnd) }.as_bool());
    popup.destroy();
}

#[test]
fn hidden_layered_popup_accepts_alpha_without_activating_or_intercepting_shadow_clicks() {
    let mut popup = Popup::default();
    popup.create().unwrap();
    let mut bitmap = None;
    use super::model::{BAR_LENGTH, BAR_THICKNESS};
    let body = Dib::sized(&mut bitmap, BAR_LENGTH, BAR_THICKNESS).unwrap();
    Canvas::new(body.pixels(), BAR_LENGTH, BAR_THICKNESS, 1.).body(16.);
    let presented = body.present(popup.hwnd, 8, 8, 1.);
    let style = |handle| unsafe { GetWindowLongW(handle, GWL_EXSTYLE) as u32 };
    let main = style(popup.hwnd);
    let shadow = style(popup.shadow);
    let visible = unsafe { IsWindowVisible(popup.hwnd).as_bool() };
    let activation = unsafe { SendMessageW(popup.hwnd, WM_MOUSEACTIVATE, None, None) };
    popup.destroy();
    let required = (WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOOLWINDOW).0;
    assert!(presented && !visible);
    assert_eq!(activation.0, MA_NOACTIVATE as isize);
    assert_eq!(main & required, required);
    assert_eq!(shadow & required, required);
    assert_eq!(main & WS_EX_TRANSPARENT.0, 0);
    assert_ne!(shadow & WS_EX_TRANSPARENT.0, 0);
}

#[test]
fn a_changing_size_keeps_its_window_and_leaves_nothing_of_a_larger_frame() {
    let mut popup = Popup::default();
    popup.create().unwrap();
    let mut layer = Layer::default();
    let mut slot = None;
    let mut put = |layer: &mut Layer, width, height| {
        let source = Dib::sized(&mut slot, width, height).unwrap();
        source.pixels().fill(0xff112233);
        assert!(layer.put(popup.hwnd, source, Point(-30_000, -30_000), 1.));
    };
    put(&mut layer, 128, 64);
    assert!(layer.room.is_none(), "the exact size at rest");
    put(&mut layer, 300, 200);
    let room = |layer: &mut Layer| {
        let room = layer.room.as_mut().unwrap();
        (room.width, room.height, room.pixels().iter().filter(|pixel| **pixel != 0).count())
    };
    assert_eq!(room(&mut layer), (384, 384, 300 * 200));
    put(&mut layer, 140, 80);
    assert_eq!(room(&mut layer), (384, 384, 140 * 80));
    put(&mut layer, 140, 80);
    assert!(layer.room.is_none());
    popup.destroy();
}

#[test]
fn a_capsule_that_was_pushed_down_comes_back_to_the_top() {
    let mut popup = Popup::default();
    popup.create().unwrap();
    let surface = super::model::Surface::default();
    popup.frame = Some(super::model::tests::resting(&surface));
    let topmost = |popup: &Popup| {
        [popup.hwnd, popup.glow, popup.shadow]
            .map(|window| unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0)
    };
    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
    for place in [HWND_NOTOPMOST, HWND_BOTTOM] {
        for window in [popup.hwnd, popup.glow, popup.shadow] {
            unsafe { SetWindowPos(window, Some(place), 0, 0, 0, 0, flags) }.unwrap();
        }
        assert_eq!(topmost(&popup), [false; 3]);
        // Long after the last change of window, and with nothing lying on it.
        popup.keep_on_top(HWND::default(), 1_000_000);
        assert_eq!(topmost(&popup), [true; 3]);
        let below = |window| unsafe { GetWindow(window, GW_HWNDNEXT) }.ok();
        assert_eq!((below(popup.hwnd), below(popup.glow)), (Some(popup.glow), Some(popup.shadow)));
    }
    // Hidden, it is left alone: it is put on top when it is shown.
    popup.frame = None;
    unsafe { SetWindowPos(popup.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags) }.unwrap();
    popup.keep_on_top(HWND::default(), 1_000_001);
    assert!(!topmost(&popup)[0]);
    popup.destroy();
}
