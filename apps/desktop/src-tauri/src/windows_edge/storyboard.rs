//! Drive the actual hover, reminder and acknowledgement state machines with a
//! fixed clock. Optional frame output is consumed by scripts/edge-clips.mjs.
use super::*;
use crate::windows_edge::dib::{Face, Type};
use crate::windows_edge::glow::{Cast, REACH};
use crate::windows_edge::motion::{entrance, shake};
use crate::windows_edge::raster::WHITE;
use crate::windows_edge::{model::{Held, News, FOCUS_CONTROLS}, settled::Undo};
use std::{fs, path::Path};
use windows::Win32::Graphics::Gdi::DT_LEFT;

type Waypoint = (u64, i32, i32);

fn pointer_at(path: &[Waypoint], tick: u64) -> Point {
    let Some(&(mut time, mut x, mut y)) = path.first() else {
        return Point(-600, -600);
    };
    for &(until, u, v) in &path[1..] {
        if tick < until {
            let t = tick.saturating_sub(time) as f64 / (until - time) as f64;
            let ease = t * t * (3. - 2. * t);
            return Point(
                x + (f64::from(u - x) * ease).round() as i32,
                y + (f64::from(v - y) * ease).round() as i32,
            );
        }
        (time, x, y) = (until, u, v);
    }
    Point(x, y)
}

fn sample_board(grouped: bool, urgent: bool) -> (Value, Value) {
    let (mut board, mut state) = queue();
    board["all"][0]["title"] = json!("整理本周进度");
    board["all"][1]["title"] = json!("参加产品评审");
    board["all"][1]["priority"] = json!(if urgent { "high" } else { "none" });
    if !grouped {
        board["all"][0]["reminderAt"] = Value::Null;
        state["unhandled"].as_array_mut().unwrap().pop();
    }
    board["today"]["items"] = json!([
        {"task":board["all"][1], "section":"must"},
        {"task":board["all"][0], "section":"must"}
    ]);
    (board, state)
}

fn click(surface: &mut Surface, action: Action, now: u64) {
    let action = match action {
        Action::Expand => return surface.expand(now),
        Action::Next => return surface.review(now),
        Action::Custom(..) => {
            surface.editing = true;
            return;
        }
        Action::Submit if surface.editing => {
            surface.editing = false;
            let current = surface.reminder.as_ref().unwrap();
            Action::Snooze(
                current.id.clone(),
                current.version,
                custom_minutes("17").unwrap(),
            )
        }
        Action::Postpone(id) => return surface.offer(id, now),
        Action::Undo(id) => {
            let version = surface.undo(&id).unwrap().version + 1;
            return surface.undone(&id, &json!({"id":id, "version":version, "status":"todo"}));
        }
        other => other,
    };
    let change = TaskChange::prepare(action, surface, now).unwrap();
    if let Some((fields, _)) = &change.moved {
        let title = &surface.data.tasks.iter().find(|task| task.id == change.id).unwrap().title;
        let mut task = json!({"id":change.id, "title":title, "version":change.version + 1, "status":"todo"});
        task.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        assert!(change.accept(surface, &json!({"status":200, "body":{"task":task}}), now));
        return;
    }
    let listed = surface.data.tasks.iter().find(|task| task.id == change.id).map(|task| &task.title);
    let title = surface.reminder.as_ref().map(|reminder| &reminder.title).or(listed).unwrap();
    let mut task = json!({"id":change.id, "title":title, "version": change.version+1, "status":"done"});
    if let Some(minutes) = change.minutes {
        task["status"] = json!("todo");
        task["reminderAt"] = json!(match minutes {
            10 => "2024-02-29T00:10:02.125Z",
            17 => "2024-02-29T00:17:03.125Z",
            60 => "2024-02-29T01:00:02.125Z",
            _ => unreachable!(),
        });
    }
    assert!(change.accept(surface, &json!({"status":200, "body":{"task":task}}), now));
}

// The Win32 EDIT is a separate window. Mirror its text and caret on the
// exported footer without focusing a control or touching the desktop.
fn input_sample(canvas: &mut Canvas, tick: u64) {
    let text = match tick {
        0..3040 => "",
        3040..3320 => "1",
        _ => "17",
    };
    let y = SUMMARY_HEADER + FOOTER / 2;
    Type::default().draw(
        canvas,
        [21, y - 11, SUBMIT_START, y + 11],
        text,
        15,
        Face::Text,
        WHITE,
        DT_LEFT,
    );
    let x = 22. + text.len() as f32 * 8.5;
    if tick < 3640 || tick >= 4000 {
        canvas.line([x, y as f32 - 8., x, y as f32 + 8.], 1., WHITE, 1.);
    }
}

fn save_frame(
    folder: &Path,
    name: &str,
    renderer: &mut Renderer,
    frame: Frame,
    scene: Scene,
    tick: u64,
) {
    let editing = scene.surface.editing;
    let composing = (scene.surface.mode == Mode::Compose).then_some(&scene.surface.draft);
    let bitmap = renderer.render(frame, scene, true).unwrap();
    let margin = px(REACH, frame.scale);
    let width = bitmap.width + margin * 2;
    let height = bitmap.height + margin * 2;
    if let Some(draft) = composing {
        let (w, h) = (bitmap.width, bitmap.height);
        let mut c = Canvas::new(bitmap.pixels(), w, h, frame.scale);
        let mut fonts = Type::default();
        let (label, color) = if draft.title.is_empty() {
            ("添加今日待办", 0x8d939c)
        } else {
            (draft.title.as_str(), WHITE)
        };
        fonts.draw(&mut c, quick::TITLE, label, 16, Face::Text, color, DT_LEFT);
        if draft.alert == quick::Alert::At {
            fonts.draw(
                &mut c,
                quick::CLOCK,
                &draft.clock,
                13,
                Face::Digits,
                WHITE,
                DT_LEFT,
            );
        }
    } else if editing {
        let (w, h) = (bitmap.width, bitmap.height);
        input_sample(&mut Canvas::new(bitmap.pixels(), w, h, frame.scale), tick);
    }
    // The shadow window, then the light window over it, as the compositor stacks them.
    let mut under = vec![0; (width * height) as usize];
    let inset = px(MARGIN, frame.scale);
    let (w, h) = (bitmap.width + inset * 2, bitmap.height + inset * 2);
    let mut shade = vec![0; (w * h) as usize];
    Canvas::new(&mut shade, w, h, frame.scale).shadow(frame.shape.radius, inset);
    let offset = margin - inset;
    for row in 0..h {
        let start = ((row + offset) * width + offset) as usize;
        let from = (row * w) as usize;
        under[start..start + w as usize].copy_from_slice(&shade[from..from + w as usize]);
    }
    let scaled = |pixel: u32, amount: f32| {
        [0, 8, 16, 24].into_iter().fold(0, |sum, shift| {
            sum | (((pixel >> shift & 255) as f32 * amount).round() as u32) << shift
        })
    };
    if frame.light.glow.visible() {
        let cast = Cast::new(width, height, frame.shape, frame.light);
        let mut glow = vec![0; (width * height) as usize];
        cast.paint(&mut Canvas::new(&mut glow, width, height, frame.scale));
        let alpha = cast.alpha(frame.light);
        for (below, above) in under.iter_mut().zip(glow) {
            let above = scaled(above, alpha);
            *below = above + scaled(*below, 1. - (above >> 24) as f32 / 255.);
        }
    }
    let bytes: Vec<_> = under
        .iter()
        .chain(bitmap.pixels().iter())
        .flat_map(|pixel| scaled(*pixel, frame.presence).to_le_bytes())
        .collect();
    fs::write(folder.join(format!("{name}-{tick}.bgra")), bytes).unwrap();
}

/// What a clip went through; nothing when TODOCUE_EDGE_ONLY left it out.
fn expect(stages: Vec<Mode>, wanted: &[Mode]) {
    assert!(stages.is_empty() || stages == wanted, "{stages:?}");
}

// Coordinates are relative to the center of the top edge of the bar.
fn play(name: &str, duration: u64, path: &[Waypoint], clicks: &[u64]) -> Vec<Mode> {
    let folder = std::env::var_os("TODOCUE_EDGE_CLIPS").map(std::path::PathBuf::from);
    if let Some(dir) = &folder {
        fs::create_dir_all(dir).expect("create native clip output folder");
    }
    // One clip at a time while working on it.
    if folder.is_some() && std::env::var("TODOCUE_EDGE_ONLY").is_ok_and(|only| !only.split(',').any(|one| one == name)) {
        return vec![];
    }
    let grouped = name == "reminders";
    // The last seconds before a reminder, its arrival, and how it keeps calling afterwards.
    let whole = matches!(name, "story" | "story-urgent");
    let lead = if whole { 3600 } else { 600 };
    let (mut board, state) = sample_board(grouped, matches!(name, "urgent" | "reminders" | "story-urgent"));
    let clock = name == "countdown";
    if name == "cleared" {
        board["today"]["items"].as_array_mut().unwrap().pop();
    }
    let mut surface = Surface {
        data: Snapshot::read(&board, &super::super::state(), NOW - 60_000).unwrap(),
        ..Surface::default()
    };
    let quiet = matches!(name, "hover" | "postpone" | "undo");
    if quiet {
        surface.data.next_reminder = None;
        surface.data.tasks[1].due = None;
    }
    let scale = if clock { 4. } else { 2. };
    let mut motion = Motion::default();
    let mut renderer = Renderer::default();
    let mut previous = None;
    let mut stages = vec![];
    let mut frames = vec![];
    let mut last_image = 0;
    let mut last_hover = None;
    for tick in (0..duration).step_by(20) {
        let now = if clock {
            NOW - 60_000 + (tick * 10).min(60_000)
        } else {
            NOW + tick - lead
        };
        if tick == lead && name == "error" {
            surface.flash(Mode::Error, now, 2200);
        } else if tick == lead && !quiet && !clock {
            let data = Snapshot::read(&board, &state, now).unwrap();
            let mut cue = event();
            if !grouped {
                cue["id"] = json!("r_2");
                cue["related"]["taskId"] = json!("t_2");
                cue["related"]["count"] = json!("1");
            }
            let reminder = Reminder::read(&cue, &board, &data, now).unwrap();
            surface.update(data, Some(reminder), true, now);
        }
        let cursor = pointer_at(path, tick);
        let point = Point(px(cursor.0, scale), px(cursor.1, scale));
        let over = previous.is_some_and(|frame: Frame| frame.inside(point));
        if clicks.contains(&tick) {
            let old = previous.unwrap();
            assert!(old.interactive(point), "{name} at {tick}");
            let action = surface.hit(old.local(point));
            click(&mut surface, action, now);
        }
        surface.hover(now, point, over, px(5, scale));
        let mode = surface.mode;
        motion.touch(over && mode == Mode::Bar);
        motion.tally(tick, Some(surface.data.count), true);
        if stages.last() != Some(&mode) {
            stages.push(mode);
        }
        if name == "hover" && tick < 1400 {
            assert_eq!(mode, Mode::Bar, "passing the capsule must not open it");
        }
        if grouped && tick == 5600 {
            assert_eq!(mode, Mode::Bar);
        }
        motion.gather = surface.automatic && notice_moving(&surface, now);
        let mut frame = frame_at(&surface, Placement::Top, scale, now);
        (frame.shape, frame.opacity, frame.light) =
            motion.step(tick, frame.shape, true);
        frame.bounds.width = (frame.shape.width * scale as f32).round() as i32;
        frame.bounds.height = (frame.shape.height * scale as f32).round() as i32;
        frame.bounds.left = -frame.bounds.width / 2;
        frame.bounds.top = 0;
        frame.row_minutes = surface.row_minutes(now);
        frame.overdue = mode == Mode::List && surface.data.overdue(now);
        frame.choreograph(&mut motion, &surface, now, false, true);
        if !quiet {
            frame.presence = 1.;
        }
        let aside = shake(&surface, now, false);
        let away = 28. * entrance(frame.presence);
        let hover = (matches!(mode, Mode::Summary | Mode::List) && frame.interactive(point))
            .then(|| surface.hit(frame.local(point)));
        if let Some(dir) = &folder {
            if previous != Some(frame)
                || hover != last_hover
                || clicks.contains(&tick)
                || (surface.editing && matches!(tick, 3040 | 3320 | 3640 | 4000))
            {
                let scene = Scene {
                    surface: &surface,
                    now,
                    hover: hover.as_ref(),
                    english: false,
                    pending: None,
                };
                save_frame(dir, name, &mut renderer, frame, scene, tick);
                last_image = tick;
            }
            frames.push(json!([
                last_image,
                frame.bounds.width,
                frame.bounds.height,
                cursor.0,
                cursor.1,
                clicks.contains(&tick),
                format!("{mode:?}"),
                (aside * scale as f32).round(),
                (-away * scale as f32).round()
            ]));
        }
        last_hover = hover;
        previous = Some(frame);
    }
    if let Some(dir) = folder {
        fs::write(
            dir.join(format!("{name}.json")),
            json!({
                "scale":scale, "margin":px(REACH, scale), "fps":50, "frames":frames
            })
            .to_string(),
        )
        .unwrap();
    }
    if matches!(name, "complete" | "ten" | "hour" | "custom") {
        assert!(surface.data.unhandled.is_empty());
        assert_eq!(surface.data.count, if name == "complete" { 1 } else { 2 });
    }
    if name == "cleared" {
        assert_eq!(surface.data.count, 0);
    }
    if name == "postpone" {
        assert_eq!((surface.data.count, surface.data.completed), (1, 0));
    }
    if name == "undo" {
        assert_eq!((surface.data.count, surface.data.completed), (2, 0));
        assert!(surface.settled.is_empty());
    }
    if grouped {
        assert_eq!(surface.data.unhandled.len(), 1);
        assert_eq!(surface.data.count, 1);
    }
    stages
}

#[test]
fn native_reminder_story_clips() {
    use Mode::*;
    for name in ["story", "story-urgent"] {
        expect(play(name, 15000, &[], &[]), &[Bar, Summary, Bar]);
    }
}

#[test]
fn native_interaction_clips() {
    use Mode::*;
    expect(
        play(
            "hover",
            6300,
            &[
                (0, -165, 73),
                (360, -70, 15),
                (540, 74, 15),
                (780, 132, 64),
                (980, 132, 64),
                (1320, 6, 16),
                (1920, 6, 16),
                (2240, 30, 32),
                (2580, 30, 32),
                (2920, 195, 91),
                (3640, 195, 91),
                (4000, 8, 15),
                (4240, 8, 15),
                (4620, 65, 32),
                (5000, 65, 32),
                (5320, 192, 145),
                (5700, 195, 185),
                (6000, 128, 231),
            ],
            &[4060]
        ),
        &[Bar, List, Bar, List, Bar],
    );
    // Tick the first task by mistake, and take it back from the same row.
    expect(
        play(
            "undo",
            6200,
            &[
                (0, -120, 90),
                (900, 6, 16),
                (1500, 6, 16),
                (2100, -151, 91),
                (2600, -151, 91),
                (3300, 128, 91),
                (4000, 128, 91),
                (4700, 230, 210),
            ],
            &[2300, 3700]
        ),
        &[Bar, List, Bar],
    );
    // Open the list, put the second task off until tomorrow, and see it go.
    expect(
        play(
            "postpone",
            6200,
            &[
                (0, -120, 90),
                (900, 6, 16),
                (1500, 6, 16),
                (2100, 128, 146),
                (2600, 128, 146),
                (3100, -9, 146),
                (3500, -9, 146),
                (3900, -9, 146),
                (4500, 160, 230),
            ],
            &[2300, 3600]
        ),
        &[Bar, List, Bar],
    );
    expect(play("countdown", 6380, &[], &[]), &[Bar]);
    expect(play("error", 3400, &[], &[]), &[Bar, Error, Bar]);
    for name in ["arrival", "urgent"] {
        expect(play(name, 2820, &[], &[]), &[Bar, Summary]);
    }
    expect(
        play(
            "reminders",
            15400,
            &[
                (0, 248, 170),
                (9740, 248, 170),
                (10340, 4, 16),
                (10620, 4, 16),
                (11080, 99, 24),
                (11480, 99, 24),
                (12000, -128, 112),
                (12300, -128, 112),
                (12780, -217, 162),
            ],
            &[10420, 11220, 12120]
        ),
        &[Bar, Summary, Bar, Summary, Receipt, Bar],
    );
    for (name, x) in [
        ("ten", -43),
        ("hour", 52),
        ("complete", -132),
        ("cleared", -132),
        ("custom", 140),
    ] {
        let custom = name == "custom";
        let end = if custom { 4160 } else { 2480 };
        let clicks = if custom { vec![2480, end] } else { vec![end] };
        let path = [
            (0, 242, 158),
            (1760, 242, 158),
            (2160, x, 115),
            (2580, x, 115),
            (end.max(2580) + 40, if custom { 148 } else { x }, 110),
            (end.max(2580) + 520, 234, 168),
        ];
        expect(
            play(name, end + 4400, &path, &clicks),
            &[Bar, Summary, Receipt, Bar],
        );
    }
}

// A normal list, the compact editor, and the list returned by the runtime.
#[test]
fn native_quick_add_clip() {
    let dir = std::env::var_os("TODOCUE_EDGE_CLIPS").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        fs::create_dir_all(dir).unwrap();
    }
    let mut board = board();
    board["context"] = json!({"timezone":"Asia/Shanghai"});
    let task = json!({"id":"t_1","title":"整理本周进度","status":"todo","version":1});
    board["all"] = json!([task]);
    board["today"]["items"] = json!([{"task":task,"section":"scheduled"}]);
    let mut surface = Surface {
        mode: Mode::List,
        data: Snapshot::read(&board, &super::super::state(), NOW).unwrap(),
        ..Surface::default()
    };
    let path = [
        (0, 46, 154),
        (500, -106, 144),
        (820, -106, 144),
        (1300, -150, 72),
        (1800, -150, 72),
        (2370, 124, 76),
        (2780, 124, 76),
        (3250, -18, 112),
        (3860, -18, 112),
        (4360, -28, 151),
        (4840, -28, 151),
        (5270, 35, 211),
        (6010, 35, 211),
        (6500, 115, 194),
        (6860, 115, 194),
        (7200, 167, 185),
    ];
    let mut renderer = Renderer::default();
    let mut frames = Vec::new();
    let mut previous = None;
    let mut last = 0;
    let scale = 2.;
    for tick in (0..8200u64).step_by(20) {
        let now = NOW + tick;
        let cursor = pointer_at(&path, tick);
        let local = Point(WIDTH / 2 + cursor.0, cursor.1);
        let click = matches!(tick, 620 | 2540 | 3440 | 4480 | 6660);
        if click {
            match surface.hit(local) {
                Action::NewTask => {
                    surface.mode = Mode::Compose;
                    surface.editing = true;
                }
                Action::Option(option) => surface
                    .draft
                    .choose(option, &surface.data.timezone, now)
                    .unwrap(),
                Action::Submit => {
                    let req = surface
                        .draft
                        .request(&surface.data.date, &surface.data.timezone, now)
                        .unwrap();
                    let mut saved = req.body.unwrap();
                    assert_eq!(saved["priority"], "high");
                    assert_eq!(saved["reminderAt"], "2024-03-01T01:30:00Z");
                    saved["id"] = json!("t_new");
                    saved["version"] = json!(1);
                    saved["status"] = json!("todo");
                    board["all"] = json!([saved, task]);
                    board["today"]["items"] = json!([{"task":saved,"section":"scheduled"},{"task":task,"section":"scheduled"}]);
                    surface.collapse();
                    surface.mode = Mode::List;
                    surface.draft = Draft::default();
                    surface.update(
                        Snapshot::read(&board, &super::super::state(), now).unwrap(),
                        None,
                        false,
                        now,
                    );
                }
                a => panic!("unexpected interaction: {a:?}"),
            }
        }
        match tick {
            1120 => surface.draft.set("提交".into()),
            1440 => surface.draft.set("提交评审".into()),
            1740 => surface.draft.set("提交评审材料".into()),
            5500 => surface.draft.set_clock("2024-03-01 09:30".into()),
            _ => {}
        }
        let hover = surface.hit(local);
        let frame = frame_at(&surface, Placement::Top, scale, now);
        if let Some(dir) = &dir {
            let key = (
                surface.mode,
                hover.clone(),
                surface.draft.title.clone(),
                surface.draft.clock.clone(),
            );
            if previous.as_ref() != Some(&key) || click {
                let scene = Scene {
                    surface: &surface,
                    english: false,
                    now,
                    hover: Some(&hover),
                    pending: None,
                };
                save_frame(dir, "quick", &mut renderer, frame, scene, tick);
                previous = Some(key);
                last = tick;
            }
            frames.push(json!([
                last,
                frame.bounds.width,
                frame.bounds.height,
                cursor.0,
                cursor.1,
                click
            ]));
        }
    }
    assert_eq!(surface.data.count, 2);
    assert_eq!(
        surface.data.tasks[0].reminder_label.as_deref(),
        Some("03-01 09:30")
    );
    if let Some(dir) = dir {
        fs::write(
            dir.join("quick.json"),
            json!({"scale":scale,"margin":px(REACH,scale),"fps":50,"frames":frames}).to_string(),
        )
        .unwrap();
    }
}

// Every state that a clip does not pass through, one picture each, for looking at them side by side.
#[test]
fn native_state_sheet() {
    let dir = std::env::var_os("TODOCUE_EDGE_CLIPS").map(std::path::PathBuf::from);
    if let Some(dir) = &dir {
        fs::create_dir_all(dir).unwrap();
    }
    let read = |focus: Value| {
        let (board, _) = sample_board(false, false);
        let mut state = super::super::state();
        state["quiet"] = json!(focus["paused"] == false);
        state["focus"] = focus;
        Snapshot::read(&board, &state, NOW).unwrap()
    };
    let focus = |left: u64, paused: bool| json!({"id":"f","version":1,"title":"写方案初稿","durationSeconds":1500,"remainingSeconds":left,"autoPause":true,"paused":paused});
    let bar = |data| Surface { data, ..Surface::default() };
    let list = |data| Surface { data, mode: Mode::List, ..Surface::default() };
    let center = |area: [i32; 4]| Point((area[0] + area[2]) / 2, (area[1] + area[3]) / 2);
    let nowhere = Point(-1, -1);
    let done = |mut surface: Surface| {
        let (id, version) = (surface.data.tasks[0].id.clone(), surface.data.tasks[0].version);
        surface.data.count = 3;
        click(&mut surface, Action::Complete(id, version), NOW);
        let (id, version) = (surface.data.tasks[0].id.clone(), surface.data.tasks[0].version);
        click(&mut surface, Action::Move(id, version, crate::windows_edge::postpone::When::Tomorrow), NOW);
        surface
    };
    let mut told = bar(read(Value::Null));
    told.tell(News::Focused(25), "写方案初稿".into(), None, NOW, 3600);
    let mut added = bar(read(Value::Null));
    added.tell(News::Added, "看看 example.com".into(), Undo::discard(&json!({"id":"t_9","version":1})), NOW, 4000);
    let mut ticked = bar(read(Value::Null));
    ticked.data.unhandled = vec![];
    ticked.data.count = 2;
    click(&mut ticked, Action::Expand, NOW);
    let mut held = bar(read(Value::Null));
    held.hold(Some(Held::Files(3)), NOW);
    let mut refused = bar(read(Value::Null));
    refused.flash(Mode::Error, NOW, 2000);
    refused.refused = Some(("单个文件不能超过 10 MB", "10 MB per file at most"));
    let side = [Placement::Top, Placement::Right];
    let shots: Vec<(Surface, Placement, Point)> = vec![
        (bar(read(focus(1121, false))), side[0], nowhere),
        (bar(read(focus(34, false))), side[0], nowhere),
        (bar(read(focus(700, true))), side[0], nowhere),
        (bar(read(focus(1121, false))), side[1], nowhere),
        (bar(read(focus(700, true))), side[1], nowhere),
        (list(read(focus(1121, false))), side[0], nowhere),
        (list(read(focus(1121, false))), side[0], center(FOCUS_CONTROLS[0])),
        (list(read(focus(700, true))), side[0], center(FOCUS_CONTROLS[1])),
        (done(list(read(Value::Null))), side[0], Point(300, HEADER + 27)),
        (told, side[0], nowhere),
        (added, side[0], center(crate::windows_edge::model::RECEIPT_UNDO)),
        (held, side[0], nowhere),
        (refused, side[0], nowhere),
        (ticked, side[0], nowhere),
    ];
    let now = NOW + 800;
    let (mut renderer, mut frames) = (Renderer::default(), Vec::new());
    for (index, (surface, side, point)) in shots.iter().enumerate() {
        let tick = index as u64 * 20;
        let mut frame = frame_at(surface, *side, 2., now);
        let mut motion = Motion::default();
        motion.tally(0, Some(surface.data.count), false);
        frame.row_minutes = surface.row_minutes(now);
        for pass in 0..60 {
            let (_, _, light) = motion.step(pass * 16, frame.shape, true);
            frame.light = light;
            frame.choreograph(&mut motion, surface, now, false, true);
        }
        frame.presence = 1.;
        let hover = (matches!(surface.mode, Mode::List | Mode::Receipt) && point.0 >= 0).then(|| surface.hit(*point));
        let scene = Scene { surface, now, hover: hover.as_ref(), english: false, pending: None };
        match &dir {
            Some(dir) => save_frame(dir, "states", &mut renderer, frame, scene, tick),
            None => assert!(renderer.render(frame, scene, true).is_some()),
        }
        frames.push(json!([tick, frame.bounds.width, frame.bounds.height, 0, 0, false, "", 0, 0]));
    }
    if let Some(dir) = dir {
        fs::write(dir.join("states.json"), json!({"scale":2.,"margin":px(REACH, 2.),"fps":50,"frames":frames}).to_string()).unwrap();
    }
}
