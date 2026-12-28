//! Entities as the API returns them.

use rusqlite::Row;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

fn is_none<T>(value: &Option<T>) -> bool {
    value.is_none()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub task_id: String,
    pub name: String,
    pub media_type: String,
    pub size: i64,
    pub sha256: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    pub id: String,
    pub title: String,
    pub notes: Option<String>,
    pub project: Option<String>,
    pub priority: String,
    pub estimate_minutes: Option<i64>,
    pub scheduled_date: Option<String>,
    pub scheduled_at: Option<String>,
    pub due_date: Option<String>,
    pub due_at: Option<String>,
    pub reminder_at: Option<String>,
    pub timezone: String,
    pub status: String,
    pub completed_at: Option<String>,
    pub series_id: Option<String>,
    pub occurrence_date: Option<String>,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub origin: Option<String>,
    /// How many times its day was put off; absent when it never was.
    #[serde(default, skip_serializing_if = "is_none")]
    pub deferrals: Option<i64>,
}

impl Task {
    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            attachments: Vec::new(),
            id: row.get("id")?,
            title: row.get("title")?,
            notes: row.get("notes")?,
            project: row.get("project")?,
            priority: row.get("priority")?,
            estimate_minutes: row.get("estimate_minutes")?,
            scheduled_date: row.get("scheduled_date")?,
            scheduled_at: row.get("scheduled_at")?,
            due_date: row.get("due_date")?,
            due_at: row.get("due_at")?,
            reminder_at: row.get("reminder_at")?,
            timezone: row.get("timezone")?,
            status: row.get("status")?,
            completed_at: row.get("completed_at")?,
            series_id: row.get("series_id")?,
            occurrence_date: row.get("occurrence_date")?,
            version: row.get("version")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            origin: None,
            deferrals: None,
        })
    }
    pub fn open(&self) -> bool {
        self.status == "todo"
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Series {
    pub id: String,
    pub title: String,
    pub notes: Option<String>,
    pub project: Option<String>,
    pub priority: String,
    pub estimate_minutes: Option<i64>,
    pub rule: Rule,
    pub scheduled_time: Option<String>,
    pub reminder_time: Option<String>,
    pub timezone: String,
    pub start_date: String,
    pub end_date: Option<String>,
    pub status: String,
    pub stopped_at: Option<String>,
    pub generated_through: Option<String>,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Rule {
    Daily,
    Weekly { weekdays: Vec<i64> },
    /// Every so many days, counted from the series' start date.
    Interval { days: i64 },
    Monthly { day: i64 },
    Yearly { month: i64, day: i64 },
    /// Working days in mainland China, public holidays and make-up workdays included.
    Workday,
}
impl Rule {
    /// `rule_kind`, `weekdays` and `rule_data`: weekly rules have had their own column since v1, the
    /// fields of the others are JSON.
    pub fn columns(&self) -> (String, Option<String>, Option<String>) {
        let mut fields = json!(self);
        let kind = fields["kind"].as_str().unwrap_or_default().to_string();
        if let Rule::Weekly { weekdays } = self {
            return (kind, Some(json!(weekdays).to_string()), None);
        }
        let fields = fields.as_object_mut().map(std::mem::take).unwrap_or_default();
        let fields: Map<String, Value> = fields.into_iter().filter(|(key, _)| key != "kind").collect();
        (kind, None, (!fields.is_empty()).then(|| Value::Object(fields).to_string()))
    }
    fn from_columns(kind: &str, weekdays: Option<String>, data: Option<String>) -> Option<Self> {
        let mut fields: Map<String, Value> = match data {
            Some(data) => serde_json::from_str(&data).ok()?,
            None => Map::new(),
        };
        if kind == "weekly" {
            fields.insert("weekdays".into(), weekdays.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default());
        }
        fields.insert("kind".into(), json!(kind));
        serde_json::from_value(Value::Object(fields)).ok()
    }
}

impl Series {
    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        let kind: String = row.get("rule_kind")?;
        let rule = Rule::from_columns(&kind, row.get("weekdays")?, row.get("rule_data")?)
            .ok_or_else(|| rusqlite::Error::InvalidColumnName(format!("rule_kind {kind}")))?;
        Ok(Self {
            id: row.get("id")?,
            title: row.get("title")?,
            notes: row.get("notes")?,
            project: row.get("project")?,
            priority: row.get("priority")?,
            estimate_minutes: row.get("estimate_minutes")?,
            rule,
            scheduled_time: row.get("scheduled_time")?,
            reminder_time: row.get("reminder_time")?,
            timezone: row.get("timezone")?,
            start_date: row.get("start_date")?,
            end_date: row.get("end_date")?,
            status: row.get("status")?,
            stopped_at: row.get("stopped_at")?,
            generated_through: row.get("generated_through")?,
            version: row.get("version")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reminder {
    pub id: String,
    pub task_id: String,
    pub fire_at: String,
    pub status: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub submitted_at: Option<String>,
    pub channel: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Reminder {
    pub fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            task_id: row.get("task_id")?,
            fire_at: row.get("fire_at")?,
            status: row.get("status")?,
            attempts: row.get("attempts")?,
            last_error: row.get("last_error")?,
            submitted_at: row.get("submitted_at")?,
            channel: row.get("channel")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderedGroup {
    pub view: String,
    pub group: String,
    pub task_ids: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ordering {
    pub revision: i64,
    pub groups: Vec<OrderedGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub at: String,
    pub id: Option<String>,
    #[serde(skip_serializing_if = "is_none")]
    pub related: Option<Map<String, Value>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TodayItem {
    pub task: Task,
    pub reasons: Vec<&'static str>,
    pub section: &'static str,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Today {
    pub date: String,
    pub timezone: String,
    pub now: String,
    pub remaining: usize,
    pub items: Vec<TodayItem>,
    pub completed: Vec<Task>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Candidate {
    pub task: Task,
    pub group: &'static str,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Next {
    pub now: String,
    pub timezone: String,
    pub next: Option<Candidate>,
    pub candidates: Vec<Candidate>,
}

pub fn related(pairs: &[(&str, &str)]) -> Option<Map<String, Value>> {
    Some(pairs.iter().map(|(key, value)| (key.to_string(), json!(value))).collect())
}
