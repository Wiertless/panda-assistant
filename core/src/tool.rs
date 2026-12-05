//! What a tool is: a JSON schema for the model, a risk level and a function.
//!
//! "Safe" tools run straight away; "confirm" tools wait for the user to press
//! Allow. Only what can't be undone or sends something out asks.

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

pub type Args = Map<String, Value>;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolError(pub String);

impl<T: Into<String>> From<T> for ToolError {
    fn from(s: T) -> Self {
        ToolError(s.into())
    }
}

/// Marks an error that retrying can't fix (a missing service, nothing running).
pub const CANNOT: &str = "[cannot] ";

impl ToolError {
    /// An error no other call can work around: the turn ends with it.
    pub fn cannot(msg: impl Into<String>) -> Self {
        ToolError(format!("{CANNOT}{}", msg.into()))
    }
    pub fn is_final(&self) -> bool {
        self.0.starts_with(CANNOT)
    }
    /// The message without the marker.
    pub fn text(&self) -> &str {
        self.0.strip_prefix(CANNOT).unwrap_or(&self.0)
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub type ToolResult = Result<String, ToolError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    Safe,
    Confirm,
}

type Hook = Arc<dyn Fn() + Send + Sync>;
type Clipboard = Arc<dyn Fn(&str) + Send + Sync>;

/// What tools may need from the app around them.
#[derive(Default, Clone)]
pub struct Context {
    pub copy_to_clipboard: Option<Clipboard>,
    /// Step the assistant's window aside (and back) around a screenshot or window read.
    pub hide_window: Option<Hook>,
    pub show_window: Option<Hook>,
    /// Pictures a tool produced (data: URLs) for the agent to show the model.
    pub images: Arc<Mutex<Vec<String>>>,
    /// The process of the window that asked (so reading "the window" skips it).
    pub client_pid: Arc<std::sync::atomic::AtomicU32>,
    /// Reminders were added or removed: the service reschedules its timer.
    pub reminders_changed: Option<Hook>,
    /// What the last changes replaced, newest last, so "undo that" can put it back.
    pub undo: Arc<Mutex<Vec<UndoStep>>>,
    /// The turn the tools run in, so a whole task's changes can be undone together.
    pub turn: usize,
    /// Ask the model a one-off question in a fresh context (system, user) ->
    /// answer, for tools that work on long text (documents, a selection).
    pub ask_model: Option<AskModel>,
    /// The same with the smarter model (the one hard requests go to), if there is one.
    pub ask_smarter: Option<AskModel>,
    /// The smarter model's name, for progress notices.
    pub smarter_name: Option<String>,
    /// The model answering this chat (research says it read the sources).
    pub model_name: Option<String>,
    /// A mid-sized writer (Qwen 3.5 4B) for when the smarter model doesn't fit in memory.
    pub ask_middle: Option<AskModel>,
    pub middle_name: Option<String>,
    /// Unload the chat model (research does before the smarter model writes).
    pub free_model: Option<Hook>,
    /// The user's message this turn, for tools that follow its wording (research depth).
    pub request: Arc<Mutex<String>>,
    /// A line for the window about a long tool's progress ("Reading 3 pages…").
    /// Set while a tool that reports progress runs.
    pub progress: Option<Progress>,
}

pub type Progress = Arc<dyn Fn(&str) + Send + Sync>;

pub type AskModel = Arc<dyn Fn(&str, &str) -> Result<String, ToolError> + Send + Sync>;

#[cfg(test)]
mod undo_tests {
    use super::*;

    #[test]
    fn undo_newest_first() {
        let ctx = Context::default();
        let log = Arc::new(Mutex::new(vec![]));
        for i in 0..25 {
            let l = log.clone();
            ctx.can_undo(&format!("change {i}"), move || {
                l.lock().unwrap().push(i);
                Ok(format!("{i} back."))
            });
        }
        let copy = ctx.clone();
        assert_eq!(
            copy.undo_last().unwrap(),
            "Undid “change 24”: 24 back.",
            "clones share the stack"
        );
        assert_eq!(ctx.undo_last().unwrap(), "Undid “change 23”: 23 back.");
        for _ in 0..23 {
            ctx.undo_last().unwrap();
        }
        assert!(ctx.undo_last().unwrap_err().0.contains("nothing to undo"));
    }

    #[test]
    fn undo_a_whole_task() {
        let mut ctx = Context::default();
        let log = Arc::new(Mutex::new(vec![]));
        for (turn, i) in [(1, 0), (2, 1), (2, 2), (2, 3)] {
            ctx.turn = turn;
            let l = log.clone();
            ctx.can_undo(&format!("change {i}"), move || {
                l.lock().unwrap().push(i);
                Ok("back.".into())
            });
        }
        let out = ctx.undo_task().unwrap();
        assert_eq!(out.lines().count(), 3, "{out}");
        assert_eq!(
            *log.lock().unwrap(),
            [3, 2, 1],
            "newest first, only the last task"
        );
        assert!(ctx.undo_last().unwrap().contains("change 0"));
    }
}

pub type UndoFn = Arc<dyn Fn() -> Result<String, ToolError> + Send + Sync>;

#[derive(Clone)]
pub struct UndoStep {
    /// What the change was ("Dark mode on"), for "Undid: …".
    pub what: String,
    pub run: UndoFn,
    pub turn: usize,
}

/// Enough for a task of many steps (renaming a folder's files one by one).
const UNDO_KEEP: usize = 100;

impl Context {
    /// Record how to reverse a change that just happened.
    pub fn can_undo(
        &self,
        what: &str,
        run: impl Fn() -> Result<String, ToolError> + Send + Sync + 'static,
    ) {
        let mut u = self.undo.lock().unwrap();
        u.push(UndoStep {
            what: what.to_string(),
            run: Arc::new(run),
            turn: self.turn,
        });
        let extra = u.len().saturating_sub(UNDO_KEEP);
        u.drain(..extra);
    }

    /// Reverse the newest change.
    pub fn undo_last(&self) -> Result<String, ToolError> {
        let step = self
            .undo
            .lock()
            .unwrap()
            .pop()
            .ok_or("there's nothing to undo")?;
        (step.run)().map(|done| format!("Undid “{}”: {done}", step.what.trim_end_matches('.')))
    }

    /// Reverse every change of the last task that made any, newest first.
    pub fn undo_task(&self) -> Result<String, ToolError> {
        let steps: Vec<UndoStep> = {
            let mut u = self.undo.lock().unwrap();
            let turn = u.last().ok_or("there's nothing to undo")?.turn;
            let keep = u.iter().rposition(|s| s.turn != turn).map_or(0, |i| i + 1);
            u.drain(keep..).rev().collect()
        };
        let lines: Vec<String> = steps
            .iter()
            .map(|s| match (s.run)() {
                Ok(done) => format!("Undid “{}”: {done}", s.what.trim_end_matches('.')),
                Err(e) => format!("Couldn't undo “{}”: {}", s.what.trim_end_matches('.'), e.0),
            })
            .collect();
        Ok(lines.join("\n"))
    }
}

pub type RunFn = Arc<dyn Fn(&Context, &Args) -> ToolResult + Send + Sync>;
pub type TextFn = Arc<dyn Fn(&Args) -> String + Send + Sync>;

#[derive(Clone)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub risk: Risk,
    pub run: RunFn,
    pub summary: TextFn,
    /// Exactly what a confirmed action will do, shown on the Allow card.
    pub detail: Option<TextFn>,
    /// Runs long and reports progress through `Context::progress`.
    pub reports_progress: bool,
}

impl Tool {
    pub fn new(
        name: &str,
        description: &str,
        parameters: Value,
        risk: Risk,
        run: impl Fn(&Context, &Args) -> ToolResult + Send + Sync + 'static,
        summary: impl Fn(&Args) -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
            risk,
            run: Arc::new(run),
            summary: Arc::new(summary),
            detail: None,
            reports_progress: false,
        }
    }

    pub fn with_progress(mut self) -> Self {
        self.reports_progress = true;
        self
    }

    pub fn with_detail(mut self, detail: impl Fn(&Args) -> String + Send + Sync + 'static) -> Self {
        self.detail = Some(Arc::new(detail));
        self
    }

    pub fn schema(&self) -> Value {
        json!({"type": "function", "function": {
            "name": self.name, "description": self.description, "parameters": self.parameters}})
    }
}

/// A JSON-schema object with these properties.
pub fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

/// How many results the model asked for, under whatever name it used ("20 latest
/// emails" comes as count, limit, n…), even where the schema has no such argument.
pub fn arg_count(args: &Args, default: usize, max: usize) -> usize {
    ["count", "limit", "n", "max_results", "number", "num_results", "top"]
        .iter()
        .find_map(|k| match args.get(*k) {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
            _ => None,
        })
        .filter(|n| *n >= 1.0)
        .map_or(default, |n| (n as usize).min(max))
}

pub fn arg_str(args: &Args, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

pub fn arg_bool(args: &Args, key: &str) -> Result<bool, ToolError> {
    match args.get(key) {
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) => match s.to_lowercase().as_str() {
            "true" | "on" | "yes" => Ok(true),
            "false" | "off" | "no" => Ok(false),
            _ => Err(format!("'{key}' must be true or false").into()),
        },
        _ => Err(format!("'{key}' must be true or false").into()),
    }
}

pub fn arg_percent(args: &Args, key: &str, low: i64) -> Result<i64, ToolError> {
    let value = match args.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .ok_or_else(|| ToolError(format!("'{key}' must be a number from {low} to 100")))?
    .round() as i64;
    if !(low..=100).contains(&value) {
        return Err(format!("'{key}' must be from {low} to 100").into());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_helpers() {
        let args: Args =
            serde_json::from_value(json!({"on": "yes", "pct": "42.4", "big": 500, "n": 3}))
                .unwrap();
        assert!(arg_bool(&args, "on").unwrap());
        assert!(arg_bool(&args, "missing").is_err());
        assert_eq!(arg_percent(&args, "pct", 0).unwrap(), 42);
        assert_eq!(
            arg_percent(&args, "big", 0).unwrap_err().0,
            "'big' must be from 0 to 100"
        );
        assert_eq!(arg_str(&args, "n"), "3");
    }
}
