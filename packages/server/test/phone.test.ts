import fs from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import os from "node:os";
import path from "node:path";
import { expect, it, onTestFinished } from "vitest";
import { FakeClock, MemoryNotifier, openDatabase, phoneAccepted, phoneAddress, phoneChannel, phoneRequest, Scheduler, TaskEngine } from "@todocue/engine";
import { PhoneSnapshot } from "@todocue/shared";
import { buildApp } from "../src/app.js";

const headers = { authorization: "Bearer test" };
const SECRET = "Zq81kLmN0pXy";

async function fixture() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "todocue-phone-"));
  const { db, schemaVersion } = openDatabase({ path: ":memory:" });
  const engine = new TaskEngine({ db, clock: new FakeClock("2027-01-13T02:00:00Z"), timezone: "Asia/Shanghai" });
  const notifier = new MemoryNotifier();
  const scheduler = new Scheduler({ engine, notifier });
  const app = buildApp({ engine, notifier, scheduler, token: "test", doctorInfo: () => ({ home, databasePath: ":memory:", schemaVersion, baseUrl: "http://test" }) });
  const received: { url: string; body: any }[] = [];
  let reply = { status: 200, body: "{}" };
  // Stands in for a self-hosted ntfy on this computer.
  const service = http.createServer((request, response) => {
    let text = "";
    request.on("data", (chunk) => { text += chunk; });
    request.on("end", () => {
      received.push({ url: request.url!, body: JSON.parse(text) });
      response.writeHead(reply.status, { "Content-Type": "application/json" }).end(reply.body);
    });
  });
  await new Promise<void>((resolve) => service.listen(0, "127.0.0.1", resolve));
  const address = `http://127.0.0.1:${(service.address() as AddressInfo).port}/push/${SECRET}`;
  onTestFinished(async () => {
    await app.close();
    await new Promise((resolve) => service.close(resolve));
    db.close();
    fs.rmSync(home, { recursive: true, force: true });
  });
  const send = async (method: "GET" | "PATCH" | "POST", url: string, payload?: object) => app.inject({ method, url: `/v1${url}`, headers, ...(payload ? { payload } : {}) });
  return { home, engine, scheduler, received, address, send, answer: (status: number, body: string) => { reply = { status, body }; } };
}

it("is off until an address is given, and never shows the address again", async () => {
  const { send, address, home } = await fixture();
  expect(PhoneSnapshot.parse((await send("GET", "/phone")).json())).toMatchObject({ enabled: false, channel: null, address: null, hideTitles: false, whenAway: true, last: null });
  expect((await send("PATCH", "/phone", { enabled: true })).statusCode).toBe(400);
  expect((await send("POST", "/phone/test", {})).statusCode).toBe(400);
  for (const body of [{}, { address: 5 }, { enabled: "yes" }, { surprise: 1 }]) expect((await send("PATCH", "/phone", body)).statusCode).toBe(400);
  const saved = await send("PATCH", "/phone", { address, enabled: true });
  expect(saved.json()).toMatchObject({ enabled: true, channel: "ntfy", address: `127.0.0.1/…${SECRET.slice(-4)}` });
  expect(saved.body).not.toContain(SECRET);
  expect(JSON.parse(fs.readFileSync(path.join(home, "phone.json"), "utf8")).address).toBe(address);
  expect((await send("GET", "/export")).body).not.toContain(SECRET);
  expect((await send("PATCH", "/phone", { address: null })).json()).toMatchObject({ enabled: false, address: null });
});

it("sends a test and says plainly why one failed", async () => {
  const { send, address, received, answer } = await fixture();
  await send("PATCH", "/phone", { address, enabled: true });
  expect((await send("POST", "/phone/test", { language: "zh-CN" })).json()).toMatchObject({ last: { ok: true, error: null } });
  expect(received).toEqual([{ url: "/push", body: { topic: SECRET, title: "手机提醒已接通", message: "电脑上的提醒会发到这里。", priority: 3 } }]);
  answer(403, '{"error":"forbidden"}');
  const refused = await send("POST", "/phone/test", {});
  expect([refused.statusCode, refused.json().error.message]).toEqual([503, "HTTP 403: forbidden"]);
  answer(200, '{"errcode":93000,"errmsg":"invalid webhook url"}');
  expect((await send("POST", "/phone/test", {})).json().error.message).toBe("code 93000: invalid webhook url");
  expect((await send("GET", "/phone")).json().last).toMatchObject({ ok: false, error: "code 93000: invalid webhook url" });
});

it("knows each service by its address and speaks its format", () => {
  const cases: [string, string, string, object][] = [
    ["https://api.day.app/AbC123/推送内容", "bark", "https://api.day.app/push", { device_key: "AbC123", title: "开会", body: "10:00", group: "TodoCue", level: "timeSensitive" }],
    ["https://ntfy.sh/my-topic", "ntfy", "https://ntfy.sh/", { topic: "my-topic", title: "开会", message: "10:00", priority: 5 }],
    ["https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k-1", "wecom", "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=k-1", { msgtype: "text", text: { content: "TodoCue：开会\n10:00" } }],
    ["https://oapi.dingtalk.com/robot/send?access_token=t1", "dingtalk", "https://oapi.dingtalk.com/robot/send?access_token=t1", { msgtype: "text", text: { content: "TodoCue：开会\n10:00" } }],
    ["https://open.feishu.cn/open-apis/bot/v2/hook/h-1", "feishu", "https://open.feishu.cn/open-apis/bot/v2/hook/h-1", { msg_type: "text", content: { text: "TodoCue：开会\n10:00" } }],
    ["SCT123456TabcDEF", "serverchan", "https://sctapi.ftqq.com/SCT123456TabcDEF.send", { title: "开会", desp: "10:00" }],
    ["sctp42tabcDEF", "serverchan", "https://42.push.ft07.com/send/sctp42tabcDEF.send", { title: "开会", desp: "10:00" }],
  ];
  for (const [address, channel, url, body] of cases) {
    expect(phoneChannel(phoneAddress(address)), address).toBe(channel);
    const request = phoneRequest(address, "开会", "10:00", true);
    expect([request.url, JSON.parse(request.body)], address).toEqual([url, body]);
  }
});

it("refuses addresses that would leak or cannot work", async () => {
  const { send } = await fixture();
  for (const address of ["ntfy.sh/topic", "http://ntfy.sh/topic", "https://user:pass@ntfy.sh/topic", "https://ntfy.sh/", "https://api.day.app/", "https://qyapi.weixin.qq.com/cgi-bin/webhook/send",
    "https://open.feishu.cn/open-apis/bot/v2/hook/", "https://ntfy.sh/a b", "https://ntfy.sh/topic#x", "javascript:alert(1)", "http://10.0.0.1.example.com/topic"]) {
    const { statusCode, body } = await send("PATCH", "/phone", { address });
    expect([address, statusCode, body.includes("VALIDATION")]).toEqual([address, 400, true]);
  }
  for (const address of ["http://192.168.1.5/topic", "http://nas.local:8080/topic", "https://push.example.com/base/topic"]) {
    expect((await send("PATCH", "/phone", { address })).statusCode, address).toBe(200);
  }
  expect(() => phoneAccepted(200, "<html>")).not.toThrow();
});
