use super::{
    glow::Glow,
    raster::mix,
    model::{Bounds, Dock, Mode, News, Point, Surface, FOOTER, SUMMARY_HEADER, WIDTH},
};
use crate::notch_display::Placement;
use std::f32::consts::TAU;

const SETTLE_MS: u64 = 320;
const CYCLE_MS: u64 = 5000;
const GATHER_MS: u64 = 96;
const ENTER_MS: u64 = 420;
const ROLL_MS: u64 = 420;
/// One "call" of a waiting reminder: a light runs round the capsule and a ring leaves it.
const CALL_MS: u64 = 1300;
/// From when an opening panel is wide enough for text until its last part has arrived.
pub const REVEALED: f32 = 300.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    /// The ring: its centre, and how far out the middle of its stroke runs.
    pub lens: [f32; 3],
    pub reading: [f32; 3],
    /// The bell: beside the time on the capsule, inside the ring of a reminder.
    pub bell: [f32; 3],
}

impl Shape {
    pub fn new(mode: Mode, side: Placement, rows: usize, focus: bool) -> Self {
        let (width, height) = mode.size(side, rows);
        let vertical = matches!(side, Placement::Left | Placement::Right);
        let (lens, reading, bell) = match mode {
            Mode::Bar if rows > 1 && vertical => ([16., 17., 8.], [16., 42., 16.], [16., 60., 0.]),
            Mode::Bar if rows > 1 => ([17., 16., 8.], [41., 16., 16.], [58., 16., 0.]),
            Mode::Bar if vertical => ([16., 17., 8.], [16., 42., 16.], if rows > 0 { [16., 71., 5.5] } else { [16., 60., 0.] }),
            Mode::Bar => ([17., 16., 8.], [if rows > 0 { 42. } else { 44. }, 16., 16.], if rows > 0 { [70., 16., 5.5] } else { [58., 16., 0.] }),
            Mode::List if focus => ([29., 32., 9.], [301., 32., 21.], [29., 32., 0.]),
            Mode::List => ([29., 32., 9.], [324., 32., 20.], [29., 32., 0.]),
            Mode::Compose => ([28., 28., 8.], [322., 28., 0.], [28., 28., 0.]),
            Mode::Summary => ([35., 43., 16.], [316., 41., 0.], [35., 43., 8.5]),
            Mode::Receipt => ([35., 42., 16.], [319., 42., 0.], [35., 42., 8.5]),
            Mode::Celebration | Mode::Drop | Mode::Error => ([28., 26., 9.5], [206., 26., 0.], [28., 26., 0.]),
        };
        Self {
            width: width as f32,
            height: height as f32,
            radius: mode.radius() as f32,
            lens,
            reading,
            bell,
        }
    }

    fn interpolate(self, next: Shape, amount: f32) -> Shape {
        if amount == 1. {
            return next;
        }
        let mix = |start: f32, end: f32| start + (end - start) * amount;
        Shape {
            width: mix(self.width, next.width),
            height: mix(self.height, next.height),
            radius: mix(self.radius, next.radius),
            lens: std::array::from_fn(|index| mix(self.lens[index], next.lens[index])),
            reading: std::array::from_fn(|index| mix(self.reading[index], next.reading[index])),
            bell: std::array::from_fn(|index| mix(self.bell[index], next.bell[index])),
        }
    }

    pub fn bounds(self, work: Bounds, dock: Dock, scale: f64) -> Bounds {
        work.anchor(
            dock,
            (self.width * scale as f32).round() as i32,
            (self.height * scale as f32).round() as i32,
            scale,
        )
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Light {
    /// How much of the ring is lit, clockwise from twelve: the time left before a reminder, what a
    /// reminder on screen has left, how long a task was put off for, or how much of today is done.
    pub ring: f32,
    /// Whose light it is. All 0 is the blue of a countdown; the day's progress runs on into teal,
    /// green is something done, amber a cue and red an urgent one.
    pub day: f32,
    pub done: f32,
    pub cue: f32,
    pub heat: f32,
    /// The last minute before a reminder, 0–1.
    pub progress: Option<f32>,
    /// A reminder nobody has dealt with, breathing between 0 and 1.
    pub unread: Option<f32>,
    /// A second ring round the first, for something urgent.
    pub halo: f32,
    pub sweep: Option<f32>,
    pub pulse: f32,
    pub rebound: f32,
    /// The ring flaring up.
    pub flare: f32,
    /// The pointer is on the capsule.
    pub touch: f32,
    /// How strongly the capsule's edge is lit.
    pub rim: f32,
    /// How much of the tick inside the ring is drawn.
    pub check: f32,
    /// How much of the arrow inside the ring is drawn: put off to another day. The bell makes way.
    pub away: f32,
    /// How far the bell hangs to the side, in radians.
    pub swing: f32,
    pub glow: Glow,
}

/// The two ends of an arc: bright at its head, deep at its start.
const BLUE: [u32; 2] = [0x9cc2ff, 0x3b7bff];
const DAY: [u32; 2] = [0x3fe6c6, 0x3b7bff];
const AMBER: [u32; 2] = [0xffdc94, 0xffa726];
const RED: [u32; 2] = [0xffa69c, 0xff4a3d];
const GREEN: [u32; 2] = [0x86efd0, 0x1fb38b];

impl Light {
    pub fn tone(&self) -> [u32; 2] {
        std::array::from_fn(|end| {
            let calm = mix(mix(BLUE[end], DAY[end], self.day), GREEN[end], self.done);
            mix(mix(calm, AMBER[end], self.cue), RED[end], self.heat)
        })
    }
}

fn ease(amount: f32) -> f32 {
    let value = amount.clamp(0., 1.);
    value * value * (3. - 2. * value)
}

fn ease_out(amount: f32) -> f32 {
    1. - (1. - amount.clamp(0., 1.)).powi(3)
}

/// Up and down once.
fn bump(amount: f32) -> f32 {
    if (0. ..=1.).contains(&amount) {
        (amount * std::f32::consts::PI).sin().max(0.)
    } else {
        0.
    }
}

fn fade(age: f32, time: f32) -> f32 {
    (-age.max(0.) / time).exp()
}

/// Two beats and a rest, for as long as something urgent is on screen.
fn heartbeat(age: f32) -> f32 {
    const PERIOD: f32 = 1500.;
    if age < 0. {
        return 0.;
    }
    let phase = age % PERIOD;
    bump(phase / 260.).max(0.78 * bump((phase - 290.) / 300.))
}

/// A bell that was struck: it swings and comes to rest.
fn ringing(age: f32, strength: f32) -> f32 {
    if age <= 0. {
        return 0.;
    }
    strength * (age * TAU / 240.).sin() * fade(age, 420.)
}

fn ripple(age: f32, time: f32, strength: f32) -> [f32; 2] {
    if (0. ..time).contains(&age) {
        [age / time, strength]
    } else {
        [0.; 2]
    }
}

/// How far a part of an opening panel has arrived; later parts have a higher index.
pub fn stage(reveal: f32, index: f32) -> f32 {
    if reveal >= REVEALED {
        1.
    } else {
        ease((reveal - 26. * index) / 132.)
    }
}

/// How long ago the current call of a waiting reminder began. Often at first, then less and less:
/// something still waiting after a quarter of an hour is known about.
fn call(surface: &Surface, now: u64) -> Option<f32> {
    let (age, urgent) = surface.data.waiting(now)?;
    if surface.mode != Mode::Bar {
        return None;
    }
    let returned = now.saturating_sub(surface.recalled);
    if returned < CALL_MS {
        return Some(returned as f32);
    }
    let period = match age {
        ..120_000 => 5_000,
        ..900_000 if urgent => 5_000,
        ..900_000 => 15_000,
        _ => 60_000,
    };
    // The first one comes just after the reminder has folded away.
    let since = (age + period - 900) % period;
    (age >= 5_900 && since < CALL_MS).then_some(since as f32)
}

/// The second that is passing, 0–1, in the last ten before a reminder.
fn second(surface: &Surface, now: u64) -> Option<f32> {
    let remaining = surface.data.remaining(now)?;
    (surface.mode == Mode::Bar && (1..=10_000).contains(&remaining))
        .then(|| (10_000 - remaining) as f32 % 1000. / 1000.)
}


/// Whether something is moving that needs every frame.
pub fn notice_moving(surface: &Surface, now: u64) -> bool {
    let age = now.saturating_sub(surface.started);
    match surface.mode {
        Mode::Summary => {
            let urgent = surface.reminder.as_ref().is_some_and(|item| item.urgent);
            surface.automatic
                && (age <= 1300 || urgent && age.saturating_sub(188) % 1500 < 600)
        }
        Mode::Receipt => age <= if surface.receipt.as_ref().is_some_and(|r| r.cleared) { 1400 } else { 900 },
        Mode::Celebration => age <= 1400,
        Mode::Error => age <= 600,
        Mode::Bar => call(surface, now).is_some() || second(surface, now).is_some(),
        Mode::List => settling(surface, now) < 1.,
        Mode::Drop => age <= 700,
        _ => false,
    }
}

/// How far the latest row that was dealt with has come to rest.
pub fn settling(surface: &Surface, now: u64) -> f32 {
    surface.settled.iter().map(|row| settled(row.since, now, false)).fold(1., f32::min)
}

pub fn settled(since: u64, now: u64, reduced: bool) -> f32 {
    if reduced {
        1.
    } else {
        (now.saturating_sub(since) as f32 / 420.).min(1.)
    }
}

/// A line drawn through the title of a task that was completed.
pub fn strike(surface: &Surface, now: u64, reduced: bool) -> f32 {
    let done = surface.receipt.as_ref().is_some_and(|receipt| receipt.minutes.is_none() && receipt.news.is_none());
    if !done || reduced {
        return 0.;
    }
    ease_out((now.saturating_sub(surface.started) as f32 - 60.) / 240.)
}

pub fn title_opacity(surface: &Surface, now: u64, reduced: bool) -> f32 {
    if !surface
        .receipt
        .as_ref()
        .is_some_and(|receipt| receipt.minutes.is_none() && receipt.news.is_none())
    {
        return 1.;
    }
    if reduced {
        return 0.;
    }
    1. - ease((now.saturating_sub(surface.started) as f32 - 300.) / 240.)
}

/// How far to the side the surface is, in logical pixels, while it shakes its head at a failure.
pub fn shake(surface: &Surface, now: u64, reduced: bool) -> f32 {
    let age = now.saturating_sub(surface.started) as f32;
    if surface.mode != Mode::Error || reduced || age > 600. {
        return 0.;
    }
    7. * (age * TAU / 150.).sin() * fade(age, 130.)
}

impl Light {
    pub fn illuminate(&mut self, surface: &Surface, now: u64, reduced: bool, active: bool) {
        let data = &surface.data;
        let waiting = data.waiting(now);
        let urgent = |yes: bool| if yes { 1. } else { 0. };
        if matches!(surface.mode, Mode::Bar | Mode::List | Mode::Compose) {
            self.heat = urgent(waiting.is_some_and(|(_, urgent)| urgent));
            self.progress = data.progress(now).map(|value| {
                if reduced || !active {
                    (value * 60.).floor() / 60.
                } else {
                    value
                }
            });
            if waiting.is_some() {
                self.ring = 1.;
                self.cue = 1.;
                let breath = if !reduced {
                    let phase = (now % CYCLE_MS) as f32 * TAU / CYCLE_MS as f32;
                    0.5 - 0.5 * phase.cos()
                } else {
                    0.7
                };
                self.unread = Some(breath);
                self.halo = self.heat * (0.55 + 0.45 * breath);
            } else if let Some(progress) = self.progress {
                // The last minute has the whole ring to itself. Half way it turns amber: all at once,
                // because blue on its slow way to amber is grey.
                self.ring = 1. - progress;
                self.cue = f32::from(progress >= 0.5);
            } else if let Some(left) = data.focusing(now) {
                self.ring = left;
            } else if let Some(hour) = data.hour(now) {
                self.ring = hour;
            } else if let Some(done) = data.done() {
                self.ring = done;
                self.day = 1.;
                self.done = f32::from(done == 1.);
                self.check = f32::from(done == 1. && surface.mode == Mode::Bar);
            }
        }
        let age = now.saturating_sub(surface.started) as f32;
        match surface.mode {
            Mode::Bar => self.resting(surface, now, reduced),
            Mode::List if waiting.is_some() => self.glow.level = 0.3,
            Mode::List | Mode::Compose => {}
            Mode::Summary => {
                self.heat = urgent(surface.reminder.as_ref().is_some_and(|item| item.urgent));
                self.reminding(surface, now, age, reduced);
            }
            Mode::Receipt => self.answering(surface, age, reduced),
            Mode::Celebration => self.clearing(age, reduced),
            Mode::Drop => {
                // It opens up for what is held over it.
                self.ring = 1.;
                self.rim = 0.8;
                self.glow.level = 0.55;
                if !reduced {
                    self.flare = 0.6 * fade(age, 240.);
                    self.glow.ripples[0] = ripple(age, 700., 0.6);
                }
            }
            Mode::Error => {
                self.ring = 1.;
                self.heat = 1.;
                self.rim = 0.7 * fade(age, 500.);
                self.glow.level = if reduced { 0.4 } else { 0.25 + 0.75 * fade(age, 380.) };
            }
        }
    }

    /// The capsule: quiet, counting down to a reminder, or holding one nobody has dealt with.
    fn resting(&mut self, surface: &Surface, now: u64, reduced: bool) {
        if let Some(breath) = self.unread {
            self.glow.level = 0.42 + 0.3 * breath;
            self.rim = 0.3 + 0.3 * breath;
            if let Some(age) = call(surface, now).filter(|_| !reduced) {
                let struck = fade(age, 420.);
                self.glow.level += (1. - self.glow.level) * struck;
                self.glow.ripples = [
                    ripple(age, 950., 0.8),
                    ripple(age - 190., 950., 0.5 * self.heat),
                ];
                self.sweep = Some((age - 40.) / 1150.).filter(|at| (0. ..=1.).contains(at)).map(ease);
                self.pulse = bump(age / 300.).max(self.heat * 0.8 * bump((age - 290.) / 300.));
                self.flare = fade(age, 260.);
                self.swing = ringing(age, 0.5);
            }
        } else if let Some(progress) = self.progress {
            self.glow.level = 0.08 + 0.42 * progress * progress;
            self.rim = 0.4 * progress * progress;
            if let Some(passed) = second(surface, now).filter(|_| !reduced) {
                let beat = bump(passed / 0.42);
                self.pulse = 0.5 * beat;
                self.flare = 0.6 * beat;
                self.glow.level += 0.3 * beat;
            }
        }
    }

    /// A reminder on screen. The capsule draws in, the ring closes and lights up, and the panel
    /// unfolds in the light it sends out. Then the ring runs down with the reminder's time.
    fn reminding(&mut self, surface: &Surface, now: u64, age: f32, reduced: bool) {
        self.cue = 1.;
        self.halo = 0.7 * self.heat;
        self.ring = surface.life(now).filter(|_| !reduced).unwrap_or(1.);
        if reduced || !surface.automatic {
            self.glow.level = 0.4;
            self.rim = 0.3;
        } else {
            let released = age - GATHER_MS as f32;
            let rest = if self.heat > 0. {
                let beat = heartbeat(age - 188.);
                self.pulse = beat;
                self.flare = 0.7 * beat;
                self.halo = 0.6 + 0.4 * beat;
                0.44 + 0.5 * beat
            } else {
                self.pulse = bump((age - 188.) / 260.);
                0.5 - 0.12 * ((age - 1200.).max(0.) * TAU / 2600.).sin()
            };
            let drawn = (age / GATHER_MS as f32).clamp(0., 1.);
            let struck = drawn * drawn * fade(released - 120., 380.);
            self.swing = ringing(age - 150., 0.55) + 0.8 * ringing(age - 1500., 0.4);
            self.glow.level = rest * drawn + (1. - rest * drawn) * struck;
            self.glow.ripples = [ripple(released, 1000., 0.95), ripple(released - 170., 1000., 0.55)];
            self.flare = self.flare.max(drawn * fade(released, 260.));
            self.rim = 0.2 + 0.7 * self.glow.level;
            self.sweep = Some((age - 210.) / 980.).filter(|at| (0. ..=1.).contains(at)).map(ease);
        }
    }

    /// What the ring says once a reminder was completed or put off.
    fn answering(&mut self, surface: &Surface, age: f32, reduced: bool) {
        let Some(receipt) = &surface.receipt else { return };
        if let Some(minutes) = receipt.minutes {
            // Put off: a new countdown is wound up, as far round as it will take.
            let hour = (minutes as f32 / 60.).min(1.);
            self.ring = hour * if reduced { 1. } else { ease_out((age - 80.) / 620.) };
            self.glow.level = if reduced { 0. } else { 0.55 * fade(age, 420.) };
            if receipt.moved.is_some_and(|moved| moved.leaves()) {
                self.away = if reduced { 1. } else { ease_out(age / 380.) };
            }
        } else if receipt.cleared || matches!(receipt.news, Some(News::Focused(_))) {
            self.clearing(age, reduced);
        } else {
            self.checked(age, reduced);
            self.glow.level = if reduced { 0. } else { 0.9 * fade(age, 420.) };
        }
    }

    fn checked(&mut self, age: f32, reduced: bool) {
        self.done = 1.;
        self.ring = if reduced { 1. } else { ease_out(age / 260.) };
        self.check = if reduced { 1. } else { ease_out((age - 130.) / 300.) };
        if !reduced {
            let time = (age - 130.).max(0.) / 1000.;
            self.rebound = -0.2 * (-9. * time).exp() * (24. * time).sin();
            self.glow.ripples[0] = ripple(age - 130., 850., 0.75);
        }
    }

    /// Nothing left today: the light goes all the way round.
    fn clearing(&mut self, age: f32, reduced: bool) {
        self.checked(age, reduced);
        if reduced {
            self.glow.level = 0.35;
            return;
        }
        self.sweep = Some((age - 160.) / 1100.).filter(|at| (0. ..=1.).contains(at)).map(ease);
        self.glow.ripples[1] = ripple(age - 300., 1000., 0.6);
        self.glow.level = 0.2 + 0.8 * fade(age - 200., 700.);
        self.rim = 0.8 * fade(age - 300., 700.);
    }
}

#[derive(Default)]
pub struct Motion {
    start: Option<Shape>,
    target: Option<Shape>,
    started: u64,
    previous: Option<u64>,
    /// The light last shown: the next one starts from it.
    shown: Light,
    /// Since the frame before, in milliseconds.
    passed: f32,
    pub gather: bool,
    delay: u64,
    pub moving: bool,
    /// The panel is opening, so its parts arrive one after another.
    opening: bool,
    /// See `stage`.
    pub reveal: f32,
    touch: f32,
    count: Option<(usize, usize, u64)>,
    /// The number before this one and how far the new one has rolled in.
    pub roll: Option<(usize, f32)>,
    entered: Option<u64>,
    /// 0–1: the capsule coming in from the screen edge.
    pub presence: f32,
    touched: bool,
}

fn expansion(age: u64, delay: u64) -> f32 {
    if delay == 0 {
        return spring(age);
    }
    const GATHER: f32 = 0.014;
    if age < delay {
        -GATHER * ease(age as f32 / delay as f32)
    } else {
        spring(age - delay) * (1. + GATHER) - GATHER
    }
}

/// How far from its place, towards the screen edge, the capsule still is: a fraction of its travel.
pub fn entrance(presence: f32) -> f32 {
    1. - ease_out(presence)
}

fn spring(elapsed: u64) -> f32 {
    if elapsed >= SETTLE_MS {
        return 1.;
    }
    let seconds = elapsed as f32 * 0.001;
    let (sine, cosine) = (16. * seconds).sin_cos();
    1. - (-22. * seconds).exp() * (cosine + 22. / 16. * sine)
}

pub struct Landing {
    pointer: Point,
    origin: Bounds,
    initial: Shape,
    destination: Bounds,
    started: u64,
}

impl Landing {
    pub fn new(
        side: Placement,
        pointer: Point,
        origin: Bounds,
        destination: Bounds,
        tick: u64,
    ) -> Self {
        Self {
            pointer,
            origin,
            initial: Shape::new(Mode::Bar, side, 0, false),
            destination,
            started: tick,
        }
    }

    pub fn frame(&self, tick: u64, target: Shape) -> Option<(Shape, Bounds)> {
        let elapsed = tick.saturating_sub(self.started);
        if elapsed >= SETTLE_MS || self.origin == self.destination {
            return None;
        }
        let amount = spring(elapsed);
        let blend = |start: i32, end: i32| {
            let distance = (end - start) as f32;
            let overshoot = (distance * (amount - 1.)).clamp(-2., 2.);
            if amount > 1. {
                end + overshoot.round() as i32
            } else {
                start + (distance * amount).round() as i32
            }
        };
        let bounds = Bounds {
            left: blend(self.origin.left, self.destination.left),
            top: blend(self.origin.top, self.destination.top),
            width: blend(self.origin.width, self.destination.width),
            height: blend(self.origin.height, self.destination.height),
        };
        let mut shape = self.initial.interpolate(target, amount);
        shape.radius = shape.width.min(shape.height) * 0.5;
        Some((shape, bounds))
    }

    pub fn matches(&self, bar: Bounds) -> bool {
        self.destination == bar
    }

    pub fn blocks_hover(&self, pointer: Point, tolerance: i32) -> bool {
        !pointer.moved(self.pointer, tolerance)
    }
}

impl Motion {
    fn age(&self, tick: u64) -> u64 {
        let elapsed = tick.saturating_sub(self.started);
        // User-initiated opens have no windup. Speed the spring and text fade
        // together so the panel doesn't sit empty or expose clipped controls.
        if self.delay == 0
            && self.start.zip(self.target).is_some_and(|(start, target)| {
                start.width < target.width && target.width == WIDTH as f32
            })
        {
            elapsed.saturating_add(elapsed / 2)
        } else {
            elapsed
        }
    }

    pub fn step(
        &mut self,
        tick: u64,
        target: Shape,
        animate: bool,
    ) -> (Shape, f32, Light) {
        if self.target != Some(target) || !animate {
            let elapsed = self.age(tick);
            self.start = if animate {
                self.start
                    .zip(self.target)
                    .map(|(start, end)| start.interpolate(end, expansion(elapsed, self.delay)))
            } else {
                None
            };
            self.target = Some(target);
            self.delay = if self.gather && self.start.is_some() {
                GATHER_MS
            } else {
                0
            };
            self.started = tick;
        }
        let start = *self.start.get_or_insert(target);
        let age = self.age(tick);
        if self.started == tick {
            self.opening = start != target && animate && expands(start, target);
        }
        let morphing = start != target && age < SETTLE_MS + self.delay;
        let shape = if morphing {
            start.interpolate(target, expansion(age, self.delay))
        } else {
            target
        };
        let expanding_panel = expands(start, target);
        self.reveal = if self.opening && animate {
            (age.saturating_sub(self.delay) as f32 - 134.).clamp(0., REVEALED)
        } else {
            REVEALED
        };
        let opacity = if morphing && expanding_panel {
            ease((age.saturating_sub(self.delay) as f32 - 134.) / 92.)
        } else if morphing && (start.width != target.width || start.lens != target.lens) {
            ease((age.saturating_sub(self.delay) as f32 - 42.) / 112.)
        } else {
            1.
        };
        let delta = self
            .previous
            .replace(tick)
            .map_or(0, |last| tick.saturating_sub(last));
        self.passed = delta.min(48) as f32;
        let goal_touch = if animate && self.touched { 1. } else { 0. };
        self.touch += (goal_touch - self.touch) * (1. - (-(delta.min(48) as f32) / 70.).exp());
        if !animate || (self.touch - goal_touch).abs() < 0.01 {
            self.touch = goal_touch;
        }
        let entered = *self.entered.get_or_insert(tick);
        self.presence = if animate {
            (tick.saturating_sub(entered) as f32 / ENTER_MS as f32).min(1.)
        } else {
            1.
        };
        self.moving = morphing
            || self.touch != goal_touch
            || self.reveal < REVEALED
            || self.presence < 1.
            || self.roll.is_some();
        let light = Light {
            touch: self.touch,
            ..Light::default()
        };
        (shape, opacity, light)
    }

    /// Start from the light that was there: the ring turns to its new place and changes colour on the
    /// way, and a tick is wiped away instead of being gone. Before the first frame it is dark and
    /// empty, so it fills as the capsule comes in.
    pub fn carry(&mut self, light: &mut Light, animate: bool) {
        if animate {
            let was = self.shown;
            let near = 1. - (-self.passed / 90.).exp();
            let mut toward = |now: &mut f32, was: f32| {
                let left = *now - was;
                if left.abs() > 0.004 {
                    *now = was + left * near;
                    self.moving = true;
                }
            };
            toward(&mut light.ring, was.ring);
            toward(&mut light.day, was.day);
            toward(&mut light.cue, was.cue);
            toward(&mut light.heat, was.heat);
            toward(&mut light.done, was.done);
            for (now, was) in [(&mut light.check, was.check), (&mut light.away, was.away)] {
                if *now < was {
                    *now = now.max(was - self.passed / 160.);
                    self.moving = true;
                }
            }
        }
        self.shown = *light;
    }

    /// The pointer is on the capsule, or not.
    pub fn touch(&mut self, over: bool) {
        self.touched = over;
    }

    /// Let a changed number roll in. The first one known just appears.
    pub fn tally(&mut self, tick: u64, value: Option<usize>, animate: bool) {
        let Some(value) = value else {
            self.count = None;
            self.roll = None;
            return;
        };
        let (current, before, since) = *self.count.get_or_insert((value, value, 0));
        if current != value {
            self.count = Some((value, current, tick));
            self.roll = animate.then_some((current, 0.));
        } else if before != value && animate && tick.saturating_sub(since) < ROLL_MS {
            self.roll = Some((before, ease_out(tick.saturating_sub(since) as f32 / ROLL_MS as f32)));
        } else {
            self.count = Some((value, value, 0));
            self.roll = None;
        }
    }
}

fn expands(start: Shape, target: Shape) -> bool {
    target.width == WIDTH as f32
        && (start.width < target.width
            || target.height == (SUMMARY_HEADER + FOOTER) as f32 && start.height < target.height)
}
