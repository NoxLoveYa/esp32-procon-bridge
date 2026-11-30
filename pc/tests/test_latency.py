"""Latency statistics, the delay estimate and the per-second report."""
import threading

import pytest

import latency
import protocol
from latency import LatencyStats, Window, estimate_ms, format_line, format_summary, summarize

ESP = protocol.Stats(accepted=250, refused=2, inputs=251, wait_avg_us=300, wait_max_us=1200,
                     enq_avg_us=2100, enq_max_us=4100, sniff_slots=16, gap_ms=8, mode=1,
                     gyro=2, allow_sniff=1, eff_gap_ms=8)


def test_summarize():
    assert summarize([]) is None
    s = summarize([1.0, 2.0, 3.0, 4.0])
    assert (s["n"], s["mean"], s["min"], s["max"]) == (4, 2.5, 1.0, 4.0)
    assert s["sd"] == pytest.approx(1.118, abs=1e-3)
    assert summarize(list(range(100)))["p99"] == 99


def test_estimate_adds_the_four_parts():
    # PC 0.1 ms + RTT/2 (1.0 ms / 2) + esp wait 0.3 ms + esp send-complete 2.1 ms
    assert estimate_ms(0.0001, 0.001, ESP) == pytest.approx(0.1 + 0.5 + 0.3 + 2.1)
    assert estimate_ms(None, 0.001, ESP) is None
    assert estimate_ms(0.0001, None, ESP) is None
    assert estimate_ms(0.0001, 0.001, None) is None


def test_window_swap_keeps_totals_and_starts_empty():
    st = LatencyStats()
    st.record_report(None, 0.0001)
    st.record_report(0.004, 0.0002)
    st.record_rtt(0.001)
    w = st.take()
    assert w.proc == [0.0001, 0.0002] and w.intervals == [0.004] and w.rtts == [0.001]
    st.record_report(0.004, 0.0003)
    w2 = st.take()
    assert w2.proc == [0.0003] and w2.rtts == []
    assert st.total.proc == [0.0001, 0.0002, 0.0003] and st.total.intervals == [0.004, 0.004]


def one_second():
    return Window(intervals=[0.004] * 250, proc=[0.0001, 0.0003] * 125, rtts=[0.0010, 0.0014])


def test_line_has_every_measure_and_the_estimate():
    line = format_line(7.0, 1.0, one_second(), ESP)
    for part in ("[  7s]", "pad 250/s", "int 4.000 ms", "pc avg 0.200 max 0.300 ms",
                 "rtt avg 1.20 min 1.00 max 1.40 ms (1-way 0.60)", "rep 250 ref 2 in 251/s",
                 "wait 0.30/1.20 ms", "enqueue 2.10/4.10 ms", "sniff 10.0 ms",
                 "gap=8 mode=1 gyro=2 sniff=1"):
        assert part in line, part
    assert "send 2.10" not in line and "eff" not in line and "WRITE FAILS" not in line
    # 0.2 pc + 0.6 serial one-way + 0.3 wait + 2.1 enqueue = 3.20 ms
    assert line.endswith("est 3.20 ms")
    assert "\n" not in line and line.isascii()          # one plain line: safe for any console code page


def test_line_flags_an_effective_gap_that_differs_from_the_configured_one():
    line = format_line(7.0, 1.0, one_second(), ESP._replace(eff_gap_ms=32))
    assert "gap=8 (eff 32!) mode=1 gyro=2 sniff=1" in line
    assert "gap=8 mode" not in line
    assert "gap=8 mode=1" in format_line(7.0, 1.0, one_second(), ESP)    # equal: no flag
    assert latency.format_gap(8) == "gap=8" and latency.format_gap(8, 32) == "gap=8 (eff 32!)"


def test_line_shows_failed_serial_writes_only_when_there_are_some():
    w = one_second()
    w.bad_writes = 3
    assert "WRITE FAILS 3" in format_line(1.0, 1.0, w, ESP)


def test_bad_writes_are_counted_per_window_and_in_total():
    st = LatencyStats()
    st.bad_writes += 2
    assert st.take().bad_writes == 2
    st.bad_writes += 1
    assert st.take().bad_writes == 1 and st.take().bad_writes == 0
    assert st.total.bad_writes == 3
    text = "\n".join(format_summary(st, 1.0))
    assert "serial writes: 3 zero or short" in text
    assert "serial writes" not in "\n".join(format_summary(LatencyStats(), 1.0))


def test_per_second_summaries_skip_the_sort_the_final_summary_does():
    assert "p99" not in summarize([1.0, 2.0], percentile=False)
    assert summarize([1.0, 2.0], percentile=False)["max"] == 2.0
    assert "p99" in summarize([1.0, 2.0])


def test_line_without_pongs_or_stats_says_so_and_has_no_estimate():
    w = Window(intervals=[0.004] * 10, proc=[0.0001] * 10)
    line = format_line(1.0, 1.0, w, None)
    assert "rtt n/a" in line and "no STATS" in line and line.endswith("est n/a ms")
    assert "pad no reports" in format_line(1.0, 1.0, Window(), None)


def test_summary_lists_parts_and_what_the_estimate_excludes():
    st = LatencyStats()
    for i in range(100):
        st.record_report(None if i == 0 else 0.004, 0.0002)
    st.record_rtt(0.001)
    st.record_rtt(0.003)
    st.record_esp(ESP, 1.0)
    st.record_esp(ESP._replace(refused=1, wait_max_us=5000), 2.0)
    st.take()
    text = "\n".join(format_summary(st, 10.0))
    assert "pad reports: 100 (10.0/s)" in text
    assert "pc processing: avg 0.200 ms" in text
    assert "serial RTT: 2 pongs  avg 2.00 ms  min 1.00" in text and "one-way (RTT/2) avg 1.00 ms" in text
    assert "refused total 3" in text and "wait avg 0.30 max 5.00 ms" in text
    assert "enqueue avg 2.10 max 4.10 ms" in text and "gap=8 mode=1" in text
    assert "est, pad report -> handed to the Bluetooth stack: 3.60 ms" in text
    assert "esp enqueue 2.100" in text and "send-complete" not in text
    for part in ("Scuf to dongle", "4.4 ms", "Bluetooth controller queue", "sniff waits",
                 "Bluetooth air time", "Switch-side processing", "display",
                 "240 fps camera test is the only end-to-end figure"):
        assert part in text
    assert "no STATS" not in text and "back-off" not in text


def test_summary_flags_the_effective_gap_next_to_the_configured_gap():
    st = LatencyStats()
    st.record_report(None, 0.0002)
    st.record_rtt(0.001)
    st.record_esp(ESP, 1.0)
    st.record_esp(ESP._replace(eff_gap_ms=32), 2.0)
    st.record_esp(ESP._replace(eff_gap_ms=16), 3.0)
    st.record_esp(ESP, 4.0)
    st.take()
    text = "\n".join(format_summary(st, 4.0))
    assert "gap=8 (eff 32!) mode=1 gyro=2 sniff=1" in text      # the highest one seen
    assert "gap back-off: 2 of 4 STATS" in text and "highest 32 ms" in text


def test_summary_without_esp32_has_no_estimate():
    st = LatencyStats()
    st.record_report(None, 0.0001)
    st.take()
    text = "\n".join(format_summary(st, 1.0))
    assert "no PONG" in text and "esp32: no STATS" in text and "n/a" in text
    assert "not included in est:" in text


def test_reporter_prints_every_second_then_the_summary_and_calls_on_done():
    st = LatencyStats()
    out, done = [], threading.Event()
    rep = latency.LatencyReporter(st, 1.0, out.append, done.set)
    st.record_report(None, 0.0002)
    rep.start()
    assert done.wait(3)
    rep.join(1)
    assert rep.done
    assert out[0].startswith("latency:") and out[1].startswith("[  1s]")
    assert any(l.startswith("--- latency summary") for l in out)
    assert any("pc processing" in l for l in out)


def test_reporter_stop_then_finish_prints_the_summary_once():
    st = LatencyStats()
    out = []
    rep = latency.LatencyReporter(st, None, out.append)
    rep.start()
    rep.stop()
    rep.join(1)
    assert not rep.done
    rep.finish(0.5)
    assert rep.done and sum(l.startswith("--- latency summary") for l in out) == 1
    rep.finish(0.7)                                      # a second call prints nothing more
    assert sum(l.startswith("--- latency summary") for l in out) == 1


def test_finish_stops_the_input_loop_before_it_computes_the_summary():
    order = []
    st = LatencyStats()
    rep = latency.LatencyReporter(st, None, lambda line: order.append("line"),
                                  lambda: order.append("stop"))
    rep.finish(1.0)
    assert order[0] == "stop" and "line" in order[1:]
