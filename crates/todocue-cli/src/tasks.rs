//! Commands about tasks, series, reminders and periodic rules: options in, one request out.

use crate::{
    args::Parsed,
    client::{encode, query, Client},
    files, show,
    show::{lines, text},
    when,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use todocue_server::core::{ids, Error, Result};

/// The reply, and how to say it to a person.
pub type Shown = (Value, String);

fn whole(value: &str, option: &str) -> Result<i64> {
    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    let number = value.parse::<i64>().ok().filter(|n| digits && *n <= 9_007_199_254_740_991);
    number.ok_or_else(|| Error::validation(format!("{option} requires a whole number")))
}
/// `{expectedVersion}` or `{}`.
fn guard(p: &Parsed) -> Result<Map<String, Value>> {
    let mut body = Map::new();
    if let Some(version) = p.get("expect") {
        body.insert("expectedVersion".into(), json!(whole(version, "--expect")?));
    }
    Ok(body)
}
fn key(p: &Parsed) -> String {
    p.get("idempotency-key").map_or_else(ids::uuid, str::to_string)
}
fn or(lines: Vec<String>, empty: &str) -> String {
    if lines.is_empty() { empty.into() } else { lines.join("\n") }
}
fn given<'p>(p: &'p Parsed, name: &str) -> Option<&'p str> {
    p.get(name).filter(|value| !value.is_empty())
}

/// Fields `add` and `edit` share.
fn fields(p: &Parsed, context: &Value) -> Result<Map<String, Value>> {
    let mut body = Map::new();
    let mut set = |name: &str, value: Value| body.insert(name.to_string(), value);
    for (option, field) in [("notes", "notes"), ("project", "project"), ("priority", "priority"), ("tz", "timezone")] {
        if let Some(value) = given(p, option) {
            set(field, json!(value));
        }
    }
    if let Some(minutes) = p.get("estimate") {
        set("estimateMinutes", json!(whole(minutes, "--estimate")?));
    }
    for (option, field) in [("date", "scheduledDate"), ("due", "dueDate")] {
        if let Some(value) = given(p, option) {
            set(field, json!(when::date(value, context)?));
        }
    }
    for (option, field) in [("at", "scheduledAt"), ("due-at", "dueAt"), ("remind", "reminderAt")] {
        if let Some(value) = given(p, option) {
            set(field, json!(when::instant(value, context)?));
        }
    }
    Ok(body)
}

pub fn run(client: &Client, p: &Parsed) -> Result<Shown> {
    let id = encode(p.arg(0));
    match p.command {
        "add" => add(client, p),
        "edit" => edit(client, p, &id),
        "list" => {
            let context = client.get("/context")?;
            let date = |name: &str| given(p, name).map(|text| when::date(text, &context)).transpose();
            let status = if p.has("all") { Some("todo,done,cancelled,skipped") } else { given(p, "status") };
            let limit = given(p, "limit").map(|limit| whole(limit, "--limit")).transpose()?;
            let reply = client.get(&format!(
                "/tasks{}",
                query(&json!({ "status": status, "project": given(p, "project"), "q": given(p, "query"),
                    "seriesId": given(p, "series"), "from": date("from")?, "to": date("to")?, "limit": limit }))
            ))?;
            let text = or(lines(&reply["tasks"], show::task), "(no tasks)");
            Ok((reply, text))
        }
        "today" => {
            let reply = client.get("/today")?;
            let mut out = vec![format!("{} · 剩余 {}", text(&reply["date"]), reply["remaining"])];
            let mut section = "";
            for item in reply["items"].as_array().into_iter().flatten() {
                if item["section"] != section {
                    section = text(&item["section"]);
                    out.push(format!(
                        "\n## {}",
                        match section {
                            "overdue" => "逾期",
                            "must" => "必须完成",
                            _ => "已安排",
                        }
                    ));
                }
                let reasons = lines(&item["reasons"], |reason| text(reason).into()).join(", ");
                out.push(show::task_with(&item["task"], &format!("原因：{reasons}")));
            }
            let done = lines(&reply["completed"], show::task);
            if !done.is_empty() {
                out.push(format!("\n## 今日已完成 ({})", done.len()));
                out.extend(done);
            }
            Ok((reply, out.join("\n")))
        }
        "next" => {
            let reply = client.get("/next")?;
            let line = |c: &Value| show::task_with(&c["task"], &format!("{} · {}", text(&c["group"]), text(&c["reason"])));
            let text = if reply["next"].is_null() {
                "(nothing to do right now)".into()
            } else if p.has("all") {
                lines(&reply["candidates"], line).join("\n")
            } else {
                line(&reply["next"])
            };
            Ok((reply, text))
        }
        "show" => {
            let reply = client.get(&format!("/tasks/{id}"))?;
            let text = show::detail(&reply);
            Ok((reply, text))
        }
        "done" | "reopen" | "cancel" | "skip" => {
            let action = if p.command == "done" { "complete" } else { p.command };
            let reply = client.post(&format!("/tasks/{id}/{action}"), &guard(p)?.into())?;
            let text = format!("{}: {}\n{}", p.command, text(&reply["task"]["status"]), show::task(&reply["task"]));
            Ok((reply, text))
        }
        "delete" => {
            let reply = client.send("DELETE", &format!("/tasks/{id}"), Some(&guard(p)?.into()), None)?;
            let text = format!("deleted\n{}", show::task(&reply["task"]));
            Ok((reply, text))
        }
        "snooze" => {
            if p.has("minutes") && p.has("until") {
                return Err(Error::validation("choose --minutes or --until, not both"));
            }
            let mut body = guard(p)?;
            if let Some(minutes) = p.get("minutes") {
                let minutes = whole(minutes, "").map_err(|_| Error::validation("minutes must be a whole number"))?;
                body.insert("minutes".into(), json!(minutes));
            }
            if let Some(until) = p.get("until") {
                body.insert("until".into(), json!(when::instant(until, &client.get("/context")?)?));
            }
            let reply = client.post(&format!("/tasks/{id}/snooze"), &body.into())?;
            let t = &reply["task"];
            let text = format!("snoozed until {}\n{}", show::local(&t["reminderAt"], &t["timezone"]), show::task(t));
            Ok((reply, text))
        }
        "attachments list" => {
            let reply = client.get(&format!("/tasks/{id}/attachments"))?;
            let line = |a: &Value| format!("{}  {}  {}  {} bytes", text(&a["id"]), text(&a["name"]), text(&a["mediaType"]), a["size"]);
            let text = or(lines(&reply["attachments"], line), "(no attachments)");
            Ok((reply, text))
        }
        "attachments add" => {
            let mut body = guard(p)?;
            body.insert("files".into(), json!(files::read(&p.args[1..])?));
            let reply = client.send("POST", &format!("/tasks/{id}/attachments"), Some(&body.into()), Some(&key(p)))?;
            let count = reply["task"]["attachments"].as_array().map_or(0, Vec::len);
            let text = format!("attached; {count} file(s)\n{}", show::task(&reply["task"]));
            Ok((reply, text))
        }
        "attachments save" => {
            let reply = client.get(&format!("/tasks/{id}/attachments/{}", encode(p.arg(1))))?;
            let data = STANDARD.decode(text(&reply["dataBase64"])).map_err(|error| Error::internal(error.to_string()))?;
            let to = p.arg(2);
            // Never over an existing file.
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(to)
                .map_err(|error| Error::internal(format!("cannot create {to}: {error}")))?;
            std::io::Write::write_all(&mut file, &data).map_err(|error| Error::internal(error.to_string()))?;
            let text = format!("saved {} to {to}", text(&reply["attachment"]["name"]));
            Ok((json!({ "attachment": reply["attachment"], "destination": to }), text))
        }
        "attachments remove" => {
            let path = format!("/tasks/{id}/attachments/{}", encode(p.arg(1)));
            let reply = client.send("DELETE", &path, Some(&guard(p)?.into()), None)?;
            let left = reply["task"]["attachments"].as_array().map_or(0, Vec::len);
            Ok((reply, format!("removed attachment; {left} file(s) remain")))
        }
        "series list" => {
            let reply = client.get(if p.has("stopped") { "/series" } else { "/series?status=active" })?;
            let text = or(lines(&reply["series"], show::series), "(no series)");
            Ok((reply, text))
        }
        "series show" => {
            let reply = client.get(&format!("/series/{id}"))?;
            let line = |t: &Value| format!("{}  {:9} {}  {}", text(&t["occurrenceDate"]), text(&t["status"]), text(&t["id"]), show::when(t));
            let text = format!("{}\n\n{}", show::series(&reply["series"]), lines(&reply["tasks"], line).join("\n"));
            Ok((reply, text))
        }
        "series stop" => {
            let reply = client.post(&format!("/series/{id}/stop"), &guard(p)?.into())?;
            let count = reply["cancelledTaskIds"].as_array().map_or(0, Vec::len);
            let text = format!("stopped {}; cancelled {count} future instance(s)", text(&reply["series"]["id"]));
            Ok((reply, text))
        }
        "reminders" => {
            let filter = json!({ "status": given(p, "status"), "taskId": given(p, "task") });
            let reply = client.get(&format!("/reminders{}", query(&filter)))?;
            let zone = client.get("/context")?["timezone"].clone();
            let text = or(lines(&reply["reminders"], |r| show::reminder(r, &zone)), "(no reminders)");
            Ok((reply, text))
        }
        "review" => {
            let date = given(p, "date").map(|text| when::date(text, &client.get("/context")?)).transpose()?;
            let reply = client.get(&format!("/review{}", query(&json!({ "date": date }))))?;
            let text = show::review(&reply);
            Ok((reply, text))
        }
        "sync" => {
            let reply = if p.has("now") { client.post("/sync/run", &json!({}))? } else { client.get("/sync")? };
            let text = show::sync(&reply);
            Ok((reply, text))
        }
        "context" => {
            let c = client.get("/context")?;
            let text = format!(
                "now       {} ({})\ntoday     {} (weekday {})\nruntime   {}",
                text(&c["localNow"]), text(&c["timezone"]), text(&c["today"]), c["weekday"], text(&c["runtimeVersion"])
            );
            Ok((c, text))
        }
        _ => periodic(client, p, &id),
    }
}

fn add(client: &Client, p: &Parsed) -> Result<Shown> {
    let repeat = when::repeat(p)?;
    if repeat.is_none() && ["time", "remind-time", "start", "end"].iter().any(|name| p.has(name)) {
        return Err(Error::validation("--time, --remind-time, --start and --end require --repeat"));
    }
    if repeat.is_some() && (p.has("due") || p.has("due-at")) {
        return Err(Error::validation("set a deadline on an individual occurrence, not the series"));
    }
    let context = client.get("/context")?;
    let mut body = fields(p, &context)?;
    body.insert("title".into(), json!(p.args.join(" ")));
    if !p.all("attach").is_empty() {
        body.insert("attachments".into(), json!(files::read(p.all("attach"))?));
    }
    if let Some(rule) = repeat {
        body.insert("repeat".into(), rule);
        for (option, field) in [("time", "scheduledTime"), ("remind-time", "reminderTime")] {
            if let Some(clock) = given(p, option) {
                body.insert(field.into(), json!(clock));
            }
        }
        for (option, field) in [("start", "startDate"), ("end", "endDate")] {
            if let Some(date) = given(p, option) {
                body.insert(field.into(), json!(when::date(date, &context)?));
            }
        }
    }
    let reply = client.send("POST", "/tasks", Some(&body.into()), Some(&key(p)))?;
    let (task, series) = (show::task(&reply["task"]), &reply["series"]);
    let text = if series.is_object() {
        format!("created series {}\n{}\nfirst instance:\n{task}", text(&series["id"]), show::series(series))
    } else {
        format!("created\n{task}")
    };
    Ok((reply, text))
}

fn edit(client: &Client, p: &Parsed, id: &str) -> Result<Shown> {
    const CLEAR: [(&str, &[&str], &[&str]); 6] = [
        ("estimate", &["estimate"], &["estimateMinutes"]),
        ("schedule", &["date", "at"], &["scheduledDate", "scheduledAt"]),
        ("due", &["due", "due-at"], &["dueDate", "dueAt"]),
        ("remind", &["remind"], &["reminderAt"]),
        ("project", &["project"], &["project"]),
        ("notes", &["notes"], &["notes"]),
    ];
    for (name, options, _) in CLEAR {
        if p.has(&format!("clear-{name}")) && options.iter().any(|option| p.has(option)) {
            return Err(Error::validation(format!("cannot set a value and --clear-{name} in the same edit")));
        }
    }
    let mut body = guard(p)?;
    body.extend(fields(p, &client.get("/context")?)?);
    if let Some(title) = given(p, "title") {
        body.insert("title".into(), json!(title));
    }
    if !p.all("remove-attachment").is_empty() {
        body.insert("removeAttachmentIds".into(), json!(p.all("remove-attachment")));
    }
    if !p.all("attach").is_empty() {
        body.insert("addAttachments".into(), json!(files::read(p.all("attach"))?));
    }
    for (name, _, cleared) in CLEAR {
        if p.has(&format!("clear-{name}")) {
            body.extend(cleared.iter().map(|field| (field.to_string(), Value::Null)));
        }
    }
    let reply = client.send("PATCH", &format!("/tasks/{id}"), Some(&body.into()), None)?;
    let text = format!("updated\n{}", show::task(&reply["task"]));
    Ok((reply, text))
}

// ---- periodic --------------------------------------------------------------------------------------

/// `30`, `30m`, `1h` as minutes.
fn interval(value: &str) -> Result<i64> {
    let (digits, factor) = value.strip_suffix('h').map_or((value.strip_suffix('m').unwrap_or(value), 1), |hours| (hours, 60));
    whole(digits, "").map(|n| n.saturating_mul(factor)).map_err(|_| Error::validation("间隔使用分钟或小时，例如 30、30m、1h"))
}
fn windows(values: &[String]) -> Result<Vec<Value>> {
    let clock = |text: &str| text.len() == 5 && text.bytes().enumerate().all(|(i, b)| if i == 2 { b == b':' } else { b.is_ascii_digit() });
    values
        .iter()
        .map(|value| match value.split_once('-') {
            Some((start, end)) if clock(start) && clock(end) => Ok(json!({ "start": start, "end": end })),
            _ => Err(Error::validation("时段使用 HH:mm-HH:mm，例如 09:00-18:00")),
        })
        .collect()
}
fn rule_fields(p: &Parsed) -> Result<Map<String, Value>> {
    let mut body = guard(p)?;
    if let Some(every) = p.get("every") {
        body.insert("intervalMinutes".into(), json!(interval(every)?));
    }
    if let Some(days) = p.get("weekdays") {
        body.insert("weekdays".into(), json!(when::weekdays(days)?));
    }
    if !p.all("between").is_empty() {
        body.insert("windows".into(), json!(windows(p.all("between"))?));
    }
    if let Some(minutes) = p.get("follow-up") {
        body.insert("followUpMinutes".into(), json!(whole(minutes, "--follow-up")?));
    }
    for (option, field) in [("mode", "mode"), ("tz", "timezone"), ("title", "title")] {
        if let Some(value) = p.get(option) {
            body.insert(field.into(), json!(value));
        }
    }
    Ok(body)
}
fn periodic(client: &Client, p: &Parsed, id: &str) -> Result<Shown> {
    let described = |reply: Value| {
        let text = show::periodic(&reply["reminder"]);
        Ok((reply, text))
    };
    let path = format!("/periodic-reminders/{id}");
    match p.command {
        "periodic add" => {
            let mut body = rule_fields(p)?;
            body.insert("title".into(), json!(p.args.join(" ")));
            described(client.send("POST", "/periodic-reminders", Some(&body.into()), Some(&key(p)))?)
        }
        "periodic edit" => described(client.send("PATCH", &path, Some(&rule_fields(p)?.into()), Some(&key(p)))?),
        "periodic show" => described(client.get(&path)?),
        "periodic list" => {
            let reply = client.get(&format!("/periodic-reminders{}", query(&json!({ "q": p.get("query") }))))?;
            let rules = lines(&reply["reminders"], show::periodic).join("\n\n");
            Ok((reply, if rules.is_empty() { "没有周期提醒".into() } else { rules }))
        }
        "periodic history" => {
            let reply = client.get(&format!("{path}/occurrences"))?;
            let line = |r: &Value| format!("{}  {}  {} / {}", text(&r["id"]), text(&r["fireAt"]), text(&r["delivery"]), text(&r["result"]));
            let text = lines(&reply["occurrences"], line).join("\n");
            Ok((reply, text))
        }
        name => {
            let action = match name.trim_start_matches("periodic ") {
                "pause-today" => "pause_today",
                "done" => "complete",
                "remove" => "delete",
                same => same,
            };
            let mut body = guard(p)?;
            body.insert("action".into(), json!(action));
            if let Some(occurrence) = given(p, "occurrence") {
                body.insert("occurrenceId".into(), json!(occurrence));
            }
            for name in ["round", "minutes"] {
                if let Some(value) = given(p, name) {
                    body.insert(name.into(), json!(whole(value, &format!("--{name}"))?));
                }
            }
            let reply = client.send("POST", &format!("{path}/action"), Some(&body.into()), Some(&key(p)))?;
            if reply["reminder"].is_object() { described(reply) } else { Ok((reply, format!("已删除 {}", p.arg(0)))) }
        }
    }
}
