CREATE TRIGGER IF NOT EXISTS close_task_workflow_wait AFTER UPDATE OF status ON tasks
  WHEN NEW.status <> 'todo'
  BEGIN
    UPDATE task_workflows SET wait_data = NULL, version = version + 1
    WHERE task_id = NEW.id AND wait_data IS NOT NULL;
  END;
CREATE TABLE IF NOT EXISTS toast_actions (
  kind TEXT NOT NULL, target TEXT NOT NULL, version INTEGER NOT NULL, reminder TEXT NOT NULL, round INTEGER,
  complete TEXT UNIQUE NOT NULL, snooze10 TEXT UNIQUE NOT NULL, snooze60 TEXT UNIQUE NOT NULL,
  issued INTEGER NOT NULL, expires INTEGER NOT NULL, PRIMARY KEY (kind, target)
);
