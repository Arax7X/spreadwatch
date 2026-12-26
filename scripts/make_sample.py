#!/usr/bin/env python3
"""Generate examples/EURUSD_ticks_sample.csv: one made-up day of EURUSD ticks.

It is synthetic (seeded, so the file is the same every time) but shaped like
real data: tight spreads in the London and New York sessions, wider ones in
the Asian session, a spike at a 13:30 UTC news release, and the daily
widening around the 22:00 UTC rollover. Written in Dukascopy's format.
"""

import math
import random
from datetime import datetime, timedelta
from pathlib import Path

rng = random.Random(42)
out = Path(__file__).resolve().parents[1] / "examples" / "EURUSD_ticks_sample.csv"

def base_spread(t):
    h = t.hour + t.minute / 60
    if 7 <= h < 16:       # London, overlapping New York from 13:00
        return 0.55
    if 16 <= h < 21:      # New York afternoon
        return 0.75
    return 1.15           # Asian session / late evening

def extra(t):
    h = t.hour + t.minute / 60 + t.second / 3600
    bump = 0.0
    # rollover: spreads blow out from 21:58 to about 22:08
    if 21.96 <= h < 22.14:
        bump += 9.0 * math.exp(-((h - 22.01) * 60) ** 2 / 18)  + rng.uniform(1.5, 3.5)
    # 13:30 news release, settling within a couple of minutes
    if 13.5 <= h < 13.54:
        bump += 6.0 * math.exp(-(h - 13.5) * 60 / 0.6)
    return bump

price = 1.05230
t = datetime(2026, 12, 1, 0, 0, 0)
end = t + timedelta(days=1)
rows = ["Gmt time,Ask,Bid,AskVolume,BidVolume"]
while t < end:
    busy = 7 <= t.hour < 17
    t += timedelta(milliseconds=rng.randint(800, 6000 if busy else 15000))
    if t >= end:
        break
    price += rng.gauss(0, 0.000035 if busy else 0.00002)
    spread_pips = max(0.1, base_spread(t) + extra(t) + rng.gauss(0, 0.08))
    if rng.random() < 0.003:
        spread_pips += rng.uniform(1.0, 2.5)  # the odd illiquid moment
    bid = round(price, 5)
    ask = round(price + round(spread_pips, 1) * 0.0001, 5)
    rows.append(f"{t:%d.%m.%Y %H:%M:%S}.{t.microsecond // 1000:03d},{ask:.5f},{bid:.5f},{rng.uniform(0.5, 3):.2f},{rng.uniform(0.5, 3):.2f}")

out.write_text("\n".join(rows) + "\n", encoding="utf-8")
print(f"Wrote {out.name}: {len(rows) - 1} ticks")
