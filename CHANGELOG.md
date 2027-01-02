# Changelog

## Unreleased

- Time columns headed `date_time`, `time_utc`, `UTC time`, `Date Time` or `UTC` are found.
- Times with an offset written as `+0200`, and Unix seconds with a fraction, are read.
- UTF-16 files, as MetaTrader and Excel can save them, are read.
- Cutting the output short, as with `| head`, no longer ends in a panic.
- A file whose symbol column names two instruments is refused instead of being measured with one pip size, and the column is used to tell the instrument.
- --weekdays limits a report to some days, such as mon-fri.
- Dukascopy JForex exports headed `Time (UTC)` or `Time (EET)` are read, with EET summer time taken into account.
- A quote size column such as `bid_size` placed before the price is no longer read as the price.
- TrueFX tick files are read.
- `compare` command shows several files side by side, such as one export from each broker.
- A spread exactly at the `--threshold` limit is no longer counted as above it on some prices.
- Broker symbols such as `USDJPYm` get the right pip size; before, yen spreads were 100 times too large.
- `--utc-offset` converts broker server time or HistData time to UTC.
- Files named for different instruments are refused instead of being mixed with one pip size.
- Dukascopy exports in local time (`GMT+0200` after each time) are read.
- Semicolon and tab files may write prices with a decimal comma, such as `1,0500`.
- A weekend or other market closure no longer counts as time with a wide spread.
- MetaTrader 5 tick exports are read, including rows where only the bid or the ask changed.
- `days` command.
- `by_weekday` gives the spread for each day of the week.

## 0.2.0 - 2026-12-26

SpreadWatch now analyses tick data files instead of quotes typed in by hand.

### Added
- `stats`: percentiles (median, p95, p99), mean, min, max with its time, and the share of time above a threshold.
- `hours`: spread by UTC hour of day.
- `episodes`: stretches where the spread stayed above a limit, widest first.
- Reads Dukascopy, HistData and generic CSV tick files, finding columns by header name.
- Correct pip sizes for JPY pairs, gold and silver, with a `--pip` override.
- Date filters, several input files, and JSON output.
- A sample day of EURUSD ticks for trying it out.

### Fixed
- Spreads were labelled "pipettes" but calculated in pips, and JPY pairs and metals came out 100× too large.

### Removed
- `record`, `latest` and `summary`, which needed every quote typed in by hand.

## 0.1.0

- Manual quote recording with a threshold alert.
