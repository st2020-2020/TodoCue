//! The light the ring throws past the capsule. It has a window of its own, under the body and
//! ignoring the mouse, so nothing here can change what is clickable.
use super::{
    motion::{Light, Shape},
    raster::{distance, mix, smooth, Canvas, Outline},
};

/// How far the light reaches, in logical pixels.
pub const REACH: i32 = 44;
const NONE: f32 = 0.004;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Glow {
    pub level: f32,
    /// Rings of light travelling outwards: how far along (0–1) and how strong.
    pub ripples: [[f32; 2]; 2],
}

impl Glow {
    pub fn visible(self) -> bool {
        self.level > NONE || self.rippling()
    }
    fn rippling(self) -> bool {
        self.ripples.iter().any(|ripple| ripple[1] > NONE)
    }
}

/// What the pixels depend on. A glow that only gets brighter or dimmer keeps its bitmap; the
/// compositor scales it, so breathing costs next to nothing.
#[derive(Clone, Copy, PartialEq)]
pub struct Cast {
    width: i32,
    height: i32,
    shape: Shape,
    tone: [u32; 2],
    travelling: Option<(Glow, Option<f32>)>,
}

impl Cast {
    pub fn new(width: i32, height: i32, shape: Shape, light: Light) -> Self {
        let travelling = light.glow.rippling() || light.sweep.is_some();
        Self {
            width,
            height,
            shape,
            tone: light.tone(),
            travelling: travelling.then_some((light.glow, light.sweep)),
        }
    }

    /// The strength the compositor applies to the whole bitmap.
    pub fn alpha(self, light: Light) -> f32 {
        if self.travelling.is_some() {
            1.
        } else {
            light.glow.level.clamp(0., 1.)
        }
    }

    pub fn paint(self, canvas: &mut Canvas) {
        let scale = canvas.scale;
        let margin = (REACH as f32 * scale).round();
        let (glow, sweep) = self.travelling.unwrap_or((
            Glow {
                level: 1.,
                ..Glow::default()
            },
            None,
        ));
        let deep = self.tone[1];
        let hot = mix(self.tone[1], self.tone[0], 0.4);
        // Brightness by distance to the capsule, worked out once per distance.
        let table: Vec<u32> = (0..=2 * margin as usize)
            .map(|step| {
                let away = step as f32 / (2. * scale);
                let near = smooth(1. - away / 12.).powi(2);
                let far = smooth(1. - away / REACH as f32).powi(2);
                let base = glow.level.min(1.) * (0.34 * near + 0.46 * far);
                let mut pixel = premultiplied(mix(deep, hot, near), base);
                for [along, strength] in glow.ripples {
                    if strength <= NONE {
                        continue;
                    }
                    // A crisp front with a wake that thins out behind it.
                    let travel = 1. - (1. - along.clamp(0., 1.)).powi(3);
                    let front = 2. + 38. * travel;
                    let wake = 7. + 15. * travel;
                    let behind = (1. - (front - away) / wake).clamp(0., 1.);
                    let edge = (front - away + 0.8).clamp(0., 1.);
                    let crest = edge * (0.3 * behind * behind + 0.7 * behind.powi(7));
                    pixel = over(
                        pixel,
                        premultiplied(hot, 0.62 * strength * crest * (1. - along).powf(1.3)),
                    );
                }
                pixel
            })
            .collect();
        let (width, height) = (canvas.width as usize, canvas.height as usize);
        let radius = (self.shape.radius * scale)
            .min(width.min(height) as f32 * 0.5 - margin);
        let sample = |away: f32| {
            if away < -1.5 {
                0 // Under the body.
            } else {
                table
                    .get((2. * away.max(0.)) as usize)
                    .copied()
                    .unwrap_or(0)
            }
        };
        let corner = ((margin + radius).ceil() as usize).min(width.div_ceil(2));
        // The light is strongest beside it and thins out along the capsule.
        let [x, y, size] = self.shape.lens;
        let from_ring = |length: usize, center: f32| -> Vec<f32> {
            (0..length)
                .map(|at| {
                    let away = (at as f32 + 0.5) / scale - REACH as f32 - center;
                    (-(away / 118.).powi(2)).exp()
                })
                .collect()
        };
        let (across, down) = (from_ring(width, x), from_ring(height, y));
        for index in 0..height.div_ceil(2) {
            let start = index * width;
            let vertical = index as f32 + 0.5 - margin;
            let row = &mut canvas.pixels[start..start + width];
            row.fill(sample(-vertical));
            for column in 0..corner {
                let color = sample(distance(column as f32 + 0.5 - margin, vertical, radius));
                row[column] = color;
                row[width - 1 - column] = color;
            }
            canvas
                .pixels
                .copy_within(start..start + width, (height - 1 - index) * width);
        }
        for (row, down) in canvas.pixels.chunks_exact_mut(width).zip(&down) {
            for (pixel, across) in row.iter_mut().zip(&across) {
                if *pixel != 0 {
                    let weight = 0.3 + 0.7 * across * down;
                    *pixel = scaled(*pixel, (256. * weight) as u32);
                }
            }
        }
        spill(canvas, [x, y], 24. + size, hot, 0.3 * glow.level);
        if let Some(phase) = sweep {
            let outline = Outline::new(self.shape.width, self.shape.height, self.shape.radius, 0.);
            // A streak rather than a ball: wide at the head, thinner along the tail.
            for (behind, radius, strength) in [(0., 40., 0.3), (22., 46., 0.24), (52., 44., 0.14)] {
                if let Some((at, visible)) = outline.head(phase, behind) {
                    spill(canvas, at, radius, hot, strength * visible);
                }
            }
        }
    }
}

fn premultiplied(color: u32, alpha: f32) -> u32 {
    let alpha = alpha.clamp(0., 1.);
    ((255. * alpha).round() as u32) << 24 | mix(0, color, alpha)
}

fn over(below: u32, above: u32) -> u32 {
    let rest = 255 - (above >> 24);
    let blend = |shift: u32| {
        (((above >> shift) & 255) + ((below >> shift) & 255) * rest / 255).min(255) << shift
    };
    blend(24) | blend(16) | blend(8) | blend(0)
}

/// All four channels times `weight` / 256.
fn scaled(pixel: u32, weight: u32) -> u32 {
    (((pixel & 0xff00ff) * weight >> 8) & 0xff00ff) | (((pixel >> 8) & 0xff00ff) * weight & 0xff00ff00)
}

/// A soft round light, `at` in the capsule's own coordinates.
fn spill(canvas: &mut Canvas, at: [f32; 2], radius: f32, color: u32, strength: f32) {
    let scale = canvas.scale;
    let [x, y] = at.map(|value| (value + REACH as f32) * scale);
    let radius = radius * scale;
    let (left, right) = (
        ((x - radius) as i32).max(0),
        ((x + radius) as i32 + 1).min(canvas.width),
    );
    for row in ((y - radius) as i32).max(0)..((y + radius) as i32 + 1).min(canvas.height) {
        for column in left..right {
            let away = (column as f32 + 0.5 - x).powi(2) + (row as f32 + 0.5 - y).powi(2);
            let light = 1. - away / (radius * radius);
            if light > 0. {
                let pixel = &mut canvas.pixels[(row * canvas.width + column) as usize];
                *pixel = over(*pixel, premultiplied(color, strength * light * light * light));
            }
        }
    }
}
