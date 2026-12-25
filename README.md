**English** · [简体中文](README.zh-CN.md)

> **This repository is maintained on its own.** It grew out of [NanmiCoder/TodoCue](https://github.com/NanmiCoder/TodoCue) (MIT) and releases its own versions from v0.11.0 on, with a focus on Windows. Installers come from this repository’s [Releases](https://github.com/st2020-2020/TodoCue/releases/latest) and the app updates itself from there. On macOS, build from source. Hardware-notch adaptation remains in the legacy v0.5.3 SwiftUI client; the older screenshots and descriptions below document that client where indicated.

<p align="center">
  <img src="assets/readme/hero.webp" width="100%" alt="TodoCue — A little cue. A clearer day. A large signal-orange open ring behind a Dial panel on a glass tray, with a reminder dropping from the notch.">
</p>

<p align="center">
  <strong>Turn your Agent conversations into things that get done.</strong><br>
  Create and manage tasks and reminders with natural language, through Skills.<br>
  TodoCue keeps them visible on your desktop and reminds you when it's time.
</p>

<p align="center">
  <a href="https://github.com/st2020-2020/TodoCue/releases/latest"><strong>Download for Windows</strong></a> ·
  <a href="#install-the-skill">Install the Skill</a> ·
  <a href="release-notes/">Release notes</a> ·
  <a href="LICENSE">MIT</a>
</p>

## Plan in the conversation. See it on your desktop.

While you code, discuss ideas, or work across projects with an Agent, little follow-ups come up: check a release tomorrow, send a draft, revisit a decision. Ask your Agent to save them in TodoCue and keep the conversation going. The tasks appear in the desktop panel; set a reminder and TodoCue will notify you when it's time.

**Your Agent is the main way to use TodoCue.** The same Skill lets Claude Code, Codex, Cursor, WorkBuddy, and other Agents that support Skills and local commands create, find, update, and complete tasks. Across projects and Agents, they work with the same task list on your computer.

| Say something like… | What happens |
| --- | --- |
| “Use TodoCue to remind me tomorrow at 9 AM to check this project's release.” | A task is saved with a reminder at the specified time. |
| “Add the three action items we just agreed on to TodoCue under Website redesign.” | Each action item becomes a task in that project. |
| “What's left in TodoCue today?” | Your Agent checks today's tasks and the next suggestion. |
| “Move the release check to 3 PM the day after tomorrow, and move its reminder too.” | Both the plan and reminder are updated. |
| “Mark the release check in TodoCue as done.” | Your Agent finds the task and completes it. |

Your Agent interprets the language. TodoCue stores the tasks and runs the reminders. You can also open the app to fill in a form or drag tasks into the order you want.

**Get started: [download and open the app](#download--install) → [install the Skill](#install-the-skill) → tell your Agent what needs doing.**

## A clear view of today

Tasks created by your Agent appear in the panel. Start with the next suggestion, then see the rest of today's plans. Open a task to see its notes, project, estimate, and deadline together.

<p align="center">
  <img src="assets/readme/en/dial.png" width="100%" alt="The Dial design language: a graphite header tile with a large wide numeral and dot tabs, a frosted Next tile with a dotted progress gauge, a graphite task list, the notch reminder cue, the notch quick look, and signal-orange components.">
</p>

**Dial** is TodoCue's design language: graphite tiles for what you read at a glance, frosted tiles for what you act on, wide numerals, and a single signal orange. The tiles sit together in one tray — Liquid Glass on macOS 26 — so the panel reads as a single object on any wallpaper. Finishing a task draws its checkmark and advances the dotted gauge; reminders drop from the notch with a soft ripple. **The app supports English and Simplified Chinese**—switch in Settings and your choice takes effect immediately. Resize the panel from 300 to 600 points; TodoCue remembers its width.

## Prefer a form? It's still here.

Away from an Agent conversation, type a task title at the bottom of the panel and press Return to add it to today. Choose **Add details** to fill in a project, priority, time, reminder, or repeat rule. Your existing text stays in place.

Drag the TodoCue logo, app title, or empty area in the top bar to move the panel anywhere on the desktop. Dragging in task titles and notes selects text. If the background service disconnects, **Retry** starts it again and reloads your data. Back keeps drafts, with new tasks and each task’s edits stored separately. If a task changes elsewhere, the editor keeps your input and offers an explicit reload of the latest task.

- **See what you finished.** Completed work is kept: open Completed from the panel menu, or from the day's completed list, to review by day and search back through it. Reopen anything with one click.
- **Look further ahead.** Open the calendar from the panel header (⌘⇧K) to see what you have done, what is in flight, and what is scheduled months out. Switch between a month grid and a week list; pick a day to work through it. Drag a task onto another day to reschedule it — the time of day is kept, the reminder goes along, and you can undo it — and add straight to the day you are looking at. Repeating tasks beyond the 30-day generation horizon show as not-yet-created placeholders rather than an empty month.
- **On macOS: carry it to your iPhone.** Turn on **Sync to Calendar** or **Sync to Reminders** in Settings › Sync and dated tasks appear in a "TodoCue" calendar or reminder list that iCloud brings to your iPhone. Changes go both ways: reschedule, rename, or check off there and TodoCue follows; deleting an item deletes its task. Reminders alone is the recommended setup — dated reminders also appear in Calendar on iOS 18 and macOS 15. Turn on **Import from other calendars** as well and new events from your other calendars become tasks (one way: TodoCue never changes those calendars). Sync runs while the app is open and adds no alerts of its own. [Details (中文)](docs/apple-sync.md)
- **Reorder as you go.** Drag a task and its neighbors move out of the way. Move between projects in All or dates in Upcoming; reorder within a group in Today. Undo a move or restore automatic sorting.
- **Choose your language.** English and Simplified Chinese are available in Settings. The first launch follows your system language, with English as the fallback. Task content stays in its original language.
- **Keep it close.** A shared React/Tauri floating panel with native system effects in light and dark appearances. Graphite tiles stay dark; frosted tiles follow your system and blur the desktop behind them.
- **Preferences, organized.** General, Notch, Alerts and Data tabs use consistent switches, sliders and selectors, with light/dark appearance and keyboard support. Changes save automatically.
- **A glance at the notch.** A virtual notch at the top of the screen shows the remaining count. Hover to expand today's tasks, then complete, snooze, reschedule, or add a task. Click to pin and type; Esc collapses it. In Settings → Notch, choose top, left or right docking. On a notched Mac, the band sits at the screen’s top edge with an empty camera spacer and the icon and task count on either side. Each wing uses just 22 pt, and the total stays within the original 273 pt maximum (229 pt with a 185 pt camera housing). On other displays it keeps that width and sits in the menu bar: centered when that space is free, otherwise right beside the menu bar icons without covering any, and below the menu bar only when there is no room. Follow the pointer or pin it to a detected display; if disconnected, it temporarily uses the main display and returns when reconnected. macOS remembers the display UUID. Turn it off in Settings if unneeded.
- **Look back at the week.** The weekly review shows what you finished each day, how long you focused and what kept being put off, and copies as a report.
- **Reach you away from the desk.** Task reminders can also go to your phone through Bark, ntfy, ServerChan or a WeCom, Feishu or DingTalk group bot. Off by default.
- **Reminders that follow through.** Repeat tasks daily, weekly, monthly, yearly, every few days or on mainland China's working days (holidays skipped, make-up days included), set reminders, snooze, and undo completion. Closing the panel leaves the background reminder service running.
- **The same list on every computer.** Sync through your own cloud drive (OneDrive, Nutstore, a NAS) or a WebDAV server, no account needed. Everything is encrypted with your passphrase before it leaves the computer, and changes made on both sides are merged field by field. Off by default, in Settings › Data.
- **Your data stays yours.** Tasks live in `~/.todocue/todocue.sqlite`. Replacing, removing, or reinstalling the app keeps that directory intact.

### Windows desktop presence (source build)

After the panel closes, a small edge bar shows how many tasks remain today. Hover for 250 ms to see the first five tasks and complete them or put them off, or click to review any unhandled reminders. Drag it anywhere and release to snap to the nearest edge. In **Settings → Desktop**, choose whether to follow the pointer across displays, stay on one screen or use only the tray. Existing preferences survive upgrades.

| Task | How to do it |
| --- | --- |
| Add a task without opening the panel | **＋ Add task**. Type a title and press `Enter`, or choose a priority and reminder first. Tomorrow’s reminder keeps the task on Today. [Quick add demo](assets/readme/dinggao-quick.gif) |
| Handle a reminder | Complete it, snooze for 10 minutes or an hour, or enter a custom duration. The ring stays lit while a reminder is waiting. [Reminder demo](assets/readme/dinggao-reminders.gif) |
| Capture a list or selection | `Ctrl+Alt+N` opens capture. Start typing to choose a day and priority. `Ctrl+Alt+Shift+N` requests selected text from the foreground app. Review suggested schedules and multiline entries before saving. |
| Undo a slip | After completing or putting off a task in the list, its row offers **Undo**. |
| Focus for a while | While a focus session runs, the ring is its countdown. Point at the list’s title to pause or stop. |
| Drop something in | Drag files, a link or some text onto the bar and let go: it is on today’s list. |
| Organize your day | Press `Ctrl+K` in the panel to find tasks and tools. Try the [inbox and batch actions](docs/inbox.md), [checklists](docs/checklists.md), focus timer, planner or [workflow links](docs/workflow.md). |

Use **Settings → Notifications** to test system notifications or hide details. For custom snooze times, use **Task details → Snooze** or the reminder center. Snoozing leaves plans and deadlines unchanged. For an urgent reminder, edit the task, set **Priority → High**, and choose a reminder time. [Hover demo](assets/readme/dinggao-hover.gif) · [Edge bar behavior](docs/design/windows-dinggao.md)

<p align="center">
  <img src="assets/readme/en/windows-flow.png" width="100%" alt="The Windows panel in light and dark: today's progress and the next reminder, the task to do now on a blue card, the rest of today on translucent cards, and a task's details.">
</p>

On Windows, content stands on translucent cards over one still wash of light. **The card in full colour is what to do now.** The ring in the edge bar is a countdown: one turn is the last hour before a reminder, and the last minute runs in seconds. With no reminder left today, it shows how much of the day is done. [Design notes (Chinese)](docs/design/flow.md)

**Upgrade notes.** These changes are in v0.11.0, which moves the database to schema v10. The app backs it up first; v0.10.3 and earlier cannot open it afterwards. Use the pre-upgrade copy for rollback. See [installation and restore instructions](docs/qa/windows-resident.md).

## Small reminders, on your schedule

Ask your Agent: “Remind me to move every half hour on Monday, Wednesday and Saturday, 9 AM–6 PM.” The Skill creates one periodic rule in one call and reports its schedule and next reminder. To create directly, choose **New periodic reminder** in the panel menu, pick Movement / Eyes / Water / Custom (each fills a suitable interval and timing), and click the interval, days or time window. Time zone stays folded until needed.

Reminders count from your last break by default, so a cue never arrives a minute after you stood up; choose fixed clock times for things like “on the hour”. A cue you ignore is asked again after 10 minutes (up to 3 times, adjustable or off), then waits on the notch until you respond, resetting on the next active day. In the desktop app, five or more minutes away from the computer counts as having stood up and restarts the timer (Settings → “Time away counts as a break”; only the time since the last input is read). Pause a rule or just pause today. Periodic rules create no pending tasks and never sync to Apple Calendar or Reminders. They use silent notch cards on your current screen, with system-notification fallback when no card can appear; sleep/offline reminders are skipped. A card stays on the notch until you complete, snooze or pause it; several wait in one stack, and a rule that comes round again before you answer adds a ×N instead of another row.

```bash
todocue --json periodic add 'Move a little' --every 30m --weekdays mon,wed,sat --between 09:00-18:00 --idempotency-key 'YOUR_UNIQUE_KEY'
```

[API and timing details](docs/api.md#periodic-reminders) · [Agent Skill guide](skills/todocue/references/periodic-reminders.md)

## Download & install

Current version: **[v0.11.0](https://github.com/st2020-2020/TodoCue/releases/tag/v0.11.0)** for **Windows 10/11 x64** and **Windows 11 ARM64**. The installers are unsigned, so Windows may ask once. [Release notes](release-notes/v0.11.0.md)

| Computer | Complete (offline) | Small (downloads WebView2 if missing) |
| --- | --- | --- |
| Windows x64 | [x64 installer](https://github.com/st2020-2020/TodoCue/releases/download/v0.11.0/TodoCue-0.11.0-Windows-x64-setup.exe) | [x64 online installer](https://github.com/st2020-2020/TodoCue/releases/download/v0.11.0/TodoCue-0.11.0-Windows-x64-online-setup.exe) |
| Windows ARM64 | [ARM64 installer](https://github.com/st2020-2020/TodoCue/releases/download/v0.11.0/TodoCue-0.11.0-Windows-arm64-setup.exe) | [ARM64 online installer](https://github.com/st2020-2020/TodoCue/releases/download/v0.11.0/TodoCue-0.11.0-Windows-arm64-online-setup.exe) |

Install over an earlier version; tasks and settings stay. Later versions can be installed from **Settings → Data → Updates**.

**macOS 14+**: this repository has no Apple signing certificate and publishes no DMG. Build one with `npm run desktop:macos`. Then open the DMG, drag **TodoCue.app into Applications** and launch it from there.

The app bundles the background service, CLI, notification helper, and Agent Skill (on macOS also the Node runtime they use). No separate runtime installation is needed. Allow notifications in Settings when you want reminders — macOS asks only once, so if you declined before, enable TodoCueNotifier under System Settings › Notifications (the app's 打开系统设置 button takes you there).

[Checksums](https://github.com/st2020-2020/TodoCue/releases/download/v0.11.0/SHA256SUMS) · [Installation, backup, and removal (中文)](docs/macos-install.md)

Verify `SHA256SUMS` from the release when you download by hand. Quit and uninstall an old Preview before installing; task data is retained.

## Install the Skill

The [task field reference](skills/todocue/references/task-fields.md) maps each create and update field to CLI options and MCP inputs. Urgent maps to `high`. Specify a reminder time separately to request a notification. Use the desktop app to manage checklists, order tasks manually, restore deleted items, or set global notification preferences.

**On Windows**, open TodoCue once. If your Agent can import a local Skill, select the entire `%LOCALAPPDATA%\TodoCue\skills\todocue` folder (adjust for custom installs). The bundled CLI needs no global Node.js. For MCP, use the absolute path to `todocue-cli.exe` and pass `--home`, the absolute data directory and `mcp` as separate arguments. See [Windows setup and troubleshooting](skills/todocue/references/windows.md).

Alternatively, use the [Skills CLI](https://github.com/vercel-labs/skills) to install from this repository. The command requires Node.js / npx. Follow the prompts to select Claude Code, Codex, Cursor, or another supported client:

```bash
npx skills add st2020-2020/TodoCue --skill todocue -g
```

For WorkBuddy or clients not listed by the installer, import the repository's [`skills/todocue`](skills/todocue) directory using the client's custom Skills setup. See [WorkBuddy's custom Skills guide](https://www.workbuddy.ai/docs/workbuddy/From-Beginner-to-Expert-Guide/Practice-Cases/Create-Skills) and the [Skills CLI supported agents](https://github.com/vercel-labs/skills#supported-agents).

Try “Use TodoCue to add a task to summarize this week's progress, plan it for today, put it under Work, and estimate 25 minutes.” If your agent supports automatic Skill selection, you can then say “Remind me in ten minutes to pick up the parcel” without naming TodoCue again.

To capture personal plans proactively, tell your agent “When I mention a definite personal commitment, save it in TodoCue. If I give a time, remind me then.” The Skill skips tentative ideas, examples and the agent's own work steps.

The Agent must have access to the same computer where TodoCue is installed and permission to run local commands. Loading the Skill in a remote or cloud-only environment does not give it access to this computer's tasks.

MCP is an optional entry point via `todocue mcp`. For custom integrations, see the [Local API documentation](docs/api.md).

<details>
<summary><strong>Build from source & contribute</strong></summary>

Requires Node 24+ and Rust 1.90+. Mac builds need macOS 14+ and Xcode 26 / Swift 6; Windows builds need MSVC C++ tools and the Windows SDK. On Windows even `npm ci` needs the MSVC C++ build tools, because `better-sqlite3` ships no prebuilt binary and compiles on install (`winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`).

```bash
npm ci
npm run build
npm test
swift test --package-path apps/macos
npm run desktop:macos
```

The shared DMG is written to `apps/desktop/build/`. On Windows use `npm run windows:build` on the matching architecture. On macOS, packaging downloads and verifies a pinned official Node runtime, installs locked production dependencies, and checks that the bundled Node, SQLite, and MCP run correctly. On Windows the background service, CLI and MCP server are native programs built from [`crates/`](crates/README.md); the package contains no Node.

| Path | Responsibility |
| --- | --- |
| `apps/macos` | Legacy SwiftUI / AppKit client and current Mac notification helper |
| `apps/desktop`, `packages/client` | Production Tauri 2 frontend and portable client |
| `packages/engine` | Task rules, recurring occurrences, reminders, and SQLite |
| `packages/server` | Local API, authentication, and SSE updates |
| `packages/cli`, `packages/shared` | CLI / MCP interfaces and shared contracts |
| `skills/todocue` | Distributable Agent Skill |

Use `npm run dev:serve` for development and `TODOCUE_HOME` to isolate development data. For `vX.Y.Z` tags, the release workflow builds unsigned online and offline Windows installers for x64 and ARM64, and signed Mac DMGs when the repository has an Apple certificate.

[Release guide (中文)](docs/github-release.md) · [Implementation and QA (中文)](docs/implementation-plan.md) · [Open an issue](https://github.com/st2020-2020/TodoCue/issues)

</details>

The shared desktop client is now the production build. Use `npm run desktop:dev` with isolated data for development. This checkout's `Release desktop (Mac and Windows)` workflow checks every installer before publication. [Setup](apps/desktop/README.md), [migration/QA status](docs/desktop-migration.md), and [handoff](docs/desktop-handoff.md) distinguish tested behavior from outstanding hardware acceptance. Earlier preview evidence remains in [UI comparison](docs/qa/desktop-p1-ui/README.md), [independent review fixes](docs/qa/desktop-review-fixes/README.md), and [offline startup fix](docs/qa/desktop-macos-runtime/README.md).

## License

[MIT](LICENSE) © 2026 NanmiCoder. Contributions welcome.
