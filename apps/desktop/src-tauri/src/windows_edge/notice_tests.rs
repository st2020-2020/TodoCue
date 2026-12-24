use super::*;
use crate::windows_edge::{
    actions::{custom_minutes, TaskChange},
    motion::{notice_moving, title_opacity},
    window::Popup,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

#[path = "storyboard.rs"]
mod storyboard;

#[test]
fn delayed_review_and_completion_follow_the_native_frame_sequence() {
    let (mut board, state) = queue();
    let urgent = board["all"][1].clone();
    board["today"]["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"task":urgent,"section":"must"}));
    let mut surface = Surface {
        data: Snapshot::read(&board, &super::state(), NOW - 1200).unwrap(),
        ..Surface::default()
    };
    let mut motion = Motion::default();
    let mut renderer = Renderer::default();
    let output = std::env::var_os("TODOCUE_EDGE_MOVIE").map(std::path::PathBuf::from);
    let mut previous: Option<Frame> = None;
    let mut stages = Vec::new();
    for index in 0..=780 {
        let tick = (index * 1000 + 30) / 60;
        let now = NOW + tick - 1200;
        match tick {
            1200 => deliver(&mut surface, &board, &state, true, now),
            8500 => surface.expand(now),
            9500 => {
                let change =
                    TaskChange::prepare(surface.hit(Point(40, 108)), &surface, now).unwrap();
                let task = json!({"id":"t_2","status":"done","version":4,"title":urgent["title"]});
                assert!(change.accept(
                    &mut surface,
                    &json!({"status":200,"body":{"task":task}}),
                    now
                ));
            }
            _ => {}
        }
        surface.hover(now, Point(0, 0), false, 5);
        let mode = surface.mode;
        if stages.last() != Some(&mode) {
            stages.push(mode);
        }
        motion.gather = surface.automatic && notice_moving(&surface, now);
        let scale = 2.;
        let mut frame = frame_at(&surface, Placement::Top, scale, now);
        (frame.shape, frame.opacity, frame.light) =
            motion.step(tick, frame.shape, true);
        frame.bounds.width = (frame.shape.width * scale as f32).round() as i32;
        frame.bounds.height = (frame.shape.height * scale as f32).round() as i32;
        if frame.mode == Mode::Summary && frame.opacity > 0. {
            assert!(frame.shape.width > 346. && frame.shape.height > 130.);
        }
        frame.choreograph(&mut motion, &surface, now, false, true);
        assert!(frame.shape.width.is_finite() && frame.shape.height.is_finite());
        assert!((0. ..=1.).contains(&frame.opacity));
        if let Some(folder) = &output {
            if previous == Some(frame) && tick != 9000 {
                continue;
            }
            let hover = (9000..9500)
                .contains(&tick)
                .then(|| surface.hit(Point(40, 108)));
            let scene = Scene {
                surface: &surface,
                english: false,
                now,
                hover: hover.as_ref(),
                pending: None,
            };
            let bitmap = renderer
                .render(
                    frame,
                    scene,
                    tick == 9000 || previous.is_none_or(|old| !old.same_content(frame)),
                )
                .unwrap();
            let margin = px(MARGIN, scale);
            let width = bitmap.width + margin * 2;
            let height = bitmap.height + margin * 2;
            let mut shade = vec![0; (width * height) as usize];
            Canvas::new(&mut shade, width, height, scale).shadow(frame.shape.radius, margin);
            let file = folder.join(format!("{tick:05}-{width}x{height}.bgra"));
            let bytes: Vec<_> = shade
                .iter()
                .chain(bitmap.pixels().iter())
                .flat_map(|pixel| pixel.to_le_bytes())
                .collect();
            std::fs::write(file, bytes).unwrap();
            previous = Some(frame);
        }
    }
    assert_eq!(
        stages,
        [
            Mode::Bar,
            Mode::Summary,
            Mode::Bar,
            Mode::Summary,
            Mode::Receipt,
            Mode::Bar
        ]
    );
    assert_eq!(surface.data.count, 1);
    assert_eq!(surface.data.unhandled.len(), 1);
}

#[test]
fn summary_text_stays_hidden_until_all_buttons_fit_on_every_edge() {
    for side in [
        Placement::Top,
        Placement::Bottom,
        Placement::Left,
        Placement::Right,
    ] {
        for source in [Mode::Bar, Mode::Receipt] {
            let mut motion = Motion::default();
            let start = Shape::new(source, side, 0, false);
            motion.step(0, start, true);
            motion.gather = true;
            let summary = Shape::new(Mode::Summary, side, 0, false);
            for tick in 1..=450 {
                let (shape, opacity, _) = motion.step(tick, summary, true);
                if opacity > 0. {
                    assert!(shape.width > 346. && shape.height > 130.);
                }
                if tick >= 340 {
                    assert_eq!(opacity, 1.);
                }
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires cargo build --workspace --bins --examples in crates/, and Node for the fixture"]
async fn runtime_reminder_round_trip() {
    use crate::{
        runtime::{Connection, Request, Runtime, SseParser},
        windows_edge,
    };
    use futures_util::StreamExt;
    use std::{
        io::{BufRead, BufReader},
        os::windows::process::CommandExt,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        time::Duration,
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let started = windows_edge::now_ms();
    let mut child = Command::new("node")
        .arg(root.join("scripts/tests/fixtures/edge-runtime.mjs"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let home = PathBuf::from(line.trim());
    assert!(
        home.is_absolute()
            && home
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("todocue-native-reminders-")
    );
    let connection: Connection =
        serde_json::from_slice(&std::fs::read(home.join("connection.json")).unwrap()).unwrap();
    crate::runtime::validate_connection(&connection).unwrap();
    let runtime = Runtime::new(home);
    let mut events = reqwest::Client::new()
        .get(format!("{}/v1/events", connection.base_url))
        .bearer_auth(&connection.token)
        .header("Last-Event-ID", "0")
        .header("X-TodoCue-Desktop", "1")
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .unwrap()
        .bytes_stream();
    let mut parser = SseParser::default();
    let cue = loop {
        let bytes = events.next().await.unwrap().unwrap();
        if let Some(event) = parser
            .feed(&bytes)
            .into_iter()
            .find(|event| event["type"] == "reminder.fired")
        {
            break event;
        }
    };
    drop(events);
    assert_eq!(cue["related"]["count"], "4");
    let get = |path: &str| {
        runtime.request(Request {
            method: "GET".into(),
            path: path.to_owned(),
            body: None,
            idempotency_key: None,
        })
    };
    let mut surface = Surface::default();
    for (step, horizontal) in [40, 122, 226, 330].into_iter().enumerate() {
        let board = get("/board").await.unwrap();
        let state = get("/desktop/state").await.unwrap();
        let now = windows_edge::now_ms();
        let update = windows_edge::read(
            &board["body"],
            &state["body"],
            Some(&cue),
            step == 0,
            started,
        )
        .unwrap();
        if step == 0 {
            let stale =
                windows_edge::read(&board["body"], &state["body"], Some(&cue), true, now + 1)
                    .unwrap();
            assert!(!stale.fresh);
        }
        surface.update(update.data, update.reminder, update.fresh, now);
        if step > 0 {
            surface.collapse();
            surface.expand(now);
        }
        assert_eq!(surface.mode, Mode::Summary);
        assert_eq!(surface.data.unhandled.len(), 4 - step);
        assert_eq!(surface.reminder.as_ref().unwrap().urgent, step == 0);
        let action = match surface.hit(Point(horizontal, 110)) {
            Action::Custom(id, version) => {
                Action::Snooze(id, version, custom_minutes("17").unwrap())
            }
            action => action,
        };
        let change = TaskChange::prepare(action, &surface, now).unwrap();
        let response = runtime.request(change.request()).await.unwrap();
        assert!(change.accept(&mut surface, &response, now));
        assert_eq!(surface.mode, Mode::Receipt);
        assert_eq!(surface.data.count, 3);
        let stale = runtime.request(change.request()).await.unwrap();
        assert_eq!(stale["status"], 409);
        assert!(!change.accept(&mut surface, &stale, now));
    }
    // A day late, and put off from its row: it is planned and due tomorrow, and not today's any more.
    use crate::windows_edge::postpone::When;
    let today: jiff::civil::Date = surface.data.date.parse().unwrap();
    let (late, tomorrow) = (today.yesterday().unwrap().to_string(), today.tomorrow().unwrap().to_string());
    let added = runtime
        .request(Request {
            method: "POST".into(),
            path: "/tasks".into(),
            body: Some(json!({"title":"Edge late", "scheduledDate":late, "dueDate":late})),
            idempotency_key: None,
        })
        .await
        .unwrap();
    let task = added["body"]["task"]["id"].as_str().unwrap().to_owned();
    let now = windows_edge::now_ms();
    let board = get("/board").await.unwrap();
    surface = Surface {
        data: Snapshot::read(&board["body"], &get("/desktop/state").await.unwrap()["body"], now).unwrap(),
        mode: Mode::List,
        ..Surface::default()
    };
    assert_eq!(surface.data.count, 4);
    let version = surface.data.tasks.iter().find(|item| item.id == task).unwrap().version;
    let change = TaskChange::prepare(Action::Move(task.clone(), version, When::Tomorrow), &surface, now).unwrap();
    let response = runtime.request(change.request()).await.unwrap();
    assert!(change.accept(&mut surface, &response, now), "{response}");
    assert_eq!((surface.mode, surface.data.count), (Mode::List, 3));
    let stored = get(&format!("/tasks/{task}")).await.unwrap();
    for field in ["scheduledDate", "dueDate"] {
        assert_eq!(stored["body"]["task"][field], tomorrow);
    }
    assert_eq!(get("/board").await.unwrap()["body"]["today"]["remaining"], 3);
    assert_eq!(runtime.request(change.request()).await.unwrap()["status"], 409);
    assert_eq!(
        get("/desktop/state").await.unwrap()["body"]["unhandled"],
        json!([])
    );
    // Taken back from the same row it is a day late again, and the runtime no longer counts the move.
    assert_eq!(stored["body"]["task"]["deferrals"], 1);
    let undo = surface.undo(&task).unwrap().request();
    let response = runtime.request(undo).await.unwrap();
    assert_eq!(response["status"], 200, "{response}");
    surface.undone(&task, &response["body"]["task"]);
    assert_eq!((surface.data.count, surface.settled.len()), (4, 0));
    let stored = get(&format!("/tasks/{task}")).await.unwrap();
    for field in ["scheduledDate", "dueDate"] {
        assert_eq!(stored["body"]["task"][field], late);
    }
    assert!(stored["body"]["task"]["deferrals"].is_null());
    // Ticked by mistake, and taken back.
    let version = surface.data.tasks.iter().find(|item| item.id == task).unwrap().version;
    let change = TaskChange::prepare(Action::Complete(task.clone(), version), &surface, now).unwrap();
    let response = runtime.request(change.request()).await.unwrap();
    assert!(change.accept(&mut surface, &response, now), "{response}");
    let response = runtime.request(surface.undo(&task).unwrap().request()).await.unwrap();
    assert_eq!(response["body"]["task"]["status"], "todo", "{response}");
    surface.undone(&task, &response["body"]["task"]);
    // A focus session, paused and ended with the buttons of the bar.
    let start = Request { method: "POST".into(), path: "/focus/start".into(), body: Some(json!({"minutes":25,"taskId":task})), idempotency_key: None };
    assert_eq!(runtime.request(start).await.unwrap()["status"], 200);
    let focusing = Snapshot::read(&board["body"], &get("/desktop/state").await.unwrap()["body"], now).unwrap();
    let focus = focusing.focus.as_ref().unwrap();
    assert_eq!((focus.total, focus.version, focus.paused), (1500, 1, false));
    let body = json!({"id":focus.id,"expectedVersion":focus.version});
    let paused = runtime.request(Request { method: "POST".into(), path: "/focus/pause".into(), body: Some(body), idempotency_key: None }).await.unwrap();
    assert_eq!(paused["body"]["active"]["paused"], true);
    let body = json!({"id":focus.id,"expectedVersion":focus.version + 1});
    let ended = runtime.request(Request { method: "POST".into(), path: "/focus/finish".into(), body: Some(body), idempotency_key: None }).await.unwrap();
    assert!(ended["body"]["active"].is_null());
    // Something dropped on the capsule is a task for today, and the way back puts it in the Trash.
    use crate::windows_edge::{drop::Dropped, settled::Undo};
    let added = runtime.request(Dropped::Text("https://example.com/a".into()).request(&surface.data.date, false).unwrap()).await.unwrap();
    assert_eq!((&added["status"], &added["body"]["task"]["title"]), (&json!(201), &json!("看看 example.com")));
    let gone = runtime.request(Undo::discard(&added["body"]["task"]).unwrap().request()).await.unwrap();
    assert_eq!((&gone["status"], &gone["body"]["deleted"]), (&json!(200), &json!(true)));
    let dropped = runtime.request(Request { method: "POST".into(), path: format!("/tasks/{task}/complete"), body: Some(json!({})), idempotency_key: None }).await.unwrap();
    assert_eq!(dropped["status"], 200);
    // Use the same hit tests, draft and idempotency key as a real quick add.
    surface.mode = Mode::Compose;
    surface.editing = true;
    surface.draft.set("Review edge reminder".into());
    let zone = &surface.data.timezone;
    assert_eq!(zone, "UTC");
    for point in [Point(302, 76), Point(160, 112)] {
        let Action::Option(option) = surface.hit(point) else {
            panic!("quick add control")
        };
        surface.draft.choose(option, zone, started).unwrap();
    }
    let add = surface
        .draft
        .request(&surface.data.date, zone, started)
        .unwrap();
    let saved = runtime.request(add).await.unwrap();
    assert_eq!(saved["status"], 201);
    let task = &saved["body"]["task"];
    assert_eq!(task["priority"], "high");
    assert_eq!(task["scheduledDate"], surface.data.date);
    assert_eq!(utc_ms(&task["reminderAt"]), Some(started + 600_000));
    let duplicate = surface
        .draft
        .request(&surface.data.date, zone, started + 100)
        .unwrap();
    let retry = runtime.request(duplicate).await.unwrap();
    assert_eq!(retry["body"]["task"]["id"], task["id"]);
    let read = get(&format!("/tasks/{}", task["id"].as_str().unwrap()))
        .await
        .unwrap();
    assert_eq!(read["body"]["task"], *task);
    assert_eq!(read["body"]["reminder"]["fireAt"], task["reminderAt"]);
    assert_eq!(read["body"]["reminder"]["status"], "pending");

    // A new draft after save starts with no inherited choices. Use the actual
    // Tomorrow control, replace HH:mm as the EDIT does, and rebuild the list.
    surface.draft = Default::default();
    surface.draft.set("次日评审".into());
    for point in [Point(307, 74), Point(154, 150)] {
        let Action::Option(choice) = surface.hit(point) else {
            panic!("priority or date control")
        };
        surface.draft.choose(choice, zone, started).unwrap();
    }
    let tomorrow = surface
        .data
        .date
        .parse::<jiff::civil::Date>()
        .unwrap()
        .tomorrow()
        .unwrap();
    assert_eq!(surface.draft.clock, format!("{tomorrow} 09:00"));
    surface.draft.set_clock(format!("{tomorrow} 09:30"));
    let request = surface
        .draft
        .request(&surface.data.date, zone, started)
        .unwrap();
    assert_eq!(surface.hit(Point(294, 194)), Action::Submit);
    let response = runtime.request(request).await.unwrap();
    assert_eq!(response["status"], 201);
    let saved = &response["body"]["task"];
    assert_eq!(saved["scheduledDate"], surface.data.date);
    assert_eq!(saved["reminderAt"], format!("{tomorrow}T09:30:00.000Z"));
    let board = get("/board").await.unwrap();
    let state = get("/desktop/state").await.unwrap();
    let back = windows_edge::read(&board["body"], &state["body"], None, false, started).unwrap();
    let row = back
        .data
        .tasks
        .iter()
        .find(|row| row.id == saved["id"])
        .unwrap();
    assert_eq!(row.title, "次日评审");
    assert_eq!(row.priority.label(false), Some("紧急"));
    assert_eq!(
        row.reminder_label,
        Some(tomorrow.strftime("%m-%d 09:30").to_string())
    );
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}

fn draw_notice(surface: &Surface, side: Placement, scale: f64, age: u64, english: bool, name: &str) {
    let mut popup = Popup::default();
    popup.create().unwrap();
    let mut frame = frame_at(surface, side, scale, NOW + age);
    frame.light = light(surface, age);
    frame.title_opacity = title_opacity(surface, NOW + age, false);
    let mut renderer = Renderer::default();
    let scene = Scene {
        surface,
        english,
        now: NOW + age,
        hover: None,
        pending: None,
    };
    let bitmap = renderer.render(frame, scene, true).unwrap();
    assert!(bitmap.present(popup.hwnd, -10, 22, 1.));
    assert!(!unsafe { IsWindowVisible(popup.hwnd) }.as_bool());
    let width = bitmap.width;
    let height = bitmap.height;
    let pixels = bitmap.pixels();
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[pixels.len() - 1], 0);
    assert!(pixels.iter().any(|pixel| pixel & 255 > 226));
    if frame.mode == Mode::Summary {
        for buttons in SUMMARY_ACTIONS.windows(2) {
            let label = pixels
                .chunks_exact(width as usize)
                .skip(px(SUMMARY_HEADER + 6, scale) as usize)
                .flat_map(|row| {
                    &row[px(buttons[0], scale) as usize..px(buttons[1], scale) as usize]
                });
            assert!(label.filter(|pixel| **pixel & 255 > 115).count() > 20);
        }
    }
    if let Some(directory) = std::env::var_os("TODOCUE_EDGE_SAMPLES") {
        let file = format!("{name}-{width}x{height}.bgra");
        let bytes: Vec<_> = pixels
            .iter()
            .flat_map(|pixel| pixel.to_le_bytes())
            .collect();
        std::fs::write(std::path::Path::new(&directory).join(file), bytes).unwrap();
    }
    popup.destroy();
}

#[test]
fn windows_copies_reminder_frames_into_real_hidden_layered_windows_at_each_dpi() {
    for scale in [1., 1.25, 1.5, 2.] {
        let mut surface = arrived();
        draw_notice(&surface, Placement::Top, scale, 655, false, "urgent");
        surface.review(NOW + 1500);
        draw_notice(&surface, Placement::Top, scale, 1750, false, "review");
        surface.reminder.as_mut().unwrap().title = "Review the quarterly plan with everyone".into();
        draw_notice(&surface, Placement::Top, scale, 1750, true, "english");
        let change =
            TaskChange::prepare(surface.hit(Point(32, 110)), &surface, NOW + 1800).unwrap();
        let task = json!({"id":"t_1","status":"done","version":8,"title":"整理周报，核对本周进度"});
        assert!(change.accept(
            &mut surface,
            &json!({"status":200,"body":{"task":task}}),
            NOW + 2000
        ));
        draw_notice(&surface, Placement::Top, scale, 2150, false, "fading");
        draw_notice(&surface, Placement::Top, scale, 2700, false, "done");
        surface.collapse();
        draw_notice(&surface, Placement::Top, scale, 5100, false, "unhandled");
        draw_notice(&surface, Placement::Left, scale, 5100, false, "unhandled-side");
        surface.data.unhandled.clear();
        surface.data.next_reminder = Some(NOW + 60_000);
        draw_notice(&surface, Placement::Top, scale, 39000, false, "countdown");
        draw_notice(&surface, Placement::Left, scale, 39000, false, "countdown-side");
        for (name, count, completed) in [("morning", 5, 0), ("day", 5, 3), ("finished", 0, 8)] {
            surface.data = super::today(count, completed);
            draw_notice(&surface, Placement::Top, scale, 0, false, name);
        }
    }
}

fn queue() -> (Value, Value) {
    let mut board = board();
    let mut state = state();
    board["all"][0]["title"] = json!("整理周报，核对本周进度");
    board["today"]["items"][0]["task"] = board["all"][0].clone();
    let second = json!({"id":"t_2", "status":"todo", "priority":"high", "version":3,
        "title":"确认下午的产品评审", "reminderAt":UTC});
    board["all"].as_array_mut().unwrap().push(second);
    state["unhandled"] = json!([
        {"id":"r_2","taskId":"t_2","fireAt":UTC},
        {"id":"r_1","taskId":"t_1","fireAt":UTC}
    ]);
    (board, state)
}

fn deliver(surface: &mut Surface, board: &Value, state: &Value, fresh: bool, now: u64) {
    let data = Snapshot::read(board, state, now).unwrap();
    let reminder = Reminder::read(&event(), board, &data, now);
    surface.update(data, reminder, fresh, now);
}

fn arrived() -> Surface {
    let (board, state) = queue();
    let mut surface = Surface::default();
    deliver(&mut surface, &board, &state, true, NOW);
    surface
}

fn light(surface: &Surface, age: u64) -> Light {
    let mut light = Light::default();
    light.illuminate(surface, NOW + age, false, true);
    light
}

#[test]
fn the_ring_runs_down_clockwise_to_the_reminder_on_all_edges_even_outside_today() {
    let mut board = board();
    board["today"]["items"] = json!([]);
    let data = Snapshot::read(&board, &state(), NOW - 100_000).unwrap();
    // The hour before it runs down like a hand on a clock face; before that the ring is full.
    assert_eq!(data.hour(NOW - 3 * 3_600_000), Some(1.));
    assert_eq!(data.hour(NOW - 45 * 60_000), Some(0.75));
    assert_eq!(data.hour(NOW - 15 * 60_000), Some(0.25));
    assert_eq!(data.hour(NOW - 15 * 60_000 + 4_000), Some(179. / 720.), "steps of five seconds");
    assert_eq!(data.hour(NOW + 1), None);
    assert_eq!(data.progress(NOW - 60_001), None);
    assert_eq!(data.progress(NOW - 60_000), Some(0.));
    assert_eq!(data.progress(NOW - 30_000), Some(0.5));
    assert_eq!(data.progress(NOW), Some(1.));
    assert_eq!(data.progress(NOW + 1), None);
    for side in [
        Placement::Top,
        Placement::Bottom,
        Placement::Left,
        Placement::Right,
    ] {
        for (rows, scale) in [0, 1].into_iter().flat_map(|rows| [1., 1.25, 1.5, 2.].map(|scale| (rows, scale))) {
            let shape = Shape::new(Mode::Bar, side, rows, false);
            let width = px(shape.width as i32, scale);
            let height = px(shape.height as i32, scale);
            let [x, y, radius] = shape.lens;
            for quarter in 0..=4 {
                let mut pixels = vec![0; (width * height) as usize];
                let mut canvas = Canvas::new(&mut pixels, width, height, scale);
                canvas.body(shape.radius);
                canvas.instrument(shape, Light { ring: quarter as f32 / 4., ..Light::default() });
                for octant in 0..4 {
                    let angle = (octant as f32 + 0.5) * std::f32::consts::FRAC_PI_2;
                    let col = ((x + radius * angle.sin()) * scale as f32) as usize;
                    let row = ((y - radius * angle.cos()) * scale as f32) as usize;
                    // The lit arc is blue; the track is a dark grey.
                    let blue = canvas.pixels[row * width as usize + col] & 255;
                    assert_eq!(blue > 200, octant < quarter, "{side:?} {scale} {quarter} {octant}");
                }
            }
        }
    }
}

#[test]
fn the_capsule_says_when_the_next_reminder_is_then_counts_seconds_then_what_is_waiting() {
    let mut surface = Surface { data: Snapshot::read(&super::board(), &state(), NOW - 7_200_000).unwrap(), ..Surface::default() };
    let next = surface.data.cue(NOW - 7_200_000);
    let Cue::Next(minute) = next else { panic!("{next:?}") };
    assert!(minute < 24 * 60);
    assert_eq!(surface.data.cue(NOW - 60_001), next);
    assert_eq!(surface.data.cue(NOW - 60_000), Cue::Seconds(60));
    assert_eq!(surface.data.cue(NOW - 60_000).parts(), Some([1, 0]));
    assert_eq!(surface.data.cue(NOW - 41_500).parts(), Some([0, 42]));
    assert_eq!(surface.data.cue(NOW + 1), Cue::None);
    // Tomorrow's reminder has no place on today's capsule.
    let mut tomorrow = super::board();
    tomorrow["today"]["date"] = json!("2001-01-01");
    let data = Snapshot::read(&tomorrow, &state(), NOW - 7_200_000).unwrap();
    assert_eq!((data.cue(NOW - 7_200_000), data.hour(NOW - 7_200_000)), (Cue::None, None));
    for guard in ["privacy", "quiet"] {
        let mut state = state();
        state[guard] = json!(true);
        assert_eq!(Snapshot::read(&super::board(), &state, NOW - 7_200_000).unwrap().cue(NOW - 7_200_000), Cue::None, "{guard}");
    }
    surface = arrived();
    surface.collapse();
    assert_eq!(surface.data.cue(NOW + 9_000), Cue::Waiting(minute));
}

#[test]
fn the_capsule_makes_room_for_the_time_and_is_carried_without_it() {
    use crate::windows_edge::model::{Grip, CUE_LENGTH};
    let work = Bounds { left: 0, top: 0, width: 1920, height: 1080 };
    for side in [Placement::Top, Placement::Bottom, Placement::Left, Placement::Right] {
        let dock = Dock { side, offset: 0.5 };
        let [small, large] = [0, 1].map(|rows| work.dock(dock, Mode::Bar, rows, 2.));
        assert_eq!((small.left + small.width / 2, small.top + small.height / 2), (large.left + large.width / 2, large.top + large.height / 2));
        assert!(large.width + large.height > small.width + small.height);
        // Taken by its far end, what is left of it is still under the pointer.
        let point = Point(large.left + large.width - 9, large.top + large.height - 9);
        let held = Grip::new(point, large, side, 2.).floating(point, 2.);
        assert_eq!((held.width, held.height), (small.width, small.height));
        assert!(held.contains(point, 1), "{side:?} {held:?} {point:?}");
    }
    assert_eq!(Mode::Bar.size(Placement::Top, 1).0, CUE_LENGTH);
}

#[test]
fn a_group_prefers_the_urgent_item_and_paging_never_changes_other_tasks() {
    let mut surface = arrived();
    assert!(surface.automatic);
    assert_eq!(surface.position(), Some(0));
    assert_eq!(surface.hit(Point(48, 54)), Action::Task("t_2".into()));
    assert_eq!(surface.hit(Point(261, 18)), Action::Next);
    assert_eq!(surface.hit(Point(335, 25)), Action::Collapse);
    assert_eq!(
        surface.hit(Point(39, 107)),
        Action::Complete("t_2".into(), 3)
    );
    assert_eq!(
        surface.hit(Point(135, 107)),
        Action::Snooze("t_2".into(), 3, 10)
    );
    assert_eq!(
        surface.hit(Point(229, 107)),
        Action::Snooze("t_2".into(), 3, 60)
    );
    assert_eq!(
        surface.hit(Point(316, 107)),
        Action::Custom("t_2".into(), 3)
    );
    let pressed = surface.hit(Point(39, 107));
    surface.review(NOW + 500);
    assert!(!surface.automatic);
    assert_eq!(surface.position(), Some(1));
    assert_ne!(pressed, surface.hit(Point(39, 107)));
    assert!(TaskChange::prepare(pressed, &surface, NOW + 501).is_none());
    assert_eq!(
        surface.hit(Point(39, 107)),
        Action::Complete("t_1".into(), 7)
    );
    surface.review(NOW + 600);
    assert_eq!(surface.position(), Some(0));
    assert_eq!(surface.data.unhandled.len(), 2);
}

#[test]
fn summary_expires_after_five_seconds_unless_the_user_really_approaches_it() {
    let mut surface = arrived();
    let still = Point(21, 61);
    surface.hover(NOW, still, false, 5);
    surface.hover(NOW + 4999, still, true, 5);
    assert_eq!(surface.mode, Mode::Summary);
    surface.hover(NOW + 5000, still, true, 5);
    assert_eq!(surface.mode, Mode::Bar);
    let dim = light(&surface, 5000).unread.unwrap();
    surface.hover(NOW + 5700, still, true, 5);
    surface.hover(NOW + 6800, still, true, 5);
    assert_eq!(surface.mode, Mode::Bar);
    let mut bright = Light::default();
    bright.illuminate(&surface, NOW + 7500, false, false);
    assert!(bright.unread.unwrap() > dim);
    let mut resting = Light::default();
    resting.illuminate(&surface, NOW + 10_000, false, false);
    assert_eq!(resting.unread.unwrap(), dim);
    surface.expand(NOW + 7600);
    assert_eq!(surface.mode, Mode::Summary);
    assert!(!surface.automatic);
    assert!(light(&surface, 7920).sweep.is_none());
    let mut approached = arrived();
    approached.hover(NOW, still, false, 5);
    approached.hover(NOW + 4800, Point(131, 110), true, 5);
    approached.hover(NOW + 5500, Point(131, 110), true, 5);
    assert_eq!(approached.mode, Mode::Summary);
    approached.hover(NOW + 5600, still, false, 5);
    approached.hover(NOW + 5600 + LEAVE_MS, still, false, 5);
    assert_eq!(approached.mode, Mode::Bar);
}

#[test]
fn restart_restores_only_the_bead_and_external_edits_clear_the_right_entry() {
    let (mut board, state) = queue();
    let mut surface = Surface::default();
    deliver(&mut surface, &board, &state, false, NOW + 400_000);
    assert_eq!(surface.mode, Mode::Bar);
    assert!(light(&surface, 400_000).unread.is_some());
    surface.review(NOW + 400_000);
    board["all"][1]["reminderAt"] = json!("2024-02-29T00:07:00.125Z");
    deliver(&mut surface, &board, &state, false, NOW + 400_001);
    assert_eq!(surface.mode, Mode::Bar);
    assert_eq!(surface.data.unhandled.len(), 1);
    surface.expand(NOW + 400_002);
    let pressed = surface.hit(Point(39, 107));
    board["all"][0]["version"] = json!(8);
    deliver(&mut surface, &board, &state, false, NOW + 400_003);
    assert_ne!(surface.hit(Point(39, 107)), pressed);
    board["all"][0]["status"] = json!("done");
    deliver(&mut surface, &board, &state, false, NOW + 400_004);
    assert!(surface.data.unhandled.is_empty());
    assert_eq!(light(&surface, 400_005).unread, None);
}

#[test]
fn a_late_snapshot_cannot_rearm_a_successful_action_or_restore_titles_during_privacy() {
    let (board, mut state) = queue();
    let mut surface = arrived();
    let change = TaskChange::prepare(surface.hit(Point(39, 107)), &surface, NOW).unwrap();
    let done = json!({"status":200,"body":{"task":{"id":"t_2","version":4,"status":"done","title":"Review"}}});
    assert!(change.accept(&mut surface, &done, NOW + 100));
    deliver(&mut surface, &board, &state, false, NOW + 105);
    assert_eq!(surface.data.unhandled.len(), 1);
    assert_eq!(surface.mode, Mode::Receipt);
    state["privacy"] = json!(true);
    deliver(&mut surface, &board, &state, false, NOW + 109);
    assert!(surface.receipt.is_none());
    assert!(surface.data.unhandled.is_empty());
}

#[test]
fn a_board_refresh_before_http_ack_never_double_counts_the_completed_task() {
    let (mut board, mut state) = queue();
    let mut surface = arrived();
    surface.review(NOW);
    let change = TaskChange::prepare(surface.hit(Point(39, 107)), &surface, NOW).unwrap();
    let done = json!({"id":"t_1","version":8,"status":"done","title":"Report"});
    board["today"]["items"] = json!([]);
    board["today"]["completed"] = json!([done]);
    board["all"].as_array_mut().unwrap().remove(0);
    state["unhandled"].as_array_mut().unwrap().pop();
    deliver(&mut surface, &board, &state, false, NOW + 100);
    assert_eq!(surface.mode, Mode::Celebration);
    assert!(change.accept(
        &mut surface,
        &json!({"status":200,"body":{"task":done}}),
        NOW + 111
    ));
    assert_eq!(surface.data.completed, 1);
    assert_eq!(surface.data.count, 0);
    assert_eq!(surface.data.unhandled.len(), 1);
    assert!(surface.receipt.as_ref().unwrap().cleared);
}

#[test]
fn no_live_controls_while_morphing_or_suppressed_and_no_writes_to_untrusted_paths() {
    let mut surface = arrived();
    for side in [
        Placement::Top,
        Placement::Right,
        Placement::Bottom,
        Placement::Left,
    ] {
        let mut frame = sample_frame(&surface, side, 1.5);
        let pointer = Point(frame.bounds.left + 66, frame.bounds.top + 166);
        assert!(frame.interactive(pointer));
        assert_eq!(
            surface.hit(frame.local(pointer)),
            Action::Complete("t_2".into(), 3)
        );
        frame.shape.width *= 0.95;
        assert!(!frame.interactive(pointer));
    }
    let change = |surface: &Surface| TaskChange::prepare(surface.hit(Point(39, 107)), surface, NOW);
    surface.fullscreen = true;
    assert!(change(&surface).is_none());
    surface.fullscreen = false;
    surface.data.privacy = true;
    assert!(change(&surface).is_none());
    surface.data.privacy = false;
    surface.reminder.as_mut().unwrap().id = "../tasks".into();
    surface.data.unhandled[0].id = "../tasks".into();
    assert!(change(&surface).is_none());
}

#[test]
fn sensitive_surfaces_are_cleared_and_quick_add_is_not_interrupted_by_delivery() {
    let (board, mut state) = queue();
    for field in ["privacy", "quiet"] {
        let mut surface = arrived();
        surface.editing = true;
        state[field] = json!(true);
        deliver(&mut surface, &board, &state, true, NOW + 80);
        assert_eq!(surface.mode, Mode::Bar);
        assert!(!surface.editing);
        assert!(surface.reminder.is_none() && surface.data.unhandled.is_empty());
        assert!(light(&surface, 90).unread.is_none());
        state[field] = json!(false);
    }
    let mut surface = active();
    surface.mode = Mode::Compose;
    surface.editing = true;
    surface.draft.set("回电".into());
    deliver(&mut surface, &board, &state, true, NOW);
    assert!(surface.editing);
    assert_eq!(surface.mode, Mode::Compose);
    assert_eq!(surface.draft.title, "回电");
    assert_eq!(surface.data.unhandled.len(), 2);
    assert_eq!(surface.hit(Point(302, 193)), Action::Submit);

    // Privacy can be enabled while a draft is in either native text field.
    state["privacy"] = json!(true);
    deliver(&mut surface, &board, &state, true, NOW + 100);
    assert_eq!(surface.mode, Mode::Bar);
    assert!(!surface.editing);
    assert!(surface.data.tasks.is_empty());
    assert_eq!(surface.draft.title, "回电");
}

#[test]
fn versioned_actions_fail_closed_and_never_decrement_today_for_other_days() {
    let mut surface = arrived();
    let change = TaskChange::prepare(surface.hit(Point(39, 107)), &surface, NOW).unwrap();
    let request = change.request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/tasks/t_2/complete");
    assert_eq!(request.body, Some(json!({"expectedVersion":3})));
    for invalid in [
        json!({"status":409}),
        json!({"status":200}),
        json!({"status":200,"body":{"task":{"id":"t_1","version":4,"status":"done"}}}),
        json!({"status":200,"body":{"task":{"id":"t_2","version":3,"status":"done"}}}),
    ] {
        assert!(!change.accept(&mut surface, &invalid, NOW + 20));
        assert_eq!(surface.mode, Mode::Summary);
        assert_eq!(surface.data.unhandled.len(), 2);
    }
    let done = json!({"status":200,"body":{"task":{"id":"t_2","version":4,"status":"done","title":"Review"}}});
    assert!(change.accept(&mut surface, &done, NOW + 100));
    assert_eq!(surface.mode, Mode::Receipt);
    assert_eq!(surface.data.unhandled.len(), 1);
    assert_eq!(surface.data.count, 1);
    assert!(!surface.receipt.as_ref().unwrap().cleared);
    assert_eq!(title_opacity(&surface, NOW + 100, false), 1.);
    // The ring closes, then the tick is drawn.
    assert!(light(&surface, 120).ring > 0. && light(&surface, 120).check == 0.);
    assert!(light(&surface, 300).rebound < 0.);
    assert_eq!((light(&surface, 550).ring, light(&surface, 550).done, light(&surface, 550).check), (1., 1., 1.));
    assert_eq!(title_opacity(&surface, NOW + 660, false), 0.);
    surface.hover(NOW + 3400, Point(0, 0), false, 5);
    surface.expand(NOW + 3401);
    let remaining = TaskChange::prepare(surface.hit(Point(39, 107)), &surface, NOW + 3401).unwrap();
    let done = json!({"status":200,"body":{"task":{"id":"t_1","version":8,"status":"done","title":"Report"}}});
    assert!(remaining.accept(&mut surface, &done, NOW + 3420));
    assert_eq!(surface.data.count, 0);
    assert!(surface.receipt.as_ref().unwrap().cleared);
    surface.hover(NOW + 6700, Point(0, 0), false, 5);
    assert_eq!(surface.mode, Mode::Bar);
    assert_eq!(light(&surface, 6701).unread, None);
}

#[test]
fn snooze_submits_only_valid_minutes_without_touching_the_plan_or_count() {
    for invalid in [
        "",
        " ",
        "-1",
        "+1",
        "0",
        "1.5",
        "43201",
        "10:30",
        "98x",
        "123456789012",
    ] {
        assert_eq!(custom_minutes(invalid), None);
    }
    for minutes in [1, 10, 17, 60, 43200] {
        assert_eq!(custom_minutes(&format!(" {minutes} ")), Some(minutes));
        let mut surface = arrived();
        surface.review(NOW);
        surface.editing = true;
        surface.hover(NOW + 7000, Point(0, 0), false, 5);
        assert_eq!(surface.hit(Point(323, 113)), Action::Submit);
        assert_eq!(surface.hit(Point(28, 113)), Action::Ignore);
        surface.editing = false;
        let change =
            TaskChange::prepare(Action::Snooze("t_1".into(), 7, minutes), &surface, NOW).unwrap();
        let request = change.request();
        assert_eq!(request.path, "/tasks/t_1/snooze");
        assert_eq!(
            request.body,
            Some(json!({"expectedVersion":7,"minutes":minutes}))
        );
        let response = json!({"status":200,"body":{"task":{
            "id":"t_1","version":8,"status":"todo","title":"Report","reminderAt":"2024-02-29T00:01:00.125Z"
        }}});
        assert!(change.accept(&mut surface, &response, NOW + 110));
        assert_eq!(surface.receipt.as_ref().unwrap().minutes, Some(minutes));
        assert_eq!(surface.data.count, 1);
        assert_eq!(surface.data.tasks[0].version, 8);
        assert_eq!(surface.data.unhandled[0].id, "t_2");
        assert!(surface.data.progress(NOW + 120).is_some());
    }
}

#[test]
fn the_cue_gathers_then_expands_with_one_sweep_and_only_urgent_tasks_pulse_twice() {
    let mut surface = arrived();
    let mut motion = Motion::default();
    let bar = Shape::new(Mode::Bar, Placement::Top, 0, false);
    let summary = Shape::new(Mode::Summary, Placement::Top, 0, false);
    motion.step(0, bar, true);
    motion.gather = true;
    assert_eq!(motion.step(10, summary, true).0, bar);
    let gathered = motion.step(106, summary, true);
    assert!(gathered.0.width < bar.width && gathered.0.width > bar.width - 5.);
    assert_eq!(gathered.1, 0.);
    assert!(motion.step(300, summary, true).0.width > summary.width);
    assert_eq!(motion.step(470, summary, true).0, summary);
    let steps: Vec<f32> = (0..5000)
        .step_by(16)
        .filter_map(|age| light(&surface, age).sweep)
        .collect();
    assert!(steps.len() > 55 && steps.windows(2).all(|pair| pair[0] <= pair[1]));
    // Urgent: red, and two beats every second and a half for as long as it is up.
    for start in [188, 1688, 3188] {
        assert_eq!(light(&surface, start + 130).heat, 1.);
        assert!(light(&surface, start + 130).pulse > 0.99);
        assert!(light(&surface, start + 440).pulse > 0.7);
        assert!(light(&surface, start + 900).pulse < 0.01);
        assert!(notice_moving(&surface, NOW + start + 130));
    }
    assert!(!notice_moving(&surface, NOW + 188 + 1500 - 60));
    // Anything else: amber, one beat, then only the slow breath of its light.
    surface.reminder.as_mut().unwrap().urgent = false;
    assert!(light(&surface, 318).pulse > 0.99);
    for age in [628, 1818, 3318] {
        assert_eq!((light(&surface, age).pulse, light(&surface, age).heat), (0., 0.));
    }
    assert!(!notice_moving(&surface, NOW + 1400));
    let mut reduced = Light::default();
    reduced.illuminate(&surface, NOW + 318, true, true);
    let still = reduced;
    reduced.illuminate(&surface, NOW + 1318, true, true);
    assert_eq!(reduced, still);
    assert!(still.glow.level > 0. && still.sweep.is_none() && still.ring == 1. && still.swing == 0.);
    surface.collapse();
    reduced = Light::default();
    reduced.illuminate(&surface, NOW + 5000, true, true);
    assert!(reduced.unread.is_some());
}

#[test]
fn the_ring_counts_down_turns_amber_in_the_last_minute_and_hands_over_when_it_is_dealt_with() {
    let mut surface = arrived();
    surface.collapse();
    // Waiting: the whole ring, amber, or red with a second one when it is urgent.
    let waiting = light(&surface, 9000);
    assert_eq!((waiting.ring, waiting.cue, waiting.heat), (1., 1., 1.));
    assert!(waiting.halo > 0.5);
    surface.data.unhandled.iter_mut().for_each(|item| item.urgent = false);
    assert_eq!((light(&surface, 9000).cue, light(&surface, 9000).heat, light(&surface, 9000).halo), (1., 0., 0.));
    let quiet = Surface { data: Snapshot::read(&super::board(), &state(), NOW - 7_200_000).unwrap(), ..Surface::default() };
    let before = |left: u64| {
        let mut light = Light::default();
        light.illuminate(&quiet, NOW - left, false, true);
        light
    };
    let rest = before(7_200_000);
    assert_eq!((rest.ring, rest.cue, rest.done, rest.glow.level), (1., 0., 0., 0.));
    assert!((before(25 * 60_000).ring - 25. / 60.).abs() < 0.01);
    // The last minute has the ring to itself again.
    assert!(before(61_000).ring < 0.02 && before(60_000).ring == 1. && before(15_000).ring == 0.25);
    assert_eq!((before(59_000).cue, before(15_000).cue), (0., 1.));
    // With nothing to wait for, it is how much of today is done, and a tick once that is all.
    let mut day = Surface { data: super::today(1, 3), ..Surface::default() };
    assert_eq!((light(&day, 0).ring, light(&day, 0).day, light(&day, 0).done, light(&day, 0).check), (0.75, 1., 0., 0.));
    day.data = super::today(0, 4);
    assert_eq!((light(&day, 0).ring, light(&day, 0).done, light(&day, 0).check), (1., 1., 1.));
    day.data = super::today(0, 0);
    assert_eq!((light(&day, 0).ring, light(&day, 0).check), (0., 0.));
    // It turns to its new place and the tick is wiped away over a few frames; nothing is swapped.
    let mut motion = Motion::default();
    let (bar, receipt) = (Shape::new(Mode::Bar, Placement::Top, 0, false), Shape::new(Mode::Receipt, Placement::Top, 0, false));
    let done = Light { ring: 1., done: 1., check: 1., ..Light::default() };
    motion.step(0, receipt, false);
    motion.carry(&mut { done }, false);
    let mut last = done;
    for tick in (16..=640).step_by(16) {
        motion.step(tick, bar, true);
        let mut light = Light { ring: 0.4, ..Light::default() };
        motion.carry(&mut light, true);
        assert!(light.ring <= last.ring && light.check <= last.check && light.done <= last.done);
        assert!(last.ring - light.ring < 0.12 && last.check - light.check < 0.12, "{tick}");
        last = light;
    }
    assert_eq!((last.ring, last.done, last.check), (0.4, 0., 0.));
}

#[test]
fn a_reminder_arrives_as_light_and_shows_how_long_it_stays() {
    let mut surface = arrived();
    let level = |surface: &Surface, age| light(surface, age).glow.level;
    assert_eq!(level(&surface, 0), 0.);
    assert!(level(&surface, 48) < 0.5 && level(&surface, 110) > 0.9);
    let ripple = |age| light(&surface, age).glow.ripples[0];
    assert_eq!(ripple(90), [0.; 2]);
    assert!(ripple(200)[0] < ripple(700)[0]);
    assert_eq!(ripple(1100), [0.; 2]);
    let left: Vec<_> = (0..5000).step_by(50).map(|age| light(&surface, age).ring).collect();
    assert_eq!(left[0], 1.);
    assert!(left.windows(2).all(|pair| pair[0] > pair[1]) && left[99] < 0.02);
    // The bell swings as it arrives, and comes to rest.
    assert!((150..600).any(|age| light(&surface, age).swing.abs() > 0.25) && light(&surface, 4900).swing.abs() < 0.01);
    // Once the pointer has come to it, it stays: the ring is whole and nothing runs out any more.
    surface.hover(NOW + 100, Point(20, 60), false, 5);
    surface.hover(NOW + 1000, Point(90, 90), true, 5);
    assert_eq!(light(&surface, 1000).ring, 1.);
}

#[test]
fn a_waiting_reminder_calls_often_at_first_then_rarely_and_never_when_private_or_quiet() {
    let mut surface = arrived();
    surface.collapse();
    surface.data.unhandled.iter_mut().for_each(|item| item.urgent = false);
    let called = |surface: &Surface, from: u64, to: u64| {
        let calls: Vec<_> = (from..to)
            .step_by(50)
            .map(|age| light(surface, age).sweep.is_some())
            .collect();
        calls.windows(2).filter(|pair| !pair[0] && pair[1]).count()
    };
    assert_eq!(called(&surface, 0, 5_500), 0, "it has only just folded away");
    assert_eq!(called(&surface, 5_500, 60_500), 11);
    assert_eq!(called(&surface, 300_000, 360_000), 4);
    assert_eq!(called(&surface, 3_600_000, 3_720_000), 2);
    assert!(light(&surface, 2_000_000).glow.level > 0.4, "the light stays on");
    // Someone who was away is told as soon as they are back.
    assert!(light(&surface, 2_000_000).sweep.is_none());
    surface.recalled = NOW + 1_999_800;
    assert!(light(&surface, 2_000_000).sweep.is_some());
    surface.recalled = 0;
    surface.data.unhandled[0].urgent = true;
    assert_eq!(called(&surface, 300_000, 360_000), 12);
    assert_eq!(light(&surface, 300_000).heat, 1.);
    surface.data.quiet = true;
    assert_eq!(light(&surface, 6_000).glow, Default::default());
    surface.data.quiet = false;
    surface.data.privacy = true;
    assert_eq!(light(&surface, 6_000).glow, Default::default());
}

#[test]
fn a_changed_count_rolls_and_the_first_one_does_not() {
    let mut motion = Motion::default();
    motion.tally(0, None, true);
    motion.tally(16, Some(3), true);
    assert_eq!(motion.roll, None);
    motion.tally(1000, Some(2), true);
    assert_eq!(motion.roll, Some((3, 0.)));
    motion.tally(1200, Some(2), true);
    assert!(motion.roll.is_some_and(|(before, amount)| before == 3 && amount > 0.5));
    motion.tally(1500, Some(2), true);
    assert_eq!(motion.roll, None);
    motion.tally(1600, Some(4), false);
    assert_eq!(motion.roll, None, "reduced motion");
}

#[test]
fn a_breathing_light_keeps_its_bitmap_and_stays_premultiplied() {
    use crate::windows_edge::glow::{Cast, REACH};
    let mut surface = arrived();
    surface.collapse();
    let shape = Shape::new(Mode::Bar, Placement::Top, 0, false);
    for scale in [1., 1.25, 1.5, 2.] {
        let margin = px(REACH, scale);
        let (w, h) = (px(BAR_LENGTH, scale) + 2 * margin, px(BAR_THICKNESS, scale) + 2 * margin);
        let cast = |age| Cast::new(w, h, shape, light(&surface, age));
        assert!(cast(7_800) == cast(8_400), "only dimmer or brighter");
        assert!(cast(6_000) != cast(6_100), "a ring is on its way");
        for age in [6_000, 6_300, 7_800] {
            let mut pixels = vec![0; (w * h) as usize];
            cast(age).paint(&mut Canvas::new(&mut pixels, w, h, scale));
            assert!(pixels.iter().all(|pixel| [0, 8, 16].iter().all(|shift| pixel >> shift & 255 <= pixel >> 24)));
            // Nothing reaches the edge of its window, where it would be cut off.
            let edge = (0..w).map(|x| pixels[x as usize]).chain((0..h).map(|y| pixels[(y * w) as usize]));
            assert!(edge.map(|pixel| pixel >> 24).max().unwrap() <= 3);
            assert!(pixels.iter().any(|pixel| pixel >> 24 > 90));
        }
    }
}

/// Not a check: prints what a frame costs. Run it optimized (see docs/design/windows-dinggao.md).
#[test]
#[ignore = "prints timings"]
fn frame_costs() {
    use crate::windows_edge::glow::{Cast, REACH};
    use std::time::Instant;
    for scale in [1., 1.5, 2.] {
        let mut surface = arrived();
        let mut renderer = Renderer::default();
        let mut motion = Motion::default();
        let (mut glow, mut shade, mut parts) = (Vec::new(), Vec::new(), Vec::new());
        let (mut costs, mut resting) = (Vec::new(), Vec::new());
        let mut old: Option<Frame> = None;
        let mut cast = None;
        motion.step(0, Shape::new(Mode::Bar, Placement::Top, 0, false), true);
        for tick in (16..12_000u64).step_by(16) {
            let now = NOW + tick - 16;
            surface.hover(now, Point(0, 0), false, 5);
            motion.gather = surface.automatic && notice_moving(&surface, now);
            let mut frame = frame_at(&surface, Placement::Top, scale, now);
            (frame.shape, frame.opacity, frame.light) =
                motion.step(tick, frame.shape, true);
            frame.bounds.width = (frame.shape.width * scale as f32).round() as i32;
            frame.bounds.height = (frame.shape.height * scale as f32).round() as i32;
            frame.choreograph(&mut motion, &surface, now, false, true);
            let started = Instant::now();
            let scene = Scene { surface: &surface, english: false, now, hover: None, pending: None };
            renderer.render(frame, scene, old.is_none_or(|old| !old.same_content(frame)));
            let body = started.elapsed().as_secs_f32() * 1000.;
            let margin = px(MARGIN, scale);
            let (w, h) = (frame.bounds.width + 2 * margin, frame.bounds.height + 2 * margin);
            if old.is_none_or(|old| !old.same_shadow(frame)) {
                shade.clear();
                shade.resize((w * h) as usize, 0);
                Canvas::new(&mut shade, w, h, scale).shadow(frame.shape.radius, margin);
            }
            let shadow = started.elapsed().as_secs_f32() * 1000. - body;
            let margin = px(REACH, scale);
            let (w, h) = (frame.bounds.width + 2 * margin, frame.bounds.height + 2 * margin);
            let next = Cast::new(w, h, frame.shape, frame.light);
            if cast != Some(next) {
                glow.clear();
                glow.resize((w * h) as usize, 0);
                next.paint(&mut Canvas::new(&mut glow, w, h, scale));
                cast = Some(next);
            }
            let cost = started.elapsed().as_secs_f32() * 1000.;
            if (NOW + 100..NOW + 460).contains(&now) {
                parts.push([body, shadow, cost - body - shadow]);
            }
            if surface.mode == Mode::Summary { &mut costs } else { &mut resting }.push(cost);
            old = Some(frame);
        }
        let mean = |part: usize| parts.iter().map(|all: &[f32; 3]| all[part]).sum::<f32>() / parts.len() as f32;
        eprintln!("{scale}x unfolding: body and text {:.2} ms, shadow {:.2} ms, light {:.2} ms", mean(0), mean(1), mean(2));
        for (name, list) in [("reminder", &mut costs), ("capsule", &mut resting)] {
            list.sort_by(f32::total_cmp);
            let at = |part: f32| list[(part * (list.len() - 1) as f32) as usize];
            eprintln!("{scale}x {name}: median {:.2} ms, 95% {:.2} ms, worst {:.2} ms", at(0.5), at(0.95), at(1.));
        }
    }
}

/// Two seconds of a reminder arriving, one `draw` per frame, far off every screen.
fn reminder_film(scale: f64, mut next: impl FnMut(&mut dyn FnMut(&mut Popup))) {
    let surface = arrived();
    let mut motion = Motion::default();
    motion.step(0, Shape::new(Mode::Bar, Placement::Top, 0, false), true);
    let started = std::time::Instant::now();
    while started.elapsed().as_millis() < 2000 {
        next(&mut |popup| {
            let tick = started.elapsed().as_millis() as u64 + 1;
            let now = NOW + tick;
            motion.gather = notice_moving(&surface, now);
            let mut frame = frame_at(&surface, Placement::Top, scale, now);
            (frame.shape, frame.opacity, frame.light) = motion.step(tick, frame.shape, true);
            frame.bounds.width = (frame.shape.width * scale as f32).round() as i32;
            frame.bounds.height = (frame.shape.height * scale as f32).round() as i32;
            frame.bounds.left = -30_000;
            frame.bounds.top = -30_000;
            frame.choreograph(&mut motion, &surface, now, false, true);
            let scene = Scene { surface: &surface, english: false, now, hover: None, pending: None };
            popup.show(frame, scene, false);
        });
    }
}

/// Not a check: prints how evenly a reminder is shown in a real window (kept off every screen),
/// with the computer idle and with every core busy.
#[test]
#[ignore = "prints timings"]
fn frame_pacing() {
    use crate::windows_edge::{pacer, window::EVERY_FRAME};
    use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_TIMER};
    use std::sync::{atomic::AtomicBool, atomic::Ordering, Arc};
    use std::time::Instant;
    for busy in [false, true] {
        let stop = Arc::new(AtomicBool::new(false));
        let load: Vec<_> = (0..if busy { std::thread::available_parallelism().map_or(4, |n| n.get()) } else { 0 })
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || while !stop.load(Ordering::Relaxed) { std::hint::spin_loop() })
            })
            .collect();
        for timer in [true, false] {
            let mut popup = Popup::default();
            popup.create().unwrap();
            popup.schedule(if timer { 16 } else { EVERY_FRAME });
            let (mut shown, mut costs) = (Vec::new(), Vec::new());
            let mut message = MSG::default();
            reminder_film(2., |draw| {
                loop {
                    unsafe { let _ = GetMessageW(&mut message, None, 0, 0); }
                    if message.message == pacer::FRAME || message.message == WM_TIMER && message.wParam.0 == 1 {
                        break;
                    }
                }
                let started = Instant::now();
                draw(&mut popup);
                pacer::drawn();
                costs.push(started.elapsed().as_secs_f64() * 1000.);
                shown.push(started);
            });
            popup.destroy();
            let mut gaps: Vec<f64> = shown.windows(2).map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.).collect();
            gaps.sort_by(f64::total_cmp);
            costs.sort_by(f64::total_cmp);
            let at = |list: &[f64], part: f64| list[((list.len() - 1) as f64 * part) as usize];
            eprintln!("{}, {}: {:.0} fps, gap 95% {:.1} ms, worst {:.1} ms, uneven frames {:.0}%, drawing 95% {:.1} ms",
                if busy { "every core busy" } else { "idle" }, if timer { "system timer" } else { "display" },
                1000. * gaps.len() as f64 / gaps.iter().sum::<f64>(), at(&gaps, 0.95), at(&gaps, 1.),
                100. * gaps.iter().filter(|gap| **gap > 1.35 * at(&gaps, 0.2)).count() as f64 / gaps.len() as f64, at(&costs, 0.95));
        }
        stop.store(true, Ordering::Relaxed);
        load.into_iter().for_each(|thread| thread.join().unwrap());
    }
}

/// Not a check: what handing a bitmap to the compositor costs, by size and by whether that changes.
#[test]
#[ignore = "prints timings"]
fn frame_present() {
    use crate::windows_edge::dib::Dib;
    use std::time::Instant;
    for (name, change) in [("same size", 0), ("size changes", 2)] {
        for (w, h) in [(128, 64), (720, 272), (896, 448)] {
            let mut popup = Popup::default();
            popup.create().unwrap();
            let mut costs = Vec::new();
            unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(popup.hwnd, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE); }
            for step in 0..60 {
                let mut slot = None;
                let dib = Dib::sized(&mut slot, w + change * (step % 20), h + change * (step % 20)).unwrap();
                dib.pixels().fill(0xff050608);
                let started = Instant::now();
                assert!(dib.present(popup.hwnd, -30_000, -30_000, 1.));
                costs.push(started.elapsed().as_secs_f64() * 1000.);
                unsafe { let _ = windows::Win32::Graphics::Dwm::DwmFlush(); }
            }
            costs.sort_by(f64::total_cmp);
            eprintln!("present {w}x{h}, {name}: median {:.2} ms, 95% {:.2} ms", costs[30], costs[56]);
            popup.destroy();
        }
    }
}
