//! Every command, its options, and the words help uses for them.

use crate::args::{Command, Flag, Program};

const EXPECT: &[Flag] = &[("--expect <version>", "expected version")];
const EXPECT_BARE: &[Flag] = &[("--expect <version>", "")];
const PORT: &[Flag] = &[("--port <n>", "")];
const TIMES: &[Flag] = &[
    ("--attach <file>", "attach a local file (repeat for multiple files) (default: [])"),
    ("-n, --notes <text>", "notes"),
    ("-p, --project <name>", "project"),
    ("-P, --priority <level>", "none (普通) | low (低) | medium (重要) | high (紧急)"),
    ("-e, --estimate <minutes>", "estimated minutes (integer, 0–43200)"),
    ("-d, --date <date>", "plan date: YYYY-MM-DD | today | tomorrow | +Nd"),
    ("-a, --at <time>", "plan time: HH:mm | \"tomorrow 09:00\" | \"YYYY-MM-DD HH:mm\" | +30m | ISO"),
    ("--due <date>", "due date (same forms as --date)"),
    ("--due-at <time>", "due time (same forms as --at)"),
    ("-r, --remind <time>", "reminder time (same forms as --at)"),
    ("--tz <zone>", "IANA timezone for interpreting local times"),
];
const REPEATING: &[Flag] = &[
    ("--repeat <rule>", "daily | weekly | monthly | yearly | workday | interval"),
    ("--weekdays <list>", "for weekly: mon,wed,fri or 1,3,5"),
    ("--on <day>", "for monthly: 1-31 (31 = last day of the month); for yearly: MM-DD"),
    ("--every <days>", "for interval: every so many days (2-365), counted from the first date"),
    ("--time <HH:mm>", "recurring: local time of each instance"),
    ("--remind-time <HH:mm>", "recurring: local reminder time of each instance"),
    ("--start <date>", "recurring: first date"),
    ("--end <date>", "recurring: last date"),
    ("--idempotency-key <key>", "reuse to make retries safe"),
];
const CLEARING: &[Flag] = &[
    ("-t, --title <title>", ""),
    ("--remove-attachment <id>", "remove an attachment in the same edit (repeatable) (default: [])"),
    ("--clear-estimate", "clear the estimated duration"),
    ("--clear-schedule", ""),
    ("--clear-due", ""),
    ("--clear-remind", ""),
    ("--clear-project", ""),
    ("--clear-notes", ""),
    ("--expect <version>", "expected version"),
];
const PERIODIC: &[Flag] = &[
    ("--every <interval>", "interval: 30, 30m, 1h"),
    ("--weekdays <days>", "mon,wed,sat or 1,3,6; default every day"),
    ("--between <range>", "HH:mm-HH:mm; repeat for multiple windows; default 09:00-18:00 (default: [])"),
    ("--mode <mode>", "after_completion (default: the timer restarts when you complete) | fixed (clock-aligned times)"),
    ("--follow-up <minutes>", "after_completion: re-ask this many minutes after an unanswered cue, up to 3 times; 0 = off (default 10)"),
    ("--tz <timezone>", "IANA timezone (default runtime timezone)"),
    ("--idempotency-key <key>", "preserve this key and payload on retry"),
];
const PERIODIC_ACTION: &[Flag] = &[
    ("--expect <version>", ""),
    ("--occurrence <id>", "current occurrence ID"),
    ("--round <number>", "delivery round"),
    ("--minutes <number>", "snooze interval; default 10"),
    ("--idempotency-key <key>", ""),
];

const fn command(path: &'static str, args: &'static str, about: &'static str, options: &'static [&'static [Flag]]) -> Command {
    Command { path, args, about, options, hidden: false }
}
const fn hidden(path: &'static str, args: &'static str) -> Command {
    Command { path, args, about: "", options: &[], hidden: true }
}

pub const PROGRAM: Program = Program {
    about: "TodoCue: local task runtime for humans (Windows and macOS) and agents (CLI / MCP / Local API)",
    version: env!("CARGO_PKG_VERSION"),
    groups: &[
        ("attachments", "task images and files (10 MiB/file, 20 files/30 MiB per task)"),
        ("series", "recurring series"),
        ("periodic", "interval reminders, separate from tasks and Apple calendars"),
        ("service", "manage the background runtime (Windows user task)"),
    ],
    aliases: &[("ls", "list"), ("rm", "delete")],
    commands: &[
        command("add", "<title...>", "create a task (add --repeat for a recurring series)", &[REPEATING, TIMES]),
        command("list", "", "list tasks (open tasks by default)", &[&[
            ("-s, --status <list>", "todo,done,cancelled,skipped (comma separated)"),
            ("-p, --project <name>", ""),
            ("-q, --query <text>", "search title/notes"),
            ("--series <id>", ""),
            ("--from <date>", ""),
            ("--to <date>", ""),
            ("--all", "all statuses"),
            ("--limit <n>", ""),
        ]]),
        command("today", "", "today's plan: overdue, due today, scheduled, carried over", &[]),
        command("next", "", "the single most relevant task now", &[&[("--all", "show all candidates")]]),
        command("show", "<id>", "show a task", &[]),
        command("edit", "<id>", "edit fields (use --clear-<field> to unset)", &[CLEARING, TIMES]),
        command("done", "<id>", "complete a task", &[EXPECT]),
        command("reopen", "<id>", "reopen (undo complete/cancel/skip)", &[EXPECT]),
        command("cancel", "<id>", "cancel a task", &[EXPECT]),
        command("skip", "<id>", "skip a recurring instance", &[EXPECT]),
        command("delete", "<id>", "move a task to the recycle bin for 7 days (use cancel to keep it in task history)", &[EXPECT]),
        command("snooze", "<id>", "move the reminder later (default 10 minutes)", &[
            &[("-m, --minutes <n>", ""), ("-u, --until <time>", "same forms as --at")],
            EXPECT,
        ]),
        command("attachments list", "<taskId>", "", &[]),
        command("attachments add", "<taskId> <files...>", "", &[EXPECT_BARE, &[("--idempotency-key <key>", "")]]),
        command("attachments save", "<taskId> <attachmentId> <destination>", "save bytes to a new file; never overwrite an existing file", &[]),
        command("attachments remove", "<taskId> <attachmentId>", "", &[EXPECT_BARE]),
        command("series list", "", "", &[&[("--stopped", "include stopped series")]]),
        command("series show", "<id>", "", &[]),
        command("series stop", "<id>", "stop a series; future instances are cancelled, history kept", &[EXPECT_BARE]),
        command("reminders", "", "list reminders", &[&[
            ("-s, --status <list>", "pending,submitted,failed,missed,cancelled"),
            ("--task <id>", ""),
        ]]),
        command("review", "", "one week: what got done, focused time, and what was put off", &[&[
            ("-d, --date <date>", "any day of that week; default this week"),
        ]]),
        command("sync", "", "syncing with other computers: where, when, and which ones", &[&[("--now", "sync first")]]),
        command("context", "", "runtime time/timezone context", &[]),
        command("periodic add", "<title...>", "create an enabled rule in one call", &[PERIODIC]),
        command("periodic list", "", "", &[&[("-q, --query <text>", "")]]),
        command("periodic show", "<id>", "", &[]),
        command("periodic history", "<id>", "", &[]),
        command("periodic edit", "<id>", "", &[PERIODIC, &[("--title <title>", ""), ("--expect <version>", "")]]),
        command("periodic pause", "<id>", "", &[PERIODIC_ACTION]),
        command("periodic resume", "<id>", "", &[PERIODIC_ACTION]),
        command("periodic pause-today", "<id>", "", &[PERIODIC_ACTION]),
        command("periodic done", "<id>", "", &[PERIODIC_ACTION]),
        command("periodic snooze", "<id>", "", &[PERIODIC_ACTION]),
        command("periodic remove", "<id>", "", &[PERIODIC_ACTION]),
        hidden("windows-integration", "<action>"),
        hidden("bootstrap", ""),
        command("serve", "", "run the runtime in the foreground (also used by the background service)", &[PORT]),
        command("service install", "", "install and start the Windows user task", &[PORT]),
        command("service uninstall", "", "stop and remove the Windows user task (task data is kept)", &[]),
        command("service start", "", "", &[]),
        command("service stop", "", "", &[]),
        command("service restart", "", "", &[]),
        command("service status", "", "", &[]),
        command("install", "", "prepare the installed Windows app runtime, CLI and current-user background task", &[&[
            ("--skip-apps", "do not copy the macOS app bundles"),
            ("--skip-notifications", "do not request notification authorization"),
            ("--port <n>", ""),
        ]]),
        command("doctor", "", "diagnose installation, runtime, notifications and reminders", &[&[
            ("--request-notifications", "request or inspect system notification authorization"),
            ("--open-notification-settings", "open System Settings › Notifications so the helper can be enabled by hand"),
        ]]),
        command("export", "", "export all tasks, series and reminders as JSON (works offline)", &[&[("-o, --out <file>", "")]]),
        command("mcp", "", "run the MCP server over stdio (for coding agents)", &[]),
    ],
};
