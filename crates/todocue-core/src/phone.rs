//! Reminders on the phone, through a push service the person picks (`packages/engine/src/phone.ts`).
//! Off until they turn it on: this is the only thing TodoCue sends to anyone else's server. The
//! address is a secret (whoever has it can write to that phone), so it stays in `phone.json` and is
//! never logged, exported or read back.

use crate::{
    error::{Error, Result},
    files,
    input::{self, Reader},
    policy,
};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::path::Path;

const FILE: &str = "phone.json";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    pub enabled: bool,
    address: Option<String>,
    hide_titles: bool,
    /// Only when nobody has touched the computer for a while.
    pub when_away: bool,
}
/// One request to the service: every one of them takes a small JSON body.
#[derive(Clone, Debug, PartialEq)]
pub struct Push {
    pub url: String,
    pub body: String,
}

fn refuse(message: &str) -> Error {
    Error::validation(message).with(json!({ "field": "address" }))
}

struct Address {
    text: String,
    origin: String,
    host: String,
    path: String,
    query: String,
}

/// Hosts that stay on this computer or the local network, where plain http is acceptable.
pub fn is_local_host(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".local") {
        return true;
    }
    let parts: Option<Vec<u16>> = host
        .split('.')
        .map(|part| part.parse().ok().filter(|_| part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())))
        .collect();
    matches!(parts.as_deref(), Some([127 | 10, _, _, _] | [192, 168, _, _] | [172, 16..=31, _, _]))
}
fn word(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric())
}
fn slug(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Address {
    /// As pasted: a link, or just a Server酱 key.
    fn parse(input: &str) -> Result<Self> {
        let mut text = input::trim(input).to_string();
        if text.strip_prefix("SCT").is_some_and(|key| key.len() >= 8 && word(key)) {
            text = format!("https://sctapi.ftqq.com/{text}.send");
        } else if let Some((id, key)) = text.strip_prefix("sctp").and_then(|rest| rest.split_once('t')) {
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && word(key) {
                text = format!("https://{id}.push.ft07.com/send/{text}.send");
            }
        }
        let whole = || refuse("Paste the full address from the push service, starting with https://");
        let (scheme, rest) = text.split_once("://").filter(|(scheme, _)| ["http", "https"].contains(scheme)).ok_or_else(whole)?;
        if text.contains(char::is_whitespace) || text.contains('#') {
            return Err(whole());
        }
        let (rest, query) = rest.find('?').map_or((rest, ""), |at| rest.split_at(at));
        let (server, path) = rest.find('/').map_or((rest, "/"), |at| rest.split_at(at));
        let (name, port) = server.find(':').map_or((server, ""), |at| server.split_at(at));
        let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
        let ported = port.is_empty() || (2..=6).contains(&port.len()) && port[1..].bytes().all(|b| b.is_ascii_digit());
        if !named || !ported {
            return Err(whole());
        }
        let host = name.to_ascii_lowercase();
        if scheme == "http" && !is_local_host(&host) {
            return Err(refuse("The address must start with https://"));
        }
        let address = Self {
            origin: format!("{scheme}://{host}{port}"),
            path: path.into(),
            query: query.into(),
            host,
            text: text.clone(),
        };
        if address.complete() {
            Ok(address)
        } else {
            Err(refuse("This address is incomplete; copy it again from the push service"))
        }
    }
    fn channel(&self) -> &'static str {
        match self.host.as_str() {
            "api.day.app" => "bark",
            "qyapi.weixin.qq.com" => "wecom",
            "open.feishu.cn" | "open.larksuite.com" => "feishu",
            "oapi.dingtalk.com" => "dingtalk",
            "sctapi.ftqq.com" => "serverchan",
            host if host.ends_with(".push.ft07.com") => "serverchan",
            _ => "ntfy",
        }
    }
    fn has(&self, key: &str) -> bool {
        self.query.trim_start_matches('?').split('&').any(|pair| pair.strip_prefix(key).is_some_and(|value| value.len() > 1 && value.starts_with('=')))
    }
    fn last(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or("")
    }
    fn complete(&self) -> bool {
        match self.channel() {
            "bark" => self.path[1..].bytes().next().is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
            "wecom" => self.path == "/cgi-bin/webhook/send" && self.has("key"),
            "feishu" => self.path.strip_prefix("/open-apis/bot/v2/hook/").is_some_and(|key| !key.is_empty() && !key.contains('/')),
            "dingtalk" => self.path == "/robot/send" && self.has("access_token"),
            "serverchan" => self.last().strip_suffix(".send").is_some_and(word),
            _ => slug(self.last()) && self.last().len() <= 64 && self.query.is_empty(),
        }
    }
    fn request(&self, title: &str, body: &str, urgent: bool) -> Push {
        // The name comes first so a DingTalk robot can require it as its keyword.
        let text = format!("TodoCue：{title}{}{body}", if body.is_empty() { "" } else { "\n" });
        let (url, value) = match self.channel() {
            "bark" => (
                format!("{}/push", self.origin),
                json!({ "device_key": self.path.split('/').nth(1), "title": title, "body": body, "group": "TodoCue",
                    "level": if urgent { "timeSensitive" } else { "active" } }),
            ),
            "wecom" | "dingtalk" => (self.text.clone(), json!({ "msgtype": "text", "text": { "content": text } })),
            "feishu" => (self.text.clone(), json!({ "msg_type": "text", "content": { "text": text } })),
            "serverchan" => {
                (self.text.clone(), json!({ "title": title.chars().take(32).collect::<String>(), "desp": body }))
            }
            _ => {
                let topic = self.last();
                let base = &self.path[..self.path.len() - topic.len() - 1];
                (
                    format!("{}{}", self.origin, if base.is_empty() { "/" } else { base }),
                    json!({ "topic": topic, "title": title, "message": if body.is_empty() { title } else { body },
                        "priority": if urgent { 5 } else { 3 } }),
                )
            }
        };
        Push { url, body: value.to_string() }
    }
}

impl Phone {
    pub fn load(home: &Path) -> Self {
        let saved = files::read_json(&home.join(FILE)).unwrap_or_default();
        let flag = |key: &str, default: bool| saved[key].as_bool().unwrap_or(default);
        let address = saved["address"].as_str().map(str::to_string);
        Self {
            enabled: flag("enabled", false) && address.is_some(),
            address,
            hide_titles: flag("hideTitles", false),
            when_away: flag("whenAway", true),
        }
    }
    pub fn update(home: &Path, value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let mut phone = Self::load(home);
        phone.enabled = input.optional("enabled", input::boolean).unwrap_or(phone.enabled);
        phone.hide_titles = input.optional("hideTitles", input::boolean).unwrap_or(phone.hide_titles);
        phone.when_away = input.optional("whenAway", input::boolean).unwrap_or(phone.when_away);
        let address = input.nullable("address", input::text(0, 500));
        if value.as_object().is_none_or(Map::is_empty) {
            input.issue("", "Provide a change");
        }
        input.finish()?;
        if let Some(address) = address {
            let given = address.filter(|address| !input::trim(address).is_empty());
            phone.address = given.map(|address| Address::parse(&address).map(|address| address.text)).transpose()?;
            phone.enabled &= phone.address.is_some();
        }
        if phone.enabled && phone.address.is_none() {
            return Err(refuse("Add an address first"));
        }
        files::write_json(&home.join(FILE), &phone)?;
        Ok(phone)
    }
    /// Without the address itself: its host and last characters are enough to recognise it.
    pub fn snapshot(&self, last: &Value) -> Value {
        let address = self.address.as_deref().and_then(|address| Address::parse(address).ok());
        let shown = address.as_ref().map(|address| {
            let text = address.text.strip_suffix(".send").unwrap_or(&address.text);
            let tail: Vec<char> = text.chars().rev().take(4).collect();
            format!("{}/…{}", address.host, tail.into_iter().rev().collect::<String>())
        });
        json!({ "enabled": self.enabled, "channel": address.map(|address| address.channel()), "address": shown,
            "hideTitles": self.hide_titles, "whenAway": self.when_away, "awaySupported": cfg!(windows), "last": last })
    }
    /// The reminder as the phone gets it, or nothing while phone reminders are off.
    pub fn push(&self, home: &Path, payload: &Value, urgent: bool) -> Option<Push> {
        let address = self.address.as_deref().filter(|_| self.enabled)?;
        let payload = policy::content(payload.clone(), self.hide_titles);
        let settings = files::read_json(&home.join("desktop-preview-settings.json")).unwrap_or_default();
        let english = settings["language"] == "en";
        let text = |key: &str| {
            payload["english"][key].as_str().filter(|_| english).or(payload[key].as_str()).filter(|text| !text.is_empty())
        };
        let body: Vec<&str> = [text("subtitle"), text("body")].into_iter().flatten().collect();
        Some(Address::parse(address).ok()?.request(text("title").unwrap_or("TodoCue"), &body.join("\n"), urgent))
    }
    /// What the test button sends.
    pub fn test(&self, english: bool) -> Result<Push> {
        let address = Address::parse(self.address.as_deref().ok_or_else(|| refuse("Add an address first"))?)?;
        Ok(if english {
            address.request("Phone reminders are on", "Reminders from your computer will show up here.", false)
        } else {
            address.request("手机提醒已接通", "电脑上的提醒会发到这里。", false)
        })
    }
}

/// The services answer 200 even when they refuse, with a code in the body.
pub fn accepted(status: u16, text: &str) -> std::result::Result<(), String> {
    let reply: Value = serde_json::from_str(text).unwrap_or_default();
    let code = ["errcode", "code", "StatusCode"].iter().find_map(|key| reply[key].as_i64());
    let fine = (200..300).contains(&status);
    if fine && matches!(code, None | Some(0 | 200)) {
        return Ok(());
    }
    let message = ["errmsg", "msg", "message", "error"].iter().find_map(|key| reply[key].as_str().filter(|text| !text.is_empty()));
    let what = if fine { format!("code {}", code.unwrap_or(0)) } else { format!("HTTP {status}") };
    Err(message.map_or(what.clone(), |message| format!("{what}: {}", message.chars().take(120).collect::<String>())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_only_for_the_local_network() {
        assert!(Address::parse("http://192.168.1.5:8080/todo").is_ok() && Address::parse("http://172.20.0.1/todo").is_ok());
        for address in ["http://ntfy.sh/todo", "http://172.32.0.1/todo", "http://10.0.0.1.evil.com/todo", "ftp://10.0.0.1/todo"] {
            assert!(Address::parse(address).is_err(), "{address}");
        }
    }
}
