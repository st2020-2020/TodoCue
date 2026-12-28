import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { startServer } from './launch.mjs';

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(check, ms = 8000) {
  const end = Date.now() + ms;
  for (;;) { const value = await check(); if (value) return value; if (Date.now() > end) throw new Error('timed out'); await pause(20); }
}
async function fixture(t, options = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'todocue-server-'));
  const server = await startServer({ home, ...options });
  t.after(async () => { await server.stop(); fs.rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); });
  return { home, server, ...client(server) };
}
function client({ baseUrl, token }) {
  const send = async (method, url, body, headers = {}) => {
    const response = await fetch(`${baseUrl}/v1${url}`, { method, headers: { Authorization: `Bearer ${token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }), ...headers },
      body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body) });
    const text = await response.text();
    return { status: response.status, headers: response.headers, text, json: text.startsWith('{') ? JSON.parse(text) : null };
  };
  /** Collects frames until closed. */
  const stream = async (headers = {}) => {
    const response = await new Promise((resolve, reject) => http.get(`${baseUrl}/v1/events`, { agent: false, headers: { Authorization: `Bearer ${token}`, ...headers } }, resolve).on('error', reject));
    const seen = { text: '', ended: false, response };
    response.on('data', (chunk) => { seen.text += chunk; }).on('close', () => { seen.ended = true; }).on('error', () => {});
    await until(() => seen.text.includes('event: runtime.started'));
    return seen;
  };
  return { send, stream };
}

test('answers only with the token, and says what is wrong', async (t) => {
  const { server, send } = await fixture(t);
  assert.equal((await fetch(`${server.baseUrl}/v1/health`)).status, 200);
  assert.equal((await fetch(`${server.baseUrl}/v1/board`)).status, 401);
  assert.equal((await fetch(`${server.baseUrl}/v1/board?token=${server.token}`)).status, 401);
  assert.equal((await send('GET', '/nowhere')).status, 404);
  assert.equal((await send('POST', '/tasks', '{')).status, 400);
  assert.equal((await send('POST', '/tasks', 'x', { 'Content-Type': 'text/plain' })).status, 415);
  assert.equal((await send('POST', '/inbox/undo', JSON.stringify({ token: 'x'.repeat(2 * 1024 * 1024) }))).status, 413);
  const bad = await send('POST', '/tasks', { title: '' });
  assert.deepEqual([bad.status, bad.json.error.details[0].path], [400, 'title']);
});

test('carries a large attachment both ways, whole or in chunks', async (t) => {
  const { server, send } = await fixture(t);
  const data = Buffer.alloc(9 * 1024 * 1024, 7);
  const { json: { task } } = await send('POST', '/tasks', { title: '图', attachments: [{ name: '大 图.bin', dataBase64: data.toString('base64') }] });
  const file = await fetch(`${server.baseUrl}/v1/tasks/${task.id}/attachments/${task.attachments[0].id}/content`, { headers: { Authorization: `Bearer ${server.token}` } });
  assert.ok(Buffer.from(await file.arrayBuffer()).equals(data));
  assert.match(file.headers.get('content-disposition'), /filename\*=UTF-8''%E5%A4%A7%20%E5%9B%BE\.bin/);
  const chunked = await new Promise((resolve, reject) => {
    const request = http.request(`${server.baseUrl}/v1/tasks`, { method: 'POST', headers: { Authorization: `Bearer ${server.token}`, 'Content-Type': 'application/json', 'Transfer-Encoding': 'chunked' } }, resolve).on('error', reject);
    request.write('{"title":"in '); request.write('two parts"}'); request.end();
  });
  assert.equal(chunked.statusCode, 201);
});

test('survives malformed and abandoned connections', async (t) => {
  const { server, send } = await fixture(t);
  const port = Number(new URL(server.baseUrl).port);
  const raw = (text) => new Promise((resolve) => {
    let reply = '';
    const socket = net.connect(port, '127.0.0.1', () => socket.write(text)).on('data', (chunk) => { reply += chunk; }).on('close', () => resolve(reply)).on('error', () => resolve(reply));
    setTimeout(() => socket.destroy(), 700);
  });
  const replies = await Promise.all([
    raw('nonsense\r\n\r\n'), raw('GET / HTTP/1.1\r\nContent-Length: abc\r\n\r\n'), raw('POST /v1/tasks HTTP/1.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n'),
    raw('GET /v1/health HTTP/1.1\r\n'), raw('POST /v1/tasks HTTP/1.1\r\nContent-Length: 999\r\n\r\nshort'), raw('GET /v1/health HTTP/1.1\r\nHost: x\r\n\r\nGET /v1/health HTTP/1.1\r\nHost: x\r\n\r\n'),
  ]);
  for (const reply of replies.slice(0, 3)) assert.match(reply, /^HTTP\/1\.1 400/);
  assert.equal(replies[5].match(/HTTP\/1\.1 200/g).length, 2, 'two requests sent together both get an answer');
  assert.equal((await send('GET', '/health')).status, 200);
});

test('streams events in order, replays what a client missed, and lets readers come and go', async (t) => {
  const { send, stream } = await fixture(t);
  const [first, second] = [await stream(), await stream()];
  const { json: { task } } = await send('POST', '/tasks', { title: 'live' });
  for (const seen of [first, second]) await until(() => seen.text.includes(task.id));
  first.response.destroy();
  for (let i = 0; i < 20; i++) await send('PATCH', `/tasks/${task.id}`, { notes: String(i) });
  await until(() => (second.text.match(/event: task\.updated/g) ?? []).length === 20);
  const ids = [...second.text.matchAll(/^id: (\d+)$/gm)].map((match) => Number(match[1]));
  assert.deepEqual(ids, [...ids].sort((a, b) => a - b));
  const late = await stream({ 'Last-Event-ID': String(ids[4]) });
  assert.deepEqual([...late.text.matchAll(/^id: (\d+)$/gm)].map((match) => Number(match[1])), ids.slice(5));
});

test('takes many clients at once without losing or repeating a write', async (t) => {
  const { send } = await fixture(t);
  const replies = await Promise.all(Array.from({ length: 200 }, (_, i) => send('POST', '/tasks', { title: `t${i}` }, { 'Idempotency-Key': `k${i % 100}` , ...(i >= 100 ? { 'X-Second': '1' } : {}) })));
  const created = replies.filter(({ status }) => status === 201).length, refused = replies.filter(({ status }) => status === 422).length;
  assert.deepEqual([created, refused], [100, 100], 'the second use of a key with other content is refused');
  assert.equal((await send('GET', '/board')).json.all.length, 100);
});

test('sends a due reminder once, retries a refused one, and its button works once', async (t) => {
  const { server, send, stream } = await fixture(t);
  const seen = await stream();
  server.refuse(true);
  const { json: { task } } = await send('POST', '/tasks', { title: '喝水', priority: 'low', reminderAt: new Date(Date.now() + 700).toISOString() });
  const failed = await until(async () => { const { reminders } = (await send('GET', `/reminders?taskId=${task.id}`)).json; return reminders[0].attempts === 1 && reminders[0]; });
  assert.deepEqual([failed.status, failed.lastError], ['pending', 'denied']);
  await until(() => seen.text.includes('event: reminder.fired'));
  server.refuse(false);
  await send('PATCH', `/tasks/${task.id}`, { reminderAt: new Date(Date.now() + 300).toISOString() });
  await until(async () => (await send('GET', `/reminders?taskId=${task.id}&status=submitted`)).json.reminders.length === 1);
  const call = server.calls().at(-1);
  assert.ok(call.args.includes('--task-id') && call.args.includes('喝水'));
  if (process.platform !== 'win32') return;
  assert.ok(!call.args.join(' ').includes(call.tickets.complete), 'tickets never appear in arguments');
  const press = () => send('POST', '/toast-actions', { ticket: call.tickets.complete });
  assert.deepEqual([(await press()).json?.action, (await press()).status], ['complete', 409]);
  assert.equal((await send('GET', `/tasks/${task.id}`)).json.task.status, 'done');
});

test('passes a due reminder on to the phone, once', async (t) => {
  const received = [];
  let status = 200;
  const service = http.createServer((request, response) => {
    let text = '';
    request.on('data', (chunk) => { text += chunk; });
    request.on('end', () => { received.push({ url: request.url, method: request.method, type: request.headers['content-type'], body: JSON.parse(text) }); response.writeHead(status).end('{"code":200}'); });
  }).listen(0, '127.0.0.1');
  await new Promise((resolve) => service.once('listening', resolve));
  t.after(() => service.close());
  const { home, server, send } = await fixture(t);
  const address = `http://127.0.0.1:${service.address().port}/my-s3cret`;
  // Without this it would wait until nobody touches this computer.
  const saved = await send('PATCH', '/phone', { address, enabled: true, whenAway: false });
  assert.deepEqual([saved.status, saved.json.channel, saved.json.awaySupported], [200, 'ntfy', process.platform === 'win32']);
  if (process.platform !== 'win32') return;
  assert.equal((await send('POST', '/phone/test', { language: 'en' })).json.last.ok, true);
  assert.deepEqual(received.splice(0), [{ url: '/', method: 'POST', type: 'application/json; charset=utf-8', body: { topic: 'my-s3cret', title: 'Phone reminders are on', message: 'Reminders from your computer will show up here.', priority: 3 } }]);
  server.refuse(true);
  await send('POST', '/tasks', { title: '取快递 📦', priority: 'high', reminderAt: new Date(Date.now() + 500).toISOString() });
  await until(() => received.length === 1);
  assert.deepEqual([received[0].body.title, received[0].body.priority], ['取快递 📦', 5]);
  assert.match(received[0].body.message, /^提醒 · \d\d:\d\d$/);
  status = 500;
  server.refuse(false);
  await send('POST', '/tasks', { title: '第二条', reminderAt: new Date(Date.now() + 300).toISOString() });
  const failed = await until(async () => { const { last } = (await send('GET', '/phone')).json; return !last.ok && last; });
  assert.equal(failed.error, 'HTTP 500');
  assert.equal(received.length, 2, 'the first one was not repeated');
  const log = fs.readFileSync(path.join(home, 'logs/runtime.log'), 'utf8');
  assert.match(log, /phone reminder failed: HTTP 500/);
  assert.ok(!log.includes('my-s3cret'), 'the address stays out of the log');
  service.close();
  service.closeAllConnections();
  assert.equal((await send('POST', '/phone/test', {})).status, 503);
});

test('keeps its data through a kill, replaces its own stale address, and refuses a second runtime', async (t) => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'todocue-server-'));
  let server = await startServer({ home });
  t.after(async () => { await server.stop().catch(() => {}); fs.rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); });
  const { json: { task } } = await client(server).send('POST', '/tasks', { title: 'keep' });
  await assert.rejects(startServer({ home }), /already running/);
  const reason = path.join(home, 'logs/startup-error.json');
  fs.writeFileSync(reason, '{"message":"from an earlier try"}');
  await server.kill();
  assert.ok(fs.existsSync(path.join(home, 'connection.json')), 'a killed process cannot clean up');
  server = await startServer({ home });
  assert.equal((await client(server).send('GET', `/tasks/${task.id}`)).json.task.title, 'keep');
  assert.ok(!fs.existsSync(reason), 'a start that works clears the reason');
  await server.stop();
  assert.ok(!fs.existsSync(path.join(home, 'connection.json')), 'a stopped one does');
});

test('moves off a port that is taken', async (t) => {
  const blocker = net.createServer().listen(0, '127.0.0.1');
  await new Promise((resolve) => blocker.once('listening', resolve));
  const { port } = blocker.address();
  t.after(() => blocker.close());
  const { server, send } = await fixture(t, { port });
  assert.notEqual(new URL(server.baseUrl).port, String(port));
  assert.equal((await send('GET', '/doctor')).json.baseUrl, server.baseUrl);
});

test('says why it cannot start, with the database code', async (t) => {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'todocue-server-'));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  fs.writeFileSync(path.join(home, 'todocue.sqlite'), 'this is not a database, it only has the name of one');
  await assert.rejects(startServer({ home }), /exited with 1/);
  assert.equal(JSON.parse(fs.readFileSync(path.join(home, 'logs/startup-error.json'), 'utf8')).code, 'SQLITE_NOTADB');
});

test('backs up and restores while serving', async (t) => {
  const { send } = await fixture(t);
  const { json: { task } } = await send('POST', '/tasks', { title: 'before' });
  const saved = await send('POST', '/backups', {});
  assert.equal(saved.status, 201);
  await send('PATCH', `/tasks/${task.id}`, { title: 'after' });
  const { revision } = (await send('GET', '/protection')).json;
  const restored = await send('POST', `/backups/${saved.json.backup.id}/restore`, { confirm: true, revision });
  assert.equal(restored.json?.safety?.kind, 'safety', restored.text);
  assert.equal((await send('GET', `/tasks/${task.id}`)).json.task.title, 'before');
});
