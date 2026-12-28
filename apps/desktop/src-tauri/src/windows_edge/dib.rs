use super::raster::Canvas;
use std::{ffi::c_void, mem::size_of, ptr::NonNull};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA},
    },
};

pub struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: NonNull<u32>,
    pub width: i32,
    pub height: i32,
}

impl Dib {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || width.checked_mul(height)? > 16_777_216 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut address: *mut c_void = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut address, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            let previous = SelectObject(dc, bitmap.into());
            if let Some(bits) = NonNull::new(address.cast()).filter(|_| !previous.is_invalid()) {
                return Some(Self {
                    dc,
                    bitmap,
                    previous,
                    bits,
                    width,
                    height,
                });
            }
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bitmap.into());
            None
        }
    }

    pub fn sized(slot: &mut Option<Self>, width: i32, height: i32) -> Option<&mut Self> {
        if slot.as_ref().map(|dib| (dib.width, dib.height)) != Some((width, height)) {
            *slot = Self::new(width, height);
        }
        slot.as_mut()
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            std::slice::from_raw_parts_mut(self.bits.as_ptr(), (self.width * self.height) as usize)
        }
    }

    /// `opacity` scales the whole bitmap in the compositor, without touching its pixels.
    pub fn present(&self, hwnd: HWND, left: i32, top: i32, opacity: f32) -> bool {
        let location = POINT { x: left, y: top };
        let size = SIZE {
            cx: self.width,
            cy: self.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (255. * opacity.clamp(0., 1.)).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&location),
                Some(&size),
                Some(self.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Text,
    Title,
    Digits,
}

pub(super) struct Font {
    face: Face,
    cjk: bool,
    height: i32,
    pub(super) handle: HFONT,
}

impl Font {
    pub(super) fn load(dc: HDC, face: Face, cjk: bool, height: i32) -> Option<Self> {
        let names: &[PCWSTR] = match (face, cjk) {
            (Face::Digits, _) => &[w!("Segoe UI Variable Text"), w!("Segoe UI")],
            (_, true) => &[w!("Microsoft YaHei UI"), w!("Microsoft YaHei")],
            _ => &[w!("Segoe UI Variable Text"), w!("Segoe UI")],
        };
        let weight = match face {
            Face::Text => 400,
            Face::Title => 600,
            Face::Digits => 600,
        };
        for &name in names {
            unsafe {
                let handle = CreateFontW(
                    -height,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    name,
                );
                if handle.is_invalid() {
                    continue;
                }
                let old = SelectObject(dc, handle.into());
                let mut resolved = [0u16; 64];
                GetTextFaceW(dc, Some(&mut resolved));
                SelectObject(dc, old);
                let end = resolved
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(resolved.len());
                if resolved[..end] == *name.as_wide() || Some(&name) == names.last() {
                    return Some(Self {
                        face,
                        cjk,
                        height,
                        handle,
                    });
                }
                let _ = DeleteObject(handle.into());
            }
        }
        None
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.handle.into());
        }
    }
}

/// A line of text as coverage, so frames that only move or fade it do not draw it again.
struct Line {
    value: String,
    form: (i32, i32, i32, Face, u32),
    coverage: Vec<u16>,
}

/// Enough for everything on the largest panel, with room for the captions that tick.
const LINES: usize = 48;

#[derive(Default)]
pub struct Type {
    mask: Option<Dib>,
    fonts: Vec<Font>,
    lines: Vec<Line>,
}

impl Type {
    /// How wide `value` is, in logical pixels.
    pub fn width(&mut self, value: &str, size: i32, face: Face, scale: f32) -> f32 {
        if self.mask.is_none() {
            self.mask = Dib::new(2, 2);
        }
        let Some(dc) = self.mask.as_ref().map(|mask| mask.dc) else {
            return 0.;
        };
        let height = (2. * size as f32 * scale).round() as i32;
        let Some(font) = self.font(dc, value, face, height) else {
            return 0.;
        };
        let text: Vec<u16> = value.encode_utf16().collect();
        let mut extent = SIZE::default();
        unsafe {
            let old = SelectObject(dc, font.into());
            let _ = GetTextExtentPoint32W(dc, &text, &mut extent);
            SelectObject(dc, old);
        }
        extent.cx as f32 / (2. * scale)
    }

    fn font(&mut self, dc: HDC, value: &str, face: Face, height: i32) -> Option<HFONT> {
        let cjk = value.chars().any(
            |character| matches!(character, '\u{3000}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}'),
        );
        if let Some(font) = self
            .fonts
            .iter()
            .find(|font| font.face == face && font.cjk == cjk && font.height == height)
        {
            return Some(font.handle);
        }
        let font = Font::load(dc, face, cjk, height)?;
        let handle = font.handle;
        self.fonts.push(font);
        Some(handle)
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        area: [i32; 4],
        value: &str,
        size: i32,
        face: Face,
        color: u32,
        align: DRAW_TEXT_FORMAT,
    ) {
        let [left, top, right, bottom] =
            area.map(|coordinate| (coordinate as f32 * canvas.scale).round() as i32);
        let width = right - left;
        let height = bottom - top;
        if value.is_empty()
            || width <= 0
            || height <= 0
            || canvas.opacity <= 0.
            || top >= canvas.height
        {
            return;
        }
        let form = (width, height, size, face, align.0);
        let known = self
            .lines
            .iter()
            .position(|line| line.form == form && line.value == value);
        let index = match known {
            Some(index) => index,
            None => {
                let Some(coverage) = self.rasterize(form, value, canvas.scale, align) else {
                    return;
                };
                if self.lines.len() >= LINES {
                    self.lines.remove(0);
                }
                self.lines.push(Line {
                    value: value.to_owned(),
                    form,
                    coverage,
                });
                self.lines.len() - 1
            }
        };
        for (row, line) in self.lines[index]
            .coverage
            .chunks_exact(width as usize)
            .enumerate()
        {
            for (column, amount) in line.iter().enumerate() {
                if *amount > 0 {
                    canvas.ink(
                        left + column as i32,
                        top + row as i32,
                        color,
                        f32::from(*amount) / 975.,
                    );
                }
            }
        }
    }

    /// Draw it at twice the size and average, which GDI's own smoothing cannot match.
    fn rasterize(
        &mut self,
        (width, height, size, face, _): (i32, i32, i32, Face, u32),
        value: &str,
        scale: f32,
        align: DRAW_TEXT_FORMAT,
    ) -> Option<Vec<u16>> {
        let mask_width = 2 * width;
        let mask_height = 2 * height;
        if !self
            .mask
            .as_ref()
            .is_some_and(|dib| dib.width >= mask_width && dib.height >= mask_height)
        {
            self.mask = Dib::new(
                mask_width.max(self.mask.as_ref().map_or(0, |dib| dib.width)),
                mask_height.max(self.mask.as_ref().map_or(0, |dib| dib.height)),
            );
        }
        let dc = self.mask.as_ref()?.dc;
        let font_height = (2. * size as f32 * scale).round() as i32;
        let handle = self.font(dc, value, face, font_height)?;
        let mask = self.mask.as_mut()?;
        let mut text: Vec<u16> = value.encode_utf16().collect();
        let mut rect = RECT {
            right: mask_width,
            bottom: mask_height,
            ..Default::default()
        };
        let stride = mask.width as usize;
        mask.pixels()[..stride * mask_height as usize].fill(0);
        unsafe {
            let old = SelectObject(mask.dc, handle.into());
            SetBkMode(mask.dc, TRANSPARENT);
            SetTextColor(mask.dc, COLORREF(0xffffff));
            DrawTextW(
                mask.dc,
                &mut text,
                &mut rect,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(mask.dc, old);
            let _ = GdiFlush();
        }
        let pixels = mask.pixels();
        let mut coverage = Vec::with_capacity((width * height) as usize);
        for row in 0..height as usize {
            let start = 2 * row * stride;
            for column in 0..width as usize {
                let offset = start + 2 * column;
                let sum = (pixels[offset] & 255)
                    + (pixels[offset + 1] & 255)
                    + (pixels[offset + stride] & 255)
                    + (pixels[offset + stride + 1] & 255);
                coverage.push(sum as u16);
            }
        }
        Some(coverage)
    }
}
