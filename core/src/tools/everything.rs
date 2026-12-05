//! One search across the user's things: file names, what's inside files, contacts,
//! calendar and mail, at once (each is its own tool too). For questions where the
//! model can't tell where the answer lives ("when's my flight?").

use super::{files, localsearch, mail, personal};
use crate::tool::{Args, Context, ToolError, ToolResult, arg_str};

type Search = fn(&Context, &Args) -> ToolResult;

const SECTION_CHARS: usize = 1500;

pub fn search_everything(ctx: &Context, args: &Args) -> ToolResult {
    let q = arg_str(args, "query").trim().to_string();
    if q.is_empty() {
        return Err("say what to look for".into());
    }
    if let Some(found) = everywhere(ctx, &q) {
        return Ok(found);
    }
    // Every word must match, so "make you mine by charli xcx" finds nothing while the
    // file is "1-06 Make you mine.m4a": try again with the part before "by".
    let shorter = [" by ", " od ", " - ", " – ", " from ", " z "]
        .iter()
        .find_map(|sep| q.to_lowercase().find(sep).map(|i| q[..i].trim().to_string()))
        .filter(|s| !s.is_empty());
    if let Some(found) = shorter.as_deref().and_then(|s| everywhere(ctx, s)) {
        return Ok(found);
    }
    Err(ToolError::cannot(format!(
        "nothing about “{q}” in your calendar, mail, files or contacts"
    )))
}

fn everywhere(ctx: &Context, q: &str) -> Option<String> {
    let q = q.to_string();
    let arg = |k: &str| -> Args {
        [(k.to_string(), serde_json::Value::String(q.clone()))]
            .into_iter()
            .collect()
    };
    let searches: [(&str, Search, Args); 5] = [
        ("Calendar", personal::find_events, arg("query")),
        ("Mail", search_mail, arg("query")),
        ("Files named like it", files::find_files, arg("name")),
        (
            "Inside files",
            localsearch::search_file_contents,
            arg("query"),
        ),
        ("Contacts", personal::find_contact, arg("name")),
    ];
    let found: Vec<String> = std::thread::scope(|s| {
        let jobs: Vec<_> = searches
            .iter()
            .map(|(label, run, a)| (label, s.spawn(move || run(ctx, a))))
            .collect();
        jobs.into_iter()
            .filter_map(|(label, j)| match j.join() {
                Ok(Ok(r)) if !r.starts_with("No ") => {
                    let mut cut: String = r.chars().take(SECTION_CHARS).collect();
                    // At a line end, so no id in brackets is cut in half.
                    if cut.len() < r.len()
                        && let Some(i) = cut.rfind('\n')
                    {
                        cut.truncate(i);
                        cut.push_str("\n…");
                    }
                    Some(format!("## {label}\n{cut}"))
                }
                _ => None,
            })
            .collect()
    });
    (!found.is_empty()).then(|| found.join("\n\n"))
}

/// The newest five, without touching search_mail's "next page" memory.
fn search_mail(_: &Context, args: &Args) -> ToolResult {
    mail::search(arg_str(args, "query").trim(), 0, 5)
}
