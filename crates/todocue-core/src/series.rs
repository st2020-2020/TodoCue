//! Repeating tasks: a rule and the instances it generates ahead of time.

use crate::{
    engine::{blank_to_null, CreateTask, Engine, PRIORITIES},
    error::{Error, Result},
    ids,
    input::{self, Reader},
    model::{related, Rule, Series, Task},
    recurrence::{next_occurrence, occurs_on},
    time,
};
use rusqlite::{named_params, params};
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct RuleInput(pub Rule);

impl RuleInput {
    pub fn read(input: &mut Reader, key: &'static str, required: bool) -> Option<Self> {
        let value = match input.raw(key) {
            Some(value) => value,
            None if required => {
                input.issue(key, "Invalid input: expected object, received undefined");
                return None;
            }
            None => return None,
        };
        let mut fields = Reader::new(value);
        let rule = match value["kind"].as_str() {
            Some("daily") => Rule::Daily,
            Some("weekly") => {
                let mut weekdays = fields.required("weekdays", input::list(1, 7, input::int(1, 7)));
                weekdays.sort_unstable();
                weekdays.dedup();
                Rule::Weekly { weekdays }
            }
            Some("interval") => Rule::Interval { days: fields.required("days", input::int(2, 365)) },
            Some("monthly") => Rule::Monthly { day: fields.required("day", input::int(1, 31)) },
            Some("yearly") => Rule::Yearly {
                month: fields.required("month", input::int(1, 12)),
                day: fields.required("day", input::int(1, 31)),
            },
            Some("workday") => Rule::Workday,
            _ => {
                input.issue(&format!("{key}.kind"), "Invalid input");
                return None;
            }
        };
        let result = fields.finish_loose();
        let valid = result.is_ok();
        input.nested(key, result);
        valid.then_some(Self(rule))
    }
    /// A stored rule has to pass the same checks as one that comes in.
    pub fn check(rule: &Rule) -> Result<()> {
        let value = json!({ "rule": rule });
        let mut input = Reader::new(&value);
        Self::read(&mut input, "rule", true);
        input.finish()
    }
}

#[derive(Clone, Debug)]
pub struct CreateSeries {
    pub title: String,
    pub notes: Option<String>,
    pub project: Option<String>,
    pub priority: String,
    pub estimate_minutes: Option<i64>,
    pub rule: Rule,
    pub scheduled_time: Option<String>,
    pub reminder_time: Option<String>,
    pub timezone: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}
impl CreateSeries {
    pub fn parse(value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let parsed = Self {
            title: input.required("title", input::title),
            notes: input.nullable("notes", input::text(0, 4000)).flatten(),
            project: input.nullable("project", input::trimmed(0, 100)).flatten(),
            priority: input.optional("priority", input::one_of(PRIORITIES)).unwrap_or_else(|| "none".into()),
            estimate_minutes: input.nullable("estimateMinutes", input::int(0, i64::MAX)).flatten(),
            rule: RuleInput::read(&mut input, "rule", true).map_or(Rule::Daily, |rule| rule.0),
            scheduled_time: input.nullable("scheduledTime", input::clock).flatten(),
            reminder_time: input.nullable("reminderTime", input::clock).flatten(),
            timezone: input.optional("timezone", input::text(1, usize::MAX)),
            start_date: input.optional("startDate", input::date),
            end_date: input.nullable("endDate", input::date).flatten(),
        };
        input.finish().map(|_| parsed)
    }
}

impl Engine {
    pub fn series(&self, id: &str) -> Result<Series> {
        self.one("SELECT * FROM series WHERE id = ?", [id], Series::from_row)?.ok_or_else(|| Error::not_found("series", id))
    }
    pub fn list_series(&self, status: Option<&str>) -> Result<Vec<Series>> {
        match status {
            Some(status) => self.all("SELECT * FROM series WHERE status = ? ORDER BY created_at", [status], Series::from_row),
            None => self.all("SELECT * FROM series ORDER BY created_at", [], Series::from_row),
        }
    }
    pub fn series_tasks(&self, id: &str) -> Result<Vec<Task>> {
        self.hydrate(self.all("SELECT * FROM tasks WHERE series_id = ? ORDER BY occurrence_date ASC", [id], Task::from_row)?)
    }

    pub(crate) fn create_repeating(&self, input: &CreateTask, rule: &RuleInput) -> Result<(Task, Series)> {
        let zone = self.zone_or_default(input.timezone.as_deref())?;
        let mut scheduled_time = input.scheduled_time.clone();
        let mut start = input.start_date.clone().or_else(|| input.times.scheduled_date.clone().flatten());
        if let Some(Some(at)) = &input.times.scheduled_at {
            let at = time::parse_instant(at, &zone, "scheduledAt")?;
            scheduled_time.get_or_insert_with(|| time::local_time_of(&at, &zone));
            start.get_or_insert_with(|| time::local_date_of(&at, &zone));
        }
        let mut reminder_time = input.reminder_time.clone();
        if let (None, Some(Some(at))) = (&reminder_time, &input.times.reminder_at) {
            reminder_time = Some(time::local_time_of(&time::parse_instant(at, &zone, "reminderAt")?, &zone));
        }
        let (series, tasks) = self.create_series(
            CreateSeries {
                title: input.title.clone(),
                notes: input.notes.clone(),
                project: input.project.clone(),
                priority: input.priority.clone().unwrap_or_else(|| "none".into()),
                estimate_minutes: input.estimate_minutes,
                rule: rule.0.clone(),
                scheduled_time,
                reminder_time,
                timezone: Some(zone),
                start_date: Some(start.unwrap_or_else(|| self.today())),
                end_date: input.end_date.clone(),
            },
            None,
        )?;
        let first = tasks.into_iter().next().ok_or_else(|| {
            Error::validation("repeat rule produces no instances before its end date").with(json!({ "rule": rule.0 }))
        })?;
        Ok((first, series))
    }

    pub fn create_series(&self, input: CreateSeries, origin: Option<&str>) -> Result<(Series, Vec<Task>)> {
        let timezone = self.zone_or_default(input.timezone.as_deref())?;
        if matches!((&input.end_date, &input.start_date), (Some(end), Some(start)) if end < start) {
            return Err(Error::validation("endDate must not be before startDate"));
        }
        let now = self.now();
        let series = Series {
            id: ids::series(),
            title: input.title,
            notes: input.notes,
            project: blank_to_null(input.project),
            priority: input.priority,
            estimate_minutes: input.estimate_minutes,
            rule: input.rule,
            scheduled_time: input.scheduled_time,
            reminder_time: input.reminder_time,
            timezone,
            start_date: input.start_date.unwrap_or_else(|| self.today()),
            end_date: input.end_date,
            status: "active".into(),
            stopped_at: None,
            generated_through: None,
            version: 1,
            created_at: now.clone(),
            updated_at: now,
        };
        self.tx(|| {
            self.save_series(&series, true)?;
            self.queue("series.created", Some(&series.id), None);
            let mut tasks = self.generate(&series)?;
            let first = tasks.len().min(1);
            self.stamp_origin(&mut tasks[..first], origin)?;
            Ok((self.series(&series.id)?, tasks))
        })
    }

    pub(crate) fn save_series(&self, s: &Series, insert: bool) -> Result<()> {
        let (kind, weekdays, data) = s.rule.columns();
        self.run(
            if insert {
                "INSERT INTO series (id, title, notes, project, priority, estimate_minutes, rule_kind, weekdays, rule_data, scheduled_time,
             reminder_time, timezone, start_date, end_date, status, stopped_at, generated_through, version, created_at, updated_at)
           VALUES (:id, :title, :notes, :project, :priority, :estimate, :kind, :weekdays, :data, :scheduled_time,
             :reminder_time, :timezone, :start, :end, :status, :stopped, :through, :version, :created, :updated)"
            } else {
                "UPDATE series SET title=:title, notes=:notes, project=:project, priority=:priority, estimate_minutes=:estimate,
             rule_kind=:kind, weekdays=:weekdays, rule_data=:data, scheduled_time=:scheduled_time, reminder_time=:reminder_time,
             timezone=:timezone, start_date=:start, end_date=:end, status=:status, stopped_at=:stopped, generated_through=:through,
             version=:version, created_at=:created, updated_at=:updated WHERE id=:id"
            },
            named_params! {
                ":id": s.id, ":title": s.title, ":notes": s.notes, ":project": s.project, ":priority": s.priority,
                ":estimate": s.estimate_minutes, ":kind": kind, ":weekdays": weekdays, ":data": data,
                ":scheduled_time": s.scheduled_time, ":reminder_time": s.reminder_time, ":timezone": s.timezone,
                ":start": s.start_date, ":end": s.end_date, ":status": s.status, ":stopped": s.stopped_at,
                ":through": s.generated_through, ":version": s.version, ":created": s.created_at, ":updated": s.updated_at,
            },
        )?;
        Ok(())
    }

    /// Instances after today are cancelled; today's and the history stay.
    pub fn stop_series(&self, id: &str, expected: Option<i64>) -> Result<(Series, Vec<String>)> {
        self.tx(|| {
            let mut series = self.series(id)?;
            Self::check_version(id, series.version, expected)?;
            if series.status == "stopped" {
                return Ok((series, Vec::new()));
            }
            let now = self.now();
            series.status = "stopped".into();
            series.stopped_at = Some(now.clone());
            series.version += 1;
            series.updated_at = now;
            self.run(
                "UPDATE series SET status = 'stopped', stopped_at = ?, version = ?, updated_at = ? WHERE id = ?",
                params![series.stopped_at, series.version, series.updated_at, id],
            )?;
            self.queue("series.updated", Some(id), None);
            let future = self.all(
                "SELECT * FROM tasks WHERE series_id = ? AND status = 'todo' AND occurrence_date > ?",
                [id, &self.today()],
                Task::from_row,
            )?;
            let mut cancelled = Vec::new();
            for mut task in future {
                task.status = "cancelled".into();
                self.write_task(&mut task)?;
                self.cancel_reminders(&task.id)?;
                self.queue("task.updated", Some(&task.id), None);
                cancelled.push(task.id);
            }
            Ok((series, cancelled))
        })
    }

    /// Top up every active series to the horizon. Reads stay out of a write transaction when there
    /// is nothing to add.
    pub fn ensure_series(&self) -> Result<usize> {
        let horizon = time::add_days(&self.today(), self.horizon_days);
        let mut needing = self.list_series(Some("active"))?;
        needing.retain(|series| match &series.generated_through {
            None => true,
            Some(through) => *through < horizon && !series.end_date.as_ref().is_some_and(|end| through >= end),
        });
        if needing.is_empty() {
            return Ok(0);
        }
        self.tx(|| needing.iter().try_fold(0, |count, series| Ok(count + self.generate(series)?.len())))
    }

    fn generate(&self, series: &Series) -> Result<Vec<Task>> {
        let (today, now) = (self.today(), self.now());
        let mut from =
            series.generated_through.as_ref().map_or_else(|| series.start_date.clone(), |through| time::add_days(through, 1));
        if from < today {
            from = today.clone();
        }
        let mut to = time::add_days(&today, self.horizon_days);
        if let Some(end) = series.end_date.as_ref().filter(|end| **end < to) {
            to.clone_from(end);
        }
        let mut created = Vec::new();
        let mut days = Vec::new();
        let mut day = from.clone();
        while day <= to {
            if occurs_on(&series.rule, &series.start_date, &day) {
                days.push(day.clone());
            }
            day = time::add_days(&day, 1);
        }
        if days.is_empty() && !self.exists("SELECT 1 FROM tasks WHERE series_id = ? AND occurrence_date >= ?", [&series.id, &today])? {
            // Rules that skip the whole window (yearly, a start months away) still show their next one.
            let after = if from > to { from } else { time::add_days(&to, 1) };
            let next = next_occurrence(&series.rule, &series.start_date, &after);
            if let Some(next) = next.filter(|next| series.end_date.as_ref().is_none_or(|end| next <= end)) {
                to.clone_from(&next);
                days.push(next);
            }
        }
        for day in days {
            let id = ids::occurrence(&series.id, &day);
            // A deleted instance waits in the Trash under the id its replacement would get.
            let taken = self.exists("SELECT 1 FROM tasks WHERE series_id = ? AND occurrence_date = ?", [&series.id, &day])?
                || self.exists("SELECT 1 FROM trash_tasks WHERE id = ?", [&id])?;
            if !taken {
                let at = |clock: &Option<String>| {
                    clock.as_ref().map(|clock| time::local_to_utc(&day, clock, &series.timezone)).transpose()
                };
                let scheduled_at = at(&series.scheduled_time)?;
                let task = Task {
                    id,
                    title: series.title.clone(),
                    notes: series.notes.clone(),
                    project: series.project.clone(),
                    priority: series.priority.clone(),
                    estimate_minutes: series.estimate_minutes,
                    scheduled_date: scheduled_at.is_none().then(|| day.clone()),
                    scheduled_at,
                    // Never one that is already in the past when the instance is made.
                    reminder_at: at(&series.reminder_time)?.filter(|at| *at > now),
                    timezone: series.timezone.clone(),
                    status: "todo".into(),
                    series_id: Some(series.id.clone()),
                    occurrence_date: Some(day.clone()),
                    version: 1,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                    ..Task::default()
                };
                self.insert_task(&task)?;
                self.queue("task.created", Some(&task.id), related(&[("seriesId", &series.id)]));
                self.sync_reminder(&task)?;
                created.push(task);
            }
        }
        if series.generated_through.as_ref().is_none_or(|through| *through < to) {
            self.run("UPDATE series SET generated_through = ? WHERE id = ?", [&to, &series.id])?;
        }
        Ok(created)
    }
}
