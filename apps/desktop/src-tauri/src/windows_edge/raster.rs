use super::motion::{Light, Shape};
use std::f32::consts::{FRAC_PI_2, TAU};

// A black capsule and coloured light (docs/design/flow.md).
pub const BLACK: u32 = 0x0b0e14;
pub const WHITE: u32 = 0xffffff;
pub const MUTED: u32 = 0xa7b3c9;
/// Words on a button that is not the first one.
pub const SOFT: u32 = 0xd3dcec;
/// The button to press.
pub const MAIN: u32 = 0x2a68ec;
pub const URGENT: u32 = 0xff5b4d;
pub const CUE: u32 = 0xffc04f;
pub const DONE: u32 = 0x1fb38b;
/// The part of a ring that is not lit.
const TRACK: u32 = 0x343c4c;
pub const MARGIN: i32 = 18;

pub(super) fn smooth(value: f32) -> f32 {
    let amount = value.clamp(0., 1.);
    amount * amount * (3. - 2. * amount)
}

pub(super) fn mix(base: u32, ink: u32, amount: f32) -> u32 {
    let weight = (amount.clamp(0., 1.) * 256.).round() as u32;
    let blend = |mask| (((base & mask) * (256 - weight) + (ink & mask) * weight) >> 8) & mask;
    blend(0xff00ff) | blend(0xff00)
}

fn alpha(color: u32, coverage: f32) -> u32 {
    let opacity = coverage.clamp(0., 1.);
    (((255. * opacity).round() as u32) << 24) | mix(0, color, opacity)
}

pub(super) fn distance(horizontal: f32, vertical: f32, radius: f32) -> f32 {
    let across = radius - horizontal;
    let down = radius - vertical;
    if across <= 0. || down <= 0. {
        -horizontal.min(vertical)
    } else {
        (across * across + down * down).sqrt() - radius
    }
}

/// The capsule's edge as one line, clockwise from the top left.
pub(super) struct Outline {
    width: f32,
    height: f32,
    radius: f32,
    inset: f32,
    across: f32,
    down: f32,
    turn: f32,
    pub half: f32,
}

impl Outline {
    pub fn new(width: f32, height: f32, radius: f32, inset: f32) -> Self {
        let radius = radius.min(width.min(height) * 0.5).max(inset + 0.1);
        let (across, down) = (width - 2. * radius, height - 2. * radius);
        let turn = (radius - inset) * FRAC_PI_2;
        Self {
            width,
            height,
            radius,
            inset,
            across,
            down,
            turn,
            half: across + down + 2. * turn,
        }
    }

    pub fn tail(&self) -> f32 {
        (self.half * 0.42).min(150.)
    }

    /// Where the part `behind` the head of a light is, once that has gone `phase` of the way
    /// round, and how bright.
    pub fn head(&self, phase: f32, behind: f32) -> Option<([f32; 2], f32)> {
        let length = phase * (2. * self.half + self.tail()) - behind.min(self.tail() * 0.7);
        let along = length / (2. * self.half);
        (0. ..=1.).contains(&along).then(|| {
            let (x, y) = self.at(length);
            ([x, y], smooth(along / 0.12) * smooth((1. - along) / 0.12))
        })
    }

    pub fn at(&self, length: f32) -> (f32, f32) {
        let Self {
            width,
            height,
            radius,
            inset,
            across,
            down,
            turn,
            half,
        } = *self;
        let distance = length.rem_euclid(half * 2.);
        let local = distance % half;
        let (horizontal, vertical) = if local < across {
            (radius + local, inset)
        } else if local < across + turn {
            let (sine, cosine) = ((local - across) / (radius - inset)).sin_cos();
            (
                width - radius + (radius - inset) * sine,
                radius - (radius - inset) * cosine,
            )
        } else if local < across + turn + down {
            (width - inset, radius + local - across - turn)
        } else {
            let (sine, cosine) = ((local - across - turn - down) / (radius - inset)).sin_cos();
            (
                width - radius + (radius - inset) * cosine,
                height - radius + (radius - inset) * sine,
            )
        };
        if distance < half {
            (horizontal, vertical)
        } else {
            (width - horizontal, height - vertical)
        }
    }
}

pub struct Canvas<'pixels> {
    pub pixels: &'pixels mut [u32],
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    pub opacity: f32,
    /// Rows to move everything drawn from here on down.
    pub shift: i32,
}

impl<'pixels> Canvas<'pixels> {
    pub fn new(pixels: &'pixels mut [u32], width: i32, height: i32, scale: f64) -> Self {
        debug_assert_eq!(pixels.len(), width as usize * height as usize);
        Self {
            pixels,
            width,
            height,
            scale: scale as f32,
            opacity: 1.,
            shift: 0,
        }
    }

    pub fn body(&mut self, radius: f32) {
        let width = self.width;
        let height = self.height;
        let radius = (radius * self.scale).min(width.min(height) as f32 * 0.5);
        let corner = radius.ceil() as i32;
        let rim = (self.scale * 0.72).max(1.);
        for (index, row) in self.pixels.chunks_exact_mut(width as usize).enumerate() {
            let vertical = (index as i32).min(height - 1 - index as i32) as f32 + 0.5;
            let paint = |depth: f32| {
                let edge = (depth + rim + 0.5).clamp(0., 1.) * 0.1;
                alpha(mix(BLACK, WHITE, edge), 0.5 - depth)
            };
            row.fill(paint(-vertical));
            let inset = if vertical < radius {
                corner
            } else {
                rim.ceil() as i32
            };
            for column in 0..inset.min((width + 1) / 2) {
                let depth = distance(column as f32 + 0.5, vertical, radius);
                let color = paint(depth);
                row[column as usize] = color;
                row[(width - 1 - column) as usize] = color;
            }
        }
    }

    pub fn shadow(&mut self, radius: f32, margin: i32) {
        let width = self.width;
        let height = self.height;
        let scale = self.scale;
        let radius = (radius * scale).min(width.min(height) as f32 * 0.5 - margin as f32);
        let inset = (margin + radius.ceil() as i32).min((width + 1) / 2);
        for (index, row) in self.pixels.chunks_exact_mut(width as usize).enumerate() {
            let down = index as f32 + 0.5;
            let vertical =
                |shift: f32| (down - shift).min(height as f32 - down + shift) - margin as f32;
            let ambient = vertical(3.5 * scale);
            let cold = vertical(1.5 * scale);
            let shade = |horizontal| {
                let falloff = |down, spread| {
                    let depth = distance(horizontal, down, radius) / scale;
                    smooth(0.66 - depth / spread).powi(2)
                };
                let neutral = 0.29 * falloff(ambient, 22.);
                let transmitted = 0.085 * falloff(cold, 11.);
                let total = neutral + transmitted;
                alpha(
                    mix(0x020305, 0x5f4d28, transmitted / total.max(0.001)),
                    total,
                )
            };
            row.fill(shade(radius));
            for column in 0..inset {
                let color = shade(column as f32 + 0.5 - margin as f32);
                row[column as usize] = color;
                row[(width - 1 - column) as usize] = color;
            }
        }
    }

    pub fn ink(&mut self, column: i32, row: i32, color: u32, coverage: f32) {
        let row = row + self.shift;
        if column < 0 || row < 0 || column >= self.width || row >= self.height || coverage <= 0. {
            return;
        }
        let pixel = &mut self.pixels[row as usize * self.width as usize + column as usize];
        if *pixel >> 24 == 255 {
            *pixel = 0xff000000 | mix(*pixel, color, coverage.min(1.) * self.opacity);
        }
    }

    /// Like `ink`, but also on the soft pixels of the outline.
    fn rim(&mut self, column: i32, row: i32, color: u32, coverage: f32) {
        let pixel = &mut self.pixels[(row * self.width + column) as usize];
        let alpha = *pixel >> 24;
        if alpha > 0 {
            let ink = mix(0, color, alpha as f32 / 255.);
            *pixel = alpha << 24 | mix(*pixel & 0xffffff, ink, coverage);
        }
    }

    pub fn line(&mut self, path: [f32; 4], weight: f32, color: u32, opacity: f32) {
        let [left, top, right, bottom] = path.map(|value| value * self.scale);
        let across = right - left;
        let down = bottom - top;
        let squared = (across * across + down * down).max(0.0001);
        let extent = weight * self.scale * 0.5 + 0.5;
        for row in
            (top.min(bottom) - extent).floor() as i32..(top.max(bottom) + extent).ceil() as i32
        {
            for column in
                (left.min(right) - extent).floor() as i32..(left.max(right) + extent).ceil() as i32
            {
                let horizontal = column as f32 + 0.5 - left;
                let vertical = row as f32 + 0.5 - top;
                let along = ((horizontal * across + vertical * down) / squared).clamp(0., 1.);
                let distance = ((horizontal - across * along).powi(2)
                    + (vertical - down * along).powi(2))
                .sqrt();
                self.ink(column, row, color, (extent - distance).min(1.) * opacity);
            }
        }
    }

    pub fn ring(&mut self, center: [f32; 2], radius: f32, weight: f32, color: u32) {
        let [horizontal, vertical] = center.map(|value| value * self.scale);
        let radius = radius * self.scale;
        let stroke = weight * self.scale * 0.5 + 0.5;
        let extent = radius + stroke;
        for row in (vertical - extent).floor() as i32..(vertical + extent).ceil() as i32 {
            for column in (horizontal - extent).floor() as i32..(horizontal + extent).ceil() as i32
            {
                let distance = ((column as f32 + 0.5 - horizontal).powi(2)
                    + (row as f32 + 0.5 - vertical).powi(2))
                .sqrt();
                self.ink(column, row, color, stroke - (distance - radius).abs());
            }
        }
    }

    pub fn highlight(&mut self, area: [i32; 4], strength: f32) {
        self.tint(area, WHITE, strength);
    }

    pub fn tint(&mut self, area: [i32; 4], color: u32, strength: f32) {
        let [left, top, right, bottom] =
            area.map(|value| (value as f32 * self.scale).round() as i32);
        let radius = 11. * self.scale;
        for row in top.max(0)..bottom.min(self.height) {
            let vertical = (row - top).min(bottom - 1 - row) as f32 + 0.5;
            for column in left.max(0)..right.min(self.width) {
                let horizontal = (column - left).min(right - 1 - column) as f32 + 0.5;
                let coverage = 0.5 - distance(horizontal, vertical, radius);
                self.ink(column, row, color, coverage.min(1.) * strength);
            }
        }
    }

    fn sweep(&mut self, radius: f32, phase: f32, tone: [u32; 2]) {
        let outline = Outline::new(
            self.width as f32 / self.scale,
            self.height as f32 / self.scale,
            radius,
            1.3,
        );
        let (tail, half) = (outline.tail(), outline.half);
        let (hot, deep) = (mix(tone[0], WHITE, 0.7), tone[1]);
        let head = phase * (2. * half + tail);
        let mut previous = outline.at(head);
        for index in 1..=72 {
            let fade = index as f32 / 72.;
            let length = head - tail * fade;
            let next = outline.at(length);
            if (0. ..=2. * half).contains(&length) {
                self.line(
                    [previous.0, previous.1, next.0, next.1],
                    1.1 + 1.5 * smooth(fade * 9.) * (1. - fade),
                    mix(hot, deep, smooth(fade * 2.2)),
                    smooth(1. - fade),
                );
            }
            previous = next;
        }
    }

    /// A lit edge just inside the capsule.
    fn edge(&mut self, radius: f32, color: u32, strength: f32) {
        let (width, height) = (self.width, self.height);
        let radius = (radius * self.scale).min(width.min(height) as f32 * 0.5);
        let depth = 1.5 * self.scale;
        let corner = (radius.ceil() as i32).min((width + 1) / 2);
        for row in 0..height {
            let vertical = row.min(height - 1 - row) as f32 + 0.5;
            let lit = |away: f32| strength * smooth(1. + away / depth);
            if vertical < depth {
                for column in corner..width - corner {
                    self.rim(column, row, color, lit(-vertical));
                }
            }
            let inset = if vertical < radius { corner } else { depth.ceil() as i32 };
            for column in 0..inset.min((width + 1) / 2) {
                let away = distance(column as f32 + 0.5, vertical, radius);
                if away > -depth {
                    self.rim(column, row, color, lit(away.min(0.)));
                    self.rim(width - 1 - column, row, color, lit(away.min(0.)));
                }
            }
        }
    }

    /// The ring warming the black around it.
    pub fn ember(&mut self, center: [f32; 2], radius: f32, color: u32, strength: f32) {
        let [x, y] = center.map(|value| value * self.scale);
        let radius = radius * self.scale;
        for row in ((y - radius) as i32).max(0)..((y + radius) as i32 + 1).min(self.height) {
            for column in ((x - radius) as i32).max(0)..((x + radius) as i32 + 1).min(self.width) {
                let away = (column as f32 + 0.5 - x).powi(2) + (row as f32 + 0.5 - y).powi(2);
                let light = 1. - away / (radius * radius);
                if light > 0. {
                    self.ink(column, row, color, strength * light * light);
                }
            }
        }
    }

    /// A tick that fits a ring of `radius`, `amount` of it drawn.
    pub fn check(&mut self, center: [f32; 2], radius: f32, amount: f32, weight: f32, color: u32) {
        if amount <= 0. {
            return;
        }
        let at = |x: f32, y: f32| [center[0] + x * radius, center[1] + y * radius];
        let points = [at(-0.44, 0.03), at(-0.12, 0.35), at(0.47, -0.31)];
        // The short stroke is a third of the way.
        for (index, part) in [amount * 3., (amount * 3. - 1.) / 2.].into_iter().enumerate() {
            let [from, to] = [points[index], points[index + 1]];
            let reach = |axis: usize| from[axis] + (to[axis] - from[axis]) * part.min(1.);
            if part > 0. {
                self.line([from[0], from[1], reach(0), reach(1)], weight, color, 1.);
            }
        }
    }

    /// An arrow to the right that fits the same ring.
    pub fn arrow(&mut self, center: [f32; 2], radius: f32, amount: f32, weight: f32, color: u32) {
        if amount <= 0. {
            return;
        }
        let tip = center[0] + radius * (0.86 * amount - 0.43);
        let barb = 0.3 * radius * (2. * amount - 1.).max(0.);
        self.line([center[0] - 0.43 * radius, center[1], tip, center[1]], weight, color, 1.);
        for side in [-barb, barb] {
            self.line([tip - barb, center[1] + side, tip, center[1]], weight, color, 1.);
        }
    }

    pub fn disc(&mut self, center: [f32; 2], radius: f32, color: u32) {
        self.line([center[0], center[1], center[0], center[1]], 2. * radius, color, 1.);
    }

    /// A bell `size` high and wide on each side of `center`, hanging `swing` radians to the side.
    pub fn bell(&mut self, center: [f32; 2], size: f32, swing: f32, color: u32) {
        if size < 1. {
            return;
        }
        let (sine, cosine) = swing.sin_cos();
        // It hangs from its top; the clapper is late and swings further.
        let at = |x: f32, y: f32, more: f32| {
            let (sine, cosine) = if more > 0. { (swing * (1. + more)).sin_cos() } else { (sine, cosine) };
            let y = y + 1.;
            [center[0] + size * (x * cosine - y * sine), center[1] + size * (x * sine + y * cosine - 1.)]
        };
        let weight = (0.2 * size).max(1.25);
        let mut previous = at(-0.98, 0.52, 0.);
        let dome = (0..=8).map(|step| {
            let (sine, cosine) = (std::f32::consts::PI * step as f32 / 8.).sin_cos();
            (-0.7 * cosine, -0.22 - 0.7 * sine)
        });
        let outline = [(-0.76, 0.2)].into_iter().chain(dome).chain([(0.76, 0.2), (0.98, 0.52), (-0.98, 0.52)]);
        for (x, y) in outline {
            let next = at(x, y, 0.);
            self.line([previous[0], previous[1], next[0], next[1]], weight, color, 1.);
            previous = next;
        }
        let (from, to) = (at(-0.2, 0.93, 0.35), at(0.2, 0.93, 0.35));
        self.line([from[0], from[1], to[0], to[1]], weight, color, 1.);
    }

    /// The dial: an arc of light over a dark track, clockwise from twelve, bright at its head.
    fn dial(&mut self, center: [f32; 2], radius: f32, weight: f32, amount: f32, tone: [u32; 2]) {
        let [x, y] = center.map(|value| value * self.scale);
        let radius = radius * self.scale;
        let half = weight * 0.5 * self.scale;
        let stroke = half + 0.5;
        let extent = radius + stroke;
        let full = amount >= 0.999;
        // With nothing lit yet the track is all there is to see, so it carries more of the colour.
        let track = mix(TRACK, tone[1], 0.32 + 0.33 * (1. - amount / 0.06).max(0.));
        let angle = amount.clamp(0., 1.) * TAU;
        let (sine, cosine) = angle.sin_cos();
        for row in (y - extent).floor() as i32..(y + extent).ceil() as i32 {
            for column in (x - extent).floor() as i32..(x + extent).ceil() as i32 {
                let dx = column as f32 + 0.5 - x;
                let dy = row as f32 + 0.5 - y;
                let coverage = (stroke - ((dx * dx + dy * dy).sqrt() - radius).abs()).min(1.);
                if coverage <= 0. {
                    continue;
                }
                let theta = dx.atan2(-dy).rem_euclid(TAU);
                let (lit, along) = if full || amount > 0. && theta <= angle {
                    (1., theta / angle)
                } else if amount > 0. {
                    // Round ends, at the head and at twelve.
                    let head = ((dx - radius * sine).powi(2) + (dy + radius * cosine).powi(2)).sqrt();
                    let tail = (dx * dx + (dy + radius).powi(2)).sqrt();
                    ((stroke - head.min(tail)).clamp(0., 1.), f32::from(head < tail))
                } else {
                    (0., 0.)
                };
                let bright = mix(tone[1], tone[0], if full { 0.25 } else { along * along });
                self.ink(column, row, mix(track, bright, lit), coverage);
            }
        }
    }

    /// Everything that is light: the ring, what is inside it, the bell, and the capsule's lit edge.
    pub fn instrument(&mut self, shape: Shape, light: Light) {
        let tone = light.tone();
        if light.rim > 0. {
            self.edge(shape.radius, tone[0], light.rim);
        }
        if light.touch > 0. {
            self.edge(shape.radius, WHITE, 0.3 * light.touch);
        }
        if let Some(phase) = light.sweep {
            self.sweep(shape.radius, phase, tone);
        }
        let [x, y, size] = shape.lens;
        let center = [x, y];
        let radius = size * (1. + light.rebound + 0.08 * light.pulse);
        let weight = 3. + 0.05 * size + 0.5 * light.touch + 0.8 * light.flare;
        let ends = tone.map(|end| mix(end, WHITE, 0.45 * light.flare));
        if light.halo > 0. {
            self.ring(center, radius + 0.5 * weight + 2.4, 1.2, mix(BLACK, tone[1], 0.75 * light.halo));
        }
        self.dial(center, radius, weight, light.ring, ends);
        self.check(center, radius, light.check, 0.9 + 0.13 * radius, WHITE);
        self.arrow(center, radius, light.away, 0.8 + 0.1 * radius, WHITE);
        let [x, y, size] = shape.bell;
        let called = light.unread.is_some() || light.cue > 0.5 || light.heat > 0.5;
        let ink = mix(if called { tone[0] } else { 0x8fb4ff }, WHITE, 0.5 * light.flare);
        self.bell([x, y], size * (1. - 5. * light.check.max(light.away)).max(0.), light.swing, ink);
    }
}
