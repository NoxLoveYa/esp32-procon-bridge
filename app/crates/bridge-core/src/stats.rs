//! Latency measurements and their text output. Port of the pure part of the Python reference's `latency.py`: windows,
//! summaries, the delay estimate and the per-second line. The text is identical to Python's so app
//! reports paste into `docs/LATENCY.md` tables. The reporter thread of Python is the supervisor's job
//! (WP4); here are only the pieces it calls.
//!
//! All times are seconds inside this module and milliseconds on screen.
//!
//! Delay estimate `est`, pad report -> handed to the Bluetooth stack (a lower bound):
//! PC processing (hid read returned -> serial write returned) + serial one way (PING/PONG round trip /
//! 2) + average ESP32 wait (INPUT arrival -> send call of the report that carries it) + average ESP32
//! enqueue time (send call -> the stack's send-report event, i.e. the time to enqueue into L2CAP, not
//! air transmission). `est` leaves out the Bluetooth controller queue, sniff-interval waits, air time
//! and Switch processing. Only a 240 fps camera test measures the whole chain.
//!
//! Numerics: Python 3.12's `sum()` of floats is compensated (Neumaier), so [`py_sum`] is too, and
//! `%.Nf` formatting rounds the exact binary value half to even like Rust's `{:.N}`; the golden file
//! `tests/golden/stats.json` pins the strings.

use procon_protocol::Stats;

/// Seconds: older ESP32 STATS are not shown (it sends them once per second).
pub const STATS_FRESH: f64 = 2.5;

pub const NOT_INCLUDED: &str =
    "Scuf to dongle (about 4.4 ms per gamepadla), the Bluetooth controller queue, \
sniff waits, Bluetooth air time, Switch-side processing and display";
pub const EST_NOTE: &str =
    "est is NOT end-to-end: a 240 fps camera test is the only end-to-end figure";

/// What the input loop and the RX side recorded since the last [`LatencyStats::take`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    /// Seconds between pad report arrivals.
    pub intervals: Vec<f64>,
    /// Seconds, read returned -> write returned.
    pub proc: Vec<f64>,
    /// Seconds, PING sent -> PONG received.
    pub rtts: Vec<f64>,
    /// Zero or short serial writes in this window.
    pub bad_writes: u64,
}

/// Everything measured since the start or the last reset. Owned by the supervisor thread: the hot
/// threads only push into rings, the supervisor drains them into this.
#[derive(Debug, Clone, Default)]
pub struct LatencyStats {
    w: Window,
    pub total: Window,
    /// INPUT frames sent without a new pad report.
    pub keepalives: u64,
    /// The latest STATS and when it arrived (clock seconds).
    pub esp: Option<Stats>,
    pub esp_at: f64,
    pub esp_all: Vec<Stats>,
    pub pongs: u64,
    /// Zero or short serial writes so far; [`take`](Self::take) turns it into a per-window count.
    pub bad_writes: u64,
    bad_seen: u64,
}

impl LatencyStats {
    pub fn new() -> Self {
        LatencyStats::default()
    }

    /// One pad report: `interval` since the previous arrival (`None` for the first), `proc` seconds.
    pub fn record_report(&mut self, interval: Option<f64>, proc: f64) {
        self.w.proc.push(proc);
        if let Some(i) = interval {
            self.w.intervals.push(i);
        }
    }

    pub fn record_rtt(&mut self, rtt: f64) {
        self.w.rtts.push(rtt);
        self.pongs += 1;
    }

    pub fn record_esp(&mut self, stats: Stats, now: f64) {
        self.esp = Some(stats);
        self.esp_at = now;
        self.esp_all.push(stats);
    }

    /// The latest STATS when it is fresh at `now` (`STATS_FRESH`), else `None`.
    pub fn fresh_esp(&self, now: f64) -> Option<&Stats> {
        if now - self.esp_at <= STATS_FRESH {
            self.esp.as_ref()
        } else {
            None
        }
    }

    /// Swap the window out, adding it to the totals.
    pub fn take(&mut self) -> Window {
        let mut w = std::mem::take(&mut self.w);
        let bad = self.bad_writes;
        w.bad_writes = bad - self.bad_seen;
        self.bad_seen = bad;
        self.total.intervals.extend_from_slice(&w.intervals);
        self.total.proc.extend_from_slice(&w.proc);
        self.total.rtts.extend_from_slice(&w.rtts);
        self.total.bad_writes += w.bad_writes;
        w
    }

    /// Forget everything (the UI's "Reset").
    pub fn reset(&mut self) {
        *self = LatencyStats::default();
    }
}

/// Python 3.12 `sum()` of floats: Neumaier compensated summation.
pub fn py_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut sum = 0.0f64;
    let mut c = 0.0f64;
    for x in values {
        let t = sum + x;
        if sum.abs() >= x.abs() {
            c += (sum - t) + x;
        } else {
            c += (x - t) + sum;
        }
        sum = t;
    }
    if c != 0.0 && c.is_finite() {
        sum += c;
    }
    sum
}

/// n, mean, sd (population), min, max and (optionally) p99 of a list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub n: usize,
    pub mean: f64,
    pub sd: f64,
    pub min: f64,
    pub max: f64,
    /// `sorted[min(n-1, floor(n*0.99))]`, only with `percentile`.
    pub p99: Option<f64>,
}

/// Statistics of a list; `None` when empty. The per-second line passes `percentile = false`: no sort,
/// so it stays cheap.
pub fn summarize(values: &[f64], percentile: bool) -> Option<Summary> {
    let n = values.len();
    if n == 0 {
        return None;
    }
    let nf = n as f64;
    let mean = py_sum(values.iter().copied()) / nf;
    let sd = (py_sum(values.iter().map(|v| (v - mean) * (v - mean))) / nf).sqrt();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let p99 = percentile.then(|| {
        let mut sorted = values.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted[(n - 1).min((nf * 0.99) as usize)]
    });
    Some(Summary {
        n,
        mean,
        sd,
        min,
        max,
        p99,
    })
}

fn estimate_core(proc_avg: f64, rtt_avg: f64, wait_us: u64, enq_us: u64) -> f64 {
    (proc_avg + rtt_avg / 2.0) * 1000.0 + (wait_us + enq_us) as f64 / 1000.0
}

/// `est`, ms: pad report -> handed to the Bluetooth stack. `None` when a part is missing. A lower
/// bound: no controller queue, sniff wait, air time or Switch processing.
pub fn estimate_ms(
    proc_avg: Option<f64>,
    rtt_avg: Option<f64>,
    esp: Option<&Stats>,
) -> Option<f64> {
    let (p, r, e) = (proc_avg?, rtt_avg?, esp?);
    Some(estimate_core(
        p,
        r,
        u64::from(e.wait_avg_us),
        u64::from(e.enq_avg_us),
    ))
}

/// `gap=8`, or `gap=8 (eff 32!)` when the firmware's congestion back-off raised it. `eff` defaults to
/// `gap`; `backed_off` defaults to `eff != gap`.
pub fn format_gap(gap: u16, eff: Option<u16>, backed_off: Option<bool>) -> String {
    let eff = eff.unwrap_or(gap);
    if backed_off.unwrap_or(eff != gap) {
        format!("gap={gap} (eff {eff}!)")
    } else {
        format!("gap={gap}")
    }
}

/// Milliseconds of a value in seconds, `n/a` when missing (Python `_ms`).
fn ms(v: Option<f64>, digits: usize) -> String {
    match v {
        None => "n/a".to_owned(),
        Some(v) => format!("{:.*}", digits, v * 1000.0),
    }
}

fn gap_text(s: &Stats) -> String {
    format_gap(s.gap_ms, Some(s.eff_gap_ms), None)
}

/// One line for the last `dt` seconds, `t` seconds into the run; `esp` is the latest fresh STATS or
/// `None`.
pub fn format_line(t: f64, dt: f64, w: &Window, esp: Option<&Stats>) -> String {
    let iv = summarize(&w.intervals, false);
    let pr = summarize(&w.proc, false);
    let rt = summarize(&w.rtts, false);
    let mut parts: Vec<String> = vec![format!("[{:3}s]", t.round_ties_even() as i64)];
    match iv {
        Some(iv) => parts.push(format!(
            "pad {:.0}/s int {} ms (sd {} max {})",
            w.proc.len() as f64 / dt.max(1e-9),
            ms(Some(iv.mean), 3),
            ms(Some(iv.sd), 2),
            ms(Some(iv.max), 2)
        )),
        None => parts.push("pad no reports".to_owned()),
    }
    parts.push(format!(
        "pc avg {} max {} ms",
        ms(pr.map(|p| p.mean), 3),
        ms(pr.map(|p| p.max), 3)
    ));
    match rt {
        Some(rt) => parts.push(format!(
            "rtt avg {} min {} max {} ms (1-way {})",
            ms(Some(rt.mean), 2),
            ms(Some(rt.min), 2),
            ms(Some(rt.max), 2),
            ms(Some(rt.mean / 2.0), 2)
        )),
        None => parts.push("rtt n/a".to_owned()),
    }
    match esp {
        Some(e) => parts.push(format!(
            "esp rep {} ref {} in {}/s wait {:.2}/{:.2} ms enqueue {:.2}/{:.2} ms sniff {:.1} ms \
             cfg {} mode={} gyro={} sniff={}",
            e.accepted,
            e.refused,
            e.inputs,
            f64::from(e.wait_avg_us) / 1000.0,
            f64::from(e.wait_max_us) / 1000.0,
            f64::from(e.enq_avg_us) / 1000.0,
            f64::from(e.enq_max_us) / 1000.0,
            e.sniff_ms(),
            gap_text(e),
            e.mode,
            e.gyro,
            e.allow_sniff
        )),
        None => parts.push("esp no STATS (not connected to the Switch?)".to_owned()),
    }
    if w.bad_writes != 0 {
        parts.push(format!("WRITE FAILS {}", w.bad_writes));
    }
    let est = estimate_ms(pr.map(|p| p.mean), rt.map(|r| r.mean), esp);
    parts.push(format!(
        "est {} ms",
        est.map_or_else(|| "n/a".to_owned(), |e| format!("{e:.2}"))
    ));
    parts.join(" | ")
}

/// The explanation printed once before the per-second lines.
pub fn header() -> String {
    format!(
        "latency: one line per second. pad = HID report rate and interval; pc = hid.read \
         returned -> serial.write returned; rtt = PING/PONG every 100 ms; esp = last \
         STATS (accepted/refused reports, INPUT/s, wait before the send call, enqueue \
         time avg/max = send call -> stack send-report event, sniff interval, config; \
         gap=8 (eff 32!) = the firmware backed the gap off). est = pc + rtt/2 + esp wait \
         avg + esp enqueue avg = pad report -> handed to the Bluetooth stack. {EST_NOTE}. \
         Not included: {NOT_INCLUDED}."
    )
}

/// The averaged STATS of a run (Python builds a `protocol.Stats` with Python ints; sums can pass u16).
struct EspAvg {
    accepted: u64,
    refused: u64,
    inputs: u64,
    wait_avg_us: u64,
    wait_max_us: u64,
    enq_avg_us: u64,
    enq_max_us: u64,
    sniff_slots: u16,
    gap_ms: u16,
    mode: u16,
    gyro: u16,
    allow_sniff: u16,
    eff_gap_ms: u16,
}

fn mean_round(es: &[Stats], f: impl Fn(&Stats) -> u16) -> u64 {
    let sum: u64 = es.iter().map(|s| u64::from(f(s))).sum();
    (sum as f64 / es.len() as f64).round_ties_even() as u64
}

/// The summary printed at the end of a run (or on "Copy summary"), `seconds` since the start.
pub fn format_summary(stats: &LatencyStats, seconds: f64) -> Vec<String> {
    let tot = &stats.total;
    let iv = summarize(&tot.intervals, true);
    let pr = summarize(&tot.proc, true);
    let rt = summarize(&tot.rtts, true);
    let mut out = vec![format!("--- latency summary, {seconds:.0} s ---")];
    match iv {
        Some(iv) => out.push(format!(
            "pad reports: {} ({:.1}/s)  interval avg {} ms  sd {}  p99 {}  max {}",
            tot.proc.len(),
            tot.proc.len() as f64 / seconds.max(1e-9),
            ms(Some(iv.mean), 3),
            ms(Some(iv.sd), 3),
            ms(iv.p99, 3),
            ms(Some(iv.max), 3)
        )),
        None => out.push("pad reports: none".to_owned()),
    }
    if let Some(pr) = pr {
        out.push(format!(
            "pc processing: avg {} ms  p99 {}  max {}   (hid.read returned -> serial.write returned)",
            ms(Some(pr.mean), 3),
            ms(pr.p99, 3),
            ms(Some(pr.max), 3)
        ));
    }
    match rt {
        Some(rt) => out.push(format!(
            "serial RTT: {} pongs  avg {} ms  min {}  p99 {}  max {}   one-way (RTT/2) avg {} ms",
            rt.n,
            ms(Some(rt.mean), 2),
            ms(Some(rt.min), 2),
            ms(rt.p99, 2),
            ms(Some(rt.max), 2),
            ms(Some(rt.mean / 2.0), 2)
        )),
        None => out.push("serial RTT: no PONG received".to_owned()),
    }
    if tot.bad_writes != 0 {
        out.push(format!(
            "serial writes: {} zero or short (the OS refused or truncated the write; \
             those INPUT frames never reached the ESP32)",
            tot.bad_writes
        ));
    }
    let es = &stats.esp_all;
    let mut esp_avg: Option<EspAvg> = None;
    if let Some(last) = es.last() {
        let n = es.len();
        let backed: Vec<u16> = es
            .iter()
            .filter(|s| s.backed_off())
            .map(|s| s.eff_gap_ms)
            .collect();
        let avg = EspAvg {
            accepted: mean_round(es, |s| s.accepted),
            refused: es.iter().map(|s| u64::from(s.refused)).sum(),
            inputs: mean_round(es, |s| s.inputs),
            wait_avg_us: mean_round(es, |s| s.wait_avg_us),
            wait_max_us: es
                .iter()
                .map(|s| u64::from(s.wait_max_us))
                .max()
                .unwrap_or(0),
            enq_avg_us: mean_round(es, |s| s.enq_avg_us),
            enq_max_us: es
                .iter()
                .map(|s| u64::from(s.enq_max_us))
                .max()
                .unwrap_or(0),
            sniff_slots: last.sniff_slots,
            gap_ms: last.gap_ms,
            mode: last.mode,
            gyro: last.gyro,
            allow_sniff: last.allow_sniff,
            eff_gap_ms: backed.iter().copied().max().unwrap_or(last.gap_ms),
        };
        out.push(format!(
            "esp32 ({n} STATS): reports/s avg {}  refused total {}  inputs/s avg {}  \
             wait avg {:.2} max {:.2} ms  enqueue avg {:.2} max {:.2} ms  sniff {:.1} ms  \
             cfg {} mode={} gyro={} sniff={}",
            avg.accepted,
            avg.refused,
            avg.inputs,
            avg.wait_avg_us as f64 / 1000.0,
            avg.wait_max_us as f64 / 1000.0,
            avg.enq_avg_us as f64 / 1000.0,
            avg.enq_max_us as f64 / 1000.0,
            f64::from(avg.sniff_slots) * 0.625,
            format_gap(avg.gap_ms, Some(avg.eff_gap_ms), Some(!backed.is_empty())),
            avg.mode,
            avg.gyro,
            avg.allow_sniff
        ));
        if !backed.is_empty() {
            out.push(format!(
                "gap back-off: {} of {n} STATS had an effective gap above the configured one \
                 (highest {} ms): the link was congested; the configured gap is too low for it",
                backed.len(),
                backed.iter().copied().max().unwrap_or(0)
            ));
        }
        esp_avg = Some(avg);
    } else {
        out.push("esp32: no STATS received".to_owned());
    }
    let est = match (&pr, &rt, &esp_avg) {
        (Some(p), Some(r), Some(e)) => {
            Some(estimate_core(p.mean, r.mean, e.wait_avg_us, e.enq_avg_us))
        }
        _ => None,
    };
    match (est, &pr, &rt, &esp_avg) {
        (Some(est), Some(p), Some(r), Some(e)) => out.push(format!(
            "est, pad report -> handed to the Bluetooth stack: {est:.2} ms = pc {:.3} + serial one-way {:.3} \
             + esp wait {:.3} + esp enqueue {:.3}",
            p.mean * 1000.0,
            r.mean * 500.0,
            e.wait_avg_us as f64 / 1000.0,
            e.enq_avg_us as f64 / 1000.0
        )),
        _ => out.push("est, pad report -> Bluetooth stack: n/a (needs PC timing, PONGs and STATS)".to_owned()),
    }
    out.push(EST_NOTE.to_owned());
    out.push(format!("not included in est: {NOT_INCLUDED}"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ESP: Stats = Stats {
        accepted: 250,
        refused: 2,
        inputs: 251,
        wait_avg_us: 300,
        wait_max_us: 1200,
        enq_avg_us: 2100,
        enq_max_us: 4100,
        sniff_slots: 16,
        gap_ms: 8,
        mode: 1,
        gyro: 2,
        allow_sniff: 1,
        eff_gap_ms: 8,
    };

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn summarize_stats() {
        assert!(summarize(&[], true).is_none());
        let s = summarize(&[1.0, 2.0, 3.0, 4.0], true).unwrap();
        assert_eq!((s.n, s.mean, s.min, s.max), (4, 2.5, 1.0, 4.0));
        assert!(near(s.sd, 1.118, 1e-3));
        let hundred: Vec<f64> = (0..100).map(f64::from).collect();
        assert_eq!(summarize(&hundred, true).unwrap().p99, Some(99.0));
    }

    #[test]
    fn estimate_adds_the_four_parts() {
        // PC 0.1 ms + RTT/2 (1.0 ms / 2) + esp wait 0.3 ms + esp send-complete 2.1 ms
        assert!(near(
            estimate_ms(Some(0.0001), Some(0.001), Some(&ESP)).unwrap(),
            0.1 + 0.5 + 0.3 + 2.1,
            1e-9
        ));
        assert_eq!(estimate_ms(None, Some(0.001), Some(&ESP)), None);
        assert_eq!(estimate_ms(Some(0.0001), None, Some(&ESP)), None);
        assert_eq!(estimate_ms(Some(0.0001), Some(0.001), None), None);
    }

    #[test]
    fn window_swap_keeps_totals_and_starts_empty() {
        let mut st = LatencyStats::new();
        st.record_report(None, 0.0001);
        st.record_report(Some(0.004), 0.0002);
        st.record_rtt(0.001);
        let w = st.take();
        assert_eq!(w.proc, [0.0001, 0.0002]);
        assert_eq!(w.intervals, [0.004]);
        assert_eq!(w.rtts, [0.001]);
        st.record_report(Some(0.004), 0.0003);
        let w2 = st.take();
        assert_eq!(w2.proc, [0.0003]);
        assert!(w2.rtts.is_empty());
        assert_eq!(st.total.proc, [0.0001, 0.0002, 0.0003]);
        assert_eq!(st.total.intervals, [0.004, 0.004]);
    }

    fn one_second() -> Window {
        Window {
            intervals: vec![0.004; 250],
            proc: [0.0001, 0.0003].repeat(125),
            rtts: vec![0.0010, 0.0014],
            bad_writes: 0,
        }
    }

    #[test]
    fn line_has_every_measure_and_the_estimate() {
        let line = format_line(7.0, 1.0, &one_second(), Some(&ESP));
        for part in [
            "[  7s]",
            "pad 250/s",
            "int 4.000 ms",
            "pc avg 0.200 max 0.300 ms",
            "rtt avg 1.20 min 1.00 max 1.40 ms (1-way 0.60)",
            "rep 250 ref 2 in 251/s",
            "wait 0.30/1.20 ms",
            "enqueue 2.10/4.10 ms",
            "sniff 10.0 ms",
            "gap=8 mode=1 gyro=2 sniff=1",
        ] {
            assert!(line.contains(part), "{part} in {line}");
        }
        assert!(
            !line.contains("send 2.10") && !line.contains("eff") && !line.contains("WRITE FAILS")
        );
        // 0.2 pc + 0.6 serial one-way + 0.3 wait + 2.1 enqueue = 3.20 ms
        assert!(line.ends_with("est 3.20 ms"), "{line}");
        assert!(!line.contains('\n') && line.is_ascii()); // one plain line: safe for any console code page
    }

    #[test]
    fn line_flags_an_effective_gap_that_differs_from_the_configured_one() {
        let backed = Stats {
            eff_gap_ms: 32,
            ..ESP
        };
        let line = format_line(7.0, 1.0, &one_second(), Some(&backed));
        assert!(line.contains("gap=8 (eff 32!) mode=1 gyro=2 sniff=1"));
        assert!(!line.contains("gap=8 mode"));
        assert!(format_line(7.0, 1.0, &one_second(), Some(&ESP)).contains("gap=8 mode=1")); // equal: no flag
        assert_eq!(format_gap(8, None, None), "gap=8");
        assert_eq!(format_gap(8, Some(32), None), "gap=8 (eff 32!)");
    }

    #[test]
    fn line_shows_failed_serial_writes_only_when_there_are_some() {
        let mut w = one_second();
        w.bad_writes = 3;
        assert!(format_line(1.0, 1.0, &w, Some(&ESP)).contains("WRITE FAILS 3"));
    }

    #[test]
    fn bad_writes_are_counted_per_window_and_in_total() {
        let mut st = LatencyStats::new();
        st.bad_writes += 2;
        assert_eq!(st.take().bad_writes, 2);
        st.bad_writes += 1;
        assert_eq!(st.take().bad_writes, 1);
        assert_eq!(st.take().bad_writes, 0);
        assert_eq!(st.total.bad_writes, 3);
        let text = format_summary(&st, 1.0).join("\n");
        assert!(text.contains("serial writes: 3 zero or short"));
        assert!(!format_summary(&LatencyStats::new(), 1.0)
            .join("\n")
            .contains("serial writes"));
    }

    #[test]
    fn per_second_summaries_skip_the_sort_the_final_summary_does() {
        assert!(summarize(&[1.0, 2.0], false).unwrap().p99.is_none());
        assert_eq!(summarize(&[1.0, 2.0], false).unwrap().max, 2.0);
        assert!(summarize(&[1.0, 2.0], true).unwrap().p99.is_some());
    }

    #[test]
    fn line_without_pongs_or_stats_says_so_and_has_no_estimate() {
        let w = Window {
            intervals: vec![0.004; 10],
            proc: vec![0.0001; 10],
            ..Window::default()
        };
        let line = format_line(1.0, 1.0, &w, None);
        assert!(
            line.contains("rtt n/a") && line.contains("no STATS") && line.ends_with("est n/a ms")
        );
        assert!(format_line(1.0, 1.0, &Window::default(), None).contains("pad no reports"));
    }

    #[test]
    fn summary_lists_parts_and_what_the_estimate_excludes() {
        let mut st = LatencyStats::new();
        for i in 0..100 {
            st.record_report(if i == 0 { None } else { Some(0.004) }, 0.0002);
        }
        st.record_rtt(0.001);
        st.record_rtt(0.003);
        st.record_esp(ESP, 1.0);
        st.record_esp(
            Stats {
                refused: 1,
                wait_max_us: 5000,
                ..ESP
            },
            2.0,
        );
        st.take();
        let text = format_summary(&st, 10.0).join("\n");
        assert!(text.contains("pad reports: 100 (10.0/s)"), "{text}");
        assert!(text.contains("pc processing: avg 0.200 ms"));
        assert!(text.contains("serial RTT: 2 pongs  avg 2.00 ms  min 1.00"));
        assert!(text.contains("one-way (RTT/2) avg 1.00 ms"));
        assert!(text.contains("refused total 3") && text.contains("wait avg 0.30 max 5.00 ms"));
        assert!(text.contains("enqueue avg 2.10 max 4.10 ms") && text.contains("gap=8 mode=1"));
        assert!(text.contains("est, pad report -> handed to the Bluetooth stack: 3.60 ms"));
        assert!(text.contains("esp enqueue 2.100") && !text.contains("send-complete"));
        for part in [
            "Scuf to dongle",
            "4.4 ms",
            "Bluetooth controller queue",
            "sniff waits",
            "Bluetooth air time",
            "Switch-side processing",
            "display",
            "240 fps camera test is the only end-to-end figure",
        ] {
            assert!(text.contains(part), "{part}");
        }
        assert!(!text.contains("no STATS") && !text.contains("back-off"));
    }

    #[test]
    fn summary_flags_the_effective_gap_next_to_the_configured_gap() {
        let mut st = LatencyStats::new();
        st.record_report(None, 0.0002);
        st.record_rtt(0.001);
        st.record_esp(ESP, 1.0);
        st.record_esp(
            Stats {
                eff_gap_ms: 32,
                ..ESP
            },
            2.0,
        );
        st.record_esp(
            Stats {
                eff_gap_ms: 16,
                ..ESP
            },
            3.0,
        );
        st.record_esp(ESP, 4.0);
        st.take();
        let text = format_summary(&st, 4.0).join("\n");
        assert!(text.contains("gap=8 (eff 32!) mode=1 gyro=2 sniff=1")); // the highest one seen
        assert!(text.contains("gap back-off: 2 of 4 STATS") && text.contains("highest 32 ms"));
    }

    #[test]
    fn summary_without_esp32_has_no_estimate() {
        let mut st = LatencyStats::new();
        st.record_report(None, 0.0001);
        st.take();
        let text = format_summary(&st, 1.0).join("\n");
        assert!(
            text.contains("no PONG") && text.contains("esp32: no STATS") && text.contains("n/a")
        );
        assert!(text.contains("not included in est:"));
    }

    #[test]
    fn fresh_stats_expire_after_2_5_seconds_and_reset_clears_everything() {
        let mut st = LatencyStats::new();
        assert!(st.fresh_esp(0.0).is_none());
        st.record_esp(ESP, 10.0);
        assert!(st.fresh_esp(12.5).is_some());
        assert!(st.fresh_esp(12.6).is_none());
        st.record_report(None, 0.1);
        st.reset();
        assert!(st.esp.is_none() && st.take().proc.is_empty() && st.total.proc.is_empty());
    }

    #[test]
    fn py_sum_is_compensated_like_python_3_12() {
        // 0.1 added ten times: naive summation gives 0.9999999999999999, Python 3.12 gives 1.0.
        assert_eq!(py_sum(std::iter::repeat_n(0.1, 10)), 1.0);
        assert_eq!(py_sum([]), 0.0);
        assert_eq!(py_sum([1e100, 1.0, -1e100]), 1.0);
    }

    #[test]
    fn percent_formatting_rounds_ties_to_even_like_python() {
        assert_eq!(format!("{:.2}", 0.125), "0.12");
        assert_eq!(format!("{:.2}", 0.375), "0.38");
        assert_eq!(format!("{:.0}", 12.5), "12");
        assert_eq!(format!("{:.0}", 13.5), "14");
        assert_eq!(format!("{:.1}", 0.25), "0.2");
    }

    #[test]
    fn avg_of_stats_does_not_overflow_the_u16_fields() {
        let mut st = LatencyStats::new();
        for t in 0..40 {
            st.record_esp(
                Stats {
                    refused: 60000,
                    ..ESP
                },
                f64::from(t),
            );
        }
        let text = format_summary(&st, 40.0).join("\n");
        assert!(text.contains("refused total 2400000"), "{text}");
    }
}
