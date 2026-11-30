"""Latency measurements for `bridge.py --latency`.

The input loop only appends to a few lists (record_report); everything else runs on
the reporter thread, so printing never delays an input. All times are in seconds
inside this module and in milliseconds on screen.

Delay estimate `est`, pad report -> handed to the Bluetooth stack (a lower bound):
    PC processing (hid.read returned -> serial.write returned)
  + serial one way (PING/PONG round trip / 2)
  + average ESP32 wait (INPUT arrival -> send call of the report that carries it)
  + average ESP32 enqueue time (send call -> the stack's send-report event, i.e. the
    time to enqueue into L2CAP, not air transmission)
`est` leaves out the Bluetooth controller queue, sniff-interval waits, air time and
Switch processing. Only a 240 fps camera test measures the whole chain.
"""
from __future__ import annotations

import math
import threading
import time
from dataclasses import dataclass, field

import protocol

STATS_FRESH = 2.5   # s: older ESP32 STATS are not shown (it sends them once per second)

NOT_INCLUDED = ("Scuf to dongle (about 4.4 ms per gamepadla), the Bluetooth controller queue, "
                "sniff waits, Bluetooth air time, Switch-side processing and display")
EST_NOTE = ("est is NOT end-to-end: a 240 fps camera test is the only end-to-end figure")


@dataclass
class Window:
    """What the input loop and the RX thread recorded since the last take()."""
    intervals: list[float] = field(default_factory=list)   # s between pad report arrivals
    proc: list[float] = field(default_factory=list)        # s, hid.read returned -> serial.write returned
    rtts: list[float] = field(default_factory=list)        # s, PING sent -> PONG received
    bad_writes: int = 0                                    # zero or short serial writes in this window


class LatencyStats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._w = Window()
        self.total = Window()
        self.reports = 0
        self.keepalives = 0        # INPUT frames sent without a new pad report
        self.esp: protocol.Stats | None = None
        self.esp_at = 0.0
        self.esp_all: list[protocol.Stats] = []
        self.pongs = 0
        self.bad_writes = 0        # zero or short serial writes; only the input thread adds to it
        self._bad_seen = 0

    # -- input thread (list.append only)
    def record_report(self, interval: float | None, proc: float) -> None:
        w = self._w
        w.proc.append(proc)
        if interval is not None:
            w.intervals.append(interval)

    # -- RX thread
    def record_rtt(self, rtt: float) -> None:
        self._w.rtts.append(rtt)
        self.pongs += 1

    def record_esp(self, stats: protocol.Stats, now: float) -> None:
        self.esp = stats
        self.esp_at = now
        self.esp_all.append(stats)

    # -- reporter thread
    def take(self) -> Window:
        with self._lock:
            w, self._w = self._w, Window()
        bad = self.bad_writes
        w.bad_writes, self._bad_seen = bad - self._bad_seen, bad
        self.total.intervals += w.intervals
        self.total.proc += w.proc
        self.total.rtts += w.rtts
        self.total.bad_writes += w.bad_writes
        return w


def summarize(values: list[float], percentile: bool = True) -> dict | None:
    """n, mean, sd, min, max (and p99 unless percentile=False) of a list; None when empty.

    The per-second line passes percentile=False: no sort, so it stays cheap next to
    the input thread (they share the GIL)."""
    n = len(values)
    if not n:
        return None
    mean = sum(values) / n
    sd = math.sqrt(sum((v - mean) ** 2 for v in values) / n)
    out = {"n": n, "mean": mean, "sd": sd, "min": min(values), "max": max(values)}
    if percentile:
        out["p99"] = sorted(values)[min(n - 1, int(n * 0.99))]
    return out


def estimate_ms(proc_avg: float | None, rtt_avg: float | None,
                esp: protocol.Stats | None) -> float | None:
    """`est`, ms: pad report -> handed to the Bluetooth stack. None when a part is missing.
    A lower bound: no controller queue, sniff wait, air time or Switch processing."""
    if proc_avg is None or rtt_avg is None or esp is None:
        return None
    return (proc_avg + rtt_avg / 2) * 1000 + (esp.wait_avg_us + esp.enq_avg_us) / 1000


def format_gap(gap: int, eff: int | None = None, backed_off: bool | None = None) -> str:
    """`gap=8`, or `gap=8 (eff 32!)` when the firmware's congestion back-off raised it."""
    if eff is None:
        eff = gap
    if backed_off is None:
        backed_off = eff != gap
    return "gap=%d (eff %d!)" % (gap, eff) if backed_off else "gap=%d" % gap


def _ms(v: float | None, digits: int = 2) -> str:
    return "n/a" if v is None else "%.*f" % (digits, v * 1000)


def format_line(t: float, dt: float, w: Window, esp: protocol.Stats | None) -> str:
    """One line for the last `dt` seconds, `t` seconds into the run; `esp` is the latest
    fresh STATS or None."""
    iv, pr, rt = (summarize(w.intervals, False), summarize(w.proc, False),
                  summarize(w.rtts, False))
    parts = ["[%3ds]" % round(t)]
    if iv:
        parts.append("pad %.0f/s int %s ms (sd %s max %s)" % (
            len(w.proc) / max(dt, 1e-9), _ms(iv["mean"], 3), _ms(iv["sd"]), _ms(iv["max"])))
    else:
        parts.append("pad no reports")
    parts.append("pc avg %s max %s ms" % (_ms(pr["mean"] if pr else None, 3), _ms(pr["max"] if pr else None, 3)))
    if rt:
        parts.append("rtt avg %s min %s max %s ms (1-way %s)" % (
            _ms(rt["mean"]), _ms(rt["min"]), _ms(rt["max"]), _ms(rt["mean"] / 2)))
    else:
        parts.append("rtt n/a")
    if esp:
        parts.append("esp rep %d ref %d in %d/s wait %.2f/%.2f ms enqueue %.2f/%.2f ms sniff %.1f ms "
                     "cfg %s mode=%d gyro=%d sniff=%d" % (
                         esp.accepted, esp.refused, esp.inputs,
                         esp.wait_avg_us / 1000, esp.wait_max_us / 1000,
                         esp.enq_avg_us / 1000, esp.enq_max_us / 1000, esp.sniff_ms,
                         format_gap(esp.gap_ms, esp.eff_gap_ms), esp.mode, esp.gyro, esp.allow_sniff))
    else:
        parts.append("esp no STATS (not connected to the Switch?)")
    if w.bad_writes:
        parts.append("WRITE FAILS %d" % w.bad_writes)
    est = estimate_ms(pr["mean"] if pr else None, rt["mean"] if rt else None, esp)
    parts.append("est %s ms" % ("n/a" if est is None else "%.2f" % est))
    return " | ".join(parts)


def header() -> str:
    return ("latency: one line per second. pad = HID report rate and interval; pc = hid.read "
            "returned -> serial.write returned; rtt = PING/PONG every 100 ms; esp = last "
            "STATS (accepted/refused reports, INPUT/s, wait before the send call, enqueue "
            "time avg/max = send call -> stack send-report event, sniff interval, config; "
            "gap=8 (eff 32!) = the firmware backed the gap off). est = pc + rtt/2 + esp wait "
            "avg + esp enqueue avg = pad report -> handed to the Bluetooth stack. " + EST_NOTE
            + ". Not included: " + NOT_INCLUDED + ".")


def format_summary(stats: LatencyStats, seconds: float) -> list[str]:
    tot = stats.total
    iv, pr, rt = summarize(tot.intervals), summarize(tot.proc), summarize(tot.rtts)
    out = ["--- latency summary, %.0f s ---" % seconds]
    if iv:
        out.append("pad reports: %d (%.1f/s)  interval avg %s ms  sd %s  p99 %s  max %s" % (
            len(tot.proc), len(tot.proc) / max(seconds, 1e-9),
            _ms(iv["mean"], 3), _ms(iv["sd"], 3), _ms(iv["p99"], 3), _ms(iv["max"], 3)))
    else:
        out.append("pad reports: none")
    if pr:
        out.append("pc processing: avg %s ms  p99 %s  max %s   (hid.read returned -> serial.write returned)" % (
            _ms(pr["mean"], 3), _ms(pr["p99"], 3), _ms(pr["max"], 3)))
    if rt:
        out.append("serial RTT: %d pongs  avg %s ms  min %s  p99 %s  max %s   one-way (RTT/2) avg %s ms" % (
            rt["n"], _ms(rt["mean"]), _ms(rt["min"]), _ms(rt["p99"]), _ms(rt["max"]), _ms(rt["mean"] / 2)))
    else:
        out.append("serial RTT: no PONG received")
    if tot.bad_writes:
        out.append("serial writes: %d zero or short (the OS refused or truncated the write; "
                   "those INPUT frames never reached the ESP32)" % tot.bad_writes)
    es = stats.esp_all
    esp_avg = None
    if es:
        n = len(es)
        mean = lambda f: sum(f(s) for s in es) / n
        backed = [s.eff_gap_ms for s in es if s.backed_off]
        esp_avg = protocol.Stats(
            round(mean(lambda s: s.accepted)), sum(s.refused for s in es),
            round(mean(lambda s: s.inputs)), round(mean(lambda s: s.wait_avg_us)),
            max(s.wait_max_us for s in es), round(mean(lambda s: s.enq_avg_us)),
            max(s.enq_max_us for s in es), es[-1].sniff_slots, es[-1].gap_ms, es[-1].mode,
            es[-1].gyro, es[-1].allow_sniff, max(backed) if backed else es[-1].gap_ms)
        out.append("esp32 (%d STATS): reports/s avg %d  refused total %d  inputs/s avg %d  "
                   "wait avg %.2f max %.2f ms  enqueue avg %.2f max %.2f ms  sniff %.1f ms  "
                   "cfg %s mode=%d gyro=%d sniff=%d" % (
                       n, esp_avg.accepted, esp_avg.refused, esp_avg.inputs,
                       esp_avg.wait_avg_us / 1000, esp_avg.wait_max_us / 1000,
                       esp_avg.enq_avg_us / 1000, esp_avg.enq_max_us / 1000, esp_avg.sniff_ms,
                       format_gap(esp_avg.gap_ms, esp_avg.eff_gap_ms, bool(backed)),
                       esp_avg.mode, esp_avg.gyro, esp_avg.allow_sniff))
        if backed:
            out.append("gap back-off: %d of %d STATS had an effective gap above the configured one "
                       "(highest %d ms): the link was congested; the configured gap is too low for "
                       "it" % (len(backed), n, max(backed)))
    else:
        out.append("esp32: no STATS received")
    est = estimate_ms(pr["mean"] if pr else None, rt["mean"] if rt else None, esp_avg)
    if est is None:
        out.append("est, pad report -> Bluetooth stack: n/a (needs PC timing, PONGs and STATS)")
    else:
        out.append("est, pad report -> handed to the Bluetooth stack: %.2f ms = pc %.3f + serial one-way %.3f "
                   "+ esp wait %.3f + esp enqueue %.3f" % (
                       est, pr["mean"] * 1000, rt["mean"] * 500, esp_avg.wait_avg_us / 1000,
                       esp_avg.enq_avg_us / 1000))
    out.append(EST_NOTE)
    out.append("not included in est: " + NOT_INCLUDED)
    return out


class LatencyReporter(threading.Thread):
    """Prints one line per second; after `seconds` (if given) prints the summary and calls on_done."""

    def __init__(self, stats: LatencyStats, seconds: float | None = None, out=print,
                 on_done=None) -> None:
        super().__init__(daemon=True, name="latency-report")
        self.stats, self.seconds, self.out, self.on_done = stats, seconds, out, on_done
        self._stop_evt = threading.Event()
        self._finish_lock = threading.Lock()
        self.started_at = 0.0
        self.elapsed = 0.0
        self.done = False

    def stop(self) -> None:
        self._stop_evt.set()

    def run(self) -> None:
        self.out(header())
        start = self.started_at = last = time.perf_counter()
        tick = 1
        while not self._stop_evt.wait(max(0.0, start + tick - time.perf_counter())):
            now = time.perf_counter()
            w = self.stats.take()
            esp = self.stats.esp if now - self.stats.esp_at <= STATS_FRESH else None
            self.out(format_line(now - start, now - last, w, esp))
            last = now
            tick += 1
            if self.seconds is not None and now - start >= self.seconds:
                self.finish(now - start)
                return

    def finish(self, elapsed: float) -> None:
        """Merge what is still unreported and print the summary (also used after Ctrl+C).

        Runs once (a second call waits for the first, then returns). on_done goes first, so
        the input loop is already stopping while the summary (sorts, percentiles) is
        computed: that work never competes with it for the GIL."""
        with self._finish_lock:
            if self.done:
                return
            self.elapsed = elapsed
            if self.on_done:
                self.on_done()
            self.stats.take()
            for line in format_summary(self.stats, elapsed):
                self.out(line)
            self.done = True
