//! Exact checks against `tests/golden/stats.json`, a frozen fixture generated from the Python reference's
//! `latency.py` at commit `8950b84`: summaries to the bit, report lines and summaries to the character.

use bridge_core::stats::{
    estimate_ms, format_gap, format_line, format_summary, header, summarize, LatencyStats, Window,
    EST_NOTE, NOT_INCLUDED, STATS_FRESH,
};
use procon_protocol::Stats;
use serde::Deserialize;
use serde_json::Value;

const GOLDEN: &str = include_str!("golden/stats.json");

#[derive(Deserialize)]
struct Consts {
    stats_fresh_bits: u64,
    not_included: String,
    est_note: String,
    header: String,
}

/// `[n, mean bits, sd bits, min bits, max bits, p99 bits]`
type SummaryRow = (usize, u64, u64, u64, u64, Option<u64>);
type StatsRow = [u16; 13];
/// `[proc bits, rtt bits, STATS, est bits]`
type EstimateRow = (Option<u64>, Option<u64>, Option<StatsRow>, Option<u64>);
/// `[t bits, dt bits, intervals, proc, rtts, bad writes, STATS, line]`
type LineRow = (
    u64,
    u64,
    Vec<u64>,
    Vec<u64>,
    Vec<u64>,
    u64,
    Option<StatsRow>,
    String,
);

#[derive(Deserialize)]
struct Golden {
    consts: Consts,
    /// `[values bits, percentile, summary]`
    summarize: Vec<(Vec<u64>, bool, Option<SummaryRow>)>,
    estimate: Vec<EstimateRow>,
    /// `[gap, eff, backed_off, text]`
    format_gap: Vec<(u16, Option<u16>, Option<bool>, String)>,
    lines: Vec<LineRow>,
    /// `[operations, seconds bits, summary lines]`
    summaries: Vec<(Vec<Vec<Value>>, u64, Vec<String>)>,
}

fn golden() -> Golden {
    serde_json::from_str(GOLDEN).expect("stats.json parses")
}

fn floats(bits: &[u64]) -> Vec<f64> {
    bits.iter().map(|b| f64::from_bits(*b)).collect()
}

fn stats(r: &StatsRow) -> Stats {
    Stats {
        accepted: r[0],
        refused: r[1],
        inputs: r[2],
        wait_avg_us: r[3],
        wait_max_us: r[4],
        enq_avg_us: r[5],
        enq_max_us: r[6],
        sniff_slots: r[7],
        gap_ms: r[8],
        mode: r[9],
        gyro: r[10],
        allow_sniff: r[11],
        eff_gap_ms: r[12],
    }
}

fn opt_f(b: Option<u64>) -> Option<f64> {
    b.map(f64::from_bits)
}

#[test]
fn texts_are_the_python_ones() {
    let c = golden().consts;
    assert_eq!(f64::from_bits(c.stats_fresh_bits), STATS_FRESH);
    assert_eq!(c.not_included, NOT_INCLUDED);
    assert_eq!(c.est_note, EST_NOTE);
    assert_eq!(c.header, header());
}

#[test]
fn summaries_match_python_to_the_bit() {
    let g = golden();
    assert!(g.summarize.len() > 60);
    for (values, percentile, want) in &g.summarize {
        let v = floats(values);
        let got = summarize(&v, *percentile);
        match (got, want) {
            (None, None) => {}
            (Some(s), Some((n, mean, sd, min, max, p99))) => {
                assert_eq!(s.n, *n);
                assert_eq!(
                    (
                        s.mean.to_bits(),
                        s.sd.to_bits(),
                        s.min.to_bits(),
                        s.max.to_bits(),
                        s.p99.map(f64::to_bits)
                    ),
                    (*mean, *sd, *min, *max, *p99),
                    "{v:?} percentile={percentile}"
                );
            }
            (got, want) => panic!("{v:?}: rust {got:?} python {want:?}"),
        }
    }
}

#[test]
fn estimate_matches_python_to_the_bit() {
    for (proc_avg, rtt_avg, esp, want) in golden().estimate {
        let esp = esp.as_ref().map(stats);
        let got = estimate_ms(opt_f(proc_avg), opt_f(rtt_avg), esp.as_ref());
        assert_eq!(
            got.map(f64::to_bits),
            want,
            "{proc_avg:?} {rtt_avg:?} {esp:?}"
        );
    }
}

#[test]
fn gap_text_matches_python() {
    for (gap, eff, backed, want) in golden().format_gap {
        assert_eq!(
            format_gap(gap, eff, backed),
            want,
            "{gap} {eff:?} {backed:?}"
        );
    }
}

#[test]
fn report_lines_match_python_character_for_character() {
    let g = golden();
    assert!(g.lines.len() > 70);
    for (t, dt, iv, pr, rt, bad, esp, want) in &g.lines {
        let w = Window {
            intervals: floats(iv),
            proc: floats(pr),
            rtts: floats(rt),
            bad_writes: *bad,
        };
        let esp = esp.as_ref().map(stats);
        let got = format_line(f64::from_bits(*t), f64::from_bits(*dt), &w, esp.as_ref());
        assert_eq!(
            got,
            *want,
            "t={} dt={}",
            f64::from_bits(*t),
            f64::from_bits(*dt)
        );
    }
}

#[test]
fn run_summaries_match_python_line_for_line() {
    let g = golden();
    assert!(g.summaries.len() > 20);
    for (n, (ops, seconds, want)) in g.summaries.iter().enumerate() {
        let mut st = LatencyStats::new();
        for op in ops {
            let f = |i: usize| f64::from_bits(op[i].as_u64().unwrap());
            match op[0].as_str().unwrap() {
                "r" => st.record_report(op[1].as_u64().map(f64::from_bits), f(2)),
                "t" => st.record_rtt(f(1)),
                "e" => {
                    let row: StatsRow = serde_json::from_value(op[1].clone()).unwrap();
                    st.record_esp(stats(&row), f(2));
                }
                "b" => st.bad_writes += op[1].as_u64().unwrap(),
                "take" => {
                    st.take();
                }
                other => panic!("op {other}"),
            }
        }
        let got = format_summary(&st, f64::from_bits(*seconds));
        assert_eq!(got, *want, "summary #{n}");
    }
}
