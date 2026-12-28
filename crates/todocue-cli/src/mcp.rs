//! The MCP server over stdio. What it advertises (`mcp.json`) was exported from the TypeScript
//! server, so agents see the same tools, schemas and prompts; the runtime validates the arguments.

use crate::{
    client::{encode, query, Client},
    files,
};
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use todocue_server::{
    core::{Error, Result, VERSION},
    home::Home,
};

const VERSIONS: [&str; 5] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05", "2024-10-07"];

struct Server<'h> {
    home: &'h Home,
    origin: String,
    shown: Value,
}
type Rpc = std::result::Result<Value, (i64, String, Option<Value>)>;

fn invalid(message: String) -> (i64, String, Option<Value>) {
    (-32602, message, None)
}
fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}
fn said(text: String) -> Value {
    json!([{ "type": "text", "text": text }])
}
fn failure(error: &Error) -> Value {
    json!({ "content": said(pretty(&error.body())), "isError": true })
}

/// Until standard input closes.
pub fn serve(home: &Home) -> Result<()> {
    let shown = serde_json::from_str(include_str!("mcp.json"))?;
    let mut server = Server { home, origin: "mcp:client".into(), shown };
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().split(b'\n') {
        let line = line?;
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let reply = match serde_json::from_slice::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let replies: Vec<Value> = batch.iter().filter_map(|message| server.answer(message)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            Ok(message) => server.answer(&message),
            Err(_) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } })),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

impl Server<'_> {
    /// `None` for notifications and for replies to requests we never make.
    fn answer(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").filter(|id| !id.is_null())?.clone();
        let method = message["method"].as_str()?;
        Some(match self.call(method, &message["params"]) {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message, data)) => {
                let mut error = json!({ "code": code, "message": message });
                if let Some(data) = data {
                    error["data"] = data;
                }
                json!({ "jsonrpc": "2.0", "id": id, "error": error })
            }
        })
    }
    fn call(&mut self, method: &str, params: &Value) -> Rpc {
        let name = params["name"].as_str().unwrap_or_default();
        Ok(match method {
            "initialize" => {
                let keep = |c: &char| c.is_ascii_alphanumeric() || "_ .()-".contains(*c);
                let client: String = params["clientInfo"]["name"].as_str().unwrap_or("").chars().filter(keep).take(60).collect();
                self.origin = format!("mcp:{}", if client.is_empty() { "client" } else { &client });
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                let version = VERSIONS.iter().find(|version| **version == asked).unwrap_or(&VERSIONS[0]);
                json!({ "protocolVersion": version, "serverInfo": { "name": "todocue", "version": VERSION },
                    "capabilities": { "tools": { "listChanged": true }, "prompts": { "listChanged": true }, "resources": { "listChanged": true } } })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": self.shown["tools"] }),
            "prompts/list" => json!({ "prompts": self.shown["prompts"] }),
            "resources/list" => json!({ "resources": self.shown["resources"] }),
            "resources/templates/list" => json!({ "resourceTemplates": [] }),
            "tools/call" => {
                let tools = self.shown["tools"].as_array();
                let tool = tools.into_iter().flatten().find(|tool| tool["name"] == name);
                let tool = tool.ok_or_else(|| invalid(format!("Tool {name} not found")))?;
                let empty = json!({});
                let args = if params["arguments"].is_object() { &params["arguments"] } else { &empty };
                let missing: Vec<String> = tool["inputSchema"]["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|key| args.get(*key).is_none())
                    .map(|key| {
                        let kind = tool["inputSchema"]["properties"][key]["type"].as_str().unwrap_or("value");
                        let kind = if kind == "integer" { "number" } else { kind };
                        format!("{key}: Invalid input: expected {kind}, received undefined")
                    })
                    .collect();
                if !missing.is_empty() {
                    let text = format!("Input validation error: Invalid arguments for tool {name}: {}", missing.join(", "));
                    return Ok(json!({ "content": said(text), "isError": true }));
                }
                match self.tool(name, args) {
                    Ok(value) => value,
                    Err(error) => failure(&error),
                }
            }
            "prompts/get" => {
                let prompt = self.shown["messages"].get(name).ok_or_else(|| invalid(format!("Prompt {name} not found")))?;
                let needs = prompt.to_string().contains("{{task}}");
                match params["arguments"]["task"].as_str() {
                    None if needs => {
                        let (at, kind) = if params["arguments"].is_object() { ("task: ", "string") } else { ("", "object") };
                        return Err(invalid(format!(
                            "Invalid arguments for prompt {name}: {at}Invalid input: expected {kind}, received undefined"
                        )));
                    }
                    task => {
                        let mut prompt = prompt.clone();
                        if let Some(text) = prompt["messages"][0]["content"]["text"].as_str() {
                            let text = text.replace("{{task}}", task.unwrap_or_default());
                            prompt["messages"][0]["content"]["text"] = json!(text);
                        }
                        prompt
                    }
                }
            }
            "resources/read" => {
                let uri = params["uri"].as_str().unwrap_or_default();
                let path = match uri {
                    "todocue://today" => "/today",
                    "todocue://next" => "/next",
                    _ => return Err((-32602, format!("Resource not found: {uri}"), Some(json!({ "uri": uri })))),
                };
                let data = self.client().and_then(|client| client.get(path)).map_err(|error| (-32603, error.message, None))?;
                json!({ "contents": [{ "uri": uri, "mimeType": "application/json", "text": pretty(&data) }] })
            }
            _ => return Err((-32601, "Method not found".into(), None)),
        })
    }

    /// Fresh each time: the runtime may have restarted on another port.
    fn client(&self) -> Result<Client> {
        Client::connect(self.home, &self.origin)
    }
    fn tool(&self, name: &str, args: &Value) -> Result<Value> {
        let client = self.client()?;
        let id = encode(args["id"].as_str().unwrap_or_default());
        let key = args["idempotencyKey"].as_str();
        // Everything that is not addressing goes to the runtime as it came.
        let rest: Map<String, Value> =
            args.as_object().into_iter().flatten().filter(|(name, _)| *name != "id" && *name != "idempotencyKey").map(|(k, v)| (k.clone(), v.clone())).collect();
        let body = Value::Object(rest);
        let version = args.get("expectedVersion").map_or_else(|| json!({}), |version| json!({ "expectedVersion": version }));
        let send = |method: &str, path: String, body: &Value| client.send(method, &path, Some(body), key);
        let value = match name.trim_start_matches("todocue_") {
            "context" => client.get("/context"),
            "today" => client.get("/today"),
            "next" => client.get("/next"),
            "doctor" => client.get("/doctor"),
            "review" => client.get(&format!("/review{}", query(&json!({ "date": args["date"] })))),
            "list_tasks" => client.get(&format!("/tasks{}", query(args))),
            "list_reminders" => client.get(&format!("/reminders{}", query(args))),
            "list_series" => client.get(&format!("/series{}", query(&json!({ "status": args["status"] })))),
            "list_periodic_reminders" => client.get(&format!("/periodic-reminders{}", query(&json!({ "q": args["q"] })))),
            "get_task" => client.get(&format!("/tasks/{id}")),
            "get_series" => client.get(&format!("/series/{id}")),
            "get_periodic_reminder" => client.get(&format!("/periodic-reminders/{id}")),
            "create_task" => send("POST", "/tasks".into(), &body),
            "update_task" => send("PATCH", format!("/tasks/{id}"), &body),
            "delete_task" => send("DELETE", format!("/tasks/{id}"), &version),
            action @ ("complete_task" | "reopen_task" | "cancel_task" | "skip_task") => {
                send("POST", format!("/tasks/{id}/{}", action.trim_end_matches("_task")), &version)
            }
            "snooze_task" => send("POST", format!("/tasks/{id}/snooze"), &body),
            "create_series" => send("POST", "/series".into(), &body),
            "stop_series" => send("POST", format!("/series/{id}/stop"), &version),
            "create_periodic_reminder" => send("POST", "/periodic-reminders".into(), &body),
            "update_periodic_reminder" => send("PATCH", format!("/periodic-reminders/{id}"), &body),
            "periodic_action" => send("POST", format!("/periodic-reminders/{id}/action"), &body),
            "list_attachments" => client.get(&format!("/tasks/{id}/attachments")),
            "add_attachments" => {
                let mut body = version;
                body["files"] = match (args["paths"].as_array(), args["files"].is_array()) {
                    (Some(paths), false) => {
                        json!(files::read(&paths.iter().map(|path| path.as_str().unwrap_or_default().into()).collect::<Vec<_>>())?)
                    }
                    (None, true) => args["files"].clone(),
                    _ => return Err(Error::validation("provide exactly one of paths or files")),
                };
                send("POST", format!("/tasks/{id}/attachments"), &body)
            }
            "remove_attachment" => {
                let file = encode(args["attachmentId"].as_str().unwrap_or_default());
                send("DELETE", format!("/tasks/{id}/attachments/{file}"), &version)
            }
            "get_attachment" => {
                let file = encode(args["attachmentId"].as_str().unwrap_or_default());
                let reply = client.get(&format!("/tasks/{id}/attachments/{file}"))?;
                let about = &reply["attachment"];
                let kind = about["mediaType"].as_str().unwrap_or_default();
                if ["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&kind) {
                    return Ok(json!({ "content": [{ "type": "text", "text": about.to_string() },
                        { "type": "image", "data": reply["dataBase64"], "mimeType": kind }] }));
                }
                Ok(reply)
            }
            "add_checklist_items" => {
                let path = format!("/tasks/{id}/checklist");
                let mut list = client.get(&path)?;
                for title in args["items"].as_array().into_iter().flatten() {
                    let step = json!({ "action": "add", "title": title, "expectedVersion": list["version"],
                        "expectedTaskVersion": list["task"]["version"] });
                    list = client.send("PATCH", &path, Some(&step), None)?;
                }
                Ok(list)
            }
            _ => Err(Error::internal(format!("{name} is advertised but not implemented"))),
        }?;
        Ok(json!({ "content": said(pretty(&value)), "structuredContent": value }))
    }
}
