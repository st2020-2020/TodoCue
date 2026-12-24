//! What the lists show and in which order. Clients render this order; they never invent one.

use crate::{
    engine::{Engine, ListQuery, TimeFields, UpdateTask},
    error::{Code, Error, Result},
    ids,
    input::{self, Reader},
    model::{Candidate, Next, OrderedGroup, Ordering, Task, Today, TodayItem},
    time::{self, iso, local_date_of},
};
use serde_json::{json, Value};
use std::{
    cmp::{Ordering as Cmp, Reverse},
    collections::HashMap,
};

pub const VIEWS: &[&str] = &["all", "today", "upcoming"];

fn overdue(t: &Task, now: &str, today: &str) -> bool {
    match (&t.due_at, &t.due_date) {
        (Some(at), _) => at.as_str() < now,
        (_, Some(date)) => date.as_str() < today,
        _ => false,
    }
}
fn due_date(t: &Task) -> Option<String> {
    t.due_date.clone().or_else(|| t.due_at.as_ref().map(|at| local_date_of(at, &t.timezone)))
}
fn due_today(t: &Task, today: &str) -> bool {
    match (&t.due_at, &t.due_date) {
        (Some(at), _) => local_date_of(at, &t.timezone) == today,
        (_, Some(date)) => date == today,
        _ => false,
    }
}
fn scheduled_day(t: &Task) -> Option<String> {
    t.scheduled_date.clone().or_else(|| t.scheduled_at.as_ref().map(|at| local_date_of(at, &t.timezone)))
}
/// `Some(true)`: planned for later than now. `Some(false)`: its time has come.
fn planned_later(t: &Task, now: &str, today: &str) -> Option<bool> {
    match (&t.scheduled_at, &t.scheduled_date) {
        (Some(at), _) => Some(at.as_str() > now),
        (_, Some(date)) => Some(date.as_str() > today),
        _ => None,
    }
}
fn group(t: &Task, now: &str, today: &str) -> &'static str {
    if overdue(t, now, today) {
        "overdue"
    } else if due_today(t, today) {
        "due_today"
    } else if planned_later(t, now, today) == Some(false) {
        "scheduled_reached"
    } else {
        "unscheduled"
    }
}
fn rank(name: &str, order: &[&str]) -> usize {
    order.iter().position(|item| *item == name).unwrap_or(order.len())
}

/// `None` sorts last.
fn last_if_none(a: &Option<String>, b: &Option<String>) -> Cmp {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    }
}

/// Everything the order looks at, derived once per task instead of once per comparison.
struct Key {
    status: usize,
    finished: Reverse<String>,
    later: bool,
    later_date: String,
    group: usize,
    priority: Reverse<usize>,
    due: Option<String>,
    plan: Option<String>,
}

impl Key {
    fn of(engine: &Engine, t: &Task, now: &str, today: &str) -> Self {
        let later = t.open() && planned_later(t, now, today) == Some(true);
        let plan = engine.plan_date(t);
        Self {
            status: rank(&t.status, &["todo", "done", "skipped", "cancelled"]),
            finished: Reverse(if t.open() { String::new() } else { t.completed_at.as_ref().unwrap_or(&t.updated_at).clone() }),
            later,
            later_date: if later { plan.clone().unwrap_or_default() } else { String::new() },
            group: if t.open() {
                rank(group(t, now, today), &["overdue", "due_today", "scheduled_reached", "unscheduled"])
            } else {
                0
            },
            priority: Reverse(rank(&t.priority, crate::engine::PRIORITIES)),
            // A date-only deadline sorts after instants on the same day.
            due: t.due_at.clone().or_else(|| t.due_date.as_ref().map(|date| format!("{date}T99"))),
            // A timeline: by day, then the tasks with a clock time, earliest first, then date-only ones.
            plan: plan.map(|date| match &t.scheduled_at {
                Some(at) => format!("{date}|0|{at}"),
                None => format!("{date}|1"),
            }),
        }
    }
    fn compare(&self, other: &Self) -> Cmp {
        let status = self.status.cmp(&other.status);
        if status != Cmp::Equal || self.status != 0 {
            return status.then_with(|| self.finished.cmp(&other.finished));
        }
        self.later
            .cmp(&other.later)
            .then_with(|| self.later_date.cmp(&other.later_date))
            .then_with(|| self.group.cmp(&other.group))
            .then_with(|| self.priority.cmp(&other.priority))
            .then_with(|| last_if_none(&self.due, &other.due))
            .then_with(|| last_if_none(&self.plan, &other.plan))
    }
}

fn human_date(date: &str, today: &str) -> String {
    if date == today {
        "今天".into()
    } else if date == time::add_days(today, -1) {
        "昨天".into()
    } else if date == time::add_days(today, 1) {
        "明天".into()
    } else {
        let number = |part: &str| part.trim_start_matches('0').to_string();
        format!("{}月{}日", number(&date[5..7]), number(&date[8..10]))
    }
}

fn describe(t: &Task, group: &str, today: &str) -> String {
    let zone = &t.timezone;
    let date = |date: &Option<String>| human_date(date.as_deref().unwrap_or(today), today);
    match group {
        "overdue" => match &t.due_at {
            Some(at) => format!("已逾期，截止 {}", time::month_day_time(at, zone)),
            None => format!("已逾期，截止 {}", date(&t.due_date)),
        },
        "due_today" => match &t.due_at {
            Some(at) => format!("今天 {} 截止", time::local_time_of(at, zone)),
            None => "今天截止".into(),
        },
        "scheduled_reached" => match (scheduled_day(t), &t.scheduled_at) {
            (Some(day), Some(at)) if day == today => format!("计划 {} 开始", time::local_time_of(at, zone)),
            (Some(day), None) if day == today => "今天计划处理".into(),
            (day, _) => format!("{}的计划尚未完成", date(&day)),
        },
        _ => match (&t.due_at, &t.due_date) {
            (Some(at), _) => format!("截止 {}，未安排时间", time::month_day_time(at, zone)),
            (_, Some(_)) => format!("截止 {}，未安排时间", date(&t.due_date)),
            _ => "未安排时间".into(),
        },
    }
}

impl Engine {
    /// The plan decides; a deadline only stands in when there is none.
    pub fn plan_date(&self, t: &Task) -> Option<String> {
        scheduled_day(t).or_else(|| due_date(t))
    }

    /// Runtime order, with `first` deciding before it.
    fn sort_by<T>(&self, items: Vec<T>, now_ms: i64, task: impl Fn(&T) -> &Task, first: impl Fn(&T) -> usize) -> Vec<T> {
        let (now, today) = (iso(now_ms), time::local_date(now_ms, &self.timezone));
        let mut keyed: Vec<_> = items
            .into_iter()
            .map(|item| (first(&item), Key::of(self, task(&item), &now, &today), item))
            .collect();
        keyed.sort_by(|(first_a, a, x), (first_b, b, y)| {
            first_a.cmp(first_b).then_with(|| a.compare(b)).then_with(|| {
                let (x, y) = (task(x), task(y));
                if a.status != 0 { Cmp::Equal } else { x.created_at.cmp(&y.created_at).then_with(|| x.id.cmp(&y.id)) }
            })
        });
        keyed.into_iter().map(|(_, _, item)| item).collect()
    }
    pub(crate) fn sort_tasks(&self, tasks: &mut Vec<Task>, now_ms: i64) {
        *tasks = self.sort_by(std::mem::take(tasks), now_ms, |task| task, |_| 0);
    }

    // ---- manual order --------------------------------------------------------------------------

    pub fn ordering(&self) -> Result<Ordering> {
        let (revision, groups): (i64, String) = self
            .one("SELECT revision, groups FROM list_ordering WHERE singleton = 1", [], |row| Ok((row.get(0)?, row.get(1)?)))?
            .ok_or_else(|| Error::internal("list ordering is missing"))?;
        Ok(Ordering { revision, groups: serde_json::from_str(&groups)? })
    }

    fn list_group(&self, t: &Task, view: &str, now: &str, today: &str) -> Option<String> {
        match view {
            "all" => Some(t.project.clone().unwrap_or_default()),
            "upcoming" => self.plan_date(t).filter(|date| date.as_str() > today),
            _ => {
                let section = if overdue(t, now, today) {
                    "overdue"
                } else if due_today(t, today) {
                    "must"
                } else if scheduled_day(t).is_some_and(|day| day.as_str() <= today) {
                    "scheduled"
                } else {
                    return None;
                };
                Some(format!("{today}:{section}"))
            }
        }
    }

    /// Apply the saved order within each group, leaving every group's positions in the list alone.
    /// Mixing group-specific ranks in one comparator would not be transitive.
    pub(crate) fn order_tasks(&self, tasks: Vec<Task>, view: &str, ordering: &Ordering) -> Result<Vec<Task>> {
        if !ordering.groups.iter().any(|group| group.view == view) {
            return Ok(tasks);
        }
        let (now, today) = (self.now(), self.today());
        let mut slots: Vec<Option<Task>> = tasks.into_iter().map(Some).collect();
        let mut partitions: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, task) in slots.iter().enumerate() {
            if let Some(task) = task.as_ref().filter(|task| task.open()) {
                if let Some(group) = self.list_group(task, view, &now, &today) {
                    partitions.entry(group).or_default().push(index);
                }
            }
        }
        for (group, positions) in partitions {
            let Some(saved) = ordering.groups.iter().find(|g| g.view == view && g.group == group) else { continue };
            let ranks: HashMap<&str, usize> = saved.task_ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
            let mut items: Vec<Task> = positions.iter().filter_map(|index| slots[*index].take()).collect();
            items.sort_by_key(|task| ranks.get(task.id.as_str()).copied().unwrap_or(usize::MAX));
            for (index, task) in positions.into_iter().zip(items) {
                slots[index] = Some(task);
            }
        }
        Ok(slots.into_iter().flatten().collect())
    }

    fn ordering_at(&self, expected: i64) -> Result<Ordering> {
        let state = self.ordering()?;
        if state.revision == expected { Ok(state) } else { Err(Error::conflict("list ordering", expected, state.revision)) }
    }
    /// Keeps one undo receipt; any later task write drops it (database triggers), so undo never
    /// overwrites someone else's edit.
    fn save_ordering(&self, groups: &[OrderedGroup], before: &Ordering, moved: Option<&Task>) -> Result<(Ordering, String)> {
        let token = ids::uuid();
        let undo = json!({ "token": token, "groups": before.groups, "task": moved.map(|task| json!({
            "id": task.id, "project": task.project, "scheduledDate": task.scheduled_date, "scheduledAt": task.scheduled_at,
        })) });
        self.run(
            "UPDATE list_ordering SET groups = ?, revision = revision + 1, undo = ? WHERE singleton = 1",
            [serde_json::to_string(groups)?, undo.to_string()],
        )?;
        self.queue("task.updated", moved.map(|task| task.id.as_str()), None);
        Ok((self.ordering()?, token))
    }

    pub fn move_task(&self, id: &str, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let view = input.required("view", input::one_of(VIEWS));
        let source = input.required("sourceGroup", input::text(0, 200));
        let target_group = input.required("targetGroup", input::text(0, 200));
        let before_id = input.required_nullable("beforeId");
        let expected_version = input.required("expectedVersion", input::any_int);
        let expected_revision = input.required("expectedRevision", input::any_int);
        let allow_past_deadline = input.optional("allowPastDeadline", input::boolean).unwrap_or(false);
        input.finish()?;
        self.ensure_series()?;
        self.tx(|| {
            let before = self.ordering_at(expected_revision)?;
            let task = self.task(id)?;
            Self::check_version(id, task.version, Some(expected_version))?;
            if !task.open() {
                return Err(Error::invalid_state("只能移动未完成任务"));
            }
            let (now, today) = (self.now(), self.today());
            if self.list_group(&task, &view, &now, &today).as_deref() != Some(&source) {
                return Err(Error::invalid_state("任务分组已改变，请刷新后重试"));
            }
            if before_id.as_deref() == Some(id) {
                return Err(Error::validation("不能将任务插入自身之前"));
            }
            let crossing = source != target_group;
            let mut moved = task.clone();
            if crossing {
                let mut patch = UpdateTask { expected_version: Some(task.version), ..UpdateTask::default() };
                match view.as_str() {
                    "today" => return Err(Error::validation("此分组由截止日期决定，请编辑日期")),
                    "all" => {
                        if input::length(&target_group) > 100 || input::trim(&target_group) != target_group {
                            return Err(Error::validation("无效的项目名称"));
                        }
                        patch.project = Some(Some(target_group.clone()).filter(|name| !name.is_empty()));
                    }
                    _ => {
                        let date = time::assert_date(&target_group, "targetGroup")?;
                        if date <= today {
                            return Err(Error::validation("即将到来的目标日期必须晚于今天"));
                        }
                        let at = task
                            .scheduled_at
                            .as_ref()
                            .map(|at| {
                                let clock = time::local_time_exact(at, &task.timezone);
                                time::parse_instant(&format!("{date}T{clock}"), &task.timezone, "instant")
                            })
                            .transpose()?;
                        let past = due_date(&task).is_some_and(|due| {
                            date > due || matches!((&at, &task.due_at), (Some(at), Some(due)) if at > due)
                        });
                        if past && !allow_past_deadline {
                            return Err(Error::new(
                                Code::DeadlineConfirmationRequired,
                                "计划晚于截止时间，请确认保留截止日期并改期",
                            ));
                        }
                        patch.times = TimeFields {
                            scheduled_date: Some(at.is_none().then_some(date)),
                            scheduled_at: Some(at),
                            ..TimeFields::default()
                        };
                    }
                }
                moved = self.update_task(id, &patch)?;
            }
            let query = ListQuery::parse(&json!({ "view": view }))?;
            let mut target: Vec<String> = self
                .list_tasks(&query)?
                .iter()
                .filter(|t| t.id != id && self.list_group(t, &view, &now, &today).as_deref() == Some(&target_group))
                .map(|t| t.id.clone())
                .collect();
            let index = match &before_id {
                None => target.len(),
                Some(before) => target
                    .iter()
                    .position(|id| id == before)
                    .ok_or_else(|| Error::invalid_state("目标任务已移动或完成，请刷新后重试"))?,
            };
            target.insert(index, moved.id.clone());
            let mut groups = before.groups.clone();
            groups.retain(|group| !(group.view == view && group.group == target_group));
            for group in groups.iter_mut().filter(|group| group.view == view) {
                group.task_ids.retain(|task| task != id);
            }
            groups.push(OrderedGroup { view: view.clone(), group: target_group.clone(), task_ids: target });
            let (ordering, token) = self.save_ordering(&groups, &before, crossing.then_some(&task))?;
            Ok(json!({ "task": moved, "ordering": ordering, "undoToken": token }))
        })
    }

    pub fn reset_order(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let view = input.required("view", input::one_of(VIEWS));
        let name = input.required("group", input::text(0, 200));
        let expected = input.required("expectedRevision", input::any_int);
        input.finish()?;
        self.tx(|| {
            let before = self.ordering_at(expected)?;
            let groups: Vec<_> = before.groups.iter().filter(|g| g.view != view || g.group != name).cloned().collect();
            let (ordering, token) = self.save_ordering(&groups, &before, None)?;
            Ok(json!({ "ordering": ordering, "undoToken": token }))
        })
    }

    pub fn undo_order(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let token = input.required("token", input::string);
        let expected = input.required("expectedRevision", input::any_int);
        input.finish()?;
        self.tx(|| {
            self.ordering_at(expected)?;
            let undo: Option<String> =
                self.one("SELECT undo FROM list_ordering WHERE singleton = 1", [], |row| row.get(0))?.flatten();
            let undo: Value = undo.map(|text| serde_json::from_str(&text)).transpose()?.unwrap_or_default();
            if undo["token"] != token {
                return Err(Error::invalid_state("任务列表已改变，无法撤销这次移动"));
            }
            let task = &undo["task"];
            let id = task["id"].as_str();
            if let Some(id) = id {
                let mut patch = task.clone();
                patch.as_object_mut().map(|patch| patch.remove("id"));
                self.update_task(id, &UpdateTask::parse(&patch)?)?;
            }
            self.run(
                "UPDATE list_ordering SET groups = ?, revision = revision + 1, undo = NULL WHERE singleton = 1",
                [undo["groups"].to_string()],
            )?;
            self.queue("task.updated", id, None);
            Ok(json!({ "ordering": self.ordering()? }))
        })
    }

    // ---- today, next and the board -------------------------------------------------------------

    fn open_tasks(&self) -> Result<Vec<Task>> {
        self.hydrate(self.all("SELECT * FROM tasks WHERE status = 'todo'", [], Task::from_row)?)
    }
    pub fn today_view(&self) -> Result<Today> {
        self.ensure_series()?;
        self.build_today(&self.open_tasks()?, self.now_ms(), &self.ordering()?)
    }
    fn build_today(&self, tasks: &[Task], now_ms: i64, ordering: &Ordering) -> Result<Today> {
        let (now, today) = (iso(now_ms), time::local_date(now_ms, &self.timezone));
        let mut items = Vec::new();
        for task in tasks {
            let mut reasons = Vec::new();
            let mut section = "scheduled";
            if overdue(task, &now, &today) {
                (reasons, section) = (vec!["overdue"], "overdue");
            } else if due_today(task, &today) {
                (reasons, section) = (vec!["due_today"], "must");
            }
            match scheduled_day(task) {
                Some(day) if day == today => reasons.push("scheduled_today"),
                Some(day) if day < today => reasons.push("carried_over"),
                _ => {}
            }
            if !reasons.is_empty() {
                items.push(TodayItem { task: task.clone(), reasons, section });
            }
        }
        let mut items = self.sort_by(items, now_ms, |item| &item.task, |item| rank(item.section, &["overdue", "must", "scheduled"]));
        let ordered = self.order_tasks(items.iter().map(|item| item.task.clone()).collect(), "today", ordering)?;
        let positions: HashMap<&str, usize> = ordered.iter().enumerate().map(|(i, task)| (task.id.as_str(), i)).collect();
        items.sort_by_key(|item| positions.get(item.task.id.as_str()).copied());
        let completed = self.hydrate(self.all(
            "SELECT * FROM tasks WHERE status = 'done' AND completed_at >= ? AND completed_at < ? ORDER BY completed_at DESC",
            [time::start_of_day(&today, &self.timezone)?, time::end_of_day(&today, &self.timezone)?],
            Task::from_row,
        )?)?;
        Ok(Today { date: today, timezone: self.timezone.clone(), now, remaining: items.len(), items, completed })
    }

    pub fn next_view(&self) -> Result<Next> {
        self.ensure_series()?;
        let (now, tasks) = (self.now_ms(), self.open_tasks()?);
        let today = self.build_today(&tasks, now, &self.ordering()?)?;
        Ok(self.build_next(&tasks, now, &today))
    }
    fn build_next(&self, tasks: &[Task], now_ms: i64, today_view: &Today) -> Next {
        let (now, today) = (iso(now_ms), time::local_date(now_ms, &self.timezone));
        let candidates = tasks
            .iter()
            .filter(|task| planned_later(task, &now, &today) != Some(true))
            .map(|task| {
                let group = group(task, &now, &today);
                Candidate { task: task.clone(), group, reason: describe(task, group, &today) }
            })
            .collect();
        let mut candidates = self.sort_by(candidates, now_ms, |item: &Candidate| &item.task, |_| 0);
        let positions: HashMap<&str, usize> =
            today_view.items.iter().enumerate().map(|(i, item)| (item.task.id.as_str(), i)).collect();
        candidates.sort_by_key(|item| positions.get(item.task.id.as_str()).copied().unwrap_or(usize::MAX));
        Next { now, timezone: self.timezone.clone(), next: candidates.first().cloned(), candidates }
    }

    /// One consistent snapshot of every list, with the revision it belongs to.
    pub fn board(&self) -> Result<Value> {
        self.ensure_series()?;
        self.tx(|| {
            let (now, context, ordering) = (self.now_ms(), self.context(), self.ordering()?);
            let waiting = self.pending_review()?;
            let (review, mut tasks): (Vec<_>, Vec<_>) =
                self.open_tasks()?.into_iter().partition(|task| waiting.contains(&task.id));
            self.sort_tasks(&mut tasks, now);
            let today = self.build_today(&tasks, now, &ordering)?;
            let next = self.build_next(&tasks, now, &today);
            let date = today.date.clone();
            let upcoming = tasks.iter().filter(|task| self.plan_date(task).is_some_and(|day| day > date)).cloned().collect();
            Ok(json!({
                "context": context, "today": today, "next": next,
                "all": self.order_tasks(tasks, "all", &ordering)?,
                "upcoming": self.order_tasks(upcoming, "upcoming", &ordering)?,
                "ordering": ordering, "review": review,
            }))
        })
    }
}
