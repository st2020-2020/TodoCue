import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const target = path.resolve(import.meta.dirname, '../../target', process.env.TODOCUE_RUST_PROFILE ?? 'debug');
const exe = process.platform === 'win32' ? '.exe' : '';

/** Start the real server on `home`; notifications land in `delivered`. */
export async function startServer({ home, port = 0, env = {} }) {
  const log = path.join(home, 'notifications.jsonl');
  const child = spawn(path.join(target, `todocue-runtime${exe}`), ['--home', home, 'serve', '--port', String(port), '--until-stdin-closes'], {
    stdio: ['pipe', 'pipe', 'pipe'],
    env: { ...process.env, TODOCUE_TZ: 'Asia/Shanghai', TODOCUE_NOTIFIER: path.join(target, 'examples', `fake-notifier${exe}`), TODOCUE_FAKE_NOTIFIER_LOG: log, ...env },
  });
  let errors = '';
  child.stderr.on('data', (chunk) => { errors += chunk; });
  const exited = new Promise((resolve) => child.once('exit', resolve));
  const line = await Promise.race([
    new Promise((resolve) => child.stdout.once('data', (chunk) => resolve(String(chunk)))),
    exited.then((code) => { throw new Error(`server exited with ${code}: ${errors.trim()}`); }),
  ]);
  const { baseUrl, token } = JSON.parse(fs.readFileSync(path.join(home, 'connection.json'), 'utf8'));
  if (!line.includes(baseUrl)) throw new Error(`unexpected address: ${line}`);
  return {
    baseUrl, token, pid: child.pid,
    /** `{ args, tickets }` for each time the helper ran. */
    calls: () => (fs.existsSync(log) ? fs.readFileSync(log, 'utf8').trim().split('\n').filter(Boolean).map((text) => JSON.parse(text)) : []),
    refuse: (on) => (on ? fs.writeFileSync(log.replace('.jsonl', '.fail'), '') : fs.rmSync(log.replace('.jsonl', '.fail'), { force: true })),
    stop: async () => { child.stdin.end(); await exited; },
    kill: async () => { child.kill('SIGKILL'); await exited; },
  };
}
