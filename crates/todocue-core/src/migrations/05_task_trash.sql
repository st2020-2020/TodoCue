CREATE TABLE trash_tasks AS SELECT *, '' AS deleted_at FROM tasks WHERE 0;
CREATE UNIQUE INDEX trash_tasks_id ON trash_tasks(id);
CREATE INDEX trash_tasks_date ON trash_tasks(deleted_at);
CREATE TABLE trash_reminders AS SELECT * FROM reminders WHERE 0;
CREATE UNIQUE INDEX trash_reminders_id ON trash_reminders(id);
CREATE INDEX trash_reminders_task ON trash_reminders(task_id);
CREATE TABLE trash_attachments AS SELECT * FROM attachments WHERE 0;
CREATE UNIQUE INDEX trash_attachments_id ON trash_attachments(id);
CREATE INDEX trash_attachments_task ON trash_attachments(task_id);
CREATE TABLE IF NOT EXISTS task_workflows (
  task_id TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
  version INTEGER NOT NULL,
  context TEXT NOT NULL,
  wait_data TEXT
);
CREATE TABLE trash_workflows (
  task_id TEXT PRIMARY KEY REFERENCES trash_tasks(id) ON DELETE CASCADE,
  version INTEGER NOT NULL,
  context TEXT NOT NULL
);
