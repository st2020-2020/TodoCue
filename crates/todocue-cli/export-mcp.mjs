// Writes src/mcp.json from the TypeScript MCP server, whose tools, prompts and resources the native
// one advertises word for word. Run after `npm run build` whenever `packages/cli/src/commands/mcp.ts` changes:
//   node crates/todocue-cli/export-mcp.mjs
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { createInterface } from 'node:readline';

const child = spawn(process.execPath, [path.join(import.meta.dirname, '../../packages/cli/dist/index.js'), 'mcp'], { stdio: ['pipe', 'pipe', 'inherit'] });
const waiting = new Map();
let id = 0;
createInterface({ input: child.stdout }).on('line', (line) => { const message = JSON.parse(line); waiting.get(message.id)?.(message.result); });
const call = (method, params = {}) => new Promise((resolve) => { waiting.set(++id, resolve); child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`); });

await call('initialize', { protocolVersion: '2025-11-25', capabilities: {}, clientInfo: { name: 'export', version: '1' } });
child.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n');
const { tools } = await call('tools/list');
const { prompts } = await call('prompts/list');
const { resources } = await call('resources/list');
const messages = {};
for (const { name } of prompts) messages[name] = await call('prompts/get', { name, arguments: { task: '{{task}}' } });
fs.writeFileSync(path.join(import.meta.dirname, 'src/mcp.json'), JSON.stringify({ tools, prompts, resources, messages }));
console.log(`${tools.length} tools, ${prompts.length} prompts, ${resources.length} resources`);
child.stdin.end();
