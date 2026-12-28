//! What the commands print for people. With `--json` the runtime's reply is printed as it is.

use serde_json::Value;
use todocue_server::core::time::{local_date_of, local_time_of};

pub fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
/// `2026-09-07 09:30`
pub fn local(instant: &Value, zone: &Value) -> String {
    let (at, zone) = (text(instant), text(zone));
    format!("{} {}", local_date_of(at, zone), local_time_of(at, zone))
}
fn short(instant: &Value, zone: &Value) -> String {
    local(instant, zone)[5..].to_string()
}
pub fn lines(items: &Value, line: impl Fn(&Value) -> String) -> Vec<String> {
    items.as_array().into_iter().flatten().map(line).collect()
}

pub fn when(t: &Value) -> String {
    let zone = &t["timezone"];
    let mut parts = Vec::new();
    for (label, at, date) in [("计划", "scheduledAt", "scheduledDate"), ("截止", "dueAt", "dueDate"), ("提醒", "reminderAt", "")] {
        if t[at].is_string() {
            parts.push(format!("{label} {}", short(&t[at], zone)));
        } else if t[date].is_string() {
            parts.push(format!("{label} {}", &text(&t[date])[5..]));
        }
    }
    parts.join("  ")
}
pub fn task(t: &Value) -> String {
    let status = match text(&t["status"]) {
        "todo" => "[ ]",
        "done" => "[x]",
        "cancelled" => "[-]",
        _ => "[>]",
    };
    let priority = match text(&t["priority"]) {
        "low" => "·",
        "medium" => "!",
        "high" => "‼",
        _ => " ",
    };
    let project = t["project"].as_str().filter(|project| !project.is_empty()).map(|project| format!("#{project}"));
    let estimate = t["estimateMinutes"].as_i64().filter(|minutes| *minutes > 0).map(|minutes| format!("~{minutes}m"));
    let series = t["seriesId"].is_string().then(|| "⟳".to_string());
    let meta: Vec<String> =
        [project, Some(when(t)).filter(|when| !when.is_empty()), estimate, series].into_iter().flatten().collect();
    let line = format!("{status} {priority} {}  {}", text(&t["id"]), text(&t["title"]));
    if meta.is_empty() { line } else { format!("{line}\n        {}", meta.join("  ")) }
}
pub fn task_with(t: &Value, extra: &str) -> String {
    format!("{}\n        {extra}", task(t))
}

const WEEKDAYS: [&str; 8] = ["", "周一", "周二", "周三", "周四", "周五", "周六", "周日"];

pub fn rule(s: &Value) -> String {
    let rule = &s["rule"];
    let mut parts = vec![match text(&rule["kind"]) {
        "weekly" => {
            format!("每周 {}", lines(&rule["weekdays"], |day| WEEKDAYS[day.as_u64().unwrap_or(0).min(7) as usize].into()).join("、"))
        }
        "interval" => format!("每 {} 天", rule["days"]),
        "monthly" if rule["day"] == 31 => "每月最后一天".into(),
        "monthly" => format!("每月 {} 日", rule["day"]),
        "yearly" => format!("每年 {} 月 {} 日", rule["month"], rule["day"]),
        "workday" => "每个工作日".into(),
        _ => "每天".to_string(),
    }];
    for (label, key) in [("计划", "scheduledTime"), ("提醒", "reminderTime")] {
        parts.extend(s[key].as_str().map(|time| format!("{label} {time}")));
    }
    parts.join(" · ")
}
pub fn series(s: &Value) -> String {
    let project = s["project"].as_str().map(|project| format!("  #{project}")).unwrap_or_default();
    let end = s["endDate"].as_str().map(|end| format!(" 止 {end}")).unwrap_or_default();
    let mark = if s["status"] == "active" { "⟳" } else { "⏹" };
    let (id, title, start) = (text(&s["id"]), text(&s["title"]), text(&s["startDate"]));
    format!("{mark} {id}  {title}\n        {}{project}  起 {start}{end}", rule(s))
}
fn span(minutes: &Value) -> String {
    match minutes.as_i64().unwrap_or(0) {
        minutes @ ..60 => format!("{minutes} 分"),
        minutes if minutes % 60 == 0 => format!("{} 小时", minutes / 60),
        minutes => format!("{} 小时 {} 分", minutes / 60, minutes % 60),
    }
}
pub fn sync(s: &Value) -> String {
    let Some(kind) = s["kind"].as_str() else {
        return "没有开启。在桌面应用的「设置 › 数据 › 多台电脑同步」里打开。".into();
    };
    let user = s["user"].as_str().map(|user| format!("  {user}")).unwrap_or_default();
    let mut out = vec![format!("{kind}  {}{user}", text(&s["place"])), format!("上次同步  {}", s["lastAt"].as_str().unwrap_or("还没有"))];
    if s["error"].is_object() {
        out.push(format!("没有成功  {}: {}", text(&s["error"]["code"]), text(&s["error"]["detail"])));
    }
    if s["waitingFiles"] != 0 {
        out.push(format!("附件在路上  {}", s["waitingFiles"]));
    }
    out.extend(lines(&s["devices"], |d| {
        let note = if d["self"] == true { "这台电脑".into() } else { format!("有改动 {}", text(&d["at"])) };
        format!("  {}  {note}", text(&d["name"]))
    }));
    out.join("\n")
}
pub fn review(r: &Value) -> String {
    let before = &r["previous"];
    let mut out = vec![
        format!("{} – {}", text(&r["from"]), text(&r["to"])),
        format!(
            "完成 {}（上周同期 {}） · 新增 {} · 专注 {}（上周同期 {}）",
            r["completed"], before["completed"], r["created"], span(&r["focusMinutes"]), span(&before["focusMinutes"])
        ),
    ];
    for (day, name) in r["days"].as_array().into_iter().flatten().zip(&WEEKDAYS[1..]) {
        out.push(format!("  {name}  完成 {}  专注 {}", day["completed"], span(&day["focusMinutes"])));
    }
    let mut part = |title: &str, items: Vec<String>| {
        if !items.is_empty() {
            out.push(format!("\n## {title}"));
            out.extend(items);
        }
    };
    let project = |p: &Value| {
        format!("  {}  完成 {}  专注 {}", p["project"].as_str().unwrap_or("（无项目）"), p["completed"], span(&p["focusMinutes"]))
    };
    part("项目", lines(&r["projects"], project));
    let deferred = |t: &Value| format!("  {}  {}  本周 {} 次，共 {} 次", text(&t["id"]), text(&t["title"]), t["count"], t["total"]);
    part("推迟过", lines(&r["deferred"], deferred));
    let done = |t: &Value| {
        let tag = t["project"].as_str().filter(|project| !project.is_empty()).map(|project| format!("  #{project}"));
        let day = local_date_of(text(&t["completedAt"]), text(&r["timezone"]));
        format!("  {day}  {}{}", text(&t["title"]), tag.unwrap_or_default())
    };
    part("完成的事", lines(&r["done"], done));
    out.join("\n")
}
pub fn reminder(r: &Value, zone: &Value) -> String {
    let via = r["channel"].as_str().map(|channel| format!("  via {channel}")).unwrap_or_default();
    let error = r["lastError"].as_str().map(|error| format!("  ✗ {error}")).unwrap_or_default();
    format!("{:9} {}  {}{via}{error}", text(&r["status"]), local(&r["fireAt"], zone), text(&r["taskId"]))
}
pub fn detail(reply: &Value) -> String {
    let (t, series, reminder) = (&reply["task"], &reply["series"], &reply["reminder"]);
    let zone = &t["timezone"];
    let or_dash = |value: &Value| value.as_str().unwrap_or("-").to_string();
    let at = |instant: &str, date: &str| if t[instant].is_string() { local(&t[instant], zone) } else { or_dash(&t[date]) };
    let done = if t["completedAt"].is_string() { format!(" ({})", local(&t["completedAt"], zone)) } else { String::new() };
    let estimate = t["estimateMinutes"].as_i64().filter(|minutes| *minutes > 0);
    let mut rows = vec![
        ("id", or_dash(&t["id"])),
        ("title", or_dash(&t["title"])),
        ("status", text(&t["status"]).to_string() + &done),
        ("priority", or_dash(&t["priority"])),
        ("project", or_dash(&t["project"])),
        ("estimate", estimate.map_or("-".into(), |minutes| format!("{minutes} min"))),
        ("scheduled", at("scheduledAt", "scheduledDate")),
        ("due", at("dueAt", "dueDate")),
        ("reminder", at("reminderAt", "")),
        ("timezone", or_dash(zone)),
        ("notes", or_dash(&t["notes"])),
        ("version", t["version"].to_string()),
        ("created", local(&t["createdAt"], zone)),
        ("updated", local(&t["updatedAt"], zone)),
    ];
    if series.is_object() {
        let (id, status, day) = (text(&series["id"]), text(&series["status"]), text(&t["occurrenceDate"]));
        rows.push(("series", format!("{id} {} ({status}), occurrence {day}", rule(series))));
    }
    if reminder.is_object() {
        let via = reminder["channel"].as_str().map(|channel| format!(" via {channel}")).unwrap_or_default();
        let error = reminder["lastError"].as_str().map(|error| format!(" — {error}")).unwrap_or_default();
        rows.push(("reminder state", format!("{}{via}{error}", text(&reminder["status"]))));
    }
    rows.iter().map(|(key, value)| format!("{key:15} {value}")).collect::<Vec<_>>().join("\n")
}
pub fn periodic(rule: &Value) -> String {
    let state = match text(&rule["state"]) {
        "waiting" => "等待确认".into(),
        "paused_today" => "今天暂停".into(),
        "paused" => "已暂停".into(),
        _ if rule["nextFireAt"].is_string() => format!("下一次 {}", local(&rule["nextFireAt"], &rule["timezone"])),
        _ => "暂无下一次提醒".to_string(),
    };
    let (id, title, summary, zone) = (text(&rule["id"]), text(&rule["title"]), text(&rule["summary"]), text(&rule["timezone"]));
    format!("{id}  {title}\n  {summary}\n  {state} ({zone}) · v{}", rule["version"])
}
