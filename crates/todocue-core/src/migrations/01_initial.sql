CREATE TABLE settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE series (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  notes TEXT,
  project TEXT,
  priority TEXT NOT NULL DEFAULT 'none',
  estimate_minutes INTEGER,
  rule_kind TEXT NOT NULL,
  weekdays TEXT,
  scheduled_time TEXT,
  reminder_time TEXT,
  timezone TEXT NOT NULL,
  start_date TEXT NOT NULL,
  end_date TEXT,
  status TEXT NOT NULL DEFAULT 'active',
  stopped_at TEXT,
  generated_through TEXT,
  version INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);

CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  notes TEXT,
  project TEXT,
  priority TEXT NOT NULL DEFAULT 'none',
  estimate_minutes INTEGER,
  scheduled_date TEXT,
  scheduled_at TEXT,
  due_date TEXT,
  due_at TEXT,
  reminder_at TEXT,
  timezone TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'todo',
  completed_at TEXT,
  series_id TEXT REFERENCES series(id),
  occurrence_date TEXT,
  version INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX tasks_status_idx ON tasks(status);
CREATE INDEX tasks_scheduled_idx ON tasks(scheduled_date, scheduled_at);
CREATE INDEX tasks_due_idx ON tasks(due_date, due_at);
CREATE INDEX tasks_completed_idx ON tasks(completed_at);
CREATE UNIQUE INDEX tasks_series_occurrence_idx ON tasks(series_id, occurrence_date) WHERE series_id IS NOT NULL;

CREATE TABLE reminders (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id),
  fire_at TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  attempts INTEGER NOT NULL DEFAULT 0,
  last_error TEXT,
  submitted_at TEXT,
  channel TEXT,
  next_attempt_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX reminders_pending_idx ON reminders(status, fire_at);
CREATE INDEX reminders_task_idx ON reminders(task_id);

CREATE TABLE idempotency (
  key TEXT PRIMARY KEY,
  request_hash TEXT NOT NULL,
  status_code INTEGER NOT NULL,
  response_body TEXT NOT NULL,
  created_at TEXT NOT NULL
);
