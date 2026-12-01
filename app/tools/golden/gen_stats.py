"""Golden vectors for bridge-core::stats, generated from pc/latency.py.

    python -I tools/golden/gen_stats.py [--check]      (from app/)

Writes app/crates/bridge-core/tests/golden/stats.json: `summarize`, `estimate_ms`, `format_gap`,
`format_line` and `format_summary` for synthetic windows, with and without STATS, back-off and bad
writes. The Rust test compares the strings exactly. Floats are IEEE-754 bit patterns (u64).

The cases include exact ties at the printed digit (0.125 ms at two digits, a 1.25 ms sniff interval at
one digit, 12.5 pads per second at zero digits, t = 2.5 s) because Python's `%` formatting rounds them
half to even, and Python 3.12's `sum()` is compensated: the Rust port must do both.
"""
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import golden_common as gc  # noqa: E402  (adds <repo>/pc to sys.path)

import latency  # noqa: E402
import protocol  # noqa: E402

OUT = gc.CRATES / "bridge-core" / "tests" / "golden" / "stats.json"


def fbits(values):
    return [gc.bits(v) for v in values]


def opt_bits(v):
    return None if v is None else gc.bits(v)


def rand_window(rnd, n):
    """Seconds: intervals near 4 ms, pc time 20 to 300 us with the odd outlier, rtt around 1.2 ms."""
    iv = [rnd.randrange(3000, 5200) * 1e-6 for _ in range(n)]
    pr = [rnd.randrange(20, 300) * 1e-6 for _ in range(n)]
    if n > 5:
        pr[rnd.randrange(n)] = rnd.randrange(300, 4000) * 1e-6
    rt = [rnd.randrange(900, 2600) * 1e-6 for _ in range(rnd.randrange(0, 12))]
    return iv, pr, rt


def rand_stats(rnd, tie=False):
    gap = [1, 4, 8, 15, 100][rnd.randrange(5)]
    eff = gap if rnd.randrange(3) else min(65535, gap + rnd.randrange(1, 40))
    slots = rnd.randrange(0, 41) if tie else rnd.randrange(0, 65536) if rnd.randrange(8) == 0 else rnd.randrange(0, 60)
    us = [125, 375, 625, 875, 1250, 2375][rnd.randrange(6)] if tie else rnd.randrange(0, 5000)
    return protocol.Stats(accepted=rnd.randrange(0, 400), refused=rnd.randrange(0, 20), inputs=rnd.randrange(0, 400),
                          wait_avg_us=us, wait_max_us=rnd.randrange(0, 65536) if rnd.randrange(10) == 0 else us + rnd.randrange(0, 3000),
                          enq_avg_us=rnd.randrange(0, 5000) if not tie else us, enq_max_us=rnd.randrange(0, 9000),
                          sniff_slots=slots, gap_ms=gap, mode=rnd.randrange(2), gyro=rnd.randrange(3),
                          allow_sniff=rnd.randrange(2), eff_gap_ms=eff)


def stats_row(s):
    return list(s)


def build_summarize(rnd):
    rows = []
    cases = [[], [0.001], [1.0, 2.0, 3.0, 4.0], [float(i) for i in range(100)], [0.1] * 10, [0.1] * 250,
             [1e-4, 1e-4, 1e-4, 3e-4], [5e-4] * 7, [1e100, 1.0, -1e100], [0.0, 0.0], [2e-3, 1e-3]]
    for n in (2, 3, 7, 33, 100, 101, 250):
        cases.append([rnd.randrange(1, 30000) * 1e-6 for _ in range(n)])
    for _ in range(14):
        cases.append([rnd.randrange(1, 30000) * 1e-6 for _ in range(rnd.randrange(1, 60))])
    for values in cases:
        for percentile in (True, False):
            s = latency.summarize(values, percentile)
            out = None if s is None else [s["n"], gc.bits(s["mean"]), gc.bits(s["sd"]), gc.bits(s["min"]),
                                          gc.bits(s["max"]), opt_bits(s.get("p99"))]
            rows.append([fbits(values), percentile, out])
    return rows


def build_estimate(rnd):
    rows = []
    for i in range(48):
        proc = None if i % 7 == 1 else rnd.randrange(10, 400) * 1e-6
        rtt = None if i % 9 == 2 else rnd.randrange(700, 3000) * 1e-6
        esp = None if i % 11 == 3 else rand_stats(rnd)
        rows.append([opt_bits(proc), opt_bits(rtt), None if esp is None else stats_row(esp),
                     opt_bits(latency.estimate_ms(proc, rtt, esp))])
    return rows


def build_gap():
    rows = []
    for gap, eff, backed in [(8, None, None), (8, 32, None), (8, 8, None), (8, None, True), (8, 8, True),
                             (8, 32, False), (1, 100, None), (100, 1, None), (0, 0, None), (65535, 65535, None)]:
        rows.append([gap, eff, backed, latency.format_gap(gap, eff, backed)])
    return rows


def window(iv, pr, rt, bad=0):
    return latency.Window(intervals=list(iv), proc=list(pr), rtts=list(rt), bad_writes=bad)


def build_lines(rnd):
    rows = []

    def add(t, dt, iv, pr, rt, bad, esp):
        line = latency.format_line(t, dt, window(iv, pr, rt, bad), esp)
        rows.append([gc.bits(t), gc.bits(dt), fbits(iv), fbits(pr), fbits(rt), bad,
                     None if esp is None else stats_row(esp), line])

    # exact ties at the printed digit
    iv = [0.004] * 25
    add(2.5, 2.0, iv, [0.000125] * 25, [0.000125, 0.000375], 0, rand_stats(rnd, tie=True))     # 12.5 pads/s, t = 2.5
    add(3.5, 2.0, iv, [0.000375] * 25, [0.00125], 0, rand_stats(rnd, tie=True))
    add(0.5, 1.0, iv, [0.0000625] * 25, [], 0, None)
    add(1.5, 0.5, [0.004, 0.0045], [0.0001, 0.0001], [0.001, 0.0015], 2, None)
    for sl in range(0, 41):
        s = rand_stats(rnd)._replace(sniff_slots=sl)
        add(7.0, 1.0, iv, [0.0002] * 25, [0.001], 0, s)
    # random windows
    for i in range(30):
        n = [0, 1, 2, 10, 60, 250][rnd.randrange(6)] if i % 3 == 0 else rnd.randrange(3, 60)
        ivs, prs, rts = rand_window(rnd, n)
        if n == 0:
            ivs, prs = [], []
        esp = None if i % 4 == 0 else rand_stats(rnd, tie=bool(i % 5 == 0))
        add(float(rnd.randrange(0, 300)) + rnd.randrange(0, 4) * 0.25, 1.0 + rnd.randrange(-3, 8) * 0.01,
            ivs, prs, rts if i % 6 else [], rnd.randrange(0, 3) if i % 7 == 0 else 0, esp)
    # no intervals but a pc time (the first report of a run), tiny dt
    add(1.0, 0.0, [], [0.0002], [], 0, None)
    return rows


def build_summaries(rnd):
    rows = []

    def run(ops, seconds):
        st = latency.LatencyStats()
        enc = []
        for op in ops:
            kind = op[0]
            if kind == "r":
                st.record_report(op[1], op[2])
                enc.append(["r", opt_bits(op[1]), gc.bits(op[2])])
            elif kind == "t":
                st.record_rtt(op[1])
                enc.append(["t", gc.bits(op[1])])
            elif kind == "e":
                st.record_esp(op[1], op[2])
                enc.append(["e", stats_row(op[1]), gc.bits(op[2])])
            elif kind == "b":
                st.bad_writes += op[1]
                enc.append(["b", op[1]])
            else:
                st.take()
                enc.append(["take"])
        st.take()
        enc.append(["take"])
        rows.append([enc, gc.bits(seconds), latency.format_summary(st, seconds)])

    esp = rand_stats(rnd)._replace(refused=2, eff_gap_ms=0)
    esp = esp._replace(eff_gap_ms=esp.gap_ms)
    run([], 1.0)                                                      # nothing recorded
    run([("r", None, 0.0001)], 1.0)                                   # one report only
    run([("r", None, 0.0002)] + [("r", 0.004, 0.0002)] * 99 + [("t", 0.001), ("t", 0.003),
                                                               ("e", esp, 1.0), ("e", esp._replace(refused=1, wait_max_us=5000), 2.0)], 10.0)
    run([("r", None, 0.0002), ("t", 0.001), ("e", esp, 1.0), ("e", esp._replace(eff_gap_ms=esp.gap_ms + 24), 2.0),
         ("e", esp._replace(eff_gap_ms=esp.gap_ms + 8), 3.0), ("e", esp, 4.0)], 4.0)                 # back-off
    run([("r", None, 0.0001), ("b", 2), ("take",), ("b", 1)], 1.0)                                   # bad writes
    run([("r", None, 0.0001), ("t", 0.001)], 2.5)                                                     # PONG, no STATS
    run([("e", esp, 1.0)], 0.5)                                                                       # STATS, no reports
    big = esp._replace(refused=60000)
    run([("r", None, 0.0003), ("t", 0.0012)] + [("e", big, float(i)) for i in range(40)], 40.0)       # refused sum passes u16
    run([("r", None, 0.0003), ("t", 0.0012)] + [("e", esp._replace(accepted=i, inputs=300 - i, wait_avg_us=i * 3,
                                                                    enq_avg_us=i * 7), float(i)) for i in range(7)], 7.0)
    for i in range(14):
        ops = []
        for _ in range(rnd.randrange(1, 4)):
            for k in range(rnd.randrange(1, 60)):
                ops.append(("r", None if k == 0 and rnd.randrange(2) else rnd.randrange(3000, 5200) * 1e-6,
                            rnd.randrange(20, 400) * 1e-6))
            for _ in range(rnd.randrange(0, 8)):
                ops.append(("t", rnd.randrange(900, 2600) * 1e-6))
            for j in range(rnd.randrange(0, 6)):
                ops.append(("e", rand_stats(rnd, tie=bool(i % 3 == 0)), float(j)))
            if rnd.randrange(3) == 0:
                ops.append(("b", rnd.randrange(1, 4)))
            ops.append(("take",))
        run(ops, [1.0, 2.5, 10.0, 30.0, 59.5, 60.0, 0.0][rnd.randrange(7)])
    return rows


def build():
    rnd = random.Random(20241204)
    return {
        "consts": {"stats_fresh_bits": gc.bits(latency.STATS_FRESH), "not_included": latency.NOT_INCLUDED,
                   "est_note": latency.EST_NOTE, "header": latency.header()},
        "summarize": build_summarize(rnd),
        "estimate": build_estimate(rnd),
        "format_gap": build_gap(),
        "lines": build_lines(rnd),
        "summaries": build_summaries(rnd),
    }


if __name__ == "__main__":
    gc.main("stats.json", OUT, build)
