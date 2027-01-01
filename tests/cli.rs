use std::process::{Command, Output};

const SAMPLE: &str = "examples/EURUSD_ticks_sample.csv";

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_spreadwatch"))
        .args(args)
        .env("NO_COLOR", "1")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(args: &[&str]) -> serde_json::Value {
    let mut a = vec!["--json"];
    a.extend_from_slice(args);
    let o = run(&a);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn stats_on_the_sample_day() {
    let v = json(&["stats", SAMPLE, "--threshold", "2"]);
    assert_eq!(v["symbol"], "EURUSD", "symbol comes from the file name");
    assert_eq!(v["pip_size"], 0.0001);
    assert!(v["ticks"].as_u64().unwrap() > 10_000);
    let (median, p95, max) = (
        v["median"].as_f64().unwrap(),
        v["p95"].as_f64().unwrap(),
        v["max"].as_f64().unwrap(),
    );
    assert!(median < p95 && p95 < max);
    assert!(max > 8.0, "the rollover spike is the widest spread");
    assert!(
        v["max_at"].as_str().unwrap().starts_with("2026-12-01T22:0")
            || v["max_at"].as_str().unwrap().starts_with("2026-12-01T21:5")
    );
    let above = v["time_above"].as_f64().unwrap();
    assert!(above > 0.0 && above < 0.05);
}

#[test]
fn hours_show_rollover_as_widest() {
    let o = run(&["hours", SAMPLE]);
    let t = text(&o);
    assert!(
        t.lines()
            .any(|l| l.starts_with("  22:00") && l.ends_with("← widest (p95)")),
        "{t}"
    );
    let v = json(&["hours", SAMPLE]);
    let london = v
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["hour"] == 9)
        .unwrap()["median"]
        .as_f64()
        .unwrap();
    let asia = v
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["hour"] == 3)
        .unwrap()["median"]
        .as_f64()
        .unwrap();
    assert!(london < asia, "London is tighter than the Asian session");
}

#[test]
fn episodes_find_rollover_and_news() {
    let v = json(&[
        "episodes",
        SAMPLE,
        "--threshold",
        "2",
        "--min-seconds",
        "20",
    ]);
    let eps = v.as_array().unwrap();
    assert_eq!(eps.len(), 2, "{eps:?}");
    assert!(eps[0]["start"].as_str().unwrap().contains("T21:5"));
    assert!(eps[0]["seconds"].as_f64().unwrap() > 300.0);
    assert!(eps[1]["start"].as_str().unwrap().contains("T13:30"));
    let t = text(&run(&["episodes", SAMPLE, "--threshold", "50"]));
    assert!(t.contains("never stayed above 50 pips"));
}

#[test]
fn date_filter_and_symbol_override() {
    let v = json(&[
        "stats",
        SAMPLE,
        "--from",
        "2026-12-01",
        "--to",
        "2026-12-01",
        "--symbol",
        "eur/usd",
    ]);
    assert_eq!(v["symbol"], "EURUSD");
    let o = run(&["stats", SAMPLE, "--from", "2027-01-01"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("No ticks"));
}

#[test]
fn jpy_pairs_use_hundredths() {
    let dir = std::env::temp_dir().join(format!("spreadwatch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("ticks.csv");
    std::fs::write(
        &f,
        "time,bid,ask\n2026-12-01 10:00:00,151.200,151.215\n2026-12-01 10:00:05,151.210,151.222\n",
    )
    .unwrap();
    let missing = run(&["stats", f.to_str().unwrap()]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("add --symbol"));
    let v = json(&["stats", f.to_str().unwrap(), "--symbol", "USDJPY"]);
    assert_eq!(v["pip_size"], 0.01);
    assert_eq!(v["max"], 1.5);
    let custom = json(&[
        "stats",
        f.to_str().unwrap(),
        "--symbol",
        "USDJPY",
        "--pip",
        "0.001",
    ]);
    assert_eq!(custom["max"], 15.0);
}

#[test]
fn bad_files_report_the_line() {
    let dir = std::env::temp_dir().join(format!("spreadwatch-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("EURUSD.csv");
    std::fs::write(
        &f,
        "time,bid,ask\n2026-12-01 10:00:00,1.1,1.1001\n2026-12-01 10:00:01,abc,1.1\n",
    )
    .unwrap();
    let o = run(&["stats", f.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("line 3: bid isn't a positive number"));
}

#[test]
fn days_splits_by_weekday() {
    let v = json(&["days", SAMPLE]);
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert!(v[0]["ticks"].as_u64().unwrap() > 10_000);
}

#[test]
fn hours_filter_splits_the_day() {
    let count = |range: &str| {
        json(&["stats", SAMPLE, "--hours", range])["ticks"]
            .as_u64()
            .unwrap()
    };
    let all = json(&["stats", SAMPLE])["ticks"].as_u64().unwrap();
    assert_eq!(count("7-16") + count("16-7"), all);
    assert!(!run(&["stats", SAMPLE, "--hours", "7-7"]).status.success());
}

#[test]
fn hours_can_be_exported_as_csv() {
    let file = std::env::temp_dir().join(format!("EURUSD-{}.csv", std::process::id()));
    std::fs::write(&file, "time,bid,ask\n2026-01-05 09:00:00,1.1000,1.1001\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_spreadwatch"))
        .args([
            "hours",
            file.to_str().unwrap(),
            "--symbol",
            "EURUSD",
            "--csv",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.starts_with("hour,median,p95,max,ticks\n9,"), "{text}");
}

#[test]
fn compare_puts_each_file_on_its_own_row() {
    let dir = std::env::temp_dir().join(format!("spreadwatch-compare-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tight = dir.join("EURUSD_tight.csv");
    let wide = dir.join("EURUSD_wide.csv");
    std::fs::write(
        &tight,
        "time,bid,ask\n2026-12-01 10:00:00,1.10000,1.10005\n2026-12-01 10:00:10,1.10000,1.10005\n",
    )
    .unwrap();
    std::fs::write(
        &wide,
        "time,bid,ask\n2026-12-01 10:00:00,1.10000,1.10030\n2026-12-01 10:00:10,1.10000,1.10030\n",
    )
    .unwrap();
    let (a, b) = (tight.to_str().unwrap(), wide.to_str().unwrap());
    let v = json(&["compare", a, b, "--threshold", "2"]);
    assert_eq!(v[0]["file"], a);
    assert_eq!(v[0]["median"], 0.5);
    assert_eq!(v[0]["time_above"], 0.0);
    assert_eq!(v[1]["median"], 3.0);
    assert_eq!(v[1]["time_above"], 1.0);
    let shown = text(&run(&["compare", a, b]));
    let lowest: Vec<&str> = shown.lines().filter(|l| l.ends_with("median")).collect();
    assert!(
        lowest.iter().any(|l| l.contains(a) && l.contains("lowest")),
        "{shown}"
    );
    assert!(!shown.contains("same time"), "{shown}");
    assert!(
        !run(&["compare", a]).status.success(),
        "one file is not a comparison"
    );
    let later = run(&["compare", a, b, "--from", "2027-01-01"]);
    assert!(String::from_utf8_lossy(&later.stderr).contains(a));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_symbol_column_says_what_the_instrument_is() {
    let dir = std::env::temp_dir().join(format!("spreadwatch-symbols-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |name: &str, rows: &str| {
        let file = dir.join(name);
        std::fs::write(&file, format!("Time,Symbol,Bid,Ask\n{rows}")).unwrap();
        std::process::Command::new(env!("CARGO_BIN_EXE_spreadwatch"))
            .arg("stats")
            .arg(&file)
            .output()
            .unwrap()
    };
    let mixed = run(
        "EURUSD.csv",
        "2026-12-01 10:00:00,EURUSD,1.1000,1.1001\n2026-12-01 10:00:01,USDJPY,150.00,150.01\n",
    );
    assert!(!mixed.status.success());
    assert!(String::from_utf8_lossy(&mixed.stderr).contains("line 3: USDJPY is mixed in"));
    // The rows know better than the file name, and a broker's suffix is no bother.
    let yen = run("export.csv", "2026-12-01 10:00:00,usdjpy.m,150.00,150.01\n");
    let text = String::from_utf8_lossy(&yen.stdout);
    assert!(
        text.starts_with("USDJPY") && text.contains("(pip 0.01)"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn utf_16_files_are_read() {
    let dir = std::env::temp_dir().join(format!("spreadwatch-utf16-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text =
        "\u{feff}<DATE>\t<TIME>\t<BID>\t<ASK>\r\n2026.12.01\t10:00:00.000\t1.1000\t1.1001\r\n";
    for (name, big) in [("EURUSD_le.csv", false), ("EURUSD_be.csv", true)] {
        let bytes: Vec<u8> = text
            .encode_utf16()
            .flat_map(|u| {
                if big {
                    u.to_be_bytes()
                } else {
                    u.to_le_bytes()
                }
            })
            .collect();
        let file = dir.join(name);
        std::fs::write(&file, bytes).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_spreadwatch"))
            .arg("stats")
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("median 1.00"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
