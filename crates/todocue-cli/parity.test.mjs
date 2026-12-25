// The TypeScript and the Rust command line, side by side on one runtime: same output, same exit code.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import test from 'node:test';
import { startServer } from '../todocue-server/test/launch.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const rust = [path.join(root, `crates/target/${process.env.TODOCUE_RUST_PROFILE ?? 'debug'}/todocue-cli${process.platform === 'win32' ? '.exe' : ''}`)];
const node = [process.execPath, path.join(root, 'packages/cli/dist/index.js')];
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'todocue-cli-parity-'));
const env = { ...process.env, TODOCUE_HOME: home };
const run = ([program, ...first], args) => new Promise((resolve) => {
  execFile(program, [...first, ...args], { env, encoding: 'utf8', cwd: os.tmpdir(), timeout: 30_000, maxBuffer: 1e8 }, (error, stdout, stderr) => resolve({ status: error ? error.code : 0, stdout, stderr }));
});
/** Both programs on many command lines, a few at a time. */
async function both(lines, check) {
  const left = [...lines];
  await Promise.all(Array.from({ length: 6 }, async () => {
    for (let args = left.shift(); args; args = left.shift()) check(args, ...await Promise.all([run(node, args), run(rust, args)]));
  }));
}
/** Values that differ between two calls even with one program. */
const steady = (text) => text.replace(/"(now|exportedAt)": "[^"]+"/g, '"$1"').replace(/"localNow": "[^"]+"/g, '"localNow"').replace(/^now .*$/m, 'now');

let server, ids;
test.before(async () => {
  server = await startServer({ home });
  const cli = async (...args) => { const { status, stdout, stderr } = await run(rust, ['--json', ...args]); assert.equal(status, 0, stderr); return JSON.parse(stdout); };
  fs.writeFileSync(path.join(home, '说明 a.txt'), 'hello');
  const plain = (await cli('add', '写周报', '--project', '工作', '--priority', 'high', '--estimate', '45', '--at', 'tomorrow 9:05', '--due', '+3d', '--remind', '+2h', '--notes', '第一行', '--attach', path.join(home, '说明 a.txt'))).task;
  const series = (await cli('add', '站会', '--repeat', 'weekly', '--weekdays', 'mon,周三,5', '--time', '09:30', '--remind-time', '09:20')).series;
  for (const rule of [['monthly', '--on', '5'], ['monthly', '--on', '31'], ['yearly', '--on', '2-29'], ['interval', '--every', '3'], ['workday']]) await cli('add', '重复', '--repeat', ...rule);
  const later = (await cli('add', '推迟', '--date', 'today')).task; await cli('edit', later.id, '--date', 'tomorrow');
  const done = (await cli('add', '已经做完', '--date', 'today')).task; await cli('done', done.id);
  await cli('add', '逾期', '--due', 'yesterday'); await cli('add', '今天', '--date', 'today'); await cli('add', '随便');
  const rule = (await cli('periodic', 'add', '喝水', '--every', '1h', '--between', '09:00-12:00', '--between', '13:00-18:00', '--weekdays', '1,2,3', '--follow-up', '15')).reminder;
  ids = { plain: plain.id, file: plain.attachments[0].id, series: series.id, done: done.id, rule: rule.id };
});
test.after(async () => { await server.stop(); fs.rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); });

const READS = () => [
  ['list'], ['ls', '--all'], ['list', '-s', 'done,todo', '--project', '工作'], ['list', '-q', '周报'], ['list', '--from', 'today', '--to', '+3d', '--limit', '2'], ['list', '--project', '没有'],
  ['today'], ['next'], ['next', '--all'], ['show', ids.plain], ['show', ids.done], ['context'], ['series', 'list'], ['series', 'list', '--stopped'], ['series', 'show', ids.series], ['review'], ['review', '--date', 'yesterday'], ['sync'], ['sync', '--now'],
  ['reminders'], ['reminders', '--task', ids.plain], ['reminders', '-s', 'failed'], ['attachments', 'list', ids.plain], ['attachments', 'list', ids.done],
  ['periodic', 'list'], ['periodic', 'list', '-q', '没有'], ['periodic', 'show', ids.rule], ['periodic', 'history', ids.rule], ['export'],
];
test('prints the same, for people and as JSON', () => both(READS().flatMap((args) => [args, [...args, '--json']]), (args, a, b) => {
  assert.equal(b.status, a.status, args.join(' '));
  assert.equal(steady(b.stdout), steady(a.stdout), args.join(' '));
}));

test('refuses the same mistakes with the same words', async () => {
  const cases = [
    ['add', 'x', '--repeat', 'hourly'], ['add', 'x', '--repeat', 'monthly'], ['add', 'x', '--repeat', 'monthly', '--on', '40'], ['add', 'x', '--repeat', 'yearly', '--on', '5'], ['add', 'x', '--repeat', 'interval'],
    ['add', 'x', '--repeat', 'interval', '--every', '1'], ['add', 'x', '--repeat', 'daily', '--on', '5'], ['add', 'x', '--repeat', 'workday', '--every', '3'], ['add', 'x', '--time', '19:30'], ['add', 'x', '--repeat', 'daily', '--due', 'today'], ['add', 'x', '--repeat', 'daily', '--weekdays', 'fri'],
    ['add', 'x', '--repeat', 'weekly', '--weekdays', '4a'], ['add', 'x', '--date', 'next week'], ['add', 'x', '--at', '25:00'], ['add', 'x', '--priority', 'urgent'],
    ['edit', ids.plain, '--estimate', '15.5'], ['edit', ids.plain, '--expect', '4a'], ['edit', ids.plain, '--clear-estimate', '--estimate', '0'], ['edit', ids.plain, '--clear-due', '--due-at', '12:00'],
    ['edit', ids.plain, '--expect', '99', '--title', 'x'], ['show', 't_nothing'], ['done', 't_nothing'], ['snooze', ids.plain, '--until', '+2h', '--minutes', '2'], ['snooze', ids.plain, '--minutes', '1.5'],
    ['snooze', ids.done], ['skip', ids.plain], ['periodic', 'add', 'x', '--every', '30minutes'], ['periodic', 'add', 'x', '--every', '30', '--between', 'work'], ['periodic', 'done', ids.rule],
  ];
  await both(cases.map((args) => ['--json', ...args]), (args, a, b) => {
    assert.equal(a.status, 1, args.join(' '));
    assert.deepEqual([b.status, b.stdout], [1, ''], args.join(' '));
    assert.deepEqual(JSON.parse(b.stderr), JSON.parse(a.stderr), args.join(' '));
  });
  await both([['add'], ['nope'], ['add', 'x', '--nope'], ['snooze', 't', '--minutes'], ['periodic'], ['periodic', 'nope'], ['show', 'a', 'b'], ['periodic', 'add', 'x']], (args, a, b) => {
    assert.deepEqual([b.status, b.stdout], [a.status, a.stdout], args.join(' '));
    assert.notEqual(b.stderr, '');
  });
});

test('describes every command in help alike', async () => {
  const words = (text) => text.replace(/\s+/g, ' ').replace(/LaunchAgent|Windows user task/g, 'service').trim();
  const pages = [[], ['add'], ['list'], ['next'], ['edit'], ['done'], ['delete'], ['snooze'], ['attachments'], ['attachments', 'add'], ['series'], ['series', 'stop'], ['reminders'], ['periodic'], ['periodic', 'add'], ['periodic', 'edit'], ['periodic', 'snooze'], ['service'], ['service', 'install'], ['doctor'], ['export'], ['install']];
  await both([...pages.map((page) => [...page, '--help']), ['--version']], (args, a, b) => assert.equal(words(b.stdout), words(a.stdout), args.join(' ')));
});

test('the installed copy serves the data directory it lies in', { skip: process.platform !== 'win32' }, async () => {
  const [own, other] = [path.join(home, '所属 home'), path.join(home, 'other')];
  const shim = path.join(own, 'bin', 'todocue.exe');
  fs.mkdirSync(path.dirname(shim), { recursive: true });
  fs.copyFileSync(rust[0], shim);
  fs.writeFileSync(path.join(own, 'bin/todocue-runtime-path.txt'), path.join(home, 'app/runtime'));
  const served = (program, args, extra) => new Promise((resolve) => {
    const { TODOCUE_HOME: _, ...clean } = process.env;
    execFile(program, [...args, '--json', 'doctor'], { env: { ...clean, ...extra }, encoding: 'utf8' }, (_error, stdout) => resolve(JSON.parse(stdout).checks.find(({ name }) => name === 'home').detail.replace(/ missing;.*/, '')));
  });
  assert.equal(await served(shim, []), own);
  assert.equal(await served(shim, [], { TODOCUE_HOME: '' }), own);
  assert.equal(await served(shim, [], { TODOCUE_HOME: other }), other);
  assert.equal(await served(shim, ['--home', other], { TODOCUE_HOME: own }), other);
  assert.equal(await served(shim, [`--home=${other}`]), other);
  assert.equal(await served(rust[0], []), path.join(os.homedir(), '.todocue'));
});

async function mcp(t, [program, ...first]) {
  const child = spawn(program, [...first, 'mcp'], { env, stdio: ['pipe', 'pipe', 'inherit'] });
  t.after(() => child.kill());
  const waiting = new Map(); let id = 0;
  createInterface({ input: child.stdout }).on('line', (line) => { const message = JSON.parse(line); waiting.get(message.id)?.(message); });
  const call = (method, params) => new Promise((resolve) => { waiting.set(++id, resolve); child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`); });
  const hello = await call('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'Parity 测试', version: '1' } });
  child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
  return { call, hello, close: () => new Promise((resolve) => { child.once('exit', resolve); child.stdin.end(); }) };
}
test('is the same MCP server', { timeout: 60_000 }, async (t) => {
  const [a, b] = [await mcp(t, node), await mcp(t, rust)];
  assert.deepEqual(b.hello, a.hello);
  const tool = (name, args = {}) => ['tools/call', { name: `todocue_${name}`, arguments: args }];
  const calls = [
    ['tools/list', {}], ['prompts/list', {}], ['resources/list', {}], ['resources/templates/list', {}], ['ping', {}], ['no/such', {}],
    ['prompts/get', { name: 'plan_today' }], ['prompts/get', { name: 'split_task', arguments: { task: '写 "周报"' } }], ['prompts/get', { name: 'split_task' }], ['prompts/get', { name: 'split_task', arguments: {} }], ['prompts/get', { name: 'nope' }],
    ['resources/read', { uri: 'todocue://nope' }], tool('nope'), tool('get_task'), tool('update_task', { title: 'x' }),
    tool('get_task', { id: ids.plain }), tool('get_task', { id: 't_none' }), tool('list_tasks', { status: ['todo', 'done'], q: '周' }), tool('list_tasks', { limit: 1, view: 'today' }),
    tool('list_series'), tool('review'), tool('review', { date: '2026-02-30' }), tool('get_series', { id: ids.series }), tool('list_reminders', { status: 'pending' }), tool('list_periodic_reminders', { q: '水' }), tool('get_periodic_reminder', { id: ids.rule }),
    tool('list_attachments', { id: ids.plain }), tool('get_attachment', { id: ids.plain, attachmentId: ids.file }), tool('add_attachments', { id: ids.plain }), tool('complete_task', { id: ids.plain, expectedVersion: 99 }),
    tool('snooze_task', { id: ids.plain, until: 'soon-ish-ok' }),
  ];
  for (const [method, params] of calls) {
    const clean = (message) => JSON.parse(steady(JSON.stringify(message)));
    assert.deepEqual(clean(await b.call(method, params)), clean(await a.call(method, params)), `${method} ${JSON.stringify(params)}`);
  }
  // Writes, once through each, compared by what they leave behind.
  const written = [];
  for (const side of [a, b]) {
    const data = async (name, args) => { const { result } = await side.call(...tool(name, args)); assert.ok(!result.isError, result.content[0].text); return result.structuredContent; };
    const { task } = await data('create_task', { title: '拆分', scheduledDate: '2030-01-02', idempotencyKey: `k-${written.length}` });
    const list = await data('add_checklist_items', { id: task.id, items: ['列出提纲', '写初稿'] });
    const { task: edited } = await data('update_task', { id: task.id, notes: null, priority: 'low', expectedVersion: task.version });
    const { task: gone } = await data('delete_task', { id: task.id, expectedVersion: edited.version });
    written.push({ origin: task.origin, steps: list.items.map(({ title }) => title), edited: [edited.priority, edited.version], gone: gone.title });
  }
  assert.deepEqual(written[1], written[0]);
  assert.equal(written[1].origin, 'mcp:Parity');
  assert.deepEqual([await a.close(), await b.close()], [0, 0]);
});
