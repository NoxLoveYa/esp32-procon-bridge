//! `headless`: the bridge without a window. Same per-second lines and summary as the `--latency` mode of the
//! Python bridge it replaced, so a run here stays comparable with the figures in `docs/LATENCY.md`.
//!
//! ```text
//! cargo run -p bridge-core --release --example headless -- --port COM5 --seconds 60
//! cargo run -p bridge-core --release --example headless -- --port COM5 --seconds 60 --priority tc
//! cargo run -p bridge-core --release --example headless -- --no-serial --seconds 10      # PC side alone
//! cargo run -p bridge-core --release --example headless -- --fake-pad --no-serial --seconds 5
//! ```
//!
//! Options (Python names where there is one):
//!   --port COMx            the ESP32 (default: the one CP210x/CH340 port, if exactly one)
//!   --no-serial            read and convert the pad, build the INPUT frames and drop them
//!   --fake-pad             a synthetic 250 Hz DualSense instead of a real controller (no hardware)
//!   --seconds N            run N seconds, print the summary and exit (default: until Enter is pressed)
//!   --priority mmcss|tc|normal   scheduling of the input thread (default: mmcss)
//!   --set key=value        tune the ESP32 after the first STATUS (gap, mode, gyro, sniff, reset); repeatable
//!   --pair                 forget the Switch and become discoverable (retried when the link reconnects)
//!   --layout positional|label, --deadzone D, --trigger-threshold N, --no-rumble
//!   --vidpid VVVV:PPPP, --format dualsense|ds4   for adapters with another ID
//!   --live                 act as a visible window: ask for `live` events and print their rate (Hz, gaps)
//!   --list                 list the HID game controllers and serial ports, then exit
//!
//! Needs no Tauri and no window; the process keeps the timer and priority tuning of the bridge while it
//! runs and gives them back when it ends. It never opens a COM port unless `--port` or a single
//! candidate says so.

use std::io::BufRead;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use bridge_core::discovery::{describe_devices, parse_vidpid, PortLister, SerialportLister};
use bridge_core::hid::{Bus, HidBackend, HidEntry, HidapiBackend};
use bridge_core::io::{HidPort, PadLost};
use bridge_core::settings::{parse_set, Settings};
use bridge_core::state::{BridgeEvent, Command, LogSource};
use bridge_core::supervisor::{Bridge, BridgeDeps, BridgeOptions};
use bridge_core::sys::PriorityPref;
use bridge_core::testkit::DsReport;
use bridge_core::{Format, Layout};
use procon_protocol::{key_by_id, CFG_RESET};

// ---------------------------------------------------------------- fake pad

/// A DualSense that reports every 4 ms in real time (waiting like `hid_read_timeout`): sticks and the
/// IMU move a little so that the conversion has work to do.
struct PacedPad {
    next: Instant,
    n: u32,
}

const PERIOD: Duration = Duration::from_micros(4000);

fn wait_until(deadline: Instant) {
    // sleep for the bulk, spin for the last 300 us: the pad's own timing is a fixture, not the thing
    // under test
    loop {
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        let left = deadline - now;
        if left > Duration::from_micros(1500) {
            thread::sleep(left - Duration::from_micros(1200));
        } else {
            std::hint::spin_loop();
        }
    }
}

impl HidPort for PacedPad {
    fn read(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, PadLost> {
        let give_up = Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);
        if self.next > give_up {
            wait_until(give_up);
            return Ok(0);
        }
        wait_until(self.next);
        self.next += PERIOD;
        let i = self.n;
        self.n = self.n.wrapping_add(1);
        let phase = f64::from(i) * 0.01;
        let report = DsReport {
            lx: (128.0 + 100.0 * phase.sin()) as u8,
            ly: (128.0 + 100.0 * phase.cos()) as u8,
            rx: (128.0 + 60.0 * (phase * 0.5).sin()) as u8,
            ry: 128,
            b0: 0x08 | (((i / 250) % 4) as u8 * 0x10),
            gyro: [
                (300.0 * phase.sin()) as i16,
                (200.0 * phase.cos()) as i16,
                40,
            ],
            accel: [
                (2000.0 * phase.sin()) as i16,
                8192,
                (1500.0 * phase.cos()) as i16,
            ],
            // the pad's own sensor clock: 4 ms per report in 1/3 us ticks
            ts: i.wrapping_mul(12_000),
            ..Default::default()
        }
        .build();
        let n = report.len().min(buf.len());
        buf[..n].copy_from_slice(&report[..n]);
        Ok(n)
    }

    fn write(&mut self, report: &[u8]) -> Result<usize, PadLost> {
        Ok(report.len())
    }

    fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, PadLost> {
        Err(PadLost("no calibration report on the fake pad".to_string()))
    }
}

struct FakePadBackend;

impl HidBackend for FakePadBackend {
    fn enumerate(&mut self) -> Result<Vec<HidEntry>, String> {
        Ok(vec![HidEntry {
            path: "fake-pad".to_string(),
            vid: 0x054C,
            pid: 0x0CE6,
            product: Some("Wireless Controller (fake)".to_string()),
            manufacturer: Some("headless".to_string()),
            usage_page: 1,
            usage: 5,
            bus: Bus::Usb,
        }])
    }

    fn open(&mut self, _entry: &HidEntry) -> Result<Box<dyn HidPort>, PadLost> {
        Ok(Box::new(PacedPad {
            next: Instant::now() + PERIOD,
            n: 0,
        }))
    }
}

// --------------------------------------------------------------- arguments

#[derive(Default)]
struct Args {
    port: Option<String>,
    no_serial: bool,
    fake_pad: bool,
    seconds: Option<f64>,
    priority: Option<PriorityPref>,
    set: Vec<Vec<(u8, u16)>>,
    pair: bool,
    layout: Option<Layout>,
    deadzone: Option<f64>,
    trigger_threshold: Option<u8>,
    no_rumble: bool,
    vidpid: Option<(u16, u16)>,
    format: Option<Format>,
    live: bool,
    list: bool,
}

fn usage() -> &'static str {
    "usage: headless [--port COMx] [--no-serial] [--fake-pad] [--seconds N] [--priority mmcss|tc|normal]\n\
     \x20               [--set key=value]... [--pair] [--layout positional|label] [--deadzone D]\n\
     \x20               [--trigger-threshold N] [--no-rumble] [--vidpid VVVV:PPPP] [--format dualsense|ds4] [--live] [--list]"
}

fn parse_args(argv: Vec<String>) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--port" => a.port = Some(value("--port")?),
            "--no-serial" => a.no_serial = true,
            "--fake-pad" => a.fake_pad = true,
            "--seconds" => {
                let s: f64 = value("--seconds")?
                    .parse()
                    .map_err(|_| "--seconds needs a number".to_string())?;
                if s <= 0.0 {
                    return Err("--seconds must be > 0".to_string());
                }
                a.seconds = Some(s);
            }
            "--priority" => {
                let v = value("--priority")?;
                a.priority = Some(
                    PriorityPref::from_name(&v)
                        .ok_or_else(|| format!("--priority is mmcss, tc or normal, not {v:?}"))?,
                );
            }
            "--set" => a.set.push(parse_set(&value("--set")?)?),
            "--pair" => a.pair = true,
            "--layout" => {
                a.layout = Some(match value("--layout")?.as_str() {
                    "positional" => Layout::Positional,
                    "label" => Layout::Label,
                    other => return Err(format!("--layout is positional or label, not {other:?}")),
                });
            }
            "--deadzone" => {
                let d: f64 = value("--deadzone")?
                    .parse()
                    .map_err(|_| "--deadzone needs a number".to_string())?;
                if !(0.0..0.9).contains(&d) {
                    return Err("--deadzone must be 0..0.9".to_string());
                }
                a.deadzone = Some(d);
            }
            "--trigger-threshold" => {
                a.trigger_threshold = Some(
                    value("--trigger-threshold")?
                        .parse()
                        .map_err(|_| "--trigger-threshold must be 0..255".to_string())?,
                );
            }
            "--no-rumble" => a.no_rumble = true,
            "--vidpid" => a.vidpid = Some(parse_vidpid(&value("--vidpid")?)?),
            "--format" => {
                a.format = Some(match value("--format")?.as_str() {
                    "dualsense" => Format::DualSense,
                    "ds4" => Format::Ds4,
                    other => return Err(format!("--format is dualsense or ds4, not {other:?}")),
                });
            }
            "--live" => a.live = true,
            "--list" => a.list = true,
            "-h" | "--help" => return Err(usage().to_string()),
            other => return Err(format!("unknown option {other:?}\n{}", usage())),
        }
    }
    if a.no_serial && !a.set.is_empty() {
        return Err(
            "--set needs the serial port; it cannot be combined with --no-serial".to_string(),
        );
    }
    if a.no_serial && a.pair {
        return Err(
            "--pair needs the serial port; it cannot be combined with --no-serial".to_string(),
        );
    }
    Ok(a)
}

/// The settings the arguments describe, and the CONFIG work that has to wait for the first STATUS:
/// `(reset first, keys to send after it)`. Python sent the frames in argument order after the first
/// STATUS; a `reset` wipes what came before it.
fn settings_from(a: &Args) -> (Settings, bool, Vec<(String, u16)>) {
    let mut s = Settings::default();
    if let Some(l) = a.layout {
        s.mapping.layout = l;
    }
    if let Some(d) = a.deadzone {
        s.mapping.deadzone = d;
    }
    if let Some(t) = a.trigger_threshold {
        s.mapping.trigger_threshold = t;
    }
    s.mapping.rumble = !a.no_rumble;
    s.devices.port = a.port.clone();
    s.devices.vidpid = a.vidpid;
    s.devices.format = a.format;
    // PING every 100 ms for the measurement, like `--latency`
    s.app.measure_in_background = !a.no_serial;
    let mut reset = false;
    let mut keys: Vec<(String, u16)> = Vec::new();
    for (key, value) in a.set.iter().flatten() {
        if *key == CFG_RESET {
            reset = true;
            keys.clear();
        } else if let Some(def) = key_by_id(*key) {
            keys.retain(|(n, _)| n != def.name);
            keys.push((def.name.to_string(), *value));
        }
    }
    (s, reset, keys)
}

fn print_list() {
    let hid = HidapiBackend::new().and_then(|mut b| b.enumerate());
    let entries = match hid {
        Ok(e) => e,
        Err(e) => {
            println!("HID enumeration failed: {e}");
            Vec::new()
        }
    };
    let ports = SerialportLister.list().unwrap_or_default();
    for line in describe_devices(&entries, &ports) {
        println!("{line}");
    }
}

// -------------------------------------------------------------------- main

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1).collect()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if args.list {
        print_list();
        return ExitCode::SUCCESS;
    }
    let (settings, reset_esp, keys) = settings_from(&args);
    let pref = args.priority.unwrap_or_default();
    let opts = BridgeOptions {
        priority: pref,
        no_serial: args.no_serial,
        pair_retry: args.pair,
        latency_text: true,
    };
    let fake_pad = args.fake_pad;
    // Arrival times of the `live` events (`--live`), for the rate and the gaps.
    let live_times: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_times = Arc::clone(&live_times);
    let sink: Arc<dyn Fn(BridgeEvent) + Send + Sync> = Arc::new(move |e| match e {
        BridgeEvent::Live(_) => sink_times.lock().unwrap().push(Instant::now()),
        BridgeEvent::Log(lines) => {
            for l in lines {
                match l.source {
                    LogSource::Esp32 => println!("[esp32] {}", l.text),
                    LogSource::App => println!("{}", l.text),
                }
            }
        }
        BridgeEvent::LatencyLine(l) => println!("{l}"),
        _ => {}
    });
    let bridge = Bridge::spawn_with(settings.clone(), sink, None, opts, move || {
        let mut deps = BridgeDeps::system(pref);
        if fake_pad {
            deps.hid = Box::new(FakePadBackend);
        }
        deps
    });
    let stop = Arc::new(AtomicBool::new(false));
    if args.seconds.is_none() {
        // Enter ends the run with a summary (EOF on stdin does not: it may be a service or a pipe)
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            let mut line = String::new();
            if matches!(std::io::stdin().lock().read_line(&mut line), Ok(n) if n > 0) {
                stop.store(true, Ordering::Release);
            }
        });
        println!("running; press Enter to stop and print the summary");
    }
    bridge.send(Command::Start);
    if args.live {
        bridge.send(Command::UiVisible(true));
    }
    if args.pair {
        bridge.send(Command::Pair);
    }
    let started = Instant::now();
    let mut config_sent = !(reset_esp || !keys.is_empty());
    let mut code = ExitCode::SUCCESS;
    loop {
        thread::sleep(Duration::from_millis(20));
        if let Some(limit) = args.seconds {
            if started.elapsed().as_secs_f64() >= limit {
                break;
            }
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        let state = bridge.state();
        if let Some(e) = &state.error {
            eprintln!("error: {e}");
            code = ExitCode::from(1);
            break;
        }
        // `--set` after the first STATUS, like Python: a reset first, then the keys
        if !config_sent && state.esp.as_ref().is_some_and(|e| e.status.is_some()) {
            config_sent = true;
            if reset_esp {
                bridge.send(Command::ResetEspConfig);
            }
            let mut s = settings.clone();
            for (name, value) in &keys {
                let _ = s.set_esp(name, *value);
            }
            bridge.send(Command::ApplySettings(Box::new(s)));
        }
    }
    let summary = bridge.latency_summary();
    bridge.shutdown();
    for line in summary {
        println!("{line}");
    }
    if args.live {
        println!("{}", live_rate(&live_times.lock().unwrap()));
    }
    code
}

/// "live events: 301 in 10.00 s = 30.0 Hz (gap ms: min 31.2, mean 33.3, max 36.9)", from the first event on.
fn live_rate(times: &[Instant]) -> String {
    let (Some(first), Some(last)) = (times.first(), times.last()) else {
        return "live events: none".to_string();
    };
    let span = last.duration_since(*first).as_secs_f64();
    let gaps: Vec<f64> = times
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1e3)
        .collect();
    let (min, max) = gaps
        .iter()
        .fold((f64::MAX, 0.0_f64), |(lo, hi), g| (lo.min(*g), hi.max(*g)));
    let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
    let hz = if span > 0.0 {
        (times.len() - 1) as f64 / span
    } else {
        0.0
    };
    format!(
        "live events: {} in {span:.2} s = {hz:.2} Hz (gap ms: min {min:.1}, mean {mean:.2}, max {max:.1})",
        times.len()
    )
}
