// SPDX-License-Identifier: MPL-2.0

//! `hkdb`, a development tool for looking at and changing `.hkdb` files. It
//! uses the hkdb crate, the code behind libhkdb.

use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;

use hkdb::{Builder, Checksum, Db, Dir, File, Item, Value, update};

const USAGE: &str = "\
usage: hkdb <command> <file> [arguments]

  show  FILE [PATH]          every value under PATH (default /): path, kind, value
  ls    FILE [PATH]          a directory's children (directories end in /)
  get   FILE PATH            one value: strings as text, bytes raw, others as `show` writes them
  check FILE                 verify the checksum and every index entry
  set   FILE PATH KIND VALUE set a value (creating the file and directories)
  mkdir FILE PATH            create a directory
  rm    FILE PATH            remove a value or a directory

KIND is bool, i64, u64, f64, string, bytes (hex), duration (10s, 1.5ms, 250ns,
2h; units h m s ms us ns) or instant (RFC 3339: 2026-12-28T06:55:00Z, offsets
allowed). Changes are made under the file's lock, and replace it whole.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["show", file] => show(file, "/"),
        ["show", file, path] => show(file, path),
        ["ls", file] => ls(file, "/"),
        ["ls", file, path] => ls(file, path),
        ["get", file, path] => get(file, path),
        ["check", file] => check(file),
        ["set", file, path, kind, value] => set(file, path, kind, value),
        ["mkdir", file, path] => change(file, |b| b.directory(path).map_err(|e| e.to_string())),
        ["rm", file, path] => change(file, |b| {
            if b.remove(path) {
                Ok(())
            } else {
                Err(format!("{path}: no such key"))
            }
        }),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("hkdb: {message}");
            ExitCode::FAILURE
        }
    }
}

fn open(file: &str, verify: bool) -> Result<File, String> {
    let checksum = if verify {
        Checksum::Verify
    } else {
        Checksum::Skip
    };
    File::open(Path::new(file), false, checksum).map_err(|e| format!("{file}: {e}"))
}

/// The value at `path`. The root, `/`, gives the root directory.
fn lookup<'a>(db: &Db<'a>, path: &str) -> Result<Value<'a>, String> {
    if path == "/" {
        return Ok(Value::Directory(db.root()));
    }
    match db.get(path) {
        Ok(Some(value)) => Ok(value),
        Ok(None) => Err(format!("{path}: no such key")),
        Err(e) => Err(format!("{path}: {e}")),
    }
}

fn child_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

// --- Reading --------------------------------------------------------------------

fn show(file: &str, path: &str) -> Result<(), String> {
    let opened = open(file, false)?;
    let db = opened.db();
    let value = lookup(&db, path)?;
    let mut out = std::io::stdout().lock();
    walk(path, value, &mut |path, value| {
        let line = match value {
            // Only empty directories get a line. The rest show up through
            // their values.
            Value::Directory(_) => format!("{path}/  dir"),
            _ => format!("{path}  {}  {}", kind(&value), format_value(&value, true)),
        };
        writeln!(out, "{line}").map_err(|e| e.to_string())
    })
}

/// Calls `visit` on every value and every empty directory under `value`,
/// in order.
fn walk(
    path: &str,
    value: Value<'_>,
    visit: &mut dyn FnMut(&str, Value<'_>) -> Result<(), String>,
) -> Result<(), String> {
    let Value::Directory(dir) = value else {
        return visit(path, value);
    };
    if dir.is_empty() {
        return visit(path.trim_end_matches('/'), value);
    }
    for child in dir.iter() {
        let (name, value) = child.map_err(|e| format!("{path}: {e}"))?;
        walk(&child_path(path, name), value, visit)?;
    }
    Ok(())
}

fn ls(file: &str, path: &str) -> Result<(), String> {
    let opened = open(file, false)?;
    let db = opened.db();
    let Value::Directory(dir) = lookup(&db, path)? else {
        return Err(format!("{path}: not a directory"));
    };
    let mut out = std::io::stdout().lock();
    for child in dir.iter() {
        let (name, value) = child.map_err(|e| format!("{path}: {e}"))?;
        let slash = if matches!(value, Value::Directory(_)) {
            "/"
        } else {
            ""
        };
        writeln!(out, "{name}{slash}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn get(file: &str, path: &str) -> Result<(), String> {
    let opened = open(file, false)?;
    let db = opened.db();
    let mut out = std::io::stdout().lock();
    let written = match lookup(&db, path)? {
        Value::Directory(_) => return Err(format!("{path}: a directory (use ls or show)")),
        Value::String(s) => writeln!(out, "{s}"),
        Value::Bytes(b) => out.write_all(b),
        value => writeln!(out, "{}", format_value(&value, false)),
    };
    written.map_err(|e| e.to_string())
}

fn check(file: &str) -> Result<(), String> {
    let opened = open(file, true)?;
    let db = opened.db();
    let (mut values, mut dirs) = (0usize, 0usize);
    count(db.root(), "/", &mut values, &mut dirs)?;
    let id: String = db.content_id().iter().map(|b| format!("{b:02x}")).collect();
    println!("{file}: ok: {values} values, {dirs} directories, content ID {id}");
    Ok(())
}

/// Counts the values and directories under `dir`, reading every one, so a
/// malformed part of the file is reported.
fn count(dir: Dir<'_>, path: &str, values: &mut usize, dirs: &mut usize) -> Result<(), String> {
    *dirs += 1;
    for child in dir.iter() {
        let (name, value) = child.map_err(|e| format!("{path}: {e}"))?;
        match value {
            Value::Directory(d) => count(d, &child_path(path, name), values, dirs)?,
            Value::Array(a) => {
                *values += 1;
                for item in a.iter() {
                    item.map_err(|e| format!("{}: {e}", child_path(path, name)))?;
                }
            }
            _ => *values += 1,
        }
    }
    Ok(())
}

fn kind(value: &Value<'_>) -> String {
    match value {
        Value::Directory(_) => "dir".into(),
        Value::Bool(_) => "bool".into(),
        Value::I64(_) => "i64".into(),
        Value::U64(_) => "u64".into(),
        Value::F64(_) => "f64".into(),
        Value::String(_) => "string".into(),
        Value::Bytes(_) => "bytes".into(),
        Value::Duration(_) => "duration".into(),
        Value::Instant(_) => "instant".into(),
        Value::Array(a) => format!("array[{}]", a.len()),
    }
}

/// Formats a value the way `show` prints it. `short` truncates long bytes.
fn format_value(value: &Value<'_>, short: bool) -> String {
    match value {
        Value::Directory(d) => format!("<directory of {}>", d.len()),
        Value::Bool(b) => b.to_string(),
        Value::I64(n) => n.to_string(),
        Value::U64(n) => n.to_string(),
        Value::F64(f) => format!("{f:?}"),
        Value::String(s) => format!("\"{}\"", s.escape_debug()),
        Value::Bytes(b) => {
            const SHOWN: usize = 32;
            let hex: String = b
                .iter()
                .take(if short { SHOWN } else { b.len() })
                .map(|x| format!("{x:02x}"))
                .collect();
            if short && b.len() > SHOWN {
                format!("{hex}… ({} bytes)", b.len())
            } else {
                hex
            }
        }
        Value::Duration(ns) => format_duration(*ns),
        Value::Instant(ns) => format_instant(*ns),
        Value::Array(a) => {
            let items: Vec<String> = a
                .iter()
                .map(|item| item.map_or_else(|e| format!("<{e}>"), |v| format_value(&v, short)))
                .collect();
            format!("[{}]", items.join(", "))
        }
    }
}

// --- Writing ----------------------------------------------------------------------

/// Changes a file under its lock, creating it if it doesn't exist.
fn change(file: &str, edit: impl FnOnce(&mut Builder) -> Result<(), String>) -> Result<(), String> {
    update(Path::new(file), edit).map_err(|e| format!("{file}: {e}"))
}

fn set(file: &str, path: &str, kind: &str, text: &str) -> Result<(), String> {
    let bad = |what: &str| format!("{text:?} is not {what}");
    let item = match kind {
        "bool" => Item::Bool(match text {
            "true" => true,
            "false" => false,
            _ => return Err(bad("true or false")),
        }),
        "i64" => Item::I64(text.parse().map_err(|_| bad("an i64"))?),
        "u64" => Item::U64(text.parse().map_err(|_| bad("a u64"))?),
        "f64" => Item::F64(text.parse().map_err(|_| bad("an f64"))?),
        "string" => Item::String(text.to_owned()),
        "bytes" => Item::Bytes(parse_hex(text).ok_or_else(|| bad("hex bytes"))?),
        "duration" => Item::Duration(parse_duration(text).ok_or_else(|| bad("a duration"))?),
        "instant" => Item::Instant(parse_instant(text).ok_or_else(|| bad("an RFC 3339 instant"))?),
        _ => return Err(format!("{kind}: not a kind (see hkdb --help)")),
    };
    change(file, |b| {
        b.set(path, item).map_err(|e| format!("{path}: {e}"))
    })
}

fn parse_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.strip_prefix("0x").unwrap_or(text);
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

// --- Durations and instants ---------------------------------------------------------

const NS_PER_S: i64 = 1_000_000_000;

/// Formats a duration in the largest of s, ms, us and ns that it reaches,
/// with as many fraction digits as it needs: `1.5s`, `250ms`, `-5ns`.
fn format_duration(ns: i64) -> String {
    let sign = if ns < 0 { "-" } else { "" };
    let ns = ns.unsigned_abs();
    let (unit, scale) = [
        ("s", 1_000_000_000u64),
        ("ms", 1_000_000),
        ("us", 1_000),
        ("ns", 1),
    ]
    .into_iter()
    .find(|(_, scale)| ns >= *scale)
    .unwrap_or(("s", 1_000_000_000));
    let (whole, frac) = (ns / scale, ns % scale);
    if frac == 0 {
        return format!("{sign}{whole}{unit}");
    }
    let width = scale.ilog10() as usize;
    let digits = format!("{frac:0width$}");
    format!("{sign}{whole}.{}{unit}", digits.trim_end_matches('0'))
}

/// Parses a decimal number followed by a unit (h, m, s, ms, us or ns).
/// The result has to be a whole number of nanoseconds.
fn parse_duration(text: &str) -> Option<i64> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let split = text.find(|c: char| c.is_ascii_alphabetic())?;
    let (number, unit) = text.split_at(split);
    let scale: i128 = match unit {
        "h" => 3600 * NS_PER_S as i128,
        "m" => 60 * NS_PER_S as i128,
        "s" => NS_PER_S as i128,
        "ms" => 1_000_000,
        "us" => 1_000,
        "ns" => 1,
        _ => return None,
    };
    let (whole, frac) = number.split_once('.').unwrap_or((number, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(frac) || frac.len() > 18 {
        return None;
    }
    let mut ns = whole.parse::<i128>().ok()?.checked_mul(scale)?;
    {
        let denominator = 10i128.pow(frac.len() as u32);
        let part = frac.parse::<i128>().ok()?.checked_mul(scale)?;
        if part % denominator != 0 {
            return None; // finer than a nanosecond
        }
        ns += part / denominator;
    }
    i64::try_from(if negative { -ns } else { ns }).ok()
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date that is `z` days after 1970-01-01 (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Formats an instant as RFC 3339 in UTC, with as many fraction digits as
/// it needs.
fn format_instant(ns: i64) -> String {
    let (secs, frac) = (ns.div_euclid(NS_PER_S), ns.rem_euclid(NS_PER_S));
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3600, rem / 60 % 60, rem % 60);
    let frac = if frac == 0 {
        String::new()
    } else {
        format!(".{}", format!("{frac:09}").trim_end_matches('0'))
    };
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}{frac}Z")
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`.
fn parse_instant(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let s = text.get(range)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let days_in_month = [
        31,
        if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
            29
        } else {
            28
        },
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
    ];
    if !(1..=12).contains(&mo)
        || d < 1
        || d > days_in_month[(mo - 1) as usize]
        || h > 23
        || mi > 59
        || s > 59
    {
        return None;
    }
    let mut at = 19;
    let mut frac_ns = 0i64;
    if b.get(at) == Some(&b'.') {
        let digits = b[at + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 || digits > 9 {
            return None;
        }
        frac_ns = num(at + 1..at + 1 + digits)? * 10i64.pow(9 - digits as u32);
        at += 1 + digits;
    }
    let offset = match &text[at..] {
        "Z" | "z" => 0,
        zone if zone.len() == 6
            && matches!(zone.as_bytes()[0], b'+' | b'-')
            && zone.as_bytes()[3] == b':' =>
        {
            let (oh, om) = (num(at + 1..at + 3)?, num(at + 4..at + 6)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let minutes = oh * 60 + om;
            if zone.starts_with('-') {
                -minutes
            } else {
                minutes
            }
        }
        _ => return None,
    };
    let secs = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s - offset * 60;
    secs.checked_mul(NS_PER_S)?.checked_add(frac_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_round_trip() {
        for (text, ns) in [
            ("10s", 10 * NS_PER_S),
            ("1.5ms", 1_500_000),
            ("250ns", 250),
            ("2h", 7200 * NS_PER_S),
            ("-0.25s", -250_000_000),
        ] {
            assert_eq!(parse_duration(text), Some(ns), "{text}");
        }
        for (ns, text) in [
            (1_500_000, "1.5ms"),
            (-10 * NS_PER_S, "-10s"),
            (-5, "-5ns"),
            (0, "0s"),
            (1_000_001, "1.000001ms"),
        ] {
            assert_eq!(format_duration(ns), text);
            assert_eq!(parse_duration(text), Some(ns), "{text}");
        }
        for bad in ["", "s", "1", "1.x", "1.5ns", "1d", "1.s"] {
            assert_eq!(parse_duration(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn instants_round_trip() {
        assert_eq!(parse_instant("1970-01-01T00:00:00Z"), Some(0));
        let ns = parse_instant("2026-12-28T06:55:00.123Z").unwrap();
        assert_eq!(format_instant(ns), "2026-12-28T06:55:00.123Z");
        assert_eq!(parse_instant("2026-12-27T22:55:00.123-08:00"), Some(ns));
        assert_eq!(format_instant(-1), "1969-12-31T23:59:59.999999999Z");
        assert_eq!(
            format_instant(parse_instant("2024-02-29T12:00:00Z").unwrap()),
            "2024-02-29T12:00:00Z"
        );
        for bad in [
            "2026-02-29T00:00:00Z",
            "2026-12-28 06:55:00Z",
            "2026-12-28T06:55:00",
            "2026-13-01T00:00:00Z",
        ] {
            assert_eq!(parse_instant(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn hex() {
        assert_eq!(parse_hex("0x00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(parse_hex(""), Some(vec![]));
        assert_eq!(parse_hex("abc"), None);
        assert_eq!(parse_hex("zz"), None);
    }
}
