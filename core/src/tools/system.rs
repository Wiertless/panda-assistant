//! Reading the computer's state: battery, system info, time.

use std::fs;
use std::path::PathBuf;

use gio::prelude::*;

use crate::context::{kernel, meminfo_kib, os_name};
use crate::tool::{Args, Context, ToolError, ToolResult};

pub fn battery_dir() -> Option<PathBuf> {
    batteries().into_iter().next()
}

fn batteries() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("BAT"))
        })
        .collect();
    out.sort();
    out
}

fn read(p: PathBuf) -> String {
    fs::read_to_string(p)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "?".into())
}

pub fn get_battery(_: &Context, _: &Args) -> ToolResult {
    let bats = batteries();
    if bats.is_empty() {
        return Ok("No battery found.".into());
    }
    Ok(bats
        .iter()
        .map(|b| {
            format!(
                "{}: {}% ({})",
                b.file_name().unwrap().to_string_lossy(),
                read(b.join("capacity")),
                read(b.join("status"))
            )
        })
        .collect::<Vec<_>>()
        .join("; "))
}

fn disk(path: &str) -> Option<String> {
    let info = gio::File::for_path(path)
        .query_filesystem_info(
            "filesystem::free,filesystem::size",
            None::<&gio::Cancellable>,
        )
        .ok()?;
    let gib = |k: &str| info.attribute_uint64(k) / (1 << 30);
    let (free, size) = (gib("filesystem::free"), gib("filesystem::size"));
    // An image-based system's / is a read-only overlay of size 0: nothing to tell.
    // The model read "163 GiB free of 474" as 474 free: spell out what's used.
    (size > 0).then(|| {
        format!(
            "{free} GiB free, {} GiB used ({}% full), {size} GiB in all",
            size - free.min(size),
            (size - free.min(size)) * 100 / size
        )
    })
}

pub fn get_system_info(_: &Context, _: &Args) -> ToolResult {
    let mut parts = vec![
        format!("os: {}", os_name()),
        format!("kernel: {}", kernel()),
    ];
    let host = glib::host_name();
    parts.push(format!("host: {host}"));
    if let Some(up) = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
    {
        let s = up as u64;
        let days = s / 86400;
        let hms = format!(
            "{}:{:02}:{:02}",
            (s % 86400) / 3600,
            (s % 3600) / 60,
            s % 60
        );
        parts.push(format!(
            "uptime: {}",
            if days > 0 {
                format!("{days} days, {hms}")
            } else {
                hms
            }
        ));
    }
    if let (Some(total), Some(avail)) = (meminfo_kib("MemTotal"), meminfo_kib("MemAvailable")) {
        parts.push(format!(
            "memory: {} MiB used of {} MiB",
            (total - avail) / 1024,
            total / 1024
        ));
    }
    let home = crate::paths::home();
    for (label, path) in [
        ("disk /", "/".to_string()),
        ("disk home", home.to_string_lossy().to_string()),
    ] {
        if let Some(d) = disk(&path) {
            parts.push(format!("{label}: {d}"));
        }
    }
    Ok(parts.join("; "))
}

pub fn get_datetime(_: &Context, _: &Args) -> ToolResult {
    glib::DateTime::now_local()
        .and_then(|d| d.format("%A %Y-%m-%d %H:%M %Z"))
        .map(|s| s.to_string())
        .map_err(|_| "couldn't read the clock".into())
}

/// Work out arithmetic exactly: the small model got "15% of 240" wrong in its head.
pub fn calculate(_: &Context, args: &Args) -> ToolResult {
    let expr = crate::tool::arg_str(args, "expression");
    let v = eval_expr(&expr)?;
    // 12 significant digits, without trailing zeros.
    let s = format!("{:.12}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    Ok(format!(
        "{} = {}",
        expr.trim(),
        if s == "-0" { "0" } else { s }
    ))
}

/// Reads numbers, the operators + - * / ^, brackets, and % after a number
/// (15% = 0.15); also "×", "÷" and a decimal comma.
pub fn eval_expr(text: &str) -> Result<f64, ToolError> {
    // Units and currencies stuck to numbers ("5070pln * 98 / 100", "12 zł", "€5") go;
    // words between two numbers ("15 procent z 240") stay an error, not 15240.
    let mut bare = String::new();
    let mut word = String::new();
    for c in text.chars().chain([' ']) {
        if c.is_alphabetic() || matches!(c, '$' | '€' | '£') {
            word.push(c);
            continue;
        }
        if !word.is_empty() {
            bare.push_str(if word == "x" { "x" } else { "§" });
            word.clear();
        }
        bare.push(c);
    }
    let squeezed: String = bare.chars().filter(|c| !c.is_whitespace()).collect();
    if regex::Regex::new(r"[\d.,]§+[\d.,]").unwrap().is_match(&squeezed) {
        return Err(format!(
            "can't read “{}”: write it with numbers and + - * / % only",
            text.trim()
        )
        .into());
    }
    let text = bare.replace('§', "");
    let t: Vec<char> = text
        .chars()
        .map(|c| match c {
            '×' | 'x' => '*',
            '÷' | ':' => '/',
            ',' => '.',
            c => c,
        })
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut p = Calc { t, i: 0 };
    let v = p.sum()?;
    if p.i < p.t.len() {
        return Err(format!(
            "can't read “{}” at “{}”",
            text.trim(),
            p.t[p.i..].iter().collect::<String>()
        )
        .into());
    }
    if !v.is_finite() {
        return Err("the result isn't a number (division by zero?)".into());
    }
    Ok(v)
}

struct Calc {
    t: Vec<char>,
    i: usize,
}

impl Calc {
    fn peek(&self) -> Option<char> {
        self.t.get(self.i).copied()
    }
    fn sum(&mut self) -> Result<f64, ToolError> {
        let mut v = self.product()?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.i += 1;
            let r = self.product()?;
            v = if op == '+' { v + r } else { v - r };
        }
        Ok(v)
    }
    fn product(&mut self) -> Result<f64, ToolError> {
        let mut v = self.power()?;
        while let Some(op @ ('*' | '/')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            v = if op == '*' { v * r } else { v / r };
        }
        Ok(v)
    }
    fn power(&mut self) -> Result<f64, ToolError> {
        let base = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            return Ok(base.powf(self.power()?)); // right to left: 2^3^2 = 2^9
        }
        Ok(base)
    }
    fn unary(&mut self) -> Result<f64, ToolError> {
        match self.peek() {
            Some('-') => {
                self.i += 1;
                Ok(-self.unary()?)
            }
            Some('+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }
    fn atom(&mut self) -> Result<f64, ToolError> {
        let mut v = if self.peek() == Some('(') {
            self.i += 1;
            let v = self.sum()?;
            if self.peek() != Some(')') {
                return Err("a bracket isn't closed".into());
            }
            self.i += 1;
            v
        } else {
            let start = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                self.i += 1;
            }
            let s: String = self.t[start..self.i].iter().collect();
            s.parse::<f64>().map_err(|_| {
                ToolError::from(format!(
                    "expected a number at “{}”",
                    self.t[start..].iter().collect::<String>()
                ))
            })?
        };
        if self.peek() == Some('%') {
            self.i += 1;
            v /= 100.0;
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculate_is_exact() {
        let v = |e: &str| eval_expr(e).unwrap();
        assert_eq!(v("15% * 240"), 36.0);
        assert_eq!(v("2 + 3 * 4"), 14.0);
        assert_eq!(v("(2 + 3) * 4"), 20.0);
        assert_eq!(v("2^3^2"), 512.0);
        assert_eq!(v("1,5 × 4"), 6.0);
        assert_eq!(v("10 ÷ 4"), 2.5);
        assert!(eval_expr("1/0").is_err());
        assert!(eval_expr("2 +").is_err());
        assert!(eval_expr("(1 + 2").is_err());
        assert!(eval_expr("rm -rf").is_err());
        assert_eq!(v("5070pln * 98 / 100"), 4968.6);
        assert_eq!(v("12 zł + €3"), 15.0);
        assert_eq!(v("2 x 3"), 6.0);
        assert!(eval_expr("15 procent z 240").is_err(), "not 15240");
        let a: Args =
            serde_json::from_value(serde_json::json!({"expression": "0.1 + 0.2"})).unwrap();
        assert_eq!(
            calculate(&Context::default(), &a).unwrap(),
            "0.1 + 0.2 = 0.3"
        );
    }
}
