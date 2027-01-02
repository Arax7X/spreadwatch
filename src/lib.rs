//! Spread analysis for forex and metals tick data.
//!
//! Reads tick CSV files (Dukascopy, HistData and most broker exports), works
//! out the spread of every tick in pips using the right pip size for the
//! instrument, and summarises it: percentiles, spreads by hour of day, and
//! episodes where the spread stayed above a limit.

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeDelta, TimeZone, Timelike, Utc};
use serde::Serialize;
use std::io::BufRead;

/// Size of one pip for a symbol such as `EURUSD`, `USDJPY` or `XAUUSD`.
///
/// JPY quotes use 0.01, gold 0.1 and silver 0.01; everything else 0.0001.
/// Brokers differ for metals and indices, so the CLI lets you override it.
pub fn pip_size(symbol: &str) -> f64 {
    let s = normalize_symbol(symbol);
    // Brokers add suffixes such as USDJPYm, so the quote currency is read by position.
    let quote = s.get(3..6).unwrap_or("");
    if s.starts_with("XAU") || s.starts_with("GOLD") {
        0.1
    } else if s.starts_with("XAG")
        || s.starts_with("SILVER")
        || s.ends_with("JPY")
        || quote == "JPY"
        || quote == "HUF"
        || quote == "THB"
    {
        0.01
    } else {
        0.0001
    }
}

/// `eur/usd`, `EUR_USD` and `eurusd.raw` all become `EURUSD`.
pub fn normalize_symbol(symbol: &str) -> String {
    let base = symbol.split(['.', ' ']).next().unwrap_or("");
    base.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_uppercase()
}

/// Guesses a symbol from a file name such as `EURUSD_Ticks_2026.12.01.csv`.
pub fn symbol_from_filename(name: &str) -> Option<String> {
    let upper = name.to_uppercase();
    let letters: String = upper
        .chars()
        .map(|c| if c.is_ascii_alphabetic() { c } else { ' ' })
        .collect();
    letters
        .split_whitespace()
        // One extra letter is a broker's suffix, as in EURUSDm.
        .find(|w| (6..=7).contains(&w.len()) && is_known(&w[..6]))
        .map(|w| w[..6].to_string())
}

fn is_known(code: &str) -> bool {
    const CCY: &[&str] = &[
        "EUR", "USD", "GBP", "JPY", "CHF", "AUD", "NZD", "CAD", "SEK", "NOK", "DKK", "PLN", "HUF",
        "CZK", "TRY", "ZAR", "MXN", "SGD", "HKD", "CNH", "XAU", "XAG", "THB", "ILS", "RON",
    ];
    CCY.contains(&&code[..3]) && CCY.contains(&&code[3..])
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Tick {
    pub time: DateTime<Utc>,
    pub bid: f64,
    pub ask: f64,
}

impl Tick {
    pub fn spread_pips(&self, pip: f64) -> f64 {
        // Subtracting prices leaves tiny errors, which would put some spreads of
        // exactly 2 pips above a limit of 2. A millionth of a pip is far finer than
        // any quote.
        ((self.ask - self.bid) / pip * 1e6).round() / 1e6
    }
}

#[derive(Debug, PartialEq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Parses timestamps found in common tick exports. Times without a zone are UTC.
pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    parse_time_ahead(s, TimeDelta::zero())
}

/// Like [`parse_time`], for a clock that runs `ahead` of UTC, as broker servers do.
/// Times that say their own zone are left as they are.
fn parse_time_ahead(s: &str, ahead: TimeDelta) -> Option<DateTime<Utc>> {
    let s = s.trim().trim_matches('"');
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    // ISO 8601 also writes an offset without the colon, as in +0200.
    for f in ["%Y-%m-%dT%H:%M:%S%.f%#z", "%Y-%m-%d %H:%M:%S%.f%#z"] {
        if let Ok(t) = DateTime::parse_from_str(s, f) {
            return Some(t.with_timezone(&Utc));
        }
    }
    // Python and others write Unix seconds with a fraction.
    if let Some((seconds, fraction)) = s.split_once('.') {
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        if seconds.len() == 10 && digits(seconds) && digits(fraction) {
            let nanos = format!("{fraction:0<9}")[..9].parse().ok()?;
            return Utc.timestamp_opt(seconds.parse().ok()?, nanos).single();
        }
    }
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        let n: i64 = s.parse().ok()?;
        return match s.len() {
            10 => Utc.timestamp_opt(n, 0).single(),
            13 => Utc.timestamp_millis_opt(n).single(),
            _ => None,
        };
    }
    const FORMATS: &[&str] = &[
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y.%m.%d %H:%M:%S%.f",
        "%d.%m.%Y %H:%M:%S%.f", // Dukascopy
        "%Y%m%d %H%M%S%3f",     // HistData ticks: 20261201 000000123
        "%Y%m%d %H%M%S",
        "%Y%m%d %H:%M:%S%.f", // TrueFX
        "%Y/%m/%d %H:%M:%S%.f",
    ];
    // Dukascopy's "Local time" export ends each time with its zone: GMT+0200.
    if let Some((local, offset)) = s.split_once(" GMT") {
        if offset.starts_with(['+', '-']) {
            let text = format!("{local} {offset}");
            return DateTime::parse_from_str(&text, "%d.%m.%Y %H:%M:%S%.f %z")
                .ok()
                .map(|t| t.with_timezone(&Utc));
        }
    }
    let cleaned = s
        .trim_end_matches(" GMT")
        .trim_end_matches(" UTC")
        .trim_end_matches('Z');
    let ahead = if cleaned == s {
        ahead
    } else {
        TimeDelta::zero()
    };
    for f in FORMATS {
        if let Ok(t) = NaiveDateTime::parse_from_str(cleaned, f) {
            return Some(Utc.from_utc_datetime(&t) - ahead);
        }
    }
    None
}

/// The clock a header such as `Time (EET)` names, as Dukascopy's JForex writes it.
#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Utc,
    Eet,
}

fn header_zone(column: &str) -> Option<Zone> {
    match column.strip_prefix("time (")?.strip_suffix(')')? {
        "utc" | "gmt" => Some(Zone::Utc),
        "eet" => Some(Zone::Eet),
        _ => None,
    }
}

/// Eastern European time: two hours ahead of UTC, three from the last Sunday of
/// March to the last Sunday of October, changing at 01:00 UTC.
fn from_eet(local: DateTime<Utc>) -> DateTime<Utc> {
    let change = |month| {
        let end = NaiveDate::from_ymd_opt(local.year(), month, 31)?;
        let back = end.weekday().num_days_from_sunday();
        let sunday = end - TimeDelta::days(back.into());
        Some(sunday.and_hms_opt(1, 0, 0)?.and_utc())
    };
    let summer = local - TimeDelta::hours(3);
    match (change(3), change(10)) {
        (Some(start), Some(end)) if summer >= start && summer < end => summer,
        _ => local - TimeDelta::hours(2),
    }
}

/// A time from a column whose header names its zone, or else from the file's clock.
fn column_time(text: &str, zone: Option<Zone>, ahead: TimeDelta) -> Option<DateTime<Utc>> {
    let Some(zone) = zone else {
        return parse_time_ahead(text, ahead);
    };
    let time = parse_time(text)?;
    // A time that says its own zone does not move with the clock, so keep it.
    let own_zone = parse_time_ahead(text, TimeDelta::hours(1)) == Some(time);
    Some(if zone == Zone::Eet && !own_zone {
        from_eet(time)
    } else {
        time
    })
}

/// A pair written as `EUR/USD`.
fn is_pair(text: &str) -> bool {
    text.split_once('/').is_some_and(|(base, quote)| {
        [base, quote]
            .iter()
            .all(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_alphabetic()))
    })
}

fn delimiter(line: &str) -> char {
    [',', ';', '\t']
        .into_iter()
        .max_by_key(|d| line.matches(*d).count())
        .unwrap_or(',')
}

/// `decimal_comma` is for semicolon and tab files, where a comma cannot split columns.
fn positive(text: &str, decimal_comma: bool) -> Option<f64> {
    let dotted;
    let text = if decimal_comma && text.matches(',').count() == 1 && !text.contains('.') {
        dotted = text.replace(',', ".");
        &dotted
    } else {
        text
    };
    text.parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// Reads ticks from CSV text. Columns are found by header name (`time`/`date`/
/// `timestamp`, `bid`, `ask`) in any order; without a header the order is
/// time, bid, ask. Separate date and time columns are joined.
pub fn read_ticks<R: BufRead>(reader: R) -> Result<Vec<Tick>, ParseError> {
    read_ticks_ahead(reader, TimeDelta::zero())
}

/// [`read_ticks`] for a file whose times run `ahead` of UTC.
pub fn read_ticks_ahead<R: BufRead>(reader: R, ahead: TimeDelta) -> Result<Vec<Tick>, ParseError> {
    read_ticks_named(reader, ahead).map(|(ticks, _)| ticks)
}

/// The instrument a value in a symbol column stands for, if it is one we know.
/// A broker's suffix is dropped, so that `EURUSDm` and `EURUSD` are the same.
fn known_symbol(text: &str) -> Option<String> {
    let s = normalize_symbol(text);
    if s.starts_with("GOLD") {
        Some("XAUUSD".into())
    } else if s.starts_with("SILVER") {
        Some("XAGUSD".into())
    } else {
        s.get(..6).filter(|pair| is_known(pair)).map(String::from)
    }
}

/// [`read_ticks_ahead`] that also returns the instrument the rows name, in a
/// symbol column or as a TrueFX pair. Rows naming two instruments are refused.
pub fn read_ticks_named<R: BufRead>(
    reader: R,
    ahead: TimeDelta,
) -> Result<(Vec<Tick>, Option<String>), ParseError> {
    let lines = utf8(reader)?.lines().enumerate();
    let mut ticks = Vec::new();
    let (mut ti, mut di, mut bi, mut ai): (usize, Option<usize>, usize, usize) = (0, None, 1, 2);
    let mut delim = ',';
    let mut first = true;
    let mut zone = None;
    // MetaTrader 5 leaves a side empty when it did not change.
    let mut metatrader = false;
    let (mut last_bid, mut last_ask) = (None, None);
    // TrueFX files have no header and start each row with the pair.
    let mut pair: Option<String> = None;
    let mut symbol_col = None;
    let mut symbol: Option<String> = None;

    for (n, line) in lines {
        let line_no = n + 1;
        let line = line.map_err(|e| ParseError {
            line: line_no,
            message: e.to_string(),
        })?;
        let line = line.trim_start_matches('\u{feff}');
        if line.trim().is_empty() {
            continue;
        }
        if first {
            first = false;
            delim = delimiter(line);
            let cols: Vec<String> = line
                .split(delim)
                .map(|c| c.trim().trim_matches(['"', '<', '>']).to_lowercase())
                .collect();
            metatrader = line.contains("<BID>") && line.contains("<ASK>");
            let has_header =
                cols.iter().any(|c| c.contains("bid")) && cols.iter().any(|c| c.contains("ask"));
            if has_header {
                let find = |pred: &dyn Fn(&str) -> bool| cols.iter().position(|c| pred(c));
                // "bid_size" or "AskVolume" is how much was quoted, not the price.
                let price = |c: &str| {
                    !["vol", "size", "sz", "qty", "amount"]
                        .iter()
                        .any(|word| c.contains(word))
                };
                bi = find(&|c| c.contains("bid") && price(c)).ok_or(ParseError {
                    line: 1,
                    message: "no bid column".into(),
                })?;
                ai = find(&|c| c.contains("ask") && price(c)).ok_or(ParseError {
                    line: 1,
                    message: "no ask column".into(),
                })?;
                // "date_time", "UTC time" and "Date (UTC)" are read word by word.
                let has = |c: &str, wanted: &[&str]| {
                    c.split(|c: char| !c.is_alphanumeric())
                        .any(|word| wanted.contains(&word))
                };
                let time_col = find(&|c| {
                    has(c, &["time", "timestamp", "datetime"])
                        || c.contains("timestamp")
                        || c.contains("gmt")
                        || c.contains("datetime")
                        || c.contains("local")
                        || header_zone(c).is_some()
                });
                let date_col = cols
                    .iter()
                    .enumerate()
                    .position(|(i, c)| Some(i) != time_col && has(c, &["date", "day"]));
                // A lone "UTC" column is the time, but "Date (UTC)" beside a time is not.
                let time_col = time_col.or_else(|| find(&|c| c == "utc"));
                match (date_col, time_col) {
                    (Some(d), Some(t)) => {
                        di = Some(d);
                        ti = t;
                    }
                    (Some(d), None) => ti = d,
                    (None, Some(t)) => ti = t,
                    (None, None) => {
                        return Err(ParseError {
                            line: 1,
                            message:
                                "no time column (expected a header like time, date or timestamp)"
                                    .into(),
                        })
                    }
                }
                zone = header_zone(&cols[ti]);
                symbol_col = find(&|c| matches!(c, "symbol" | "instrument" | "pair" | "ticker"));
                continue;
            }
            let start = line.split(delim).next().unwrap_or("").trim();
            if is_pair(start) {
                (pair, ti, bi, ai) = (Some(start.to_string()), 1, 2, 3);
            }
        }
        let fields: Vec<&str> = line
            .split(delim)
            .map(|f| f.trim().trim_matches('"'))
            .collect();
        let get = |i: usize| {
            fields.get(i).copied().ok_or(ParseError {
                line: line_no,
                message: format!("expected at least {} columns", i + 1),
            })
        };
        if let Some(expected) = &pair {
            let found = get(0)?;
            if found != expected {
                return Err(ParseError {
                    line: line_no,
                    message: format!("{found} is mixed in with {expected}; use one pair at a time"),
                });
            }
        }
        let named = symbol_col.and_then(|i| fields.get(i)).copied();
        if let Some(found) = named.map(normalize_symbol).filter(|f| !f.is_empty()) {
            match &symbol {
                Some(first) if *first != found => {
                    return Err(ParseError {
                        line: line_no,
                        message: format!(
                            "{found} is mixed in with {first}; use one instrument at a time"
                        ),
                    });
                }
                Some(_) => {}
                None => symbol = Some(found),
            }
        }
        let time_text = match di {
            Some(d) => format!("{} {}", get(d)?, get(ti)?),
            None => get(ti)?.to_string(),
        };
        let time = column_time(&time_text, zone, ahead).ok_or(ParseError {
            line: line_no,
            message: format!("unrecognised time {time_text:?}"),
        })?;
        let num = |i: usize, what: &str| -> Result<f64, ParseError> {
            positive(get(i)?, delim != ',').ok_or(ParseError {
                line: line_no,
                message: format!("{what} isn't a positive number"),
            })
        };
        let (bid, ask, carried) = if metatrader {
            let given = |i: usize| fields.get(i).is_some_and(|f| !f.is_empty());
            let (has_bid, has_ask) = (given(bi), given(ai));
            if has_bid {
                last_bid = Some(num(bi, "bid")?);
            }
            if has_ask {
                last_ask = Some(num(ai, "ask")?);
            }
            // Rows with only a trade, or before both sides are known, say nothing.
            match (last_bid, last_ask) {
                (Some(bid), Some(ask)) if has_bid || has_ask => (bid, ask, !(has_bid && has_ask)),
                _ => continue,
            }
        } else {
            (num(bi, "bid")?, num(ai, "ask")?, false)
        };
        if ask < bid && carried {
            continue; // the old side is out of date until the next row
        }
        if ask < bid {
            return Err(ParseError {
                line: line_no,
                message: format!("ask {ask} is below bid {bid}"),
            });
        }
        ticks.push(Tick { time, bid, ask });
    }
    ticks.sort_by_key(|t| t.time);
    let symbol = symbol.or(pair);
    Ok((ticks, symbol.as_deref().and_then(known_symbol)))
}

/// MetaTrader and Excel save some files as UTF-16, which starts with its own mark.
fn utf8<'a, R: BufRead + 'a>(mut reader: R) -> Result<Box<dyn BufRead + 'a>, ParseError> {
    let failed = |e: std::io::Error| ParseError {
        line: 1,
        message: e.to_string(),
    };
    let little = match reader.fill_buf().map_err(failed)? {
        [0xff, 0xfe, ..] => true,
        [0xfe, 0xff, ..] => false,
        _ => return Ok(Box::new(reader)),
    };
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).map_err(failed)?;
    let units = bytes.chunks_exact(2).map(|pair| {
        let pair = [pair[0], pair[1]];
        if little {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    let text: String = char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect();
    Ok(Box::new(std::io::Cursor::new(text.into_bytes())))
}

/// A silence longer than this is a closed market, not a price that stayed put.
const MAX_GAP_MS: i64 = 30 * 60 * 1000;

fn gap_ms(from: &DateTime<Utc>, to: &DateTime<Utc>) -> i64 {
    (*to - *from).num_milliseconds().max(0)
}

/// Linear-interpolated percentile of sorted values (p in 0..=100).
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = (p / 100.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64)
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stats {
    pub symbol: String,
    pub pip_size: f64,
    pub ticks: usize,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub min: f64,
    pub median: f64,
    pub mean: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub max_at: DateTime<Utc>,
    /// Share of time (not ticks) the spread was above the threshold, if one was given.
    pub time_above: Option<f64>,
}

/// Summary of the spread. Percentiles are per tick; `time_above` weights each
/// tick by how long it lasted until the next one.
pub fn stats(symbol: &str, ticks: &[Tick], pip: f64, threshold: Option<f64>) -> Option<Stats> {
    let first = ticks.first()?;
    let last = ticks.last()?;
    let spreads: Vec<f64> = ticks.iter().map(|t| t.spread_pips(pip)).collect();
    let mut sorted = spreads.clone();
    sorted.sort_by(f64::total_cmp);
    let (max_i, max) = spreads
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let time_above = threshold.map(|limit| {
        let (mut above, mut total) = (0i64, 0i64);
        for w in ticks.windows(2) {
            let dt = gap_ms(&w[0].time, &w[1].time);
            if dt > MAX_GAP_MS {
                continue;
            }
            total += dt;
            if w[0].spread_pips(pip) > limit {
                above += dt;
            }
        }
        if total == 0 {
            0.0
        } else {
            above as f64 / total as f64
        }
    });
    Some(Stats {
        symbol: symbol.to_string(),
        pip_size: pip,
        ticks: ticks.len(),
        from: first.time,
        to: last.time,
        min: r2(sorted[0]),
        median: r2(percentile(&sorted, 50.0)),
        mean: r2(spreads.iter().sum::<f64>() / spreads.len() as f64),
        p95: r2(percentile(&sorted, 95.0)),
        p99: r2(percentile(&sorted, 99.0)),
        max: r2(max),
        max_at: ticks[max_i].time,
        time_above,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hour {
    pub hour: u32,
    pub ticks: usize,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
}

/// Spread by UTC hour of day, for hours that have ticks.
pub fn by_hour(ticks: &[Tick], pip: f64) -> Vec<Hour> {
    let mut buckets: Vec<Vec<f64>> = vec![Vec::new(); 24];
    for t in ticks {
        buckets[t.time.hour() as usize].push(t.spread_pips(pip));
    }
    buckets
        .into_iter()
        .enumerate()
        .filter(|(_, b)| !b.is_empty())
        .map(|(h, mut b)| {
            b.sort_by(f64::total_cmp);
            Hour {
                hour: h as u32,
                ticks: b.len(),
                median: r2(percentile(&b, 50.0)),
                p95: r2(percentile(&b, 95.0)),
                max: r2(*b.last().unwrap()),
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Day {
    pub day: &'static str,
    pub ticks: usize,
    pub median: f64,
    pub p95: f64,
    pub max: f64,
}

/// Spread by UTC weekday, Monday first, for days that have ticks.
pub fn by_weekday(ticks: &[Tick], pip: f64) -> Vec<Day> {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let mut buckets: [Vec<f64>; 7] = Default::default();
    for t in ticks {
        buckets[t.time.weekday().num_days_from_monday() as usize].push(t.spread_pips(pip));
    }
    NAMES
        .into_iter()
        .zip(buckets)
        .filter(|(_, b)| !b.is_empty())
        .map(|(day, mut b)| {
            b.sort_by(f64::total_cmp);
            Day {
                day,
                ticks: b.len(),
                median: r2(percentile(&b, 50.0)),
                p95: r2(percentile(&b, 95.0)),
                max: r2(*b.last().unwrap()),
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Episode {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub seconds: f64,
    pub peak: f64,
    pub ticks: usize,
}

/// Stretches where the spread stayed above `limit` pips. An episode ends at the
/// first tick back at or below the limit. Episodes shorter than `min_seconds` are dropped.
pub fn episodes(ticks: &[Tick], pip: f64, limit: f64, min_seconds: f64) -> Vec<Episode> {
    let mut out = Vec::new();
    let mut current: Option<Episode> = None;
    for t in ticks {
        let s = t.spread_pips(pip);
        // Close an episode at its last tick when the market went quiet.
        if let Some(mut e) = current.take_if(|e| gap_ms(&e.end, &t.time) > MAX_GAP_MS) {
            e.seconds = gap_ms(&e.start, &e.end) as f64 / 1000.0;
            e.peak = r2(e.peak);
            if e.seconds >= min_seconds {
                out.push(e);
            }
        }
        match (&mut current, s > limit) {
            (None, true) => {
                current = Some(Episode {
                    start: t.time,
                    end: t.time,
                    seconds: 0.0,
                    peak: s,
                    ticks: 1,
                })
            }
            (Some(e), true) => {
                e.end = t.time;
                e.peak = e.peak.max(s);
                e.ticks += 1;
            }
            (Some(_), false) => {
                let mut e = current.take().unwrap();
                e.end = t.time;
                e.seconds = (e.end - e.start).num_milliseconds() as f64 / 1000.0;
                e.peak = r2(e.peak);
                if e.seconds >= min_seconds {
                    out.push(e);
                }
            }
            (None, false) => {}
        }
    }
    if let Some(mut e) = current {
        e.seconds = (e.end - e.start).num_milliseconds() as f64 / 1000.0;
        e.peak = r2(e.peak);
        if e.seconds >= min_seconds {
            out.push(e);
        }
    }
    out
}

/// Keeps ticks on or after `from` and before the day after `to`.
pub fn filter_dates(ticks: Vec<Tick>, from: Option<NaiveDate>, to: Option<NaiveDate>) -> Vec<Tick> {
    ticks
        .into_iter()
        .filter(|t| {
            from.is_none_or(|d| t.time.date_naive() >= d)
                && to.is_none_or(|d| t.time.date_naive() <= d)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn t(s: &str) -> DateTime<Utc> {
        parse_time(s).unwrap()
    }

    #[test]
    fn time_headers_written_in_other_ways() {
        for header in [
            "date_time",
            "Time_UTC",
            "UTC time",
            "Date Time",
            "UTC",
            "date_utc",
        ] {
            let csv = format!("{header},bid,ask\n2026-12-01 10:00:00,1.1,1.1002\n");
            let ticks = read_ticks(Cursor::new(csv)).expect(header);
            assert_eq!(ticks[0].time, t("2026-12-01 10:00:00"), "{header}");
        }
        for header in [
            "Date (UTC),Time (UTC)",
            "date_utc,time_utc",
            "<DATE>,<TIME>",
        ] {
            let csv = format!("{header},bid,ask\n2026.12.01,10:00:00,1.1,1.1002\n");
            let ticks = read_ticks(Cursor::new(csv)).expect(header);
            assert_eq!(ticks[0].time, t("2026-12-01 10:00:00"), "{header}");
        }
    }

    #[test]
    fn pip_sizes() {
        assert_eq!(pip_size("EURUSD"), 0.0001);
        assert_eq!(pip_size("usd/jpy"), 0.01);
        assert_eq!(pip_size("EURJPY.raw"), 0.01);
        assert_eq!(pip_size("XAUUSD"), 0.1);
        assert_eq!(pip_size("XAGUSD"), 0.01);
    }

    #[test]
    fn a_spread_equal_to_the_limit_is_not_above_it() {
        let ticks: Vec<Tick> = (0..20)
            .map(|i| {
                let bid = format!("{:.5}", 1.1 + f64::from(i) * 0.00013);
                let ask = format!("{:.5}", 1.1002 + f64::from(i) * 0.00013);
                Tick {
                    time: t(&format!("2026-12-01 10:00:{i:02}")),
                    bid: bid.parse().unwrap(),
                    ask: ask.parse().unwrap(),
                }
            })
            .collect();
        let found = stats("EURUSD", &ticks, 0.0001, Some(2.0)).unwrap();
        assert_eq!(found.time_above, Some(0.0));
        assert!(episodes(&ticks, 0.0001, 2.0, 0.0).is_empty());
    }

    #[test]
    fn spreads_in_pips() {
        let tick = Tick {
            time: t("2026-12-01 10:00:00"),
            bid: 1.10000,
            ask: 1.10012,
        };
        assert!((tick.spread_pips(pip_size("EURUSD")) - 1.2).abs() < 1e-9);
        let jpy = Tick {
            time: tick.time,
            bid: 151.200,
            ask: 151.215,
        };
        assert!((jpy.spread_pips(pip_size("USDJPY")) - 1.5).abs() < 1e-9);
    }

    #[test]
    fn symbols() {
        assert_eq!(normalize_symbol("eur/usd"), "EURUSD");
        assert_eq!(normalize_symbol("EUR_USD"), "EURUSD");
        assert_eq!(
            symbol_from_filename("EURUSD_Ticks_01.12.2026-01.12.2026.csv").as_deref(),
            Some("EURUSD")
        );
        assert_eq!(
            symbol_from_filename("HISTDATA_COM_ASCII_GBPJPY_T202612.csv").as_deref(),
            Some("GBPJPY")
        );
        assert_eq!(symbol_from_filename("ticks.csv"), None);
    }

    #[test]
    fn truefx_files() {
        let text = "EUR/USD,20261201 00:00:00.098,1.10000,1.10012\nEUR/USD,20261201 00:00:01.098,1.10001,1.10012\n";
        let ticks = read_ticks(Cursor::new(text)).unwrap();
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].time, t("2026-12-01 00:00:00.098"));
        assert_eq!((ticks[0].bid, ticks[0].ask), (1.1, 1.10012));
        let mixed =
            "EUR/USD,20261201 00:00:00.098,1.1,1.2\nUSD/JPY,20261201 00:00:01.098,151.1,151.2\n";
        assert_eq!(read_ticks(Cursor::new(mixed)).unwrap_err().line, 2);
    }

    #[test]
    fn time_formats() {
        let want = Utc.with_ymd_and_hms(2026, 12, 1, 13, 30, 5).unwrap()
            + chrono::Duration::milliseconds(250);
        for s in [
            "2026-12-01T13:30:05.250Z",
            "2026-12-01 13:30:05.250",
            "01.12.2026 13:30:05.250",
            "20261201 133005250",
            "2026.12.01 13:30:05.250",
            "1796131805250",
            "01.12.2026 13:30:05.250 GMT",
        ] {
            assert_eq!(parse_time(s), Some(want), "{s}");
        }
        assert_eq!(parse_time("2026-12-01T14:30:05.250+01:00"), Some(want));
        assert_eq!(parse_time("yesterday"), None);
    }

    #[test]
    fn reads_dukascopy_with_ask_before_bid() {
        let csv = "Gmt time,Ask,Bid,AskVolume,BidVolume\n01.12.2026 00:00:00.120,1.05012,1.05000,1.2,0.9\n01.12.2026 00:00:01.000,1.05013,1.05003,1,1\n";
        let ticks = read_ticks(Cursor::new(csv)).unwrap();
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].bid, 1.05000);
        assert_eq!(ticks[0].ask, 1.05012);
    }

    #[test]
    fn reads_headerless_histdata() {
        let csv = "20261201 000000123,1.0500,1.0501,0\n20261201 000001000,1.0502,1.0503,0\n";
        let ticks = read_ticks(Cursor::new(csv)).unwrap();
        assert_eq!(ticks[1].ask, 1.0503);
    }

    #[test]
    fn reads_split_date_time_and_semicolons() {
        let csv = "Date;Time;Bid;Ask\n2026.12.01;10:00:00;1.2;1.2002\n";
        let ticks = read_ticks(Cursor::new(csv)).unwrap();
        assert_eq!(ticks[0].time, t("2026-12-01 10:00:00"));
    }

    #[test]
    fn reports_bad_rows_with_line_numbers() {
        let err = read_ticks(Cursor::new(
            "time,bid,ask\n2026-12-01 10:00:00,1.1,1.2\n2026-12-01 10:00:01,1.3,1.2\n",
        ))
        .unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.message.contains("below bid"));
        assert!(read_ticks(Cursor::new("bid,ask\n1,2\n"))
            .unwrap_err()
            .message
            .contains("no time column"));
        assert!(read_ticks(Cursor::new("time,bid,ask\nsoon,1,2\n"))
            .unwrap_err()
            .message
            .contains("unrecognised time"));
    }

    #[test]
    fn reads_metatrader_exports_with_one_sided_rows() {
        let csv = "<DATE>\t<TIME>\t<BID>\t<ASK>\t<LAST>\t<VOLUME>\t<FLAGS>\n\
                   2026.12.01\t00:00:00.000\t1.0500\t\t\t\t2\n\
                   2026.12.01\t00:00:01.000\t\t1.0502\t\t\t4\n\
                   2026.12.01\t00:00:02.000\t1.0501\n\
                   2026.12.01\t00:00:03.000\t\t\t1.0501\t5\t8\n\
                   2026.12.01\t00:00:04.000\t1.0503\t\t\t\t2\n\
                   2026.12.01\t00:00:05.000\t1.0503\t1.0506\t\t\t6\n";
        let ticks = read_ticks(Cursor::new(csv)).unwrap();
        let sides: Vec<_> = ticks.iter().map(|t| (t.bid, t.ask)).collect();
        assert_eq!(
            sides,
            [(1.0500, 1.0502), (1.0501, 1.0502), (1.0503, 1.0506)]
        );
    }

    #[test]
    fn reads_decimal_commas_outside_comma_files() {
        let csv = "time;bid;ask\n2026-12-01 10:00:00;1,0500;1,0502\n";
        let ticks = read_ticks(Cursor::new(csv)).unwrap();
        assert_eq!((ticks[0].bid, ticks[0].ask), (1.0500, 1.0502));
        assert!(read_ticks(Cursor::new("time;bid;ask\n2026-12-01 10:00:00;1.050,0;2\n")).is_err());
    }

    #[test]
    fn percentiles() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(percentile(&v, 50.0), 3.0);
        assert_eq!(percentile(&v, 95.0), 4.8);
        assert_eq!(percentile(&v, 0.0), 1.0);
        assert!(percentile(&[], 50.0).is_nan());
    }

    fn ticks(spec: &[(&str, f64)]) -> Vec<Tick> {
        spec.iter()
            .map(|(time, pips)| Tick {
                time: t(time),
                bid: 1.0,
                ask: 1.0 + pips * 0.0001,
            })
            .collect()
    }

    #[test]
    fn stats_and_time_above() {
        let tk = ticks(&[
            ("2026-12-01 10:00:00", 1.0),
            ("2026-12-01 10:00:30", 5.0),
            ("2026-12-01 10:00:40", 1.0),
            ("2026-12-01 10:01:00", 1.0),
        ]);
        let s = stats("EURUSD", &tk, 0.0001, Some(2.0)).unwrap();
        assert_eq!((s.ticks, s.min, s.median, s.max), (4, 1.0, 1.0, 5.0));
        assert_eq!(s.max_at, t("2026-12-01 10:00:30"));
        assert_eq!(s.mean, 2.0);
        // above 2 pips for 10 of 60 seconds
        assert!((s.time_above.unwrap() - 10.0 / 60.0).abs() < 1e-9);
        assert!(stats("X", &[], 0.0001, None).is_none());
    }

    #[test]
    fn hours() {
        let tk = ticks(&[
            ("2026-12-01 21:59:00", 1.0),
            ("2026-12-01 22:00:00", 6.0),
            ("2026-12-01 22:05:00", 4.0),
        ]);
        let h = by_hour(&tk, 0.0001);
        assert_eq!(h.len(), 2);
        assert_eq!(
            (h[1].hour, h[1].ticks, h[1].median, h[1].max),
            (22, 2, 5.0, 6.0)
        );
    }

    #[test]
    fn episode_detection() {
        let tk = ticks(&[
            ("2026-12-01 13:29:50", 1.0),
            ("2026-12-01 13:30:00", 4.0),
            ("2026-12-01 13:30:20", 7.5),
            ("2026-12-01 13:31:00", 1.2),
            ("2026-12-01 14:00:00", 3.0),
            ("2026-12-01 14:00:01", 1.0),
            ("2026-12-01 22:00:00", 9.0),
        ]);
        let eps = episodes(&tk, 0.0001, 2.0, 0.0);
        assert_eq!(eps.len(), 3);
        assert_eq!(
            (
                eps[0].start,
                eps[0].end,
                eps[0].seconds,
                eps[0].peak,
                eps[0].ticks
            ),
            (
                t("2026-12-01 13:30:00"),
                t("2026-12-01 13:31:00"),
                60.0,
                7.5,
                2
            )
        );
        assert_eq!(
            eps[2].seconds, 0.0,
            "an episode still open at the end of the data has no length yet"
        );
        assert_eq!(
            episodes(&tk, 0.0001, 2.0, 5.0).len(),
            1,
            "short blips are dropped"
        );
    }

    #[test]
    fn a_weekend_is_not_a_wide_spread() {
        let tk = ticks(&[
            ("2026-12-04 21:58:00", 1.0),
            ("2026-12-04 21:59:00", 9.0),
            ("2026-12-04 21:59:30", 9.0),
            ("2026-12-06 22:00:00", 1.0),
            ("2026-12-06 22:01:00", 1.0),
        ]);
        let eps = episodes(&tk, 0.0001, 2.0, 0.0);
        assert_eq!((eps.len(), eps[0].seconds), (1, 30.0));
        let share = stats("EURUSD", &tk, 0.0001, Some(2.0))
            .unwrap()
            .time_above
            .unwrap();
        assert!((share - 30.0 / 150.0).abs() < 1e-9, "{share}");
    }

    #[test]
    fn date_filter() {
        let tk = ticks(&[
            ("2026-11-30 23:59:59", 1.0),
            ("2026-12-01 00:00:00", 1.0),
            ("2026-12-02 12:00:00", 1.0),
        ]);
        let d = |s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
        assert_eq!(filter_dates(tk.clone(), d("2026-12-01"), None).len(), 2);
        assert_eq!(filter_dates(tk, d("2026-12-01"), d("2026-12-01")).len(), 1);
    }
}

#[cfg(test)]
mod local_time_export {
    use super::*;

    #[test]
    fn the_written_offset_is_taken_off() {
        let text = "Local time,Ask,Bid\n01.12.2026 09:00:11.276 GMT+0200,1.05245,1.05233\n";
        let ticks = read_ticks(text.as_bytes()).unwrap();
        assert_eq!(
            ticks[0].time,
            parse_time("2026-12-01 07:00:11.276").unwrap()
        );
        assert_eq!(
            parse_time("01.12.2026 23:00:00.000 GMT-0500"),
            parse_time("2026-12-02 04:00:00")
        );
    }
}

#[cfg(test)]
mod broker_clock {
    use super::*;

    #[test]
    fn only_times_without_a_zone_are_moved() {
        let ahead = TimeDelta::hours(2);
        let text = "time,bid,ask\n2026.12.01 09:00:00,1.1,1.2\n2026-12-01T09:00:00+00:00,1.1,1.2\n";
        let ticks = read_ticks_ahead(text.as_bytes(), ahead).unwrap();
        assert_eq!(ticks[0].time, parse_time("2026-12-01 07:00:00").unwrap());
        assert_eq!(ticks[1].time, parse_time("2026-12-01 09:00:00").unwrap());
        assert_eq!(
            parse_time_ahead("2026-12-01 09:00:00Z", ahead),
            parse_time("2026-12-01 09:00:00")
        );
    }
}

#[cfg(test)]
mod broker_suffixes {
    use super::*;

    #[test]
    fn pip_size_ignores_the_suffix() {
        for symbol in ["USDJPYm", "usdjpy-ecn", "EURJPY_i", "EURHUF", "SILVER"] {
            assert_eq!(pip_size(symbol), 0.01, "{symbol}");
        }
        assert_eq!(pip_size("GOLD"), 0.1);
        assert_eq!(pip_size("EURUSDm"), 0.0001);
        assert_eq!(
            symbol_from_filename("USDJPYm_2026.csv").as_deref(),
            Some("USDJPY")
        );
    }
}

#[cfg(test)]
mod more_currencies {
    use super::*;

    #[test]
    fn baht_shekel_and_leu_pairs_are_known() {
        for name in ["USDTHB_2026.csv", "USDILS.csv", "eurron_ticks.csv"] {
            assert!(symbol_from_filename(name).is_some(), "{name}");
        }
        assert_eq!(pip_size("USDTHB"), 0.01);
        assert_eq!(pip_size("USDILS"), 0.0001);
    }
}

#[cfg(test)]
mod quote_sizes {
    use super::*;

    #[test]
    fn a_size_column_is_not_a_price() {
        let text = "time,bid_size,bid,askQty,ask\n2026-12-01 09:00:00,100000,1.05,200000,1.0502\n";
        let ticks = read_ticks(text.as_bytes()).unwrap();
        assert_eq!((ticks[0].bid, ticks[0].ask), (1.05, 1.0502));
    }
}

#[cfg(test)]
mod jforex_headers {
    use super::*;

    fn first_time(header: &str, time: &str) -> DateTime<Utc> {
        let text = format!("{header},Ask,Bid\n{time},1.0502,1.05\n");
        let ticks = read_ticks_ahead(text.as_bytes(), TimeDelta::hours(5)).unwrap();
        ticks[0].time
    }

    #[test]
    fn the_zone_in_the_header_is_used() {
        for (header, written, utc) in [
            (
                "Time (UTC)",
                "2026.12.01 09:00:00.123",
                "2026-12-01 09:00:00.123",
            ),
            ("Time (EET)", "2026.12.01 09:00:00", "2026-12-01 07:00:00"),
            ("Time (EET)", "2026.07.01 09:00:00", "2026-07-01 06:00:00"),
            // Summer time starts on 29 March and ends on 25 October in 2026.
            ("Time (EET)", "2026.03.29 02:59:00", "2026-03-29 00:59:00"),
            ("Time (EET)", "2026.03.29 04:00:00", "2026-03-29 01:00:00"),
            ("Time (EET)", "2026.10.25 05:00:00", "2026-10-25 03:00:00"),
        ] {
            assert_eq!(
                first_time(header, written),
                parse_time(utc).unwrap(),
                "{written}"
            );
        }
    }
}

#[cfg(test)]
mod more_times {
    use super::parse_time;

    #[test]
    fn offsets_without_a_colon_and_fractional_unix_seconds() {
        let same = |a: &str, b: &str| {
            assert!(parse_time(a).is_some(), "{a}");
            assert_eq!(parse_time(a), parse_time(b), "{a}");
        };
        same("2026-12-01T10:00:00+0200", "2026-12-01 08:00:00");
        same("2026-12-01 10:00:00.5-05", "2026-12-01 15:00:00.5");
        same("1700000000.123", "1700000000123");
        assert!(parse_time("1.5").is_none());
    }
}
