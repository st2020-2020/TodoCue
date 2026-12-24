//! One-time buttons on a Windows notification (complete, snooze 10 or 60 minutes). Only hashes of
//! the tickets are stored, bound to this data directory.

use crate::{
    engine::Engine,
    error::Result,
    ids,
    time::{iso, MINUTE_MS},
};
use rusqlite::params;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq)]
struct Target {
    kind: &'static str,
    id: String,
    version: i64,
    reminder: String,
    round: Option<i64>,
}
pub struct Grant {
    /// `{complete, snooze10, snooze60}` for the helper.
    pub tickets: Value,
    revoke: String,
}

fn valid(id: &Value) -> Option<&str> {
    id.as_str().filter(|id| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))
}

pub struct Toasts<'e>(&'e Engine);
impl Engine {
    pub fn toasts(&self) -> Toasts<'_> {
        Toasts(self)
    }
}

impl Toasts<'_> {
    fn digest(&self, ticket: &str) -> String {
        let scope = self.0.home.as_ref().map(|home| home.to_string_lossy().to_lowercase()).unwrap_or_default();
        ids::hex(&Sha256::digest(format!("{scope}\0{ticket}")))
    }
    /// The reminder this notification may still act on; `None` once it went stale.
    fn target(&self, payload: &Value) -> Result<Option<Target>> {
        let absent = |keys: &[&str]| keys.iter().all(|key| payload[*key].is_null());
        let number = |key: &str| payload[key].as_i64().filter(|n| *n > 0);
        if let (Some(task), Some(version), Some(reminder), true) = (
            valid(&payload["taskId"]),
            number("taskVersion"),
            valid(&payload["reminderId"]),
            absent(&["periodicId", "occurrenceId", "round"]),
        ) {
            let live = self.0.exists(
                "SELECT 1 FROM tasks t JOIN reminders r ON r.task_id = t.id
        WHERE t.id = ? AND t.version = ? AND t.status = 'todo' AND r.id = ? AND r.fire_at = t.reminder_at
        AND r.status IN ('pending', 'submitted', 'missed')
        AND (r.fire_at <= ? OR (r.status = 'pending' AND t.priority = 'medium' AND r.fire_at <= ?))",
                params![task, version, reminder, self.0.now(), iso(self.0.now_ms() + 10 * MINUTE_MS)],
            )?;
            return Ok(live.then(|| Target { kind: "task", id: task.into(), version, reminder: reminder.into(), round: None }));
        }
        let (Some(rule_id), Some(occurrence), Some(round), true) = (
            valid(&payload["periodicId"]),
            valid(&payload["occurrenceId"]),
            number("round"),
            absent(&["taskId", "reminderId", "taskVersion"]),
        ) else {
            return Ok(None);
        };
        let rule = self.0.periodic().get(rule_id)?;
        let current = &rule["currentOccurrence"];
        let live = rule["enabled"] == true
            && current["id"] == occurrence
            && current["ruleVersion"] == rule["version"]
            && current["round"] == round
            && current["result"] == "pending"
            && (current["delivery"] == "claimed" && current["channel"] == "system"
                || current["delivery"] == "submitted" && current["channel"] == "windows-toast");
        Ok(live.then(|| Target {
            kind: "periodic",
            id: rule_id.into(),
            version: rule["version"].as_i64().unwrap_or(0),
            reminder: occurrence.into(),
            round: Some(round),
        }))
    }

    /// Fresh tickets for a notification about to be shown; older ones for the same target end.
    pub fn grant(&self, payload: &Value) -> Result<Option<Grant>> {
        self.0.tx(|| {
            let Some(target) = self.target(payload)? else { return Ok(None) };
            let issued = self.0.now_ms();
            let expires = issued + if target.kind == "task" { 240 } else { 15 } * MINUTE_MS;
            let tickets: Vec<String> = (0..3).map(|_| ids::ticket()).collect();
            let hashes: Vec<String> = tickets.iter().map(|ticket| self.digest(ticket)).collect();
            self.0.run("DELETE FROM toast_actions WHERE expires <= ?", [issued])?;
            self.0.run(
                "INSERT OR REPLACE INTO toast_actions
        (kind, target, version, reminder, round, complete, snooze10, snooze60, issued, expires)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    target.kind, target.id, target.version, target.reminder, target.round, hashes[0], hashes[1], hashes[2],
                    issued, expires
                ],
            )?;
            let tickets = json!({ "complete": tickets[0], "snooze10": tickets[1], "snooze60": tickets[2] });
            Ok(Some(Grant { tickets, revoke: hashes[0].clone() }))
        })
    }
    pub fn revoke(&self, grant: &Grant) -> Result<()> {
        self.0.run("DELETE FROM toast_actions WHERE complete = ?", [&grant.revoke])?;
        Ok(())
    }

    /// Spend a ticket. `None` when it is unknown, expired, or its reminder has moved on.
    pub fn redeem(&self, ticket: &str) -> Result<Option<Value>> {
        let hash = self.digest(ticket);
        let result = self.0.tx(|| {
            type Row = (String, String, i64, String, Option<i64>, String, String, i64, i64);
            let row: Option<Row> = self.0.one(
                "DELETE FROM toast_actions WHERE complete = ?1 OR snooze10 = ?1 OR snooze60 = ?1
          RETURNING kind, target, version, reminder, round, complete, snooze10, issued, expires",
                [&hash],
                |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?, row.get(8)?))
                },
            )?;
            let Some((kind, id, version, reminder, round, complete, snooze10, issued, expires)) = row else { return Ok(None) };
            let now = self.0.now_ms();
            if now < issued || now >= expires {
                return Ok(None);
            }
            let (action, minutes) = if hash == complete {
                ("complete", None)
            } else if hash == snooze10 {
                ("snooze10", Some(10))
            } else {
                ("snooze60", Some(60))
            };
            if kind == "task" {
                let payload = json!({ "taskId": id, "taskVersion": version, "reminderId": reminder });
                if self.target(&payload)?.is_none() {
                    return Ok(None);
                }
                match minutes {
                    None => self.0.complete_task(&id, Some(version))?,
                    Some(minutes) => self.0.snooze_task(&id, &json!({ "expectedVersion": version, "minutes": minutes }))?,
                };
                return Ok(Some(json!({ "ok": true, "action": action, "taskId": id })));
            }
            let payload = json!({ "periodicId": id, "occurrenceId": reminder, "round": round });
            if self.target(&payload)?.is_none_or(|target| target.version != version) {
                return Ok(None);
            }
            let mut act = json!({ "action": if minutes.is_some() { "snooze" } else { "complete" },
                "occurrenceId": reminder, "round": round, "expectedVersion": version });
            if let Some(minutes) = minutes {
                act["minutes"] = json!(minutes);
            }
            self.0.periodic().action(&id, &act)?;
            Ok(Some(json!({ "ok": true, "action": action, "periodicId": id })))
        });
        // A refusal by the rules (already done, version moved on) is just an unusable ticket.
        match result {
            Err(error) if error.code != crate::Code::Internal => Ok(None),
            other => other,
        }
    }
}
