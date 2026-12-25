# TodoCue 的原生后台、命令行和 MCP

**Windows 安装包用的就是这里的程序**，不再带 Node。macOS 仍用 `packages/` 里的 TypeScript 版。两边共用同一份接口约定（`docs/api.md`）、同一个数据库结构和同一个数据目录。

- `todocue-core`：规则、数据库、接口，不依赖网络，桌面端可以直接在进程内调用。
- `todocue-server`：把核心跑起来，包括计时、发通知、HTTP 接口、数据目录、多台电脑同步的收发（`src/sync/`）。程序名是 `todocue-runtime`。
- `todocue-service`：Windows 上的安装与启停，包括计划任务、单实例、停止信号、命令行安装、用户 PATH，以及安装程序调用的 `stop` / `start` / `uninstall`。桌面端直接调用它。
- `todocue-cli`：`todocue` 命令和 MCP 服务。`src/mcp.json` 是从 TypeScript 版导出的工具说明：改了 `packages/cli/src/commands/mcp.ts` 之后，先 `npm run build`，再运行 `node crates/todocue-cli/export-mcp.mjs`。
- `core-node`：只给测试用的 Node 扩展，让现有的 TypeScript 测试直接测 Rust 版，不会发布。

## 设计

核心只做判断，不等待、不发送。需要外界的地方，它把要做的事交给外层，做完再把结果交回来：

- 调度：`Scheduler::plan` 说下次什么时候来，`begin` 给出这一轮要发的，`prepare` 在发之前再核对一遍，`settle` 记录结果。
- 接口：`Service::handle` 要么直接给出回应，要么返回 `Step::Ask`（发通知、查通知状态、复制数据库），外层做完用 `resume` 接着走。
- 杂务（专注计时、下班收尾、每日备份）：`chores_at` / `chores` / `chore_done`。

这样发通知、做备份时都不占着引擎的锁，测试也能用假时钟和假通知。

## 验证

```bash
npm run test:rust                              # 下面几项一起跑
TODOCUE_SMOKE_RUNTIME=rust npm run test:smoke  # 真实命令行和 MCP 连 Rust 服务器
```

- 原有的引擎和服务端测试原样跑在 Rust 上。`core-node/bridge.ts`、`app.ts` 顶替两个入口，只保留定时器和等待通知这些外层工作。
- `core-node/parity.test.ts`：同一个数据库文件，新旧引擎的输出逐字段比较。
- `core-node/scheduler-host.test.ts`：少数原有测试监听的是 TypeScript 内部函数，这里是对应的等价测试（清单在 `vitest.rust.config.ts`）。
- `todocue-cli/parity.test.mjs`：新旧命令行和 MCP 连同一个后台，逐条比较输出、报错、退出码和帮助。需要先 `npm run build`。
- `core-node/sync-mixed.test.ts`：TypeScript 和 Rust 两套核心互相同步，随机操作后结果要一致。
- `todocue-server/test`：真实服务器的压力和异常测试；`sync.test.mjs` 让两种后台经文件夹和 WebDAV 真的同步一遍。

改规则、命令或 MCP 工具时，`packages/` 和这里都要改，上面的测试会查出不一致。

安装包由 `scripts/package-windows.mjs` 生成，`scripts/smoke-windows-install.mjs` 做真实安装验收。

与 TypeScript 版的差别：`doctor` 的 `nodeVersion` 是 `none (Rust runtime)`；没有休眠和唤醒。macOS 和 Linux 上还没有编译、运行过。
