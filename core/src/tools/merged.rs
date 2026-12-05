//! Tools that each stand for several narrow ones, so the small model has fewer
//! to choose from (one schema for six switches). Each hands its call to the
//! narrow tool's code; `forward` maps calls to the old names onto these, since
//! models fine-tuned on them still call them.

use serde_json::{Value, json};

use super::{brains, connect, images, localsearch, settings};
use crate::tool::{Args, Context, ToolResult, arg_bool, arg_str};

fn with(pairs: Value) -> Args {
    pairs.as_object().cloned().unwrap_or_default()
}

/// The switches `switch` turns: (what, the narrow tool's code, its argument).
pub const SWITCHES: [&str; 6] = [
    "dark_mode",
    "do_not_disturb",
    "night_light",
    "wifi",
    "bluetooth",
    "mute",
];

pub fn switch(ctx: &Context, args: &Args) -> ToolResult {
    let what = arg_str(args, "what").trim().to_lowercase().replace([' ', '-'], "_");
    let on = arg_bool(args, "on")?;
    let enabled = with(json!({ "enabled": on }));
    match what.as_str() {
        "dark_mode" | "dark" | "dark_style" => settings::set_dark_mode(ctx, &enabled),
        "do_not_disturb" | "dnd" => settings::set_do_not_disturb(ctx, &enabled),
        "night_light" => settings::set_night_light(ctx, &enabled),
        "wifi" | "wi_fi" => settings::set_wifi(ctx, &enabled),
        "bluetooth" => settings::set_bluetooth(ctx, &enabled),
        "mute" | "muted" | "sound" => settings::set_mute(ctx, &with(json!({ "muted": on }))),
        _ => Err(format!("what must be one of {}", SWITCHES.join(", ")).into()),
    }
}

pub fn set_level(ctx: &Context, args: &Args) -> ToolResult {
    let mut rest = args.clone();
    rest.remove("what");
    match arg_str(args, "what").trim().to_lowercase().as_str() {
        "volume" | "sound" => settings::set_volume(ctx, &rest),
        "brightness" | "screen" => settings::set_brightness(ctx, &rest),
        _ => Err("what must be volume or brightness".into()),
    }
}

/// Bluetooth when the name is a paired device's, else a saved network.
fn is_bluetooth(args: &Args) -> bool {
    match arg_str(args, "kind").trim().to_lowercase().as_str() {
        "bluetooth" => true,
        "network" | "wifi" | "vpn" => false,
        _ => {
            let names = connect::bt_names();
            !names.is_empty() && super::pick(&arg_str(args, "name"), &names, "device").is_ok()
        }
    }
}

pub fn connect(ctx: &Context, args: &Args) -> ToolResult {
    let off = args.get("disconnect").is_some() && arg_bool(args, "disconnect")?;
    let name = arg_str(args, "name");
    if is_bluetooth(args) {
        let a = with(json!({ "device": name }));
        if off {
            connect::disconnect_bluetooth(ctx, &a)
        } else {
            connect::connect_bluetooth(ctx, &a)
        }
    } else {
        let a = with(json!({ "name": name }));
        if off {
            connect::disconnect_network(ctx, &a)
        } else {
            connect::connect_network(ctx, &a)
        }
    }
}

pub fn list_connections(ctx: &Context, args: &Args) -> ToolResult {
    let kind = arg_str(args, "kind").trim().to_lowercase();
    let mut parts = vec![];
    if kind != "bluetooth" {
        parts.push(connect::list_networks(ctx, args));
    }
    if !matches!(kind.as_str(), "network" | "wifi" | "vpn") {
        parts.push(connect::list_bluetooth(ctx, args));
    }
    let ok: Vec<String> = parts.iter().filter_map(|p| p.as_ref().ok().cloned()).collect();
    if ok.is_empty() {
        return parts.pop().unwrap_or_else(|| Err("nothing to list".into()));
    }
    Ok(ok.join("\n\n"))
}

pub fn reminders(ctx: &Context, args: &Args) -> ToolResult {
    let cancel = match args.get("cancel") {
        Some(Value::Bool(b)) => b.then(String::new),
        Some(Value::String(s)) if !s.trim().is_empty() && s != "false" => Some(s.clone()),
        _ => None,
    };
    match cancel {
        Some(which) => crate::reminders::cancel_reminder(ctx, &with(json!({ "which": which }))),
        None => crate::reminders::list_reminders(ctx, args),
    }
}

/// The index first; a plain-text search of a folder when one is named or the
/// index has nothing (code and notes outside the indexed folders).
pub fn search_file_contents(ctx: &Context, args: &Args) -> ToolResult {
    if arg_str(args, "folder").trim().is_empty() {
        let found = localsearch::search_file_contents(ctx, args)?;
        if !found.starts_with("No files mention") {
            return Ok(found);
        }
    }
    super::edit::search_text(ctx, args)
}

pub fn edit_image(ctx: &Context, args: &Args) -> ToolResult {
    if arg_str(args, "format").trim().eq_ignore_ascii_case("pdf") {
        images::images_to_pdf(ctx, args)
    } else {
        images::edit_image(ctx, args)
    }
}

pub fn open_file(ctx: &Context, args: &Args) -> ToolResult {
    if args.get("reveal").is_some() && arg_bool(args, "reveal")? {
        super::intents::show_in_files(ctx, args)
    } else {
        super::files::open_file(ctx, args)
    }
}

pub fn remember(ctx: &Context, args: &Args) -> ToolResult {
    if args.get("forget").is_some() && arg_bool(args, "forget")? {
        brains::forget(ctx, args)
    } else {
        brains::remember(ctx, args)
    }
}

/// The old names `forward` takes.
pub const OLD_NAMES: [&str; 25] = [
    "read_document",
    "get_battery",
    "get_datetime",
    "list_servers",
    "set_dark_mode",
    "set_do_not_disturb",
    "set_night_light",
    "set_wifi",
    "set_bluetooth",
    "set_mute",
    "set_volume",
    "set_brightness",
    "list_networks",
    "list_bluetooth",
    "connect_network",
    "disconnect_network",
    "connect_bluetooth",
    "disconnect_bluetooth",
    "list_reminders",
    "cancel_reminder",
    "search_text",
    "images_to_pdf",
    "show_in_files",
    "forget",
    "list_app_actions",
];

/// A call to a tool that was folded into another: the tool it goes to now and
/// the arguments rewritten for it. Old names keep working for models trained on them.
pub fn forward(name: &str, args: &Args) -> Option<(&'static str, Args)> {
    let mut a = args.clone();
    let mut set = |k: &str, v: Value| {
        a.insert(k.into(), v);
    };
    let take = |k: &str| args.get(k).cloned().unwrap_or(Value::Null);
    let to = match name {
        "read_document" => "read_file",
        "get_battery" | "get_datetime" => "get_status",
        "list_servers" => "get_system_info",
        "set_dark_mode" | "set_do_not_disturb" | "set_night_light" | "set_wifi"
        | "set_bluetooth" => {
            set("what", json!(name.trim_start_matches("set_")));
            set("on", take("enabled"));
            "switch"
        }
        "set_mute" => {
            set("what", json!("mute"));
            set("on", take("muted"));
            "switch"
        }
        "set_volume" | "set_brightness" => {
            set("what", json!(name.trim_start_matches("set_")));
            "set_level"
        }
        "list_networks" => {
            set("kind", json!("network"));
            "list_connections"
        }
        "list_bluetooth" => {
            set("kind", json!("bluetooth"));
            "list_connections"
        }
        "connect_network" | "disconnect_network" | "connect_bluetooth"
        | "disconnect_bluetooth" => {
            let bt = name.ends_with("bluetooth");
            set("kind", json!(if bt { "bluetooth" } else { "network" }));
            if bt {
                set("name", take("device"));
            }
            if name.starts_with("dis") {
                set("disconnect", json!(true));
            }
            "connect"
        }
        "list_reminders" => "reminders",
        "cancel_reminder" => {
            let which = arg_str(args, "which");
            set("cancel", if which.is_empty() { json!(true) } else { json!(which) });
            "reminders"
        }
        "search_text" => "search_file_contents",
        "images_to_pdf" => {
            set("format", json!("pdf"));
            "edit_image"
        }
        "show_in_files" => {
            set("reveal", json!(true));
            "open_file"
        }
        "forget" => {
            set("forget", json!(true));
            "remember"
        }
        "list_app_actions" => "run_app_action",
        _ => return None,
    };
    Some((to, a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_calls_forward_with_their_arguments() {
        let f = |n: &str, v: Value| forward(n, &with(v)).unwrap();
        let (to, a) = f("set_dark_mode", json!({"enabled": true}));
        assert_eq!((to, a["what"].clone(), a["on"].clone()), ("switch", json!("dark_mode"), json!(true)));
        let (to, a) = f("set_mute", json!({"muted": "true"}));
        assert_eq!((to, a["what"].clone(), a["on"].clone()), ("switch", json!("mute"), json!("true")));
        let (to, a) = f("set_volume", json!({"change": "up"}));
        assert_eq!((to, a["what"].clone(), a["change"].clone()), ("set_level", json!("volume"), json!("up")));
        let (to, a) = f("disconnect_bluetooth", json!({"device": "AirPods"}));
        assert_eq!(to, "connect");
        assert_eq!((a["name"].clone(), a["kind"].clone(), a["disconnect"].clone()), (json!("AirPods"), json!("bluetooth"), json!(true)));
        let (to, a) = f("cancel_reminder", json!({}));
        assert_eq!((to, a["cancel"].clone()), ("reminders", json!(true)));
        assert_eq!(f("images_to_pdf", json!({"files": "*.jpg"})).1["format"], json!("pdf"));
        assert_eq!(f("show_in_files", json!({"path": "x"})).1["reveal"], json!(true));
        assert!(forward("inflation", &Args::new()).is_none());
        for n in OLD_NAMES {
            assert!(forward(n, &Args::new()).is_some(), "{n}");
        }
    }
}
