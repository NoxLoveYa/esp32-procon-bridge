//! Pad discovery, opening and setup (`hid.rs`): ports the pad-setup, bus-type and Omega tests of
//! `pc/tests/test_bridge.py`, plus `#[ignore]`d measurements against the real pad.
//!
//! The real-pad tests only read: they open the pad through hidapi, ask for the calibration feature report
//! (a read) and never write an output or feature report. Run them with the receiver plugged in:
//!
//! ```text
//! cargo test -p bridge-core --release --test hid -- --ignored --nocapture real_pad
//! ```

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bridge_core::hid::{
    find_pads, open_pad, pc_mode_receiver_present, setup_pad, Bus, HidBackend, HidEntry,
    HidapiBackend, PadOpenError, PadOpenOptions, SetupInput,
};
use bridge_core::io::{Clock, FrameWriter, Handoff, LinkLost, LinkShared, MonotonicClock, PadLost};
use bridge_core::parse::{
    is_no_rumble, known_format, parse_calibration, DS4_CALIB_BT_ID, DS4_CALIB_BT_LEN,
    DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN, DS_CALIB_ID, DS_CALIB_LEN, FORMATS,
};
use bridge_core::pump::spawn_input;
use bridge_core::stats::{format_line, format_summary, header, summarize, LatencyStats};
use bridge_core::sys::{self, PriorityPref};
use bridge_core::telemetry::{input_channel, PumpEvent};
use bridge_core::testkit::fake_hid::{FakeHid, FakeHidBackend};
use bridge_core::testkit::{CalReport, Ds4Report, DsReport, VirtualClock};
use bridge_core::{ConvSettings, Format, ImuCalibration};

fn entry(path: &str, vid: u16, pid: u16, usage_page: u16, usage: u16, bus: Bus) -> HidEntry {
    HidEntry {
        path: path.to_string(),
        vid,
        pid,
        product: Some("Wireless Controller".to_string()),
        manufacturer: None,
        usage_page,
        usage,
        bus,
    }
}

fn clock() -> Arc<VirtualClock> {
    Arc::new(VirtualClock::new())
}

fn now_times(c: &Arc<VirtualClock>, n: usize) -> Vec<f64> {
    vec![c.now(); n]
}

fn input(format: Option<Format>, bus: Option<bool>) -> SetupInput {
    SetupInput {
        format,
        bus_bluetooth: bus,
        vid: 0x054C,
        pid: 0x05C4,
        has_motors: true,
        conv: ConvSettings::default(),
    }
}

fn ds4_bt_calibration(id: u8, len: usize) -> Result<Vec<u8>, PadLost> {
    Ok(CalReport {
        report_id: id,
        length: len,
        ds4_bluetooth: true,
        ..Default::default()
    }
    .build())
}

// ------------------------------------------------------------ bus / bluetooth

#[test]
fn bus_is_bluetooth() {
    assert_eq!(Bus::Usb.is_bluetooth(), Some(false));
    assert_eq!(Bus::Bluetooth.is_bluetooth(), Some(true));
    assert_eq!(Bus::Unknown.is_bluetooth(), None);
}

#[test]
fn ds4_over_usb_uses_calibration_0x02_and_can_rumble() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30)).make(|_| Ds4Report::default().build());
    let (setup, info) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::Ds4), Some(false)),
    )
    .unwrap();
    assert!(!setup.bluetooth && !info.bluetooth);
    assert_eq!(
        dev.feature_requests(),
        vec![(DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN)]
    );
    assert!(setup.rumble_capable());
}

#[test]
fn ds4_bluetooth_by_bus_type_uses_calibration_0x05_and_skips_rumble() {
    // USB-shaped reports, but the bus says Bluetooth: the bus wins
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30))
        .make(|_| Ds4Report::default().build())
        .features(ds4_bt_calibration);
    let (setup, _) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::Ds4), Some(true)),
    )
    .unwrap();
    assert!(setup.bluetooth && setup.calibration.from_device);
    assert_eq!(
        dev.feature_requests(),
        vec![(DS4_CALIB_BT_ID, DS4_CALIB_BT_LEN)]
    );
    assert!(!setup.rumble_capable()); // Bluetooth output reports are not implemented
}

#[test]
fn ds4_bus_unknown_falls_back_to_guessing_from_the_reports() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30))
        .make(|_| {
            Ds4Report {
                bt: true,
                ..Default::default()
            }
            .build()
        })
        .features(ds4_bt_calibration);
    let (setup, _) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::Ds4), None),
    )
    .unwrap();
    assert!(setup.bluetooth && setup.calibration.from_device);
    assert_eq!(
        dev.feature_requests(),
        vec![(DS4_CALIB_BT_ID, DS4_CALIB_BT_LEN)]
    );

    let dev = FakeHid::new(&c, now_times(&c, 30)).make(|_| Ds4Report::default().build());
    let (setup, _) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::Ds4), None),
    )
    .unwrap();
    assert!(!setup.bluetooth);
    assert_eq!(
        dev.feature_requests(),
        vec![(DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN)]
    );
}

#[test]
fn dualsense_over_bluetooth_calibration_retry_parses_the_dualsense_layout() {
    // The first feature read fails; the retry must not use the DS4 Bluetooth layout.
    let c = clock();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let dev = FakeHid::new(&c, now_times(&c, 30)).features(move |id, len| {
        if seen.fetch_add(1, Ordering::Relaxed) == 0 {
            return Err(PadLost("busy".to_string()));
        }
        Ok(CalReport {
            report_id: id,
            length: len,
            gyro_bias: [10, 20, 30],
            gyro_plus: [8000, 8100, 8200],
            gyro_minus: [-7000, -7100, -7200],
            ..Default::default()
        }
        .build())
    });
    let (setup, _) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::DualSense), Some(true)),
    )
    .unwrap();
    assert!(setup.bluetooth && setup.calibration.from_device);
    assert_eq!(dev.feature_requests(), vec![(DS_CALIB_ID, DS_CALIB_LEN); 2]);
    let expect = parse_calibration(
        &CalReport {
            gyro_bias: [10, 20, 30],
            gyro_plus: [8000, 8100, 8200],
            gyro_minus: [-7000, -7100, -7200],
            ..Default::default()
        }
        .build(),
        false,
    );
    assert_eq!(setup.calibration, expect);
}

#[test]
fn a_known_pad_and_bus_are_not_peeked_and_the_device_stays_blocking() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30));
    setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::DualSense), Some(false)),
    )
    .unwrap();
    assert!(dev.is_blocking() && dev.read_timeouts().is_empty());
}

#[test]
fn an_unknown_layout_is_voted_from_the_reports() {
    let c = clock();
    let ds = FakeHid::new(&c, now_times(&c, 30));
    let (setup, info) = setup_pad(&mut ds.clone(), c.as_ref(), &input(None, Some(false))).unwrap();
    assert_eq!(setup.format, Format::DualSense);
    assert!(!info.layout_assumed);
    assert!(ds.read_timeouts().iter().all(|t| *t == 50)); // peeked with read(.., 50)
    assert_eq!(ds.read_timeouts().len(), 20); // at most 20 reports

    let d4 = FakeHid::new(&c, now_times(&c, 30)).make(|_| Ds4Report::default().build());
    let (setup, _) = setup_pad(&mut d4.clone(), c.as_ref(), &input(None, Some(false))).unwrap();
    assert_eq!(setup.format, Format::Ds4);
    assert_eq!(
        d4.feature_requests(),
        vec![(DS4_CALIB_USB_ID, DS4_CALIB_USB_LEN)]
    );
}

#[test]
fn an_unreadable_layout_assumes_dualsense_with_a_warning() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30)).make(|_| vec![0x77; 20]);
    let (setup, info) = setup_pad(&mut dev.clone(), c.as_ref(), &input(None, Some(false))).unwrap();
    assert_eq!(setup.format, Format::DualSense);
    assert!(info.layout_assumed);
    let lines = info.lines("1234:5678 X");
    assert!(lines[0].starts_with("warning: cannot tell the report layout; assuming dualsense"));
    assert!(
        lines[1].starts_with("controller: 1234:5678 X  layout=dualsense  USB  IMU calibration:")
    );
}

#[test]
fn a_pad_with_no_reports_while_peeking_ends_the_peek_after_a_second() {
    let c = clock();
    let start = c.now();
    let dev = FakeHid::new(&c, vec![]).end(start + 10.0);
    let (setup, info) = setup_pad(&mut dev.clone(), c.as_ref(), &input(None, None)).unwrap();
    assert!(info.layout_assumed && !setup.bluetooth);
    assert!(c.now() - start <= 1.1, "{} s", c.now() - start);
}

#[test]
fn a_pad_that_fails_while_peeking_is_an_error() {
    let c = clock();
    let start = c.now();
    let dev = FakeHid::new(&c, vec![]).end(start + 0.05);
    assert!(setup_pad(&mut dev.clone(), c.as_ref(), &input(None, None)).is_err());
}

#[test]
fn setup_lines_say_what_python_said() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30)).features(ds4_bt_calibration);
    let (_, info) = setup_pad(
        &mut dev.clone(),
        c.as_ref(),
        &input(Some(Format::DualSense), Some(true)),
    )
    .unwrap();
    // DualSense over Bluetooth with a user who wants rumble: the Bluetooth note
    let lines = info.lines("054C:0CE6 DualSense");
    assert_eq!(lines.len(), 2);
    assert!(lines[0].contains("layout=dualsense  Bluetooth  IMU calibration:"));
    assert_eq!(
        lines[1],
        "note: Bluetooth output reports are not implemented, rumble disabled"
    );
}

// -------------------------------------------------------------- enumeration

#[test]
fn find_pads_keeps_known_gamepad_interfaces_and_sorts_gamepads_first() {
    let entries = vec![
        entry("kbd", 0x046D, 0xC31C, 1, 6, Bus::Usb), // not a known pad
        entry("ds-vendor", 0x054C, 0x0CE6, 0xFF00, 1, Bus::Usb), // vendor page: skipped
        entry("ds-other", 0x054C, 0x0CE6, 0x0D, 5, Bus::Usb),
        entry("ds-pad", 0x054C, 0x0CE6, 1, 5, Bus::Usb),
        entry("ds4", 0x054C, 0x05C4, 1, 4, Bus::Bluetooth),
    ];
    let paths: Vec<_> = find_pads(&entries, None)
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(paths, ["ds-pad", "ds4", "ds-other"]);
    // an explicit VID:PID overrides the table and keeps vendor interfaces
    let paths: Vec<_> = find_pads(&entries, Some((0x054C, 0x0CE6)))
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(paths, ["ds-pad", "ds-vendor", "ds-other"]);
    let paths: Vec<_> = find_pads(&entries, Some((0x046D, 0xC31C)))
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(paths, ["kbd"]);
}

fn omega_entries() -> Vec<HidEntry> {
    let base = HidEntry {
        path: String::new(),
        vid: 0x1B1C,
        pid: 0x3A29,
        product: Some("SCUF OMEGA WIRELESS RECEIVER".to_string()),
        manufacturer: Some("Corsair".to_string()),
        usage_page: 0,
        usage: 0,
        bus: Bus::Usb,
    };
    vec![
        HidEntry {
            path: "vendor-ff42".into(),
            usage_page: 0xFF42,
            usage: 1,
            ..base.clone()
        },
        HidEntry {
            path: "gamepad".into(),
            usage_page: 1,
            usage: 5,
            ..base.clone()
        },
        HidEntry {
            path: "vendor-fff0".into(),
            usage_page: 0xFFF0,
            usage: 0x40,
            ..base
        },
    ]
}

fn omega_dev(c: &Arc<VirtualClock>) -> FakeHid {
    // the measured at-rest values: gyro about (30, 4, 60), accel about (-333, 8178, 2034)
    FakeHid::new(
        c,
        (0..300).map(|i| c.now() + 0.004 * f64::from(i)).collect(),
    )
    .make(|_| {
        DsReport {
            gyro: [30, 4, 60],
            accel: [-333, 8178, 2034],
            ..Default::default()
        }
        .build()
    })
    .without_features()
    .end(c.now() + 2.0)
}

#[test]
fn the_omega_is_known_as_a_dualsense_layout_device_without_rumble() {
    assert_eq!(known_format(0x1B1C, 0x3A29), Some(Format::DualSense));
    assert!(is_no_rumble(0x1B1C, 0x3A29));
    assert!(!is_no_rumble(0x054C, 0x0CE6));
    assert_eq!(FORMATS.len(), 2);
}

#[test]
fn find_pads_picks_only_the_gamepad_interface_of_the_omega() {
    let entries = omega_entries();
    let paths: Vec<_> = find_pads(&entries, None)
        .iter()
        .map(|e| e.path.as_str())
        .collect();
    assert_eq!(paths, ["gamepad"]);
    // an explicit VID:PID keeps every interface, the gamepad one first
    let paths = find_pads(&entries, Some((0x1B1C, 0x3A29)));
    assert_eq!(paths.len(), 3);
    assert_eq!(paths[0].path, "gamepad");
}

#[test]
fn the_omega_opens_as_dualsense_usb_with_nominal_scales_and_no_output_reports() {
    let c = clock();
    let dev = omega_dev(&c);
    let mut backend = FakeHidBackend::new(omega_entries()).with_device("gamepad", dev.clone());
    let opened = open_pad(&mut backend, c.as_ref(), &PadOpenOptions::default()).expect("opens");
    assert_eq!(opened.setup.format, Format::DualSense);
    assert!(!opened.setup.bluetooth);
    assert!(
        !opened.setup.calibration.from_device
            && opened.setup.calibration == ImuCalibration::default()
    );
    // asked twice (the DualSense preload and the retry), always for the same report
    let asked = dev.feature_requests();
    assert!(!asked.is_empty() && asked.iter().all(|r| *r == (DS_CALIB_ID, DS_CALIB_LEN)));
    let lines = opened.lines().join("\n");
    assert!(
        lines.contains("nominal scales")
            && !lines.contains("NOT available")
            && !lines.contains("warning")
    );
    assert!(lines.contains("no rumble motors"));
    assert!(
        lines.contains("controller: 1B1C:3A29 SCUF OMEGA WIRELESS RECEIVER  layout=dualsense  USB")
    );
    // rumble is off for this device even though the user did not turn it off
    assert!(!opened.setup.has_motors && !opened.setup.rumble_capable());
    drop(opened); // closing it writes nothing, not even a stop
    assert!(dev.writes().is_empty());
}

#[test]
fn the_omega_with_a_vidpid_override_is_also_rumble_free() {
    let c = clock();
    let dev = omega_dev(&c);
    let mut backend = FakeHidBackend::new(omega_entries()).with_device("gamepad", dev);
    let opts = PadOpenOptions {
        vidpid: Some((0x1B1C, 0x3A29)),
        ..Default::default()
    };
    let opened = open_pad(&mut backend, c.as_ref(), &opts).unwrap();
    assert_eq!(opened.setup.format, Format::DualSense);
    assert!(!opened.setup.rumble_capable());
    assert_eq!(backend.opened, vec!["gamepad"]); // the gamepad interface opened first, and it worked
}

#[test]
fn the_pc_mode_receiver_only_produces_a_hint() {
    let mut entries = vec![entry("pcmode", 0x1B1C, 0x3A2A, 1, 5, Bus::Usb)];
    assert!(pc_mode_receiver_present(&entries));
    assert!(find_pads(&entries, None).is_empty());
    entries.clear();
    assert!(!pc_mode_receiver_present(&entries));
}

// -------------------------------------------------------------------- open

#[test]
fn open_reads_the_bus_type_from_enumeration() {
    let c = clock();
    let dev = FakeHid::new(&c, now_times(&c, 30))
        .make(|_| Ds4Report::default().build())
        .features(ds4_bt_calibration);
    let mut backend = FakeHidBackend::new(vec![entry("p", 0x054C, 0x05C4, 1, 5, Bus::Bluetooth)])
        .with_device("p", dev);
    let opened = open_pad(&mut backend, c.as_ref(), &PadOpenOptions::default()).unwrap();
    assert!(opened.setup.bluetooth && opened.info.bluetooth);
    assert_eq!(opened.setup.format, Format::Ds4);
    assert_eq!(opened.name, "054C:05C4 Wireless Controller");
}

#[test]
fn open_failures_say_what_happened() {
    let c = clock();
    let mut none = FakeHidBackend::new(vec![entry("kbd", 0x046D, 0xC31C, 1, 6, Bus::Usb)]);
    assert_eq!(
        open_pad(&mut none, c.as_ref(), &PadOpenOptions::default()).unwrap_err(),
        PadOpenError::NotFound
    );
    // listed, but nothing opens: held exclusively, or hidden by HidHide / DS4Windows
    let mut locked =
        FakeHidBackend::new(vec![entry("p", 0x054C, 0x0CE6, 1, 5, Bus::Usb)]).with_unopenable("p");
    match open_pad(&mut locked, c.as_ref(), &PadOpenOptions::default()).unwrap_err() {
        PadOpenError::CannotOpen {
            candidates,
            last_error,
        } => {
            assert_eq!(candidates, 1);
            assert!(last_error.contains("access denied"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn open_skips_a_candidate_that_fails_and_prefers_the_saved_path() {
    let c = clock();
    let good = FakeHid::new(&c, now_times(&c, 30));
    let entries = vec![
        entry("a", 0x054C, 0x0CE6, 1, 5, Bus::Usb),
        entry("b", 0x054C, 0x0CE6, 1, 5, Bus::Usb),
        entry("c", 0x054C, 0x0CE6, 1, 5, Bus::Usb),
    ];
    let mut backend = FakeHidBackend::new(entries.clone())
        .with_unopenable("a")
        .with_device("b", good.clone())
        .with_device("c", good.clone());
    let opened = open_pad(&mut backend, c.as_ref(), &PadOpenOptions::default()).unwrap();
    assert_eq!(
        (opened.entry.path.as_str(), backend.opened.as_slice()),
        ("b", ["a".to_string(), "b".to_string()].as_slice())
    );
    let mut backend = FakeHidBackend::new(entries)
        .with_unopenable("a")
        .with_device("b", good.clone())
        .with_device("c", good);
    let opts = PadOpenOptions {
        prefer_path: Some("c".to_string()),
        ..Default::default()
    };
    assert_eq!(
        open_pad(&mut backend, c.as_ref(), &opts)
            .unwrap()
            .entry
            .path,
        "c"
    );
    assert_eq!(backend.opened, vec!["c"]);
}

#[test]
fn a_setup_failure_skips_the_candidate_too() {
    let c = clock();
    let start = c.now();
    // layout unknown (override VID:PID) and the pad is gone while peeking: the next candidate wins
    let dead = FakeHid::new(&c, vec![]).end(start + 0.01);
    let alive = FakeHid::new(&c, vec![start + 20.0; 1]).end(start + 60.0);
    let mut backend = FakeHidBackend::new(vec![
        entry("dead", 0x1234, 0x5678, 1, 5, Bus::Unknown),
        entry("alive", 0x1234, 0x5678, 1, 5, Bus::Unknown),
    ])
    .with_device("dead", dead)
    .with_device("alive", alive);
    let opts = PadOpenOptions {
        vidpid: Some((0x1234, 0x5678)),
        ..Default::default()
    };
    let opened = open_pad(&mut backend, c.as_ref(), &opts).unwrap();
    assert_eq!(opened.entry.path, "alive");
    assert!(opened.info.layout_assumed);
}

// ---------------------------------------------------------------- real pad

/// A link that takes the frames and does nothing: the PC side alone, like Python's `--no-serial`.
struct NullWriter;

impl FrameWriter for NullWriter {
    fn write(&mut self, _bytes: &[u8]) -> Result<(), LinkLost> {
        Ok(())
    }
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Enumerate and open whatever known pad is plugged in, read-only.
#[test]
#[ignore = "needs a plugged-in controller; see the module docs"]
fn real_pad_lists_and_opens() {
    let mut backend = HidapiBackend::new().expect("hidapi");
    let entries = backend.enumerate().expect("enumerate");
    let pads = find_pads(&entries, None);
    println!(
        "{} HID interfaces, {} candidate pad(s)",
        entries.len(),
        pads.len()
    );
    for e in &pads {
        println!(
            "  {}  usage {:02X}/{:02X}  {:?}  {}",
            e.name(),
            e.usage_page,
            e.usage,
            e.bus,
            e.path
        );
    }
    let clock = MonotonicClock::new();
    let opened = open_pad(&mut backend, &clock, &PadOpenOptions::default()).expect("a pad opens");
    for line in opened.lines() {
        println!("{line}");
    }
    println!("rumble capable: {}", opened.setup.rumble_capable());
}

/// 10 s (`BRIDGE_PROBE_SECONDS`) of the real input loop on the real pad with a null writer: the
/// numbers of Python's `--latency --no-serial`, plus the applied scheduling and the timer resolution.
/// `BRIDGE_PROBE_PRIORITY` = mmcss (default), tc or normal; `BRIDGE_PROBE_PING=1` also builds PING+INPUT.
#[test]
#[ignore = "needs a plugged-in controller; see the module docs"]
fn real_pad_measurement_with_a_null_writer() {
    let seconds: f64 = env_or("BRIDGE_PROBE_SECONDS", 10.0);
    let pref = std::env::var("BRIDGE_PROBE_PRIORITY")
        .ok()
        .and_then(|v| PriorityPref::from_name(&v))
        .unwrap_or_default();
    let ping = std::env::var("BRIDGE_PROBE_PING").is_ok_and(|v| v == "1");

    // 1 ms timer: a wait the way hidapi does it, before and after the tuning. This process has no window.
    let timer_before = sys::timer_resolution();
    let wait_before = sys::probe_wait(1, 100);
    let tuning = sys::tune_process();
    println!("process tuning: {}", tuning.report().describe());
    let wait_after = sys::probe_wait(1, 100);
    let timer_after = sys::timer_resolution();
    println!(
        "wait(1 ms) before tuning: avg {:.3} ms max {:.3} ms | with tuning: avg {:.3} ms max {:.3} ms",
        wait_before.avg_ms, wait_before.max_ms, wait_after.avg_ms, wait_after.max_ms
    );
    println!(
        "system timer resolution: before {:?} ms, with tuning {:?} ms (finest {:?} ms)",
        timer_before.map(|t| t.current_ms()),
        timer_after.map(|t| t.current_ms()),
        timer_after.map(|t| f64::from(t.finest_100ns) / 10_000.0)
    );

    let clock = Arc::new(MonotonicClock::new());
    let mut backend = HidapiBackend::new().expect("hidapi");
    let opened =
        open_pad(&mut backend, clock.as_ref(), &PadOpenOptions::default()).expect("a pad opens");
    for line in opened.lines() {
        println!("{line}");
    }
    println!("priority: asked {pref:?}");

    let (ends, mut sup) = input_channel();
    let c: Arc<dyn Clock> = clock.clone();
    let thread = spawn_input(c, ends, pref).expect("spawn");
    let shared = Arc::clone(sup.shared());
    let start = Instant::now();
    while !shared.is_running() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    println!(
        "priority applied: {}",
        shared.priority().map_or("?", |m| m.as_str())
    );
    let link_shared = Arc::new(LinkShared::new(clock.now()));
    assert!(sup
        .hand_off(Handoff::Pad(opened.port, opened.setup))
        .is_ok());
    assert!(sup
        .hand_off(Handoff::Link(Box::new(NullWriter), link_shared))
        .is_ok());
    if ping {
        assert!(sup.send(bridge_core::io::InputCtl::Ping(true)).is_ok());
    }

    // The supervisor's job in miniature: drain on a 30 Hz tick into the latency stats, print per second.
    let mut stats = LatencyStats::new();
    let mut all_proc: Vec<f64> = Vec::new();
    let mut all_interval: Vec<f64> = Vec::new();
    println!("{}", header());
    let run_start = Instant::now();
    let mut last_line = Instant::now();
    let mut events = Vec::new();
    let mut counters_prev = shared.counters();
    while run_start.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(33));
        sup.drain_samples(|r| {
            stats.record_report(r.interval_opt(), r.proc);
            all_proc.push(r.proc);
            if let Some(i) = r.interval_opt() {
                all_interval.push(i);
            }
        });
        sup.drain_events(|e| events.push(e));
        let dt = last_line.elapsed().as_secs_f64();
        if dt >= 1.0 {
            let c = shared.counters();
            stats.keepalives += c.keepalives - counters_prev.keepalives;
            counters_prev = c;
            let w = stats.take();
            println!(
                "{}",
                format_line(run_start.elapsed().as_secs_f64(), dt, &w, None)
            );
            last_line = Instant::now();
        }
    }
    let elapsed = run_start.elapsed().as_secs_f64();
    // the timer resolution holds while the pump runs and the process has no window
    let wait_running = sys::probe_wait(8, 25);
    thread.stop_and_join().expect("join");
    sup.drain_samples(|r| {
        stats.record_report(r.interval_opt(), r.proc);
        all_proc.push(r.proc);
        if let Some(i) = r.interval_opt() {
            all_interval.push(i);
        }
    });
    sup.drain_events(|e| events.push(e));
    let counters = shared.counters();
    stats.keepalives += counters.keepalives - counters_prev.keepalives;
    let _ = stats.take(); // the last partial window joins the totals
    for line in format_summary(&stats, elapsed) {
        println!("{line}");
    }
    let pad_events: Vec<_> = events
        .iter()
        .filter(|e| !matches!(e, PumpEvent::Exited { .. }))
        .collect();
    println!("events: {pad_events:?}");
    println!(
        "reports {} in {:.2} s = {:.1} /s, keep-alives {}, unparsed {}, samples dropped {}",
        counters.reports,
        elapsed,
        counters.reports as f64 / elapsed,
        counters.keepalives,
        counters.unparsed,
        counters.samples_dropped,
    );
    println!(
        "wait(8 ms) while the pump runs, process tuned, no window: avg {:.3} ms max {:.3} ms",
        wait_running.avg_ms, wait_running.max_ms
    );
    let us = |v: f64| v * 1e6;
    if let (Some(p), Some(i)) = (summarize(&all_proc, true), summarize(&all_interval, true)) {
        println!(
            "PC processing (hid read returned -> write returned): avg {:.1} us, p99 {:.1} us, max {:.1} us (n {})",
            us(p.mean),
            us(p.p99.unwrap_or(f64::NAN)),
            us(p.max),
            p.n
        );
        println!(
            "report interval: mean {:.3} ms, sd {:.3} ms, min {:.3} ms, p99 {:.3} ms, max {:.3} ms",
            i.mean * 1e3,
            i.sd * 1e3,
            i.min * 1e3,
            i.p99.unwrap_or(f64::NAN) * 1e3,
            i.max * 1e3
        );
    }
    drop(tuning);
    let wait_ended = sys::probe_wait(8, 25);
    println!(
        "wait(8 ms) after the process tuning ended: avg {:.3} ms max {:.3} ms",
        wait_ended.avg_ms, wait_ended.max_ms
    );
    assert!(
        counters.reports > 0,
        "the pad produced no reports (is it on?)"
    );
}
