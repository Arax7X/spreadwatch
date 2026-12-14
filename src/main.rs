use chrono::{SecondsFormat, Utc};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
};

const HISTORY_FILE: &str = "spreadwatch.jsonl";

#[derive(Parser)]
#[command(name = "spreadwatch")]
#[command(about = "Record forex spreads and detect threshold breaches")]
struct Cli {
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Record one bid/ask observation
    Record {
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        bid: f64,
        #[arg(long)]
        ask: f64,
        /// Spread threshold in pipettes
        #[arg(long)]
        threshold: Option<f64>,
    },
    /// Show the latest observation
    Latest {
        #[arg(long)]
        symbol: Option<String>,
    },
    /// Summarize recent observations
    Summary {
        #[arg(long)]
        symbol: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
struct Observation {
    timestamp: String,
    symbol: String,
    bid: f64,
    ask: f64,
    spread_pipettes: f64,
    threshold_pipettes: Option<f64>,
    exceeded_threshold: bool,
}

fn pipettes(bid: f64, ask: f64) -> f64 {
    if bid >= 0.0 && ask >= bid {
        ((ask - bid) * 10_000.0 * 10.0).round() / 10.0
    } else {
        0.0
    }
}

fn make_observation(symbol: &str, bid: f64, ask: f64, threshold: Option<f64>) -> Observation {
    let spread = pipettes(bid, ask);
    Observation {
        timestamp: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        symbol: symbol.to_uppercase(),
        bid,
        ask,
        spread_pipettes: spread,
        threshold_pipettes: threshold,
        exceeded_threshold: threshold.is_some_and(|limit| spread > limit),
    }
}

fn append_observation(path: &Path, observation: &Observation) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("Unable to open history: {error}"))?;
    writeln!(
        file,
        "{}",
        serde_json::to_string(observation).map_err(|error| error.to_string())?
    )
    .map_err(|error| format!("Unable to write history: {error}"))
}

fn read_observations(path: &Path) -> Result<Vec<Observation>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }

    let file = File::open(path).map_err(|error| format!("Unable to read history: {error}"))?;
    let reader = BufReader::new(file);
    let mut observations = Vec::new();

    for line in reader.lines() {
        let line = line.map_err(|error| error.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        observations.push(
            serde_json::from_str(&line)
                .map_err(|error| format!("Invalid history entry: {error}"))?,
        );
    }
    Ok(observations)
}

fn matching_observations(observations: &[Observation], symbol: Option<&str>) -> Vec<Observation> {
    match symbol {
        Some(symbol) => {
            let symbol = symbol.to_uppercase();
            observations
                .iter()
                .filter(|observation| observation.symbol == symbol)
                .cloned()
                .collect()
        }
        None => observations.to_vec(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let path = Path::new(HISTORY_FILE);

    match cli.command {
        Commands::Record {
            symbol,
            bid,
            ask,
            threshold,
        } => {
            if !symbol.trim().is_empty() && bid.is_finite() && ask.is_finite() && ask >= bid {
                let observation = make_observation(&symbol, bid, ask, threshold);
                append_observation(path, &observation).map_err(std::io::Error::other)?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&observation)?);
                } else {
                    println!(
                        "{} spread: {:.1} pipettes",
                        observation.symbol, observation.spread_pipettes
                    );
                    if observation.exceeded_threshold {
                        println!("WARNING: spread exceeded the configured threshold");
                        std::process::exit(2);
                    }
                }
            } else {
                eprintln!("Invalid symbol or quote: bid and ask must be finite and ask >= bid");
                std::process::exit(1);
            }
        }
        Commands::Latest { symbol } => {
            let observations = read_observations(path).map_err(std::io::Error::other)?;
            let matching = matching_observations(&observations, symbol.as_deref());
            match matching.last() {
                Some(observation) if cli.json => {
                    println!("{}", serde_json::to_string_pretty(observation)?);
                }
                Some(observation) => {
                    println!(
                        "{} {} bid={} ask={} spread={:.1}",
                        observation.timestamp,
                        observation.symbol,
                        observation.bid,
                        observation.ask,
                        observation.spread_pipettes
                    );
                }
                None => {
                    println!("No matching observations");
                }
            }
        }
        Commands::Summary { symbol, limit } => {
            let observations = read_observations(path).map_err(std::io::Error::other)?;
            let matching = matching_observations(&observations, symbol.as_deref());
            let start = matching.len().saturating_sub(limit);
            let recent = &matching[start..];
            let count = recent.len();
            let average = if count == 0 {
                0.0
            } else {
                recent.iter().map(|item| item.spread_pipettes).sum::<f64>() / count as f64
            };
            let maximum = recent
                .iter()
                .map(|item| item.spread_pipettes)
                .fold(0.0_f64, f64::max);

            if cli.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "count": count,
                        "average_pipettes": average,
                        "maximum_pipettes": maximum
                    })
                );
            } else {
                println!("Observations: {count}");
                println!("Average spread: {average:.1} pipettes");
                println!("Maximum spread: {maximum:.1} pipettes");
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculates_spread_in_pipettes() {
        assert!((pipettes(1.1000, 1.1002) - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn rejects_invalid_spreads() {
        assert_eq!(pipettes(1.1002, 1.1000), 0.0);
    }

    #[test]
    fn detects_threshold_breach() {
        let observation = make_observation("EURUSD", 1.1000, 1.1010, Some(8.0));
        assert!(observation.exceeded_threshold);
    }

    #[test]
    fn filters_by_normalized_symbol() {
        let observations = vec![make_observation("eurusd", 1.1, 1.1001, None)];
        assert_eq!(
            matching_observations(&observations, Some("EURUSD")).len(),
            1
        );
    }
}
