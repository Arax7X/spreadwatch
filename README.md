# SpreadWatch

![Rust CI](https://github.com/Arax7X/spreadwatch/actions/workflows/rust.yml/badge.svg)

SpreadWatch is an original Rust CLI for recording forex bid/ask observations and detecting wide spreads.

## Features

- Records timestamped JSON Lines observations locally
- Calculates spreads in pipettes
- Supports per-observation threshold alerts
- Filters latest and summary results by symbol
- Provides JSON output for scripts and dashboards

## Usage

```bash
cargo run -- record --symbol EURUSD --bid 1.1000 --ask 1.1002
cargo run -- record --symbol EURUSD --bid 1.1000 --ask 1.1011 --threshold 8
cargo run -- latest --symbol EURUSD
cargo run -- summary --symbol EURUSD --limit 100
cargo run -- --json summary
```

For a 4-decimal forex pair, one pipette is represented by `0.0001`. A spread of 2 pipettes means the ask is 0.0002 above the bid.

## Development

```bash
cargo test
cargo fmt --check
cargo clippy -- -D warnings
```
