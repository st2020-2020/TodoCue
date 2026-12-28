import { useCallback, useEffect, useState } from "react";
import type { PhoneChannel, PhoneSnapshot, UpdatePhoneInput } from "@todocue/shared";
import { client } from "./bridge.js";
import { describeError } from "./errors.js";
import { hintClass, SettingField, SettingsButton, SettingSwitch } from "./SettingsControls.js";

const channels: Record<PhoneChannel, [string, string]> = {
  bark: ["Bark（iPhone）", "Bark (iPhone)"],
  ntfy: ["ntfy", "ntfy"],
  wecom: ["企业微信群机器人", "WeCom group bot"],
  feishu: ["飞书群机器人", "Feishu group bot"],
  dingtalk: ["钉钉群机器人", "DingTalk group bot"],
  serverchan: ["Server酱（微信）", "ServerChan (WeChat)"],
};

/** Reminders on the phone, through a push service the person already has. Off until an address is given. */
export function PhoneReminders({ language, online }: { language: "zh-CN" | "en"; online: boolean }) {
  const en = language === "en";
  const text = (zh: string, english: string) => (en ? english : zh);
  const [phone, setPhone] = useState<PhoneSnapshot>();
  const [address, setAddress] = useState("");
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ text: string; error: boolean } | null>(null);
  const load = useCallback(() => client.phone().then(setPhone, () => {}), []);
  useEffect(() => { if (online) void load(); }, [online, load]);

  async function perform(action: () => Promise<PhoneSnapshot>, done?: string) {
    setBusy(true);
    setMessage(null);
    try {
      setPhone(await action());
      if (done) setMessage({ text: done, error: false });
      return true;
    } catch (error) {
      setMessage({ text: describeError(error, language), error: true });
      void load();
      return false;
    } finally {
      setBusy(false);
    }
  }
  const change = (input: UpdatePhoneInput) => perform(() => client.updatePhone(input));
  async function connect() {
    if (!(await perform(() => client.updatePhone({ address, enabled: true })))) return;
    setAddress("");
    setEditing(false);
    await perform(() => client.testPhone(language), text("已发出一条测试消息，看看手机。", "Test sent. Check your phone."));
  }

  if (!phone) return null;
  const entering = !phone.address || editing;
  return (
    <section className="tw:mt-6 tw:grid tw:gap-4" aria-label={text("手机提醒", "Phone reminders")}>
      <SettingSwitch label={text("手机也提醒我", "Remind me on my phone too")}
        hint={text("到点时也发到手机。内容会经过你选的推送服务。", "Task reminders also go to your phone. The text passes through the push service you choose.")}
        checked={phone.enabled} disabled={!online || busy || !phone.address} onChange={(enabled) => void change({ enabled })} />
      {entering ? (
        <SettingField label={text("推送地址", "Push address")} hint={text("支持 Bark、ntfy、Server酱，以及企业微信、飞书、钉钉的群机器人。在对应的 App 里复制地址，粘贴到这里。钉钉机器人的关键词填 TodoCue。", "Works with Bark, ntfy, ServerChan and group bots from WeCom, Feishu and DingTalk. Copy the address there and paste it here. For DingTalk set the keyword to TodoCue.")}>
          {(id) => (
            <form className="tw:flex tw:gap-2" onSubmit={(event) => { event.preventDefault(); void connect(); }}>
              <input id={id} aria-describedby={`${id}-hint`} type="text" autoComplete="off" spellCheck={false} className="settings-input tw:min-w-0 tw:flex-1"
                placeholder="https://…" value={address} onChange={(event) => setAddress(event.target.value)} />
              <SettingsButton type="submit" primary disabled={!online || busy || !address.trim()}>{text("接通", "Connect")}</SettingsButton>
              {editing && <SettingsButton disabled={busy} onClick={() => { setEditing(false); setAddress(""); setMessage(null); }}>{text("取消", "Cancel")}</SettingsButton>}
            </form>
          )}
        </SettingField>
      ) : (
        <>
          <div className="tw:flex tw:items-center tw:justify-between tw:gap-3">
            <div className="tw:min-w-0"><p className="tw:text-xs tw:font-medium">{phone.channel && channels[phone.channel][en ? 1 : 0]}</p><p className={`${hintClass} tw:truncate`}>{phone.address}</p></div>
            <div className="tw:flex tw:shrink-0 tw:gap-2">
              <SettingsButton disabled={!online || busy} onClick={() => void perform(() => client.testPhone(language), text("已发出一条测试消息，看看手机。", "Test sent. Check your phone."))}>{text("测试", "Test")}</SettingsButton>
              <SettingsButton disabled={busy} onClick={() => setEditing(true)}>{text("更换", "Change")}</SettingsButton>
            </div>
          </div>
          {phone.awaySupported && <SettingSwitch label={text("只在我离开电脑时发", "Only while I’m away")}
            hint={text("3 分钟没碰键盘鼠标，提醒又没处理，才发到手机。", "Sent once the keyboard and mouse have been idle for 3 minutes and the reminder is still open.")}
            checked={phone.whenAway} disabled={busy} onChange={(whenAway) => void change({ whenAway })} />}
          <SettingSwitch label={text("不发任务内容", "Leave out what it says")} hint={text("手机上只看到「你有一条新提醒」。", "The phone only shows that there is a reminder.")}
            checked={phone.hideTitles} disabled={busy} onChange={(hideTitles) => void change({ hideTitles })} />
          <button type="button" className="settings-quiet" disabled={busy} onClick={() => void change({ address: null })}>{text("移除这个地址", "Remove this address")}</button>
        </>
      )}
      {message ? <p role={message.error ? "alert" : "status"} className="settings-feedback">{message.text}</p>
        : phone.last && !phone.last.ok && <p role="status" className={hintClass}>{text("上一条没有发出去：", "The last one was not sent: ")}{phone.last.error}</p>}
    </section>
  );
}
