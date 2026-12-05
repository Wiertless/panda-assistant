//! Mail from the accounts in GNOME Online Accounts, read over IMAP, so it works
//! whatever mail app the user has (Convey, Thunderbird, Evolution, Geary, webmail).
//! Read-only: mailboxes are opened with EXAMINE and bodies fetched with PEEK, so
//! nothing is marked as read. Credentials come from GOA and stay in this process.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use base64::Engine;
use regex::Regex;

use crate::tool::{Args, Context, ToolError, ToolResult, arg_count, arg_str};

const GOA: &str = "org.gnome.OnlineAccounts";
/// Messages per page of search results.
const PER_PAGE: usize = 10;
const SNIPPET: usize = 300;

struct Account {
    path: String,
    email: String,
    host: String,
    user: String,
    tls: bool,
    oauth: bool,
}

/// A dictionary's value by its string key (a{sv} values come out of their variant box).
fn lookup(dict: &glib::Variant, key: &str) -> Option<glib::Variant> {
    (0..dict.n_children())
        .map(|i| dict.child_value(i))
        .find(|e| e.child_value(0).str() == Some(key))
        .map(|e| {
            let v = e.child_value(1);
            if v.type_().is_variant() {
                v.as_variant().unwrap_or(v)
            } else {
                v
            }
        })
}

fn accounts() -> Result<Vec<Account>, ToolError> {
    let none = || ToolError::cannot("no mail accounts: add one in Settings → Online Accounts");
    let all = super::run::dbus_call(
        false,
        GOA,
        "/org/gnome/OnlineAccounts",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        None,
        None,
        5000,
    )
    .map_err(|_| none())?;
    let objects = all.child_value(0);
    let mut out = vec![];
    for i in 0..objects.n_children() {
        let entry = objects.child_value(i);
        let path = entry.child_value(0).str().unwrap_or_default().to_string();
        let ifaces = entry.child_value(1);
        let Some(mail) = lookup(&ifaces, "org.gnome.OnlineAccounts.Mail") else {
            continue;
        };
        let s = |k: &str| {
            lookup(&mail, k)
                .and_then(|v| v.get::<String>())
                .unwrap_or_default()
        };
        let b = |k: &str| {
            lookup(&mail, k)
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
        };
        let disabled = lookup(&ifaces, "org.gnome.OnlineAccounts.Account")
            .and_then(|a| lookup(&a, "MailDisabled"))
            .and_then(|v| v.get::<bool>())
            .unwrap_or(false);
        if disabled || s("ImapHost").is_empty() {
            continue;
        }
        out.push(Account {
            oauth: lookup(&ifaces, "org.gnome.OnlineAccounts.OAuth2Based").is_some(),
            path,
            email: s("EmailAddress"),
            host: s("ImapHost"),
            user: s("ImapUserName"),
            tls: b("ImapUseSsl"),
        });
    }
    if out.is_empty() {
        return Err(none());
    }
    Ok(out)
}

fn secret(a: &Account) -> Result<String, ToolError> {
    let (iface, method, args) = if a.oauth {
        (
            "org.gnome.OnlineAccounts.OAuth2Based",
            "GetAccessToken",
            None,
        )
    } else {
        (
            "org.gnome.OnlineAccounts.PasswordBased",
            "GetPassword",
            Some(glib::Variant::from(("imap-password",))),
        )
    };
    let r = super::run::dbus_call(
        false,
        GOA,
        &a.path,
        iface,
        method,
        args.as_ref(),
        None,
        20000,
    )
    .map_err(|e| {
        ToolError(format!(
            "{}: couldn't get its sign-in from Online Accounts ({e})",
            a.email
        ))
    })?;
    Ok(r.child_value(0).get::<String>().unwrap_or_default())
}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

struct Imap {
    r: BufReader<Box<dyn Stream>>,
    tag: u32,
}

/// One response line, and the literal ({n} bytes) that came with it, if any.
type Item = (String, Vec<u8>);

impl Imap {
    fn connect(a: &Account) -> Result<Self, ToolError> {
        let err = |e: &dyn std::fmt::Display| ToolError(format!("{}: {e}", a.host));
        let port = if a.tls { 993 } else { 143 };
        let addr = (a.host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| err(&e))?
            .next()
            .ok_or_else(|| err(&"no address"))?;
        let tcp =
            TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| err(&e))?;
        tcp.set_read_timeout(Some(Duration::from_secs(30))).ok();
        if !a.tls {
            // shortcut: plain IMAP (STARTTLS) isn't spoken, only 993 with TLS; add STARTTLS if an account needs it.
            return Err(ToolError::cannot(format!(
                "{}: only IMAP over TLS (port 993) is supported",
                a.email
            )));
        }
        use rustls_platform_verifier::ConfigVerifierExt;
        let config = rustls::ClientConfig::with_platform_verifier().map_err(|e| err(&e))?;
        let name = rustls::pki_types::ServerName::try_from(a.host.clone()).map_err(|e| err(&e))?;
        let conn = rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| err(&e))?;
        let stream: Box<dyn Stream> = Box::new(rustls::StreamOwned::new(conn, tcp));
        let mut imap = Imap {
            r: BufReader::new(stream),
            tag: 0,
        };
        imap.line().map_err(|e| err(&e))?; // greeting
        Ok(imap)
    }

    fn line(&mut self) -> std::io::Result<String> {
        let mut l = String::new();
        if self.r.read_line(&mut l)? == 0 {
            return Err(std::io::Error::other("the server closed the connection"));
        }
        Ok(l)
    }

    /// Send a command; the untagged responses until its tagged OK.
    fn cmd(&mut self, c: &str) -> Result<Vec<Item>, ToolError> {
        static LITERAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{(\d+)\}\r?\n$").unwrap());
        self.tag += 1;
        let tag = format!("A{}", self.tag);
        let io = |e: std::io::Error| ToolError(e.to_string());
        self.r
            .get_mut()
            .write_all(format!("{tag} {c}\r\n").as_bytes())
            .map_err(io)?;
        self.r.get_mut().flush().map_err(io)?;
        let mut out = vec![];
        loop {
            let l = self.line().map_err(io)?;
            if let Some(rest) = l.strip_prefix(&format!("{tag} ")) {
                return if rest.starts_with("OK") {
                    Ok(out)
                } else {
                    Err(ToolError(rest.trim().to_string()))
                };
            }
            let mut lit = vec![];
            if let Some(n) = LITERAL
                .captures(&l)
                .and_then(|m| m[1].parse::<usize>().ok())
            {
                lit = vec![0; n.min(10_000_000)];
                self.r.read_exact(&mut lit).map_err(io)?;
            }
            out.push((l, lit));
        }
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn login(a: &Account) -> Result<Imap, ToolError> {
    let mut imap = Imap::connect(a)?;
    let secret = secret(a)?;
    let auth = if a.oauth {
        let sasl = format!("user={}\x01auth=Bearer {secret}\x01\x01", a.user);
        imap.cmd(&format!(
            "AUTHENTICATE XOAUTH2 {}",
            base64::engine::general_purpose::STANDARD.encode(sasl)
        ))
    } else {
        imap.cmd(&format!("LOGIN {} {}", quote(&a.user), quote(&secret)))
    };
    auth.map_err(|e| ToolError(format!("{}: sign-in refused ({})", a.email, e.0)))?;
    Ok(imap)
}

/// A message: its headers' From, Subject and Date, and the text of its body.
#[derive(Debug, Default, PartialEq)]
pub struct Mail {
    pub uid: u32,
    pub from: String,
    pub subject: String,
    pub date: String,
    /// Unix seconds from the Date header (0 if it didn't parse), to sort accounts together.
    pub time: i64,
    pub text: String,
}

/// Messages out of a UID FETCH of header fields and the start of the body.
fn parse_fetch(items: &[Item]) -> Vec<Mail> {
    static UID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"UID (\d+)").unwrap());
    let mut out: Vec<Mail> = vec![];
    // Each message's headers and raw body, decoded once the whole response is in:
    // a server may send the body before the headers it needs (Gmail did, which left
    // base64 undecoded).
    let mut raw: Vec<(String, Vec<u8>)> = vec![];
    for (line, lit) in items {
        if line.contains(" FETCH (") {
            raw.push(Default::default());
            out.push(Mail {
                uid: UID
                    .captures(line)
                    .and_then(|c| c[1].parse().ok())
                    .unwrap_or(0),
                ..Mail::default()
            });
        }
        let Some(m) = out.last_mut() else { continue };
        if m.uid == 0
            && let Some(c) = UID.captures(line)
        {
            m.uid = c[1].parse().unwrap_or(0);
        }
        let Some(r) = raw.last_mut() else { continue };
        if line.contains("HEADER.FIELDS") {
            let head = String::from_utf8_lossy(lit).into_owned();
            m.from = decode_words(&header(&head, "from"));
            m.subject = decode_words(&header(&head, "subject"));
            let date = header(&head, "date");
            m.date = mail_date(&date, &glib::TimeZone::local());
            m.time = mail_time(&date).map_or(0, |t| t.to_unix());
            r.0 = head;
        } else if line.contains("BODY[TEXT]") {
            r.1 = lit.clone();
        }
    }
    for (m, (head, body)) in out.iter_mut().zip(&raw) {
        m.text = body_text(head, body);
    }
    out
}

/// One header's value, with folded lines joined.
fn header(head: &str, name: &str) -> String {
    let mut value = String::new();
    let mut on = false;
    for l in head.lines() {
        if l.starts_with([' ', '\t']) {
            if on {
                value.push(' ');
                value.push_str(l.trim());
            }
            continue;
        }
        on = l
            .split_once(':')
            .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(name));
        if on {
            value = l
                .split_once(':')
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_default();
        }
    }
    value
}

/// RFC 2047 words: =?utf-8?B?…?= and =?iso-8859-2?Q?…?=.
fn decode_words(s: &str) -> String {
    static WORD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"=\?([^?]+)\?([bBqQ])\?([^?]*)\?=").unwrap());
    let joined = Regex::new(r"\?=\s+=\?").unwrap().replace_all(s, "?==?");
    WORD.replace_all(&joined, |c: &regex::Captures| {
        let bytes = if c[2].eq_ignore_ascii_case("b") {
            base64::engine::general_purpose::STANDARD
                .decode(c[3].trim())
                .unwrap_or_default()
        } else {
            quoted_printable(&c[3].replace('_', " "))
        };
        charset(&c[1], &bytes)
    })
    .into_owned()
}

fn charset(name: &str, bytes: &[u8]) -> String {
    let n = name.to_lowercase();
    if n.contains("8859-2") || n.contains("1250") {
        // The Polish letters; the rest is ASCII.
        const PL: [(u8, char); 18] = [
            (0xA1, 'Ą'),
            (0xB1, 'ą'),
            (0xC6, 'Ć'),
            (0xE6, 'ć'),
            (0xCA, 'Ę'),
            (0xEA, 'ę'),
            (0xA3, 'Ł'),
            (0xB3, 'ł'),
            (0xD1, 'Ń'),
            (0xF1, 'ń'),
            (0xD3, 'Ó'),
            (0xF3, 'ó'),
            (0xA6, 'Ś'),
            (0xB6, 'ś'),
            (0xAC, 'Ź'),
            (0xBC, 'ź'),
            (0xAF, 'Ż'),
            (0xBF, 'ż'),
        ];
        return bytes
            .iter()
            .map(|b| {
                PL.iter()
                    .find(|(k, _)| k == b)
                    .map(|(_, c)| *c)
                    .unwrap_or(*b as char)
            })
            .collect();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn quoted_printable(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if b.get(i + 1) == Some(&b'\r') || b.get(i + 1) == Some(&b'\n') {
                i += if b.get(i + 1) == Some(&b'\r') { 3 } else { 2 };
                continue;
            }
            if let Some(h) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(h);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// The readable text of a message body: the first text/plain part, else HTML as
/// text, decoded from base64 or quoted-printable.
fn body_text(head: &str, body: &[u8]) -> String {
    static BOUNDARY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)boundary="?([^";\s]+)"?"#).unwrap());
    let ctype = header(head, "content-type").to_lowercase();
    let raw = String::from_utf8_lossy(body);
    // Without a Content-Type header a body that opens with "--boundary" is still multipart.
    let bare = raw
        .trim_start()
        .strip_prefix("--")
        .and_then(|r| r.lines().next())
        .map(|b| b.trim().to_string())
        .filter(|b| !ctype.starts_with("multipart/") && !b.is_empty() && !b.contains(' '));
    if ctype.starts_with("multipart/") || bare.is_some() {
        let Some(b) = BOUNDARY
            .captures(&header(head, "content-type"))
            .map(|c| c[1].to_string())
            .or(bare)
        else {
            return raw.into_owned();
        };
        let parts: Vec<(String, String)> = raw
            .split(&format!("--{b}"))
            .skip(1)
            .filter_map(|p| {
                let p = p.trim_start_matches(['\r', '\n']);
                let (h, rest) = p.split_once("\r\n\r\n").or_else(|| p.split_once("\n\n"))?;
                Some((h.to_string(), rest.to_string()))
            })
            .collect();
        let pick = |want: &str| {
            parts.iter().find(|(h, _)| {
                let t = header(h, "content-type").to_lowercase();
                t.starts_with(want) || (want == "multipart/" && t.starts_with("multipart/"))
            })
        };
        if let Some((h, b)) = pick("text/plain")
            .or_else(|| pick("multipart/"))
            .or_else(|| pick("text/html"))
        {
            return body_text(h, b.as_bytes());
        }
        return String::new();
    }
    let enc = header(head, "content-transfer-encoding").to_lowercase();
    let bytes = if enc.contains("base64") {
        let clean: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let usable = clean.len() / 4 * 4; // the fetch may cut it short
        base64::engine::general_purpose::STANDARD
            .decode(&clean[..usable])
            .unwrap_or_default()
    } else if enc.contains("quoted-printable") {
        quoted_printable(&raw)
    } else {
        body.to_vec()
    };
    let cs = BOUNDARY_CHARSET
        .captures(&ctype)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let text = charset(&cs, &bytes);
    if ctype.starts_with("text/html") {
        super::web::page_text(&text).1
    } else {
        super::web::unescape(&text)
    }
}

static BOUNDARY_CHARSET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"charset="?([^";\s]+)"?"#).unwrap());

const FIELDS: &str =
    "BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE CONTENT-TYPE CONTENT-TRANSFER-ENCODING)]";

fn fetch(imap: &mut Imap, uids: &[u32], bytes: usize) -> Result<Vec<Mail>, ToolError> {
    let set: Vec<String> = uids.iter().map(u32::to_string).collect();
    let items = imap.cmd(&format!(
        "UID FETCH {} (UID {FIELDS} BODY.PEEK[TEXT]<0.{bytes}>)",
        set.join(",")
    ))?;
    Ok(parse_fetch(&items))
}

/// "Tue, 17 Nov 2026 07:48:16 -0000" as "Tuesday 2026-11-17 08:48" in `tz`, the
/// same shape as the prompt's date line: small models misread raw RFC 2822 dates.
fn mail_date(raw: &str, tz: &glib::TimeZone) -> String {
    let now = glib::DateTime::now(tz).ok();
    mail_time(raw)
        .and_then(|t| {
            let t = t.to_timezone(tz).ok()?;
            let full = t.format("%A %Y-%m-%d %H:%M").ok()?.to_string();
            // The model counted Friday's mail as "today" on a Saturday: say it.
            let days = now.as_ref().map(|n| {
                (n.ymd().0, n.day_of_year()) == (t.ymd().0, t.day_of_year())
            });
            let yesterday = now.as_ref().and_then(|n| n.add_days(-1).ok()).map(|y| {
                (y.ymd().0, y.day_of_year()) == (t.ymd().0, t.day_of_year())
            });
            Some(match (days, yesterday) {
                (Some(true), _) => format!("today, {full}"),
                (_, Some(true)) => format!("yesterday, {full}"),
                _ => full,
            })
        })
        .unwrap_or_else(|| raw.to_string())
}

/// A Date header's moment.
fn mail_time(raw: &str) -> Option<glib::DateTime> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(\d{1,2}) ([A-Za-z]{3}) (\d{4}) (\d{1,2}):(\d{2})(?::(\d{2}))? ?([+-]\d{4}|UT|UTC|GMT)?").unwrap()
    });
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let c = DATE.captures(raw)?;
    let n = |i: usize| {
        c.get(i)
            .and_then(|m| m.as_str().parse::<i32>().ok())
            .unwrap_or(0)
    };
    let month = MONTHS.iter().position(|m| c[2].eq_ignore_ascii_case(m))? as i32 + 1;
    let zone = match c.get(7).map(|m| m.as_str()) {
        Some(z) if z.starts_with(['+', '-']) => {
            glib::TimeZone::new(Some(&format!("{}:{}", &z[..3], &z[3..])))
        }
        _ => glib::TimeZone::utc(),
    };
    glib::DateTime::new(&zone, n(3), month, n(1), n(4), n(5), n(6) as f64).ok()
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max).collect::<String>())
    } else {
        flat
    }
}

/// IMAP TEXT terms, one per word, all required, cut to a stem so Polish endings
/// match ("algebra" finds "algebry"): TEXT matches substrings.
fn text_search(query: &str) -> String {
    query
        .split_whitespace()
        .map(|w| {
            let n = w.chars().count();
            let keep = if n > 6 {
                n - 2
            } else if n > 4 {
                n - 1
            } else {
                n
            };
            format!("TEXT {}", quote(&w.chars().take(keep).collect::<String>()))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn search_mail(ctx: &Context, args: &Args) -> ToolResult {
    // Only words go into the IMAP command: no quotes, backslashes or line breaks.
    let query: String = arg_str(args, "query")
        .chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n'))
        .collect();
    let query = query.trim();
    let request = ctx.request.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // "20 latest emails": the model often leaves the number out.
    let count = arg_count(args, asked_count(&request).unwrap_or(PER_PAGE), 30);
    // The same search again soon after, when the user asks for more ("and the rest?"),
    // gets the next, older page: the small model repeats the call rather than reading
    // further in its result. Other repeats ("which need a reply?") start over.
    let skip = {
        let mut last = LAST_SEARCH.lock().unwrap_or_else(|e| e.into_inner());
        let skip = match &*last {
            Some((q, shown, at))
                if q == query
                    && at.elapsed() < Duration::from_secs(600)
                    && asks_for_more(&request) =>
            {
                *shown
            }
            _ => 0,
        };
        *last = Some((query.to_string(), skip + count, std::time::Instant::now()));
        skip
    };
    search(query, skip, count)
}

/// A number of messages in the user's words ("20 latest emails", "ostatnie 5 maili").
fn asked_count(request: &str) -> Option<usize> {
    static N: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{1,2})\b").unwrap());
    let n: usize = N.captures(request)?[1].parse().ok()?;
    (1..=30).contains(&n).then_some(n)
}

/// The user wants what wasn't listed yet.
fn asks_for_more(request: &str) -> bool {
    static MORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(more|rest|others?|next|older|else|remaining|reszt\w*|więcej|wiecej|pozostał\w*|inne|innych|starsz\w*|dalej|kolejn\w*|następn\w*)\b").unwrap()
    });
    MORE.is_match(request)
}

/// Page `skip`.. of the mail matching `query` (all of it when empty), newest first.
pub fn search(query: &str, skip: usize, count: usize) -> ToolResult {
    // Only words go into the IMAP command: no quotes, backslashes or line breaks.
    let query: String = query
        .chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n'))
        .collect();
    let query = query.trim();
    let want = skip + count;
    let bytes = if count > PER_PAGE { 1500 } else { 3000 };
    let mut found = vec![];
    let mut total = 0;
    let mut errors = vec![];
    for a in accounts()? {
        let once = || -> Result<(usize, Vec<Mail>), ToolError> {
            let mut imap = login(&a)?;
            imap.cmd("EXAMINE INBOX")?;
            let search = if query.is_empty() {
                "UID SEARCH ALL".to_string()
            } else if a.host.ends_with("gmail.com") {
                format!("UID SEARCH X-GM-RAW {}", quote(query))
            } else {
                format!("UID SEARCH {}", text_search(query))
            };
            let uids: Vec<u32> = imap
                .cmd(&search)?
                .iter()
                .filter_map(|(l, _)| l.strip_prefix("* SEARCH"))
                .flat_map(|l| {
                    l.split_whitespace()
                        .filter_map(|n| n.parse().ok())
                        .collect::<Vec<u32>>()
                })
                .collect();
            // Higher UIDs arrived later; each account's newest `want` can hold the page.
            let newest: Vec<u32> = uids.iter().rev().take(want).copied().collect();
            if newest.is_empty() {
                return Ok((0, vec![]));
            }
            let mails = fetch(&mut imap, &newest, bytes)?;
            let _ = imap.cmd("LOGOUT");
            Ok((uids.len(), mails))
        };
        // Gmail now and then times out signing in (os error 11): one more try.
        let got = once().or_else(|_| once());
        match got {
            Ok((n, m)) => {
                total += n;
                found.extend(m.into_iter().map(|m| (a.email.clone(), m)));
            }
            Err(e) => errors.push(e.0),
        }
    }
    let tail = if errors.is_empty() {
        String::new()
    } else {
        format!(" ({})", errors.join("; "))
    };
    if found.is_empty() {
        return Ok(format!("No mail matches “{query}”{tail}."));
    }
    found.sort_by_key(|(_, m)| std::cmp::Reverse((m.time, m.uid)));
    let page: Vec<_> = found.into_iter().skip(skip).take(count).collect();
    {
        let mut listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
        if skip == 0 {
            listed.clear();
        }
        listed.extend(
            page.iter()
                .enumerate()
                .map(|(i, (a, m))| (skip + i + 1, a.clone(), m.uid)),
        );
    }
    if page.is_empty() {
        *LAST_SEARCH.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return Ok(format!(
            "All {total} messages matching “{query}” were already listed above{tail}."
        ));
    }
    // The model once called an older mail "the newest" from this list: say which it is.
    // A long list goes without the start of each text: listing 20 with them, the
    // model lost its place and repeated one subject a dozen times.
    let short = count > PER_PAGE;
    let lines: Vec<String> = page
        .iter()
        .enumerate()
        .map(|(i, (acct, m))| {
            format!(
                "{}. [{acct}:{}] {} — {} ({}{}){}",
                skip + i + 1,
                m.uid,
                m.from,
                m.subject,
                m.date,
                if skip + i == 0 { ", the newest" } else { "" },
                if short {
                    String::new()
                } else {
                    format!("\n  {}", one_line(&m.text, SNIPPET))
                }
            )
        })
        .collect();
    let range = format!("{}–{} of {total}", skip + 1, skip + page.len());
    let older = if skip > 0 { ", older than the ones listed before" } else { "" };
    // "What mail did I get today?" was answered with yesterday's: count today's.
    let today = page.iter().filter(|(_, m)| m.date.starts_with("today")).count();
    let older = if skip == 0 && query.is_empty() {
        format!("{older}; {today} of them arrived today")
    } else {
        older.to_string()
    };
    Ok(format!(
        "Mail matching “{query}”, newest first ({range}{older}){tail}:\n{}\nread_mail with an id in brackets (or its number here) reads the whole message. When the user asks for more, the same search_mail lists the next, older ones.",
        lines.join("\n")
    ))
}

/// What the last searches listed: (number shown, account, uid), so read_mail can take "1".
static LISTED: std::sync::Mutex<Vec<(usize, String, u32)>> = std::sync::Mutex::new(vec![]);

/// read_mail's id: "[acct:uid]", or a number from the last list (its position, or a
/// uid), or anything else meaning the newest listed. The note says which was taken.
fn resolve_id(id: &str) -> Result<(String, u32, &'static str), ToolError> {
    let id = id.trim().trim_matches(['[', ']']).trim();
    if let Some((a, u)) = id.rsplit_once(':')
        && let Ok(u) = u.trim().parse::<u32>()
    {
        return Ok((a.trim().to_string(), u, ""));
    }
    let listed = LISTED.lock().unwrap_or_else(|e| e.into_inner());
    let n = id.trim_start_matches('#').parse::<usize>().ok();
    let hit = n
        .and_then(|n| listed.iter().find(|(pos, _, _)| *pos == n))
        .or_else(|| n.and_then(|n| listed.iter().find(|(_, _, uid)| *uid as usize == n)));
    if let Some((_, a, u)) = hit {
        return Ok((a.clone(), *u, ""));
    }
    match listed.iter().min_by_key(|(pos, _, _)| *pos) {
        Some((_, a, u)) if n.is_none() => Ok((a.clone(), *u, "(No id given: this is the newest message listed.)\n")),
        _ => Err("give the id search_mail showed, like [name@example.com:1234]".into()),
    }
}

/// The last search (query, how many it has listed, when), for "the rest".
static LAST_SEARCH: std::sync::Mutex<Option<(String, usize, std::time::Instant)>> =
    std::sync::Mutex::new(None);

pub fn read_mail(_: &Context, args: &Args) -> ToolResult {
    let (acct, uid, note) = resolve_id(&arg_str(args, "id"))?;
    let a = accounts()?
        .into_iter()
        .find(|a| a.email.eq_ignore_ascii_case(&acct))
        .ok_or_else(|| ToolError(format!("no mail account {acct}")))?;
    let mut imap = login(&a)?;
    imap.cmd("EXAMINE INBOX")?;
    let m = fetch(&mut imap, &[uid], 60_000)?
        .pop()
        .ok_or_else(|| ToolError::cannot("that message isn't in the inbox any more"))?;
    let _ = imap.cmd("LOGOUT");
    let text: String = m.text.trim().chars().take(12_000).collect();
    Ok(format!(
        "{note}From: {}\nSubject: {}\nDate: {}\n\n{text}",
        m.from, m.subject, m.date
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_responses_and_mime() {
        let head = "From: =?UTF-8?B?T2xhIEtvd2Fsc2th?= <ola@x.pl>\r\nSubject: =?iso-8859-2?Q?Umowa_najmu_=B3=F3d=BC?=\r\nDate: Mon, 16 Nov 2026 10:00:00 +0100\r\nContent-Type: multipart/alternative; boundary=\"b1\"\r\n\r\n";
        let body = "--b1\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nCzynsz 3 200 z=C5=82,\r\n do pi=C4=85tku.=\r\n\r\n--b1\r\nContent-Type: text/html\r\n\r\n<p>x</p>\r\n--b1--";
        let items: Vec<Item> = vec![
            (
                format!(
                    "* 3 FETCH (UID 812 BODY[HEADER.FIELDS (FROM SUBJECT DATE CONTENT-TYPE)] {{{}}}\r\n",
                    head.len()
                ),
                head.as_bytes().to_vec(),
            ),
            (
                format!(" BODY[TEXT]<0> {{{}}}\r\n", body.len()),
                body.as_bytes().to_vec(),
            ),
            (")\r\n".into(), vec![]),
        ];
        let m = &parse_fetch(&items)[0];
        assert_eq!(m.uid, 812);
        assert_eq!(m.from, "Ola Kowalska <ola@x.pl>");
        assert_eq!(m.subject, "Umowa najmu łódź");
        assert_eq!(m.text.trim(), "Czynsz 3 200 zł,\r\n do piątku.");
    }

    #[test]
    fn dates_read_like_the_prompt() {
        let warsaw = glib::TimeZone::new(Some("+01:00"));
        assert_eq!(
            mail_date("Tue, 17 Nov 2026 07:48:16 -0000", &warsaw),
            "Tuesday 2026-11-17 08:48"
        );
        assert_eq!(
            mail_date("Mon, 16 Nov 2026 23:30:00 +0000", &warsaw),
            "Tuesday 2026-11-17 00:30"
        );
        assert_eq!(
            mail_date("16 Nov 2026 10:00 +0100", &warsaw),
            "Monday 2026-11-16 10:00"
        );
        assert_eq!(mail_date("not a date", &warsaw), "not a date");
    }

    #[test]
    fn search_terms_are_stems() {
        assert_eq!(
            text_search("algebra Pogorzały"),
            r#"TEXT "algeb" TEXT "Pogorza""#
        );
        assert_eq!(text_search("umowa"), r#"TEXT "umow""#);
    }

    #[test]
    fn multipart_without_content_type() {
        let body = "--XYZ\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\nHej, za\u{142}\u{105}cznik w &oacute;sme.\r\n--XYZ--";
        assert_eq!(
            body_text("", body.as_bytes()).trim(),
            "Hej, załącznik w ósme."
        );
    }

    #[test]
    fn base64_body_cut_short_still_reads() {
        let head =
            "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n";
        let b64 = base64::engine::general_purpose::STANDARD.encode("Spotkanie w piątek o 13.");
        assert!(
            body_text(head, &b64.as_bytes()[..b64.len() - 2]).starts_with("Spotkanie w piątek")
        );
    }

    #[test]
    fn body_before_headers_still_decodes() {
        let head = "From: a@x.pl\r\nSubject: Hi\r\nDate: Thu, 03 Dec 2026 20:10:00 +0000\r\nContent-Transfer-Encoding: base64\r\n\r\n";
        let b64 = base64::engine::general_purpose::STANDARD.encode("Thank you for registering.");
        let items: Vec<Item> = vec![
            (
                format!("* 9 FETCH (UID 7410 BODY[TEXT]<0> {{{}}}\r\n", b64.len()),
                b64.into_bytes(),
            ),
            (
                format!(" BODY[HEADER.FIELDS (FROM SUBJECT DATE)] {{{}}}\r\n", head.len()),
                head.as_bytes().to_vec(),
            ),
            (")\r\n".into(), vec![]),
        ];
        let m = parse_fetch(&items);
        assert_eq!(m[0].uid, 7410);
        assert_eq!(m[0].text, "Thank you for registering.");
        assert_eq!(m[0].time, 1796328600);
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;

    #[test]
    fn counts_paging_and_ids() {
        assert_eq!(asked_count("20 latest emails"), Some(20));
        assert_eq!(asked_count("ostatnie 5 maili"), Some(5));
        assert_eq!(asked_count("mail from 2024"), None);
        assert_eq!(asked_count("what did Ola write"), None);
        assert!(asks_for_more("ok what are the rest about"));
        assert!(asks_for_more("a pozostałe?"));
        assert!(!asks_for_more("which of them need a reply from me?"));
        *LISTED.lock().unwrap() = vec![(1, "a@x.pl".into(), 188), (2, "b@x.pl".into(), 7405)];
        assert_eq!(resolve_id("[b@x.pl:9]").unwrap().1, 9);
        assert_eq!(resolve_id("2").unwrap().0, "b@x.pl");
        assert_eq!(resolve_id("188").unwrap().1, 188);
        let (a, u, note) = resolve_id("newest").unwrap();
        assert_eq!((a.as_str(), u), ("a@x.pl", 188));
        assert!(!note.is_empty());
        assert!(resolve_id("99").is_err());
    }
}
