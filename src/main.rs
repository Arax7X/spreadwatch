/// `println!`, except that a reader that stops early, as `head` does, ends the
/// program quietly instead of with a panic.
macro_rules! println {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        if let Err(error) = writeln!(std::io::stdout(), $($arg)*) {
            if error.kind() == std::io::ErrorKind::BrokenPipe {
                std::process::exit(141);
            }
            panic!("failed printing to stdout: {error}");
        }
    }};
}

use chrono::{Datelike, NaiveDate, TimeDelta, Timelike};
use clap::{Args, Parser, Subcommand};
use spreadwatch::{
    by_hour, by_weekday, episodes, filter_dates, normalize_symbol, pip_size, read_ticks_named,
    stats, symbol_from_filename, Stats, Tick,
};
use std::fs::File;
use std::io::{BufReader, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "spreadwatch", version)]
#[command(about = "Analyse forex and metals spreads from tick data")]
struct Cli {
    /// Print JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Spread summary: median, mean, 95th/99th percentile, widest spread
    Stats {
        #[command(flatten)]
        input: Input,
        /// Also report the share of time above this many pips
        #[arg(long)]
        threshold: Option<f64>,
    },
    /// Spread by hour of day (UTC)
    Hours {
        #[command(flatten)]
        input: Input,
        /// Print CSV for spreadsheets
        #[arg(long, conflicts_with = "json")]
        csv: bool,
    },
    /// Spread by weekday (UTC)
    Days {
        #[command(flatten)]
        input: Input,
    },
    /// Compare files side by side, such as one export from each broker
    Compare {
        #[command(flatten)]
        input: Input,
        /// Also report the share of time above this many pips
        #[arg(long)]
        threshold: Option<f64>,
    },
    /// List stretches where the spread stayed above a limit
    Episodes {
        #[command(flatten)]
        input: Input,
        /// Limit in pips
        #[arg(long)]
        threshold: f64,
        /// Ignore episodes shorter than this many seconds
        #[arg(long, default_value_t = 0.0)]
        min_seconds: f64,
        /// Show at most this many, widest first
        #[arg(long, default_value_t = 20)]
        top: usize,
    },
}

#[derive(Args, Clone)]
struct Input {
    /// Tick CSV files (Dukascopy, HistData or any file with time, bid and ask columns)
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Instrument, e.g. EURUSD (default: guessed from the file name)
    #[arg(short, long)]
    symbol: Option<String>,
    /// Pip size override, e.g. 0.01 for a broker that quotes gold that way
    #[arg(long)]
    pip: Option<f64>,
    /// Hours the file's clock is ahead of UTC, such as 2 for many MetaTrader
    /// brokers or -5 for HistData. Times that say their own zone are not moved
    #[arg(long, value_name = "HOURS", value_parser = utc_offset, allow_hyphen_values = true)]
    utc_offset: Option<TimeDelta>,
    /// First day to include (YYYY-MM-DD, UTC)
    #[arg(long)]
    from: Option<NaiveDate>,
    /// Last day to include (YYYY-MM-DD, UTC)
    #[arg(long)]
    to: Option<NaiveDate>,
    /// Hours of the day to include (UTC), such as 7-16 for London
    #[arg(long, value_parser = hour_range)]
    hours: Option<(u32, u32)>,
    /// Days of the week to include (UTC), such as mon-fri
    #[arg(long, value_parser = weekday_range)]
    weekdays: Option<(u32, u32)>,
}

fn utc_offset(text: &str) -> Result<TimeDelta, String> {
    match text.parse::<f64>() {
        Ok(hours) if (-14.0..=14.0).contains(&hours) => {
            Ok(TimeDelta::minutes((hours * 60.0).round() as i64))
        }
        _ => Err("use hours from -14 to 14, such as 2 or -5".into()),
    }
}

/// "7-16" is 07:00 up to 16:00; "22-2" runs past midnight.
fn hour_range(text: &str) -> Result<(u32, u32), String> {
    let parsed = text
        .split_once('-')
        .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
    match parsed {
        Some((from, to)) if from < 24 && to <= 24 && from != to => Ok((from, to)),
        _ => Err("use two hours such as 7-16".into()),
    }
}

/// "mon-fri" includes both ends; "sun-thu" runs past the end of the week.
fn weekday_range(text: &str) -> Result<(u32, u32), String> {
    let day = |name: &str| {
        name.parse::<chrono::Weekday>()
            .ok()
            .map(|d| d.num_days_from_monday())
    };
    text.split_once('-')
        .and_then(|(a, b)| Some((day(a)?, day(b)?)))
        .ok_or_else(|| "use two days such as mon-fri".into())
}

fn on_weekdays(day: u32, (from, to): (u32, u32)) -> bool {
    if from <= to {
        day >= from && day <= to
    } else {
        day >= from || day <= to
    }
}

struct Loaded {
    symbol: String,
    pip: f64,
    ticks: Vec<Tick>,
}

/// The ticks of one file, and the instrument its rows or else its name mention.
struct FileTicks {
    ticks: Vec<Tick>,
    symbol: Option<String>,
}

fn read_file(path: &Path, input: &Input) -> Result<FileTicks, String> {
    let file = File::open(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    let ahead = input.utc_offset.unwrap_or_default();
    let (ticks, symbol) = read_ticks_named(BufReader::new(file), ahead)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let symbol = symbol.or_else(|| {
        path.file_name()
            .and_then(|n| symbol_from_filename(&n.to_string_lossy()))
    });
    Ok(FileTicks { ticks, symbol })
}

/// The one instrument the files mention. Mixing two would make every number wrong.
fn pick_symbol<'a>(
    asked: Option<&str>,
    mentioned: impl Iterator<Item = &'a Option<String>>,
) -> Result<String, String> {
    if let Some(s) = asked {
        return Ok(normalize_symbol(s));
    }
    let mut found: Vec<&String> = mentioned.flatten().collect();
    found.sort();
    found.dedup();
    match found[..] {
        [] => Err(
            "Couldn't tell the instrument from the file name; add --symbol, e.g. --symbol EURUSD."
                .into(),
        ),
        [one] => Ok(one.clone()),
        _ => Err(format!(
            "The files are for different instruments ({}); run one instrument at a time.",
            found
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn load(input: &Input) -> Result<Loaded, String> {
    let read = input
        .files
        .iter()
        .map(|f| read_file(f, input))
        .collect::<Result<Vec<_>, _>>()?;
    let symbol = pick_symbol(input.symbol.as_deref(), read.iter().map(|f| &f.symbol))?;
    let ticks = read.into_iter().flat_map(|f| f.ticks).collect();
    select(input, symbol, ticks)
}

/// The ticks the dates and hours ask for, with the pip size to measure them.
fn select(input: &Input, symbol: String, mut ticks: Vec<Tick>) -> Result<Loaded, String> {
    let pip = match input.pip {
        Some(p) if p > 0.0 && p.is_finite() => p,
        Some(_) => return Err("--pip must be a positive number.".into()),
        None => pip_size(&symbol),
    };
    ticks.sort_by_key(|t| t.time);
    let mut ticks = filter_dates(ticks, input.from, input.to);
    if let Some((from, to)) = input.hours {
        ticks.retain(|t| {
            let hour = t.time.hour();
            if from < to {
                hour >= from && hour < to
            } else {
                hour >= from || hour < to
            }
        });
    }
    if let Some(range) = input.weekdays {
        ticks.retain(|t| on_weekdays(t.time.weekday().num_days_from_monday(), range));
    }
    if ticks.is_empty() {
        return Err("No ticks in the chosen files and dates.".into());
    }
    Ok(Loaded { symbol, pip, ticks })
}

#[derive(serde::Serialize)]
struct Source {
    file: String,
    #[serde(flatten)]
    stats: Stats,
}

/// Each file on its own, with the same instrument and filters.
fn load_each(input: &Input, threshold: Option<f64>) -> Result<Vec<Source>, String> {
    if input.files.len() < 2 {
        return Err("Give at least two files to compare.".into());
    }
    let read = input
        .files
        .iter()
        .map(|f| read_file(f, input))
        .collect::<Result<Vec<_>, _>>()?;
    let symbol = pick_symbol(input.symbol.as_deref(), read.iter().map(|f| &f.symbol))?;
    input
        .files
        .iter()
        .zip(read)
        .map(|(file, read)| {
            let name = file.display().to_string();
            let l =
                select(input, symbol.clone(), read.ticks).map_err(|e| format!("{name}: {e}"))?;
            Ok(Source {
                stats: stats(&l.symbol, &l.ticks, l.pip, threshold).expect("ticks are not empty"),
                file: name,
            })
        })
        .collect()
}

fn cmd_compare(sources: &[Source], threshold: Option<f64>, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(&sources).unwrap());
        return;
    }
    let width = sources
        .iter()
        .map(|s| s.file.chars().count())
        .max()
        .unwrap_or(0)
        .max(4);
    let lowest = sources
        .iter()
        .map(|s| s.stats.median)
        .fold(f64::INFINITY, f64::min);
    println!(
        "{}  spread in pips by file\n",
        bold(&sources[0].stats.symbol)
    );
    let above_head = threshold.map_or(String::new(), |t| format!("  {:>9}", format!(">{t} pips")));
    println!(
        "  {:width$}  median   mean    p95    p99    max{above_head}   ticks  from (UTC)        to (UTC)",
        "file"
    );
    for s in sources {
        let v = &s.stats;
        let above = v
            .time_above
            .map_or(String::new(), |a| format!("  {:>8.1}%", a * 100.0));
        let mark = if v.median == lowest {
            "  ← lowest median"
        } else {
            ""
        };
        println!(
            "  {:width$}  {:>6.2} {:>6.2} {:>6.2} {:>6.2} {:>6.2}{above}  {:>6}  {}  {}{mark}",
            s.file,
            v.median,
            v.mean,
            v.p95,
            v.p99,
            v.max,
            thousands(v.ticks),
            v.from.format("%Y-%m-%d %H:%M"),
            v.to.format("%Y-%m-%d %H:%M"),
        );
    }
    let start = sources.iter().map(|s| s.stats.from).max();
    let end = sources.iter().map(|s| s.stats.to).min();
    if start > end {
        println!("\n  These files do not cover the same time, so the difference may be the market, not the source.");
    }
}

fn bold(s: &str) -> String {
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        format!("\x1b[1m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.command {
        Commands::Stats { input, threshold } => {
            load(input).map(|l| cmd_stats(&l, *threshold, cli.json))
        }
        Commands::Hours { input, csv } => load(input).map(|l| {
            if *csv {
                println!("hour,median,p95,max,ticks");
                for h in by_hour(&l.ticks, l.pip) {
                    println!(
                        "{},{:.2},{:.2},{:.2},{}",
                        h.hour, h.median, h.p95, h.max, h.ticks
                    );
                }
            } else {
                cmd_hours(&l, cli.json)
            }
        }),
        Commands::Days { input } => load(input).map(|l| cmd_days(&l, cli.json)),
        Commands::Compare { input, threshold } => {
            load_each(input, *threshold).map(|s| cmd_compare(&s, *threshold, cli.json))
        }
        Commands::Episodes {
            input,
            threshold,
            min_seconds,
            top,
        } => load(input).map(|l| cmd_episodes(&l, *threshold, *min_seconds, *top, cli.json)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

fn cmd_stats(l: &Loaded, threshold: Option<f64>, json: bool) {
    let s = stats(&l.symbol, &l.ticks, l.pip, threshold).expect("ticks are not empty");
    if json {
        println!("{}", serde_json::to_string_pretty(&s).unwrap());
        return;
    }
    println!(
        "{}  {} ticks  {} → {} UTC  (pip {})",
        bold(&s.symbol),
        thousands(s.ticks),
        s.from.format("%Y-%m-%d %H:%M"),
        s.to.format("%Y-%m-%d %H:%M"),
        s.pip_size
    );
    println!("  Spread in pips: min {:.2} · median {:.2} · mean {:.2} · p95 {:.2} · p99 {:.2} · max {:.2}", s.min, s.median, s.mean, s.p95, s.p99, s.max);
    println!("  Widest at {}", s.max_at.format("%Y-%m-%d %H:%M:%S"));
    if let (Some(limit), Some(share)) = (threshold, s.time_above) {
        println!("  Above {limit} pips {:.1}% of the time", share * 100.0);
    }
}

fn cmd_hours(l: &Loaded, json: bool) {
    let hours = by_hour(&l.ticks, l.pip);
    if json {
        println!("{}", serde_json::to_string_pretty(&hours).unwrap());
        return;
    }
    let widest = hours
        .iter()
        .map(|h| h.median)
        .fold(0.0, f64::max)
        .max(f64::EPSILON);
    let worst = hours
        .iter()
        .max_by(|a, b| a.p95.total_cmp(&b.p95).then(a.max.total_cmp(&b.max)))
        .map(|h| h.hour);
    println!("{}  spread in pips by hour (UTC)\n", bold(&l.symbol));
    println!("  hour  median    p95    max  ticks");
    for h in &hours {
        let bar = "█".repeat(((h.median / widest) * 24.0).round() as usize);
        let mark = if Some(h.hour) == worst {
            "  ← widest (p95)"
        } else {
            ""
        };
        println!(
            "  {:02}:00 {:>6.2} {:>6.2} {:>6.2} {:>6}  {bar}{mark}",
            h.hour,
            h.median,
            h.p95,
            h.max,
            thousands(h.ticks)
        );
    }
}

fn cmd_days(l: &Loaded, json: bool) {
    let days = by_weekday(&l.ticks, l.pip);
    if json {
        println!("{}", serde_json::to_string_pretty(&days).unwrap());
        return;
    }
    println!("{}  spread in pips by weekday (UTC)\n", bold(&l.symbol));
    println!("  day  median    p95    max  ticks");
    for d in &days {
        println!(
            "  {} {:>7.2} {:>6.2} {:>6.2} {:>6}",
            d.day,
            d.median,
            d.p95,
            d.max,
            thousands(d.ticks)
        );
    }
}

fn duration(seconds: f64) -> String {
    let s = seconds.round() as i64;
    match s {
        0 => "<1s".into(),
        1..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

fn cmd_episodes(l: &Loaded, threshold: f64, min_seconds: f64, top: usize, json: bool) {
    let mut eps = episodes(&l.ticks, l.pip, threshold, min_seconds);
    let total = eps.len();
    let total_secs: f64 = eps.iter().map(|e| e.seconds).sum();
    eps.sort_by(|a, b| b.peak.total_cmp(&a.peak).then(a.start.cmp(&b.start)));
    eps.truncate(top);
    if json {
        println!("{}", serde_json::to_string_pretty(&eps).unwrap());
        return;
    }
    if total == 0 {
        println!(
            "{}  the spread never stayed above {threshold} pips.",
            bold(&l.symbol)
        );
        return;
    }
    println!(
        "{}  {total} episode(s) above {threshold} pips, {} in total. Widest first:\n",
        bold(&l.symbol),
        duration(total_secs)
    );
    println!("  start (UTC)          length    peak");
    for e in &eps {
        println!(
            "  {}  {:>8}  {:>6.2}",
            e.start.format("%Y-%m-%d %H:%M:%S"),
            duration(e.seconds),
            e.peak
        );
    }
    if total > eps.len() {
        println!(
            "\n  … and {} more (use --top to see them)",
            total - eps.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_instruments_are_not_mixed() {
        let named = |names: &[&str]| {
            names
                .iter()
                .map(|n| symbol_from_filename(n))
                .collect::<Vec<_>>()
        };
        let mixed = named(&["EURUSD.csv", "USDJPY.csv"]);
        let error = pick_symbol(None, mixed.iter()).unwrap_err();
        assert!(error.contains("EURUSD, USDJPY"));
        let same = named(&["EURUSD_mon.csv", "EURUSD_tue.csv", "more.csv"]);
        assert_eq!(pick_symbol(None, same.iter()).unwrap(), "EURUSD");
    }
}

#[cfg(test)]
mod weekdays {
    use super::*;

    #[test]
    fn ranges_include_both_ends_and_may_wrap() {
        let work = weekday_range("mon-fri").unwrap();
        assert!(on_weekdays(0, work) && on_weekdays(4, work));
        assert!(!on_weekdays(5, work) && !on_weekdays(6, work));
        let wrapped = weekday_range("sun-thu").unwrap();
        assert!(on_weekdays(6, wrapped) && on_weekdays(3, wrapped));
        assert!(!on_weekdays(4, wrapped));
        assert!(weekday_range("weekdays").is_err());
    }
}
