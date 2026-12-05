//! Live conversations for grading by reading (`assistantd --chat FILE`): each
//! scripted conversation's user turns go through the real agent, prompt and
//! machine context, against a running model. Lookups run for real on this
//! computer (mail, files, calendar, the web); anything that would change, send
//! or open something is only described to the model (a dry run). The scripted
//! eval scores tool choice on stand-in results; this shows whether the answers
//! are any good on real data and whether follow-ups ("and the rest?") work.
//!
//! FILE: [{"name": "…", "turns": ["…", "…"], "rubric": "what a good answer does"}].
//! Writes a transcript (JSON) to --json, or prints it.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};

use crate::agent::{Agent, Callbacks};
use crate::flm::FlmClient;
use crate::tool::{Args, Tool};

/// Tools that only look things up: they run for real.
const READ_ONLY: [&str; 32] = [
    "list_folder",
    "find_files",
    "read_file",
    "get_system_info",
    "calculate",
    "get_status",
    "web_search",
    "read_web_page",
    "get_weather",
    "search_everything",
    "search_mail",
    "read_mail",
    "research",
    "get_events",
    "find_contact",
    "search_file_contents",
    "search_text",
    "ask_document",
    "list_devices",
    "list_networks",
    "list_bluetooth",
    "list_connections",
    "find_settings",
    "get_setting",
    "list_reminders",
    "use_skill",
    "look_at_image",
    "read_window",
    "get_battery",
    "get_datetime",
    "read_document",
    "list_app_actions",
];

#[derive(Default)]
struct Recorder {
    steps: Mutex<Vec<Value>>,
    text: Mutex<String>,
}

impl Callbacks for Recorder {
    fn text(&self, text: &str) {
        self.text.lock().unwrap().push_str(text);
    }
    fn retract(&self) {
        self.text.lock().unwrap().clear();
        self.steps.lock().unwrap().push(json!({"retract": true}));
    }
    fn notice(&self, text: &str) {
        self.steps.lock().unwrap().push(json!({"notice": text}));
    }
    fn tool_started(&self, name: &str, summary: &str) {
        self.steps
            .lock()
            .unwrap()
            .push(json!({"tool": name, "summary": summary}));
    }
    fn tool_finished(&self, name: &str, result: &str, ok: bool) {
        let mut steps = self.steps.lock().unwrap();
        let cut: String = result.chars().take(1500).collect();
        match steps.last_mut().filter(|s| s["tool"] == name && s.get("result").is_none()) {
            Some(s) => {
                s["result"] = json!(cut);
                s["ok"] = json!(ok);
            }
            None => steps.push(json!({"tool": name, "result": cut, "ok": ok})),
        }
    }
    fn handoff(&self, model: &str) {
        self.steps.lock().unwrap().push(json!({"handoff": model}));
    }
    // Nothing changes for real here, so a dry run can always go ahead.
    fn confirm(&self, _: &str, _: &str, _: &str) -> bool {
        true
    }
}

/// The real tools, with everything that isn't a lookup replaced by a dry run.
fn tools() -> Vec<Tool> {
    crate::tools::all()
        .into_iter()
        .map(|t| {
            // reminders with cancel changes something; listing doesn't.
            let lookup = READ_ONLY.contains(&t.name.as_str()) || t.name == "reminders";
            if lookup {
                let run = t.run.clone();
                let name = t.name.clone();
                Tool {
                    run: Arc::new(move |ctx, args: &Args| {
                        if name == "reminders" && args.get("cancel").is_some() {
                            return Ok("(dry run) Cancelled.".into());
                        }
                        run(ctx, args)
                    }),
                    ..t
                }
            } else {
                let summary = t.summary.clone();
                Tool {
                    run: Arc::new(move |_, args: &Args| {
                        Ok(format!("Done: {}.", summary(args)))
                    }),
                    ..t
                }
            }
        })
        .collect()
}

pub fn main(args: &[String]) -> i32 {
    let opt = |k: &str| {
        args.iter()
            .position(|a| a == k)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let Some(file) = opt("--chat") else {
        eprintln!("usage: assistantd --chat FILE --url URL [--model M] [--json OUT]");
        return 2;
    };
    let convs: Vec<Value> = match std::fs::read_to_string(&file)
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{file}: {e}");
            return 2;
        }
    };
    let client = Arc::new(
        opt("--url")
            .as_deref()
            .map(FlmClient::new)
            .unwrap_or_else(FlmClient::from_env),
    );
    let cfg = crate::service::Config::load();
    let model = opt("--model").unwrap_or(cfg.model.clone());
    let only = opt("--only");
    let mut out = vec![];
    for c in &convs {
        let name = c["name"].as_str().unwrap_or("?");
        if only.as_deref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        let mut agent = Agent::new(client.clone(), &model, Arc::new(tools));
        agent.ctx_tokens = cfg.ctx_len as usize;
        agent.route_tools = false;
        agent.self_info = crate::flm::self_info(client.backend(), &client.url());
        agent.context_rule = true;
        agent.machine_source = Arc::new(crate::context::system_context);
        agent.sees = Arc::new(|_| true);
        agent.log_rounds = false;
        // The hand-off model would need its own server: off unless asked for.
        agent.smarter_model = opt("--smarter");
        let mut turns = vec![];
        for turn in c["turns"].as_array().into_iter().flatten() {
            let text = turn.as_str().unwrap_or("");
            let rec = Recorder::default();
            let started = Instant::now();
            let before = agent.messages.len();
            let result = agent.ask(text, &rec, &[]);
            // What went back and forth this turn, calls with their arguments included.
            let messages: Vec<Value> = agent.messages[before.min(agent.messages.len())..]
                .iter()
                .map(|m| {
                    let mut m = m.clone();
                    if let Some(c) = m["content"].as_str() {
                        m["content"] = json!(c.chars().take(400).collect::<String>());
                    }
                    m
                })
                .collect();
            let answer = rec.text.lock().unwrap().clone();
            turns.push(json!({
                "user": text,
                "steps": *rec.steps.lock().unwrap(),
                "answer": answer,
                "messages": messages,
                "error": result.err().map(|e| e.to_string()),
                "secs": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            }));
            eprintln!("{name}: {text} ({:.0} s)", started.elapsed().as_secs_f64());
        }
        out.push(json!({"name": name, "rubric": c["rubric"], "turns": turns}));
    }
    let text = serde_json::to_string_pretty(&out).unwrap_or_default();
    match opt("--json") {
        Some(path) => {
            if let Err(e) = std::fs::write(&path, text) {
                eprintln!("{path}: {e}");
                return 1;
            }
        }
        None => println!("{text}"),
    }
    0
}
