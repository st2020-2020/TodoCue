use super::{
    dib::{Dib, Face, Type},
    model::{
        header_height, Action, Bounds, Cue, Held, Mode, News, Point, Surface, Task, COMPLETE_END, FOCUS_CONTROLS, FOOTER,
        RECEIPT_UNDO, RESCHEDULE_START, ROW, ROW_LIMIT, SUBMIT_START, SUMMARY_ACTIONS, SUMMARY_CLOSE,
        SUMMARY_HEADER, SUMMARY_NEXT, WIDTH,
    },
    motion::{self, Light, Motion, Shape},
    postpone::{self, Deadline, Moved, When},
    quick::{self, Alert, OptionButton, Priority, Problem},
    raster::{mix, Canvas, CUE, DONE, MAIN, MUTED, SOFT, URGENT, WHITE},
    settled::{Outcome, Row, Settled},
};
use crate::notch_display::Placement;
use windows::Win32::Graphics::Gdi::{DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT, DT_RIGHT};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub bounds: Bounds,
    pub mode: Mode,
    pub side: Placement,
    pub scale: f64,
    pub shape: Shape,
    pub opacity: f32,
    pub title_opacity: f32,
    pub strike: f32,
    /// See `motion::stage`.
    pub reveal: f32,
    pub roll: Option<(usize, f32)>,
    /// 0–1: how far the capsule has come in from the screen edge.
    pub presence: f32,
    pub light: Light,
    pub countdown: Option<u64>,
    /// The time beside the number on the capsule.
    pub cue: Cue,
    pub overdue: bool,
    pub row_minutes: [Option<u64>; ROW_LIMIT],
    /// See `motion::settling`.
    pub settling: f32,
    /// The receipt has a way back on it.
    pub undo: bool,
}

impl Frame {
    pub fn local(self, pointer: Point) -> Point {
        Point(
            (f64::from(pointer.0 - self.bounds.left) / self.scale).floor() as i32,
            (f64::from(pointer.1 - self.bounds.top) / self.scale).floor() as i32,
        )
    }

    pub fn inside(self, pointer: Point) -> bool {
        self.bounds
            .inside(pointer, self.shape.radius * self.scale as f32)
    }

    /// Everything about this moment that does not depend on where the capsule is.
    pub fn choreograph(
        &mut self,
        motion: &mut Motion,
        surface: &Surface,
        now: u64,
        reduced: bool,
        active: bool,
    ) {
        self.reveal = motion.reveal;
        self.roll = motion.roll;
        self.presence = motion.presence;
        self.title_opacity = motion::title_opacity(surface, now, reduced);
        self.strike = motion::strike(surface, now, reduced);
        self.settling = if reduced { 1. } else { motion::settling(surface, now) };
        self.undo = surface.receipt.as_ref().is_some_and(|receipt| receipt.undo.is_some());
        self.light.illuminate(surface, now, reduced, active);
        motion.carry(&mut self.light, !reduced);
    }

    pub fn interactive(self, pointer: Point) -> bool {
        if self.mode == Mode::Receipt && !self.undo
            || self.mode == Mode::Drop
            || (self.mode == Mode::Summary
                && (self.reveal < motion::REVEALED
                    || (self.shape.width - WIDTH as f32).abs() > 1.
                    || (self.shape.height - (SUMMARY_HEADER + FOOTER) as f32).abs() > 1.))
        {
            return false;
        }
        self.inside(pointer) && (self.mode == Mode::Bar || self.opacity >= 0.95)
    }

    pub fn same_content(mut self, other: Self) -> bool {
        self.light = Light {
            heat: self.light.heat,
            ..other.light
        };
        self.presence = other.presence;
        self.bounds.left = other.bounds.left;
        self.bounds.top = other.bounds.top;
        self == other
    }

    pub fn same_shadow(self, other: Self) -> bool {
        self.bounds.width == other.bounds.width
            && self.bounds.height == other.bounds.height
            && self.shape.radius == other.shape.radius
            && self.scale == other.scale
    }
}

pub struct Scene<'data> {
    pub surface: &'data Surface,
    pub english: bool,
    pub now: u64,
    pub hover: Option<&'data Action>,
    pub pending: Option<&'data str>,
}

#[derive(Default)]
pub struct Renderer {
    bitmap: Option<Dib>,
    base: Vec<u32>,
    fonts: Type,
}

impl Renderer {
    pub fn render(&mut self, frame: Frame, scene: Scene, dirty: bool) -> Option<&mut Dib> {
        let Bounds { width, height, .. } = frame.bounds;
        let bitmap = Dib::sized(&mut self.bitmap, width, height)?;
        let size = width as usize * height as usize;
        if dirty || self.base.len() != size {
            self.base.resize(size, 0);
            let mut canvas = Canvas::new(&mut self.base, width, height, frame.scale);
            canvas.body(frame.shape.radius);
            if matches!(frame.mode, Mode::Summary | Mode::Receipt | Mode::Celebration | Mode::Drop | Mode::Error) {
                let [x, y, size] = frame.shape.lens;
                // It comes with the panel, so the capsule itself stays black.
                let open = ((frame.shape.width - 90.) / 140.).clamp(0., 1.);
                canvas.ember([x, y], 92. + size, frame.light.tone()[1], (0.15 + 0.07 * frame.light.heat) * open);
            }
            canvas.opacity = frame.opacity;
            Layout {
                frame,
                canvas,
                fonts: &mut self.fonts,
                scene,
            }
            .paint(frame);
        }
        let mut canvas = Canvas::new(bitmap.pixels(), width, height, frame.scale);
        canvas.pixels.copy_from_slice(&self.base);
        canvas.instrument(frame.shape, frame.light);
        Some(bitmap)
    }
}

fn tally(number: usize) -> String {
    if number > 99 {
        "99+".to_owned()
    } else {
        number.to_string()
    }
}

struct Layout<'pixels, 'data> {
    frame: Frame,
    canvas: Canvas<'pixels>,
    fonts: &'pixels mut Type,
    scene: Scene<'data>,
}

impl Layout<'_, '_> {
    fn label<'text>(&self, chinese: &'text str, english: &'text str) -> &'text str {
        if self.scene.english {
            english
        } else {
            chinese
        }
    }

    fn text(
        &mut self,
        area: [i32; 4],
        value: &str,
        size: i32,
        face: Face,
        color: u32,
        align: DRAW_TEXT_FORMAT,
    ) {
        self.fonts
            .draw(&mut self.canvas, area, value, size, face, color, align);
    }

    /// Draw what follows as part `index` of a panel that is opening: it rises into place a little
    /// after the part before it.
    fn part(&mut self, index: f32) {
        let amount = motion::stage(self.frame.reveal, index);
        self.canvas.opacity = self.frame.opacity * amount;
        self.canvas.shift = ((1. - amount) * 9. * self.canvas.scale).round() as i32;
    }

    fn number(&mut self, frame: Frame, value: &str) {
        let [horizontal, vertical, size] = frame.shape.reading.map(|value| value.round() as i32);
        let clock = frame.countdown.is_some();
        let half = if clock { 50 } else { 22 };
        let size = match value.len() {
            3 => size - (19 - size).clamp(0, 3),
            6.. => size - 3,
            _ => size,
        };
        if !clock {
            self.canvas.opacity = ((frame.shape.reading[2] - 7.) / 7.).clamp(0., 1.);
        }
        if size > 0 {
            let area = [
                horizontal - half,
                vertical - 20,
                horizontal + half,
                vertical + 20,
            ];
            if let Some((before, amount)) = frame.roll.filter(|_| !clock && !matches!(frame.cue, Cue::Focus { .. })) {
                // The dial turns: fewer left rolls down, more rolls up.
                let whole = self.canvas.opacity;
                let up = if before > self.scene.surface.data.count { 1. } else { -1. };
                let travel = 0.72 * size as f32 * self.canvas.scale * up;
                self.canvas.opacity = whole * (1. - 1.6 * amount).max(0.);
                self.canvas.shift = (travel * amount).round() as i32;
                self.text(area, &tally(before), size, Face::Digits, WHITE, DT_CENTER);
                self.canvas.opacity = whole * (1.6 * amount - 0.6).max(0.);
                self.canvas.shift = (travel * (amount - 1.)).round() as i32;
            }
            self.text(area, value, size, Face::Digits, WHITE, DT_CENTER);
            self.canvas.shift = 0;
        }
        self.canvas.opacity = frame.opacity;
    }

    fn paint(&mut self, frame: Frame) {
        let data = &self.scene.surface.data;
        let count = if !data.loaded() {
            "--".to_owned()
        } else {
            tally(data.count)
        };
        let reading = match (frame.countdown, frame.cue) {
            (Some(left), _) if left >= 6000 => format!("{}:{:02}", left / 3600, left / 60 % 60),
            (Some(left), _) => format!("{:02}:{:02}", left / 60, left % 60),
            (None, Cue::Focus { left, .. }) if frame.mode == Mode::Bar => left.to_string(),
            _ => count,
        };
        // Under the pointer the clock of a focus session makes way for its buttons.
        let controls = frame.countdown.is_some()
            && matches!(self.scene.hover, Some(Action::Drag | Action::FocusToggle | Action::FocusFinish));
        if matches!(
            frame.mode,
            Mode::Bar | Mode::List | Mode::Summary | Mode::Receipt
        ) && !controls
        {
            self.number(frame, &reading);
        }
        match frame.mode {
            Mode::Bar => self.cue(frame),
            Mode::List => self.list(frame),
            Mode::Compose => self.composer(),
            Mode::Summary => self.summary(),
            Mode::Receipt => self.receipt(frame),
            Mode::Celebration | Mode::Drop | Mode::Error => {
                let files;
                let title = match (frame.mode, self.scene.surface.held) {
                    (Mode::Celebration, _) => self.label("今天已全部完成", "All done today"),
                    (Mode::Error, _) => {
                        let (chinese, english) = self.scene.surface.refused.unwrap_or(("操作失败，请重试", "Failed. Try again."));
                        self.label(chinese, english)
                    }
                    (_, Some(Held::Files(count))) if count > 1 => {
                        files = if self.scene.english { format!("Drop {count} files for today") } else { format!("松手，带上 {count} 个文件") };
                        &files
                    }
                    (_, Some(Held::Files(_))) => self.label("松手，带着文件加到今天", "Drop to add with the file"),
                    (_, Some(Held::Link)) => self.label("松手，今天看这个链接", "Drop to read it today"),
                    (_, Some(Held::Lines)) => self.label("松手，逐条整理", "Drop to sort the lines"),
                    _ => self.label("松手，加到今天", "Drop to add to today"),
                };
                if frame.mode == Mode::Drop {
                    let [x, y, _] = frame.shape.lens;
                    self.canvas.line([x - 3.6, y, x + 3.6, y], 1.7, WHITE, 1.);
                    self.canvas.line([x, y - 3.6, x, y + 3.6], 1.7, WHITE, 1.);
                }
                self.text([49, 0, 224, 52], title, 14, Face::Title, WHITE, DT_LEFT);
            }
        }
    }

    /// The capsule's second half: a thin line, the bell (which is light), and the time.
    fn cue(&mut self, frame: Frame) {
        if let Cue::Focus { seconds, paused, .. } = frame.cue {
            return self.focus(frame, seconds, paused);
        }
        let Some([left, right]) = frame.cue.parts() else {
            return;
        };
        let ink = match frame.cue {
            Cue::Waiting(_) if frame.light.heat > 0.5 => 0xffb3aa,
            Cue::Waiting(_) => 0xffd98f,
            Cue::Seconds(_) => WHITE,
            _ => 0xc3d0e6,
        };
        if matches!(frame.side, Placement::Left | Placement::Right) {
            self.canvas.line([10., 58., 22., 58.], 1., WHITE, 0.2);
            self.text([0, 79, 32, 93], &format!("{left:02}"), 12, Face::Digits, ink, DT_CENTER);
            self.text([0, 91, 32, 105], &format!("{right:02}"), 12, Face::Digits, ink, DT_CENTER);
        } else {
            self.canvas.line([57., 10.5, 57., 21.5], 1., WHITE, 0.2);
            let clock = match frame.cue {
                Cue::Seconds(_) => format!("{left}:{right:02}"),
                _ => format!("{left:02}:{right:02}"),
            };
            self.text([79, 0, 122, 32], &clock, 13, Face::Digits, ink, DT_LEFT);
        }
    }

    /// A focus session on the capsule: the minutes left, and inside the ring whether it runs.
    fn focus(&mut self, frame: Frame, seconds: bool, paused: bool) {
        let [x, y, _] = frame.shape.lens;
        self.mark([x, y], if paused { CUE } else { 0x9cc2ff }, paused);
        let unit = match (paused, seconds) {
            (true, _) => self.label("已暂停", "paused"),
            (false, true) => self.label("秒", "sec"),
            (false, false) => self.label("分钟", "min"),
        };
        let ink = if paused { CUE } else { MUTED };
        if matches!(frame.side, Placement::Left | Placement::Right) {
            let unit = if paused { self.label("暂停", "hold") } else { unit };
            self.text([0, 55, 32, 73], unit, 11, Face::Text, ink, DT_CENTER);
        } else {
            self.text([55, 0, 102, 32], unit, 12, Face::Text, ink, DT_LEFT);
        }
    }

    /// Two bars for something that is paused, a dot for something that runs.
    fn mark(&mut self, [x, y]: [f32; 2], ink: u32, paused: bool) {
        if paused {
            for side in [-1.7, 1.7] {
                self.canvas.line([x + side, y - 2.2, x + side, y + 2.2], 1.5, ink, 1.);
            }
        } else {
            self.canvas.disc([x, y], 2.3, ink);
        }
    }

    /// Pause or go on, and stop: where the clock was.
    fn controls(&mut self, paused: bool) {
        for (index, area) in FOCUS_CONTROLS.into_iter().enumerate() {
            let over = self.scene.hover == Some(if index == 0 { &Action::FocusToggle } else { &Action::FocusFinish });
            self.canvas.highlight(area, if over { 0.24 } else { 0.12 });
            let ink = if over { WHITE } else { SOFT };
            let (x, y) = ((area[0] + area[2]) as f32 * 0.5, (area[1] + area[3]) as f32 * 0.5);
            if index == 1 {
                for row in -3..=3 {
                    self.canvas.line([x - 3.2, y + row as f32, x + 3.2, y + row as f32], 1.1, ink, 1.);
                }
            } else if paused {
                for step in 0..=8 {
                    let across = step as f32;
                    let half = (8. - across) * 0.6;
                    self.canvas.line([x - 3.2 + across, y - half, x - 3.2 + across, y + half], 1.1, ink, 1.);
                }
            } else {
                for side in [-2.6, 2.6] {
                    self.canvas.line([x + side, y - 4., x + side, y + 4.], 2.1, ink, 1.);
                }
            }
        }
    }

    fn undo_chip(&mut self, area: [i32; 4], id: &str) {
        let over = matches!(self.scene.hover, Some(Action::Undo(task)) if task == id);
        let pending = self.scene.pending == Some(id);
        self.canvas.highlight(area, if over && !pending { 0.24 } else { 0.12 });
        let label = self.label("撤销", "Undo");
        self.text(area, label, 13, Face::Title, if pending { MUTED } else { WHITE }, DT_CENTER);
    }

    fn summary(&mut self) {
        let surface = self.scene.surface;
        let Some(current) = surface.reminder.as_ref() else {
            return;
        };
        let hover = self.scene.hover;
        let pending = self.scene.pending == Some(&current.id);
        let label = if surface.invalid_minutes {
            self.label("需填 1–43200", "Use 1–43200")
        } else if current.urgent {
            self.label("紧急提醒", "Urgent")
        } else if surface.automatic {
            self.label("到点提醒", "Reminder")
        } else {
            self.label("待处理提醒", "To review")
        };
        self.part(0.);
        let (face, ink) = if current.urgent {
            (Face::Title, mix(URGENT, WHITE, 0.35))
        } else if surface.automatic {
            (Face::Text, CUE)
        } else {
            (Face::Text, MUTED)
        };
        self.text([64, 14, 164, 40], label, 13, face, ink, DT_LEFT);
        let total = surface.data.unhandled.len();
        if total > 1 && !surface.editing {
            let selected = hover == Some(&Action::Next);
            if selected {
                self.canvas
                    .highlight([SUMMARY_NEXT, 9, SUMMARY_CLOSE, 41], 0.085);
            }
            let ink = if selected { WHITE } else { MUTED };
            let position = surface.position().unwrap_or(0) + 1;
            let page = if total < 10 {
                format!("{position} / {total}")
            } else {
                format!("{position}/{total}")
            };
            self.text(
                [SUMMARY_NEXT, 10, SUMMARY_CLOSE - 19, 40],
                &page,
                12,
                Face::Digits,
                ink,
                DT_CENTER,
            );
            self.canvas.line([300., 21., 304., 25.], 1.5, ink, 1.);
            self.canvas.line([300., 29., 304., 25.], 1.5, ink, 1.);
        }
        let closing = hover == Some(&Action::Collapse);
        if closing {
            self.canvas.highlight([318, 9, 350, 41], 0.085);
        }
        let ink = if closing { WHITE } else { MUTED };
        self.canvas.line([330., 21., 338., 29.], 1.45, ink, 1.);
        self.canvas.line([330., 29., 338., 21.], 1.45, ink, 1.);
        self.part(1.);
        self.text(
            [64, 39, 338, 70],
            &current.title,
            17,
            Face::Title,
            WHITE,
            DT_LEFT,
        );
        self.part(2.);
        if surface.editing {
            self.divider(SUMMARY_HEADER);
            self.enter_arrow(SUMMARY_HEADER);
            return;
        }
        if pending {
            self.text(
                [16, SUMMARY_HEADER, WIDTH - 16, SUMMARY_HEADER + FOOTER],
                self.label("正在处理…", "Saving…"),
                14,
                Face::Text,
                MUTED,
                DT_CENTER,
            );
            return;
        }
        let Some(buttons) = surface.summary_buttons() else {
            return;
        };
        let captions = [
            self.label("完成", "Done"),
            self.label("10 分钟后", "In 10 min"),
            self.label("1 小时后", "In 1 hour"),
            self.label("自定义", "Custom"),
        ];
        for (index, button) in buttons.iter().enumerate() {
            self.part(2.6 + 0.8 * index as f32);
            let left = SUMMARY_ACTIONS[index];
            let right = SUMMARY_ACTIONS[index + 1];
            let selected = hover == Some(button);
            let area = [left + if index == 0 { 6 } else { 3 }, SUMMARY_HEADER + 2, right - if index == 3 { 6 } else { 3 }, SUMMARY_HEADER + 36];
            let inset = if index == 0 {
                self.canvas.tint(area, if selected { mix(MAIN, WHITE, 0.16) } else { MAIN }, 1.);
                self.canvas.check([32., (SUMMARY_HEADER + 19) as f32], 9., 1., 1.9, WHITE);
                14
            } else {
                self.canvas.highlight(area, if selected { 0.2 } else { 0.11 });
                0
            };
            self.text(
                [area[0] + inset, area[1], area[2], area[3]],
                captions[index],
                13,
                if index == 0 { Face::Title } else { Face::Text },
                if selected || index == 0 { WHITE } else { SOFT },
                DT_CENTER,
            );
        }
        self.canvas.shift = 0;
    }

    fn receipt(&mut self, frame: Frame) {
        let Some(receipt) = &self.scene.surface.receipt else {
            return;
        };
        let status = match receipt.minutes {
            _ if receipt.news.is_some() => match (receipt.news.unwrap(), self.scene.english) {
                (News::Focused(minutes), false) => format!("专注了 {minutes} 分钟"),
                (News::Focused(minutes), true) => format!("{minutes} minutes of focus"),
                (News::Added, false) => "已加到今天".into(),
                (News::Added, true) => "Added to today".into(),
            },
            _ if receipt.moved.is_some() => self.put_off(receipt.moved.unwrap()),
            Some(minutes) if self.scene.english => format!("Snoozed · {minutes} min"),
            Some(minutes) => format!("已延后 {minutes} 分钟"),
            None if receipt.cleared => self.label("今天已全部完成", "All done today").to_owned(),
            None => self.label("已完成", "Done").to_owned(),
        };
        let end = if receipt.undo.is_some() { RECEIPT_UNDO[0] - 8 } else { WIDTH - 20 };
        self.text([64, 12, end, 40], &status, if self.scene.english { 14 } else { 15 }, Face::Title, WHITE, DT_LEFT);
        if let Some(undo) = &receipt.undo {
            self.undo_chip(RECEIPT_UNDO, &undo.id);
        }
        self.canvas.opacity = frame.opacity * (2. * frame.title_opacity - 1.).clamp(0., 1.);
        let title = match (receipt.title.is_empty(), receipt.news) {
            (true, Some(News::Focused(_))) => self.label("休息一下吧", "Time for a break"),
            _ => &receipt.title,
        };
        self.text(
            [64, 40, end, 70],
            title,
            14,
            Face::Title,
            WHITE,
            DT_LEFT,
        );
        if frame.strike > 0. && self.canvas.opacity > 0. {
            let width = self.fonts.width(&receipt.title, 14, Face::Text, self.canvas.scale);
            let end = 63. + (width + 2.).min(end as f32 - 63.) * frame.strike;
            self.canvas.line([63., 56., end, 56.], 1.4, SOFT, 1.);
        }
        if receipt.minutes.is_none() && receipt.news.is_none() {
            self.canvas.opacity = frame.opacity * (1. - 2. * frame.title_opacity).clamp(0., 1.);
            let left = self.scene.surface.data.count;
            let left = match (left, self.scene.english) {
                (0, false) => "一件不剩".to_owned(),
                (0, true) => "Nothing left".to_owned(),
                (_, false) => format!("今天还剩 {left} 项"),
                (_, true) => format!("{left} left today"),
            };
            self.text(
                [64, 40, end, 70],
                &left,
                14,
                Face::Text,
                MUTED,
                DT_LEFT,
            );
        }
        self.canvas.opacity = frame.opacity;
    }

    fn put_off(&self, Moved { when, clock, deadline }: Moved) -> String {
        let time = clock.map(|clock| format!("{:02}:{:02}", clock / 60, clock % 60)).unwrap_or_default();
        let status = match (when, self.scene.english) {
            (When::Later, false) => format!("{time} 再提醒你"),
            (When::Tonight, false) => format!("今晚 {time} 再提醒你"),
            (When::Tomorrow, false) => "已推迟到明天".into(),
            (When::Monday, false) => "已推迟到下周一".into(),
            (When::Later, true) => format!("Reminding you at {time}"),
            (When::Tonight, true) => format!("Reminding you tonight, {time}"),
            (When::Tomorrow, true) => "Moved to tomorrow".into(),
            (When::Monday, true) => "Moved to Monday".into(),
        };
        status + match (deadline, self.scene.english) {
            (Deadline::Fine, _) => "",
            (Deadline::Moved, false) => "，截止日顺延",
            (Deadline::Moved, true) => ", deadline too",
            (Deadline::Missed, false) => "，晚于截止日",
            (Deadline::Missed, true) => ", past deadline",
        }
    }

    /// The moments a task can be put off to, in place of its title, and three dots for any other.
    fn choices(&mut self, top: i32, id: &str, choices: &[When]) {
        let hover = self.scene.hover;
        for (index, [left, right]) in postpone::chips(choices.len()).enumerate() {
            let area = [left, top + 10, right, top + ROW - 10];
            let Some(when) = choices.get(index) else {
                let selected = matches!(hover, Some(Action::Reschedule(task)) if task == id);
                self.canvas.highlight(area, if selected { 0.24 } else { 0.12 });
                for dot in [-6., 0., 6.] {
                    self.canvas.disc([(left + right) as f32 * 0.5 + dot, (top + ROW / 2) as f32], 1.4, if selected { WHITE } else { SOFT });
                }
                continue;
            };
            let selected = matches!(hover, Some(Action::Move(task, _, picked)) if task == id && picked == when);
            if selected {
                self.canvas.tint(area, MAIN, 1.);
            } else {
                self.canvas.highlight(area, 0.12);
            }
            let label = match when {
                When::Later => self.label("晚一点", "Later"),
                When::Tonight => self.label("今晚", "Tonight"),
                When::Tomorrow => self.label("明天", "Tomorrow"),
                When::Monday => self.label("下周一", "Monday"),
            };
            self.text(area, label, 13, Face::Text, if selected { WHITE } else { SOFT }, DT_CENTER);
        }
    }

    fn list(&mut self, frame: Frame) {
        let surface = self.scene.surface;
        let data = &surface.data;
        let rows = surface.rows();
        let focus = data.focus(self.scene.now);
        let review;
        let title = match focus {
            _ if !data.unhandled.is_empty() => {
                review = format!(
                    "{} {} ›",
                    self.label("查看提醒", "Review"),
                    data.unhandled.len()
                );
                &review
            }
            Some(focus) if focus.paused => self.label("专注已暂停", "Paused"),
            Some(focus) if !focus.title.is_empty() => &focus.title,
            Some(_) => self.label("专注中", "Focus"),
            None if data.quiet => self.label("勿扰中", "Quiet mode"),
            None if data.privacy => self.label("隐私模式", "Private"),
            None if rows.is_empty() => "TodoCue",
            None if frame.overdue => self.label("今天待办 · 有逾期", "Today · Overdue"),
            None => self.label("今天待办", "Today"),
        };
        self.part(0.);
        let end = if frame.countdown.is_some() { 250 } else { 292 };
        if let Some(focus) = focus.filter(|_| frame.countdown.is_some()) {
            let [x, y, _] = frame.shape.lens;
            self.mark([x, y], if focus.paused { CUE } else { 0x9cc2ff }, focus.paused);
            if matches!(self.scene.hover, Some(Action::Drag | Action::FocusToggle | Action::FocusFinish)) {
                self.controls(focus.paused);
            }
        }
        self.text([COMPLETE_END, 7, end, 57], title, 17, Face::Title, WHITE, DT_LEFT);
        if rows.is_empty() {
            let hint = if !data.loaded() {
                self.label("桌面浮条", "Desktop edge bar")
            } else if data.privacy && data.count > 0 {
                self.label("任务标题已隐藏", "Task titles are hidden")
            } else {
                self.label("今天暂无待办", "No tasks today")
            };
            self.text([COMPLETE_END, 48, 339, 72], hint, 13, Face::Text, MUTED, DT_LEFT);
        }
        let header = header_height(rows.len());
        for (index, row) in rows.iter().enumerate() {
            self.part(1. + index as f32);
            let top = header + index as i32 * ROW;
            match row {
                Row::Open(task) => self.row(top, task, frame.row_minutes[index]),
                Row::Settled(row) => self.settled(top, row, frame.settling >= 1.),
            }
        }
        self.part(1. + rows.len() as f32);
        self.footer(header + ROW * rows.len() as i32);
        self.canvas.shift = 0;
    }

    /// A row that was just dealt with: what became of it, and the way back.
    fn settled(&mut self, top: i32, row: &Settled, still: bool) {
        let middle = (top + ROW / 2) as f32;
        let amount = motion::settled(row.since, self.scene.now, still);
        let grown = 1. - (1. - amount).powi(3);
        let end = RESCHEDULE_START - 5;
        match row.outcome {
            Outcome::Done => {
                self.canvas.disc([29., middle], 9.2 * (0.6 + 0.4 * grown), DONE);
                self.canvas.check([29., middle], 9., (1.6 * amount).min(1.), 1.9, WHITE);
                self.text([COMPLETE_END, top, end, top + ROW], &row.task.title, 14, Face::Text, MUTED, DT_LEFT);
                let width = self.fonts.width(&row.task.title, 14, Face::Text, self.canvas.scale);
                let to = COMPLETE_END as f32 + width.min((end - COMPLETE_END) as f32) * grown;
                self.canvas.line([COMPLETE_END as f32, middle + 1., to, middle + 1.], 1.3, MUTED, 1.);
            }
            Outcome::Moved(moved) => {
                self.canvas.disc([29., middle], 9.2 * (0.6 + 0.4 * grown), MAIN);
                self.canvas.arrow([29., middle], 9., (1.4 * amount).min(1.), 1.7, WHITE);
                self.text([COMPLETE_END, top + 4, end, top + 30], &row.task.title, 14, Face::Text, MUTED, DT_LEFT);
                let said = self.put_off(moved);
                self.text([COMPLETE_END, top + 28, end, top + 48], &said, 12, Face::Text, SOFT, DT_LEFT);
            }
        }
        self.undo_chip([RESCHEDULE_START + 18, top + 12, WIDTH - 18, top + ROW - 12], &row.undo.id);
    }

    fn row(&mut self, top: i32, task: &Task, minutes: Option<u64>) {
        let middle = (top + ROW / 2) as f32;
        let hover = self.scene.hover;
        let completing = matches!(hover, Some(Action::Complete(id, _)) if *id == task.id);
        let rescheduling = matches!(hover, Some(Action::Postpone(id)) if *id == task.id);
        let offered = self.scene.surface.postponing.as_ref().filter(|(id, _)| *id == task.id);
        let opening = matches!(hover, Some(Action::Task(id)) if *id == task.id);
        if completing || rescheduling || opening {
            self.canvas
                .highlight([9, top + 1, WIDTH - 9, top + ROW - 1], 0.077);
        }
        if self.scene.pending == Some(task.id.as_str()) {
            for center in [24., 29., 34.] {
                self.canvas
                    .line([center, middle, center, middle], 2.5, MUTED, 1.);
            }
        } else {
            let highlighted = completing && self.scene.pending.is_none();
            if highlighted {
                // What a click would leave there.
                self.canvas.disc([29., middle], 9.2, DONE);
                self.canvas.check([29., middle], 9., 1., 1.9, WHITE);
            } else {
                let ink = if task.priority == Priority::High { URGENT } else { MUTED };
                self.canvas.ring([29., middle], 8.5, 1.45, ink);
            }
        }
        if let Some((id, choices)) = offered.filter(|_| self.scene.pending != Some(task.id.as_str())) {
            self.choices(top, id, choices);
            return;
        }
        let overdue = minutes == Some(0);
        let due = if overdue {
            Some(self.label("已逾期", "Overdue").to_owned())
        } else {
            minutes.map(|minutes| match (minutes, self.scene.english) {
                (0..=59, true) => format!("Due in {minutes} min"),
                (0..=59, false) => format!("还有 {minutes} 分钟"),
                (_, true) => format!("Due in {}h {:02}m", minutes / 60, minutes % 60),
                (_, false) => format!("还有 {} 小时 {:02} 分钟", minutes / 60, minutes % 60),
            })
        };
        let caption = [
            due.as_deref(),
            task.priority.label(self.scene.english),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let title = if !caption.is_empty() {
            [top + 4, top + 30]
        } else {
            [top, top + ROW]
        };
        self.text(
            [COMPLETE_END, title[0], RESCHEDULE_START - 5, title[1]],
            &task.title,
            14,
            Face::Text,
            WHITE,
            DT_LEFT,
        );
        if !caption.is_empty() {
            self.text(
                [COMPLETE_END, top + 28, RESCHEDULE_START - 5, top + 48],
                &caption,
                12,
                if overdue { Face::Title } else { Face::Text },
                MUTED,
                DT_LEFT,
            );
        }
        // The right side says when it calls, and under the pointer what can be done about it.
        if completing || rescheduling || opening {
            let area = [RESCHEDULE_START + 18, top + 12, WIDTH - 18, top + ROW - 12];
            self.canvas.highlight(area, if rescheduling { 0.24 } else { 0.1 });
            let ink = if rescheduling { WHITE } else { SOFT };
            self.text(area, self.label("推迟", "Later"), 13, Face::Text, ink, DT_CENTER);
        } else if let Some(time) = &task.reminder_label {
            let right = WIDTH - 22;
            let width = self.fonts.width(time, 13, Face::Digits, self.canvas.scale);
            self.text([RESCHEDULE_START - 10, top, right, top + ROW], time, 13, Face::Digits, SOFT, DT_RIGHT);
            self.canvas.bell([right as f32 - width - 11., middle], 5.2, 0., 0x8fb4ff);
        }
    }

    fn composer(&mut self) {
        let draft = &self.scene.surface.draft;
        let hover = self.scene.hover;
        let closing = hover == Some(&Action::Cancel);
        if closing {
            self.canvas.highlight(quick::CLOSE, 0.09);
        }
        let ink = if closing { WHITE } else { MUTED };
        self.canvas.line([326., 24., 334., 32.], 1.55, ink, 1.);
        self.canvas.line([326., 32., 334., 24.], 1.55, ink, 1.);
        self.divider(52);
        for (y, zh, en) in [
            (60, "优先级", "Priority"),
            (98, "提醒", "Remind"),
            (136, "指定", "Date"),
        ] {
            self.text(
                [20, y, 75, y + 32],
                self.label(zh, en),
                13,
                Face::Text,
                MUTED,
                DT_LEFT,
            );
        }
        for button in quick::OPTIONS {
            let selected = draft.selected(button.option, &self.scene.surface.data.date);
            if button.option == OptionButton::Alert(Alert::At) && selected {
                // The actual date and time are in the native edit field.
                self.canvas
                    .line([190., 165., 337., 165.], 1.4, MAIN, 1.);
                continue;
            }
            let over = hover == Some(&Action::Option(button.option));
            let color = if selected {
                self.canvas.tint(button.area, if over { mix(MAIN, WHITE, 0.16) } else { MAIN }, 1.);
                WHITE
            } else {
                self.canvas
                    .highlight(button.area, if over { 0.135 } else { 0.052 });
                if over {
                    WHITE
                } else {
                    SOFT
                }
            };
            self.text(
                button.area,
                self.label(button.zh, button.en),
                if self.scene.english { 12 } else { 13 },
                if selected { Face::Title } else { Face::Text },
                color,
                DT_CENTER,
            );
        }
        let hint = match draft.problem {
            Some(Problem::Title) => self.label("请先输入待办标题", "Enter a task title"),
            Some(Problem::Past) => self.label("请选择将来的提醒时间", "Choose a future time"),
            Some(Problem::Format) => {
                self.label("格式应为 YYYY-MM-DD HH:mm", "Use YYYY-MM-DD HH:mm")
            }
            Some(Problem::Ambiguous) => {
                self.label("夏令时切换，请换个时间", "DST change. Pick another time")
            }
            Some(Problem::Unavailable) => self.label("时间信息暂不可用", "Time unavailable"),
            None => match draft.alert {
                Alert::Off => self.label("添加到今天 · 不提醒", "Today · No reminder"),
                Alert::Ten => self.label("10 分钟后提醒", "Remind in 10 minutes"),
                Alert::Hour => self.label("1 小时后提醒", "Remind in 1 hour"),
                Alert::Morning => self.label("明天 09:00 提醒", "Remind tomorrow at 09:00"),
                Alert::At => &self.scene.surface.data.timezone,
            },
        };
        self.text(
            [21, 177, 243, 211],
            hint,
            13,
            Face::Text,
            if draft.problem.is_some() {
                mix(URGENT, WHITE, 0.35)
            } else {
                MUTED
            },
            DT_LEFT,
        );
        self.canvas.tint(
            quick::SAVE,
            if hover == Some(&Action::Submit) { mix(MAIN, WHITE, 0.16) } else { MAIN },
            1.,
        );
        self.text(
            quick::SAVE,
            self.label("添加  ↵", "Add  ↵"),
            14,
            Face::Title,
            WHITE,
            DT_CENTER,
        );
    }

    fn divider(&mut self, top: i32) {
        self.canvas
            .line([21., top as f32, 339., top as f32], 1., WHITE, 0.115);
    }

    fn enter_arrow(&mut self, top: i32) {
        let middle = (top + FOOTER / 2) as f32;
        if self.scene.hover == Some(&Action::Submit) {
            self.canvas
                .highlight([SUBMIT_START, top + 6, WIDTH - 10, top + FOOTER - 7], 0.08);
        }
        for segment in [
            [334., middle - 6., 334., middle + 2.],
            [334., middle + 2., 320., middle + 2.],
            [320., middle + 2., 325., middle - 3.],
            [320., middle + 2., 325., middle + 7.],
        ] {
            self.canvas.line(segment, 1.65, WHITE, 1.);
        }
    }

    fn footer(&mut self, top: i32) {
        let adding = self.scene.hover == Some(&Action::NewTask);
        let opening = self.scene.hover == Some(&Action::Open);
        let middle = (top + FOOTER / 2) as f32;
        let (split, bottom) = (WIDTH / 2, top + FOOTER - 14);
        self.canvas.highlight([14, top + 2, split - 4, bottom], if adding { 0.2 } else { 0.11 });
        self.canvas.tint([split + 4, top + 2, WIDTH - 14, bottom], if opening { mix(MAIN, WHITE, 0.16) } else { MAIN }, 1.);
        let middle = middle - 6.;
        let ink = if adding { WHITE } else { SOFT };
        self.canvas.line([53., middle, 63., middle], 1.6, ink, 1.);
        self.canvas.line([58., middle - 5., 58., middle + 5.], 1.6, ink, 1.);
        self.text([72, top + 2, split - 4, bottom], self.label("添加待办", "Add task"), 13, Face::Text, ink, DT_LEFT);
        self.text([split + 4, top + 2, WIDTH - 14, bottom], self.label("打开面板", "Open panel"), 13, Face::Title, WHITE, DT_CENTER);
    }
}
