//! Small helpers shared by the other modules.
use std::fmt::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Runs `f` over `items` on every core, keeping the order.
pub fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let cores = std::thread::available_parallelism()
        .map_or(4, std::num::NonZero::get)
        .min(items.len());
    if cores <= 1 {
        return items.iter().enumerate().map(|(i, x)| f(i, x)).collect();
    }
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..cores {
            s.spawn(|| {
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(x) = items.get(i) else { break };
                    mine.push((i, f(i, x)));
                }
                done.lock().unwrap().extend(mine);
            });
        }
    });
    let mut all = done.into_inner().unwrap();
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

pub fn unesc(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    for c in s
        .to_lowercase()
        .replace('+', "p")
        .replace('#', "sharp")
        .chars()
    {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "section".into()
    } else {
        out.into()
    }
}

pub fn encode(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.into())
}

/// Joins and tidies a path made of forward slashes. A trailing slash is kept.
pub fn join(dir: &str, file: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let whole = if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    };
    for p in whole.split('/') {
        match p {
            "" | "." => {}
            ".." if parts.last().is_some_and(|l| *l != "..") => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let mut out = parts.join("/");
    if !out.is_empty() && (file.ends_with('/') || file.ends_with("/.") || file.ends_with("..")) {
        out.push('/');
    }
    out
}

pub fn dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

pub fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, b)| b)
}

pub fn extension(path: &str) -> String {
    basename(path)
        .rsplit_once('.')
        .map_or(String::new(), |(_, e)| e.to_lowercase())
}

pub fn list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

pub fn read(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

/// Files under `dir`, as paths with forward slashes. Symlinks, dotfiles and _names are left out.
pub fn walk(dir: &Path) -> Vec<String> {
    fn go(dir: &Path, prefix: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if name.starts_with(['.', '_']) {
                continue;
            }
            if kind.is_dir() {
                go(&e.path(), &format!("{prefix}{name}/"), out);
            } else if kind.is_file() {
                out.push(format!("{prefix}{name}"));
            }
        }
    }
    let mut out = Vec::new();
    go(dir, "", &mut out);
    out.sort();
    out
}

/// Days since 1970-01-01, or None if there is no such date.
pub fn day_number(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !date.is_ascii() {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (
        date[..4].parse().ok()?,
        date[5..7].parse().ok()?,
        date[8..].parse().ok()?,
    );
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let last = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ]
    .get(usize::try_from(m - 1).ok()?)
    .copied()?;
    if d < 1 || d > last {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

/// The date a number of days after 1970-01-01.
pub fn date_of(day: i64) -> String {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

pub fn rfc822(date: &str) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(n) = day_number(date) else {
        return String::new();
    };
    let month = date[5..7].parse::<usize>().unwrap_or(1);
    format!(
        "{}, {} {} {} 00:00:00 GMT",
        DAYS[n.rem_euclid(7) as usize],
        &date[8..],
        MONTHS[month - 1],
        &date[..4]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_convert_both_ways() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        for date in ["1969-12-31", "2000-02-29", "2024-12-31", "2026-03-01"] {
            assert_eq!(date_of(day_number(date).unwrap()), date);
        }
        for bad in [
            "2026-02-29",
            "2026-13-01",
            "2026-00-10",
            "26-01-01",
            "2026-1-1",
        ] {
            assert_eq!(day_number(bad), None, "{bad}");
        }
        assert_eq!(rfc822("2026-01-02"), "Fri, 02 Jan 2026 00:00:00 GMT");
    }

    #[test]
    fn paths_are_tidied() {
        assert_eq!(join("posts/x", "../y/./a.md"), "posts/y/a.md");
        assert_eq!(join("posts", "../../etc"), "../etc");
        assert_eq!(join("", "posts/"), "posts/");
    }

    #[test]
    fn slugs_and_escapes() {
        assert_eq!(slugify("My \"C++\" & C# post!"), "my-cpp-csharp-post");
        assert_eq!(slugify("!!"), "section");
        assert_eq!(decode(&encode("a b/ü%.png")), "a b/ü%.png");
        assert_eq!(unesc(&esc("<a href=\"x\">&amp;")), "<a href=\"x\">&amp;");
    }
}
