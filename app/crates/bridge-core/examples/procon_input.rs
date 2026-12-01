//! `procon_input`: a scripted INPUT source for the ESP32 firmware, with no gamepad needed.
//!
//! A protocol-level test tool. It opens the ESP32's serial port itself (DTR and RTS low, so the board is
//! not reset), speaks `docs/PROTOCOL.md` through `procon-protocol` and sends INPUT frames at 250 Hz:
//! centred sticks, IMU at rest (accel -688, 0, 4038, gyro 0) and the buttons you script. It prints LOG
//! frames, STATUS changes and one STATS line per second. It does not use the supervisor, so it shares no
//! behaviour with the app: only one program can hold the port, close the app first.
//!
//! ```text
//! cargo run -p bridge-core --example procon_input -- --port COM3 --duration 60
//! cargo run -p bridge-core --example procon_input -- --pair --press L+R --at 3 --hold 0.3
//! cargo run -p bridge-core --example procon_input -- --set sniff=0 --set gap=8 --press A --at 10 --hold 0.1 --count 5 --period 2
//! cargo run -p bridge-core --example procon_input -- --dump-frames 1      # no port: print the first frame
//! ```
//!
//! Exit code 0 when the run ended normally, 1 when the serial port failed, 2 for a bad command line.

use std::io::{Read, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use procon_protocol::{
    encode_command, encode_config, encode_input, key_by_name, pack_input, parse_stats,
    parse_status, status_name, FrameDecoder, ImuSample, Stats, BAUD, CFG_RESET, CMD_PAIR,
    INPUT_FRAME_LEN, INPUT_LEN, STATE_PAIRING, STATS_LEN, STATUS_LEN, T_INPUT, T_LOG, T_RUMBLE,
    T_STATS, T_STATUS,
};

const USAGE: &str = "\
procon_input: scripted INPUT source for the ESP32 firmware (no gamepad needed)

Usage: procon_input [options]

  --port NAME         serial port (default COM3)
  --press BUTTONS     buttons joined by +, e.g. A, L+R, Home. Names: Y X B A R ZR (right byte), Minus Plus
                      RStick LStick Home Capture (shared byte), Down Up Right Left L ZL (left byte), SR SL
                      (right byte), LSR LSL (left byte). Repeatable
  --at SECONDS        when the press of the previous --press starts (default 1)
  --hold SECONDS      how long it is held (default 0.2)
  --count N           press N times, --period seconds apart (default 1 time)
  --period SECONDS    time between presses of one --press (default 1)
  --pair              COMMAND 0x01 (forget the stored Switch, go discoverable); resent until STATE 1
  --command HEX@S     raw COMMAND byte S seconds in (e.g. 70@30: debug build only, close the link now)
  --reset             pulse RTS (EN) first: reboot the ESP32 and keep the port open
  --set KEY=VALUE     CONFIG frame (gap, mode, gyro, sniff, reset), sent at the start. Repeatable
  --duration SECONDS  stop after SECONDS (default: until Ctrl+C)
  --quiet-stats       print a STATS line only every 10 s (events still print at once)
  --dump-frames N     print the first N INPUT frames of the script as hex and exit; no port is opened
  --help              this text

Exit code 0 when the run ended normally, 1 when the serial port failed, 2 for a bad command line.
";

/// One INPUT frame every 4 ms.
const INPUT_PERIOD: Duration = Duration::from_millis(4);
/// IMU at rest: accel (-688, 0, 4038), gyro 0, the same in all three samples.
const IMU_REST: ImuSample = [-688, 0, 4038, 0, 0, 0];
/// Stick centre in the 12-bit Switch range.
const STICK_CENTER: (i32, i32) = (2048, 2048);

/// Button name (upper case) -> (index in the three button bytes, bit).
const BUTTONS: &[(&str, usize, u8)] = &[
    ("Y", 0, 0x01),
    ("X", 0, 0x02),
    ("B", 0, 0x04),
    ("A", 0, 0x08),
    ("SR", 0, 0x10),
    ("SL", 0, 0x20),
    ("R", 0, 0x40),
    ("ZR", 0, 0x80),
    ("MINUS", 1, 0x01),
    ("PLUS", 1, 0x02),
    ("RSTICK", 1, 0x04),
    ("LSTICK", 1, 0x08),
    ("HOME", 1, 0x10),
    ("CAPTURE", 1, 0x20),
    ("DOWN", 2, 0x01),
    ("UP", 2, 0x02),
    ("RIGHT", 2, 0x04),
    ("LEFT", 2, 0x08),
    ("LSR", 2, 0x10),
    ("LSL", 2, 0x20),
    ("L", 2, 0x40),
    ("ZL", 2, 0x80),
];

/// `A+B` -> the three button bytes.
fn parse_buttons(spec: &str) -> Result<[u8; 3], String> {
    let mut out = [0u8; 3];
    for name in spec.to_ascii_uppercase().split('+') {
        let Some(&(_, idx, bit)) = BUTTONS.iter().find(|(n, _, _)| *n == name) else {
            let known: Vec<&str> = BUTTONS.iter().map(|b| b.0).collect();
            return Err(format!(
                "unknown button {name:?} (known: {})",
                known.join(" ")
            ));
        };
        out[idx] |= bit;
    }
    Ok(out)
}

/// A scripted press: `count` presses of `hold` seconds, `period` apart, the first at `at`.
#[derive(Debug, Clone, PartialEq)]
struct Press {
    spec: String,
    buttons: [u8; 3],
    at: f64,
    hold: f64,
    count: u32,
    period: f64,
}

impl Press {
    fn new(spec: &str) -> Result<Self, String> {
        Ok(Self {
            spec: spec.to_owned(),
            buttons: parse_buttons(spec)?,
            at: 1.0,
            hold: 0.2,
            count: 1,
            period: 1.0,
        })
    }

    /// Held at `t` seconds into the run.
    fn held_at(&self, t: f64) -> bool {
        (0..self.count).any(|i| {
            let start = self.at + f64::from(i) * self.period;
            t >= start && t < start + self.hold
        })
    }
}

/// A CONFIG frame to send at the start: `(name, key, value)`.
type SetItem = (String, u8, u16);

/// `key=value` or `reset`, checked against the CONFIG table.
fn parse_set(text: &str) -> Result<SetItem, String> {
    let (name, value) = text.split_once('=').unwrap_or((text, ""));
    let name = name.trim().to_ascii_lowercase();
    if name == "reset" {
        return Ok((name, CFG_RESET, 0));
    }
    let names = || {
        procon_protocol::CONFIG_KEYS
            .iter()
            .map(|k| k.name)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some(def) = key_by_name(&name).filter(|_| !value.is_empty()) else {
        return Err(format!(
            "expected key=value, key one of {} or reset",
            names()
        ));
    };
    let v: i64 = value
        .trim()
        .parse()
        .map_err(|_| format!("{name} needs a number"))?;
    match u16::try_from(v) {
        Ok(v) if def.contains(v) => Ok((name, def.id, v)),
        _ => Err(format!("{name} must be {}..{}", def.min, def.max)),
    }
}

/// `70@30` -> (30 s, 0x70).
fn parse_command(text: &str) -> Result<(f64, u8), String> {
    let bad = || "--command expects HEX@SECONDS, e.g. 70@30".to_owned();
    let (byte, at) = text.split_once('@').ok_or_else(bad)?;
    let byte = u8::from_str_radix(byte.trim_start_matches("0x"), 16).map_err(|_| bad())?;
    let at: f64 = at.parse().map_err(|_| bad())?;
    Ok((at, byte))
}

#[derive(Debug, Default)]
struct Args {
    help: bool,
    port: String,
    presses: Vec<Press>,
    pair: bool,
    reset: bool,
    commands: Vec<(f64, u8)>,
    sets: Vec<SetItem>,
    duration: f64,
    quiet_stats: bool,
    dump_frames: Option<usize>,
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut a = Args {
        port: "COM3".to_owned(),
        ..Args::default()
    };
    let mut it = argv.iter();
    while let Some(flag) = it.next() {
        let mut value = |what: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs {what}"))
        };
        match flag.as_str() {
            "--help" | "-h" => a.help = true,
            "--port" => a.port = value("a port name")?,
            "--press" => a.presses.push(Press::new(&value("buttons")?)?),
            "--at" | "--hold" | "--period" => {
                let n: f64 = value("seconds")?
                    .parse()
                    .map_err(|_| format!("{flag} needs a number"))?;
                let p = a
                    .presses
                    .last_mut()
                    .ok_or_else(|| format!("{flag} needs a --press before it"))?;
                match flag.as_str() {
                    "--at" => p.at = n,
                    "--hold" => p.hold = n,
                    _ => p.period = n,
                }
            }
            "--count" => {
                let n: u32 = value("a number")?
                    .parse()
                    .map_err(|_| "--count needs a whole number".to_owned())?;
                let p = a
                    .presses
                    .last_mut()
                    .ok_or("--count needs a --press before it")?;
                p.count = n;
            }
            "--pair" => a.pair = true,
            "--reset" => a.reset = true,
            "--command" => a.commands.push(parse_command(&value("HEX@SECONDS")?)?),
            "--set" => a.sets.push(parse_set(&value("KEY=VALUE")?)?),
            "--duration" => {
                a.duration = value("seconds")?
                    .parse()
                    .map_err(|_| "--duration needs a number".to_owned())?;
            }
            "--quiet-stats" => a.quiet_stats = true,
            "--dump-frames" => {
                a.dump_frames = Some(
                    value("a count")?
                        .parse()
                        .map_err(|_| "--dump-frames needs a whole number".to_owned())?,
                );
            }
            other => return Err(format!("unknown option {other:?} (try --help)")),
        }
    }
    a.commands.sort_by(|x, y| x.0.total_cmp(&y.0));
    Ok(a)
}

/// The union of every press held at `t`.
fn buttons_at(presses: &[Press], t: f64) -> [u8; 3] {
    let mut out = [0u8; 3];
    for p in presses.iter().filter(|p| p.held_at(t)) {
        for (o, b) in out.iter_mut().zip(p.buttons) {
            *o |= b;
        }
    }
    out
}

fn input_payload(buttons: [u8; 3]) -> [u8; INPUT_LEN] {
    pack_input(buttons, STICK_CENTER, STICK_CENTER, &[IMU_REST; 3])
}

fn input_frame(buttons: [u8; 3]) -> [u8; INPUT_FRAME_LEN] {
    encode_input(&input_payload(buttons))
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `--dump-frames N`: the first N frames of the script, each checked by decoding it again. Offline.
fn dump_frames(args: &Args, n: usize) -> Result<(), String> {
    let mut decoder = FrameDecoder::new();
    for i in 0..n {
        let t = INPUT_PERIOD.as_secs_f64() * i as f64;
        let buttons = buttons_at(&args.presses, t);
        let frame = input_frame(buttons);
        println!("{}", hex(&frame));
        let mut seen = Vec::new();
        decoder.feed(&frame, t, |ftype, payload| {
            seen.push((ftype, payload.to_vec()))
        });
        if seen != [(T_INPUT, input_payload(buttons).to_vec())] {
            return Err(format!(
                "frame {i} did not decode back to its payload: {seen:?}"
            ));
        }
    }
    Ok(())
}

fn format_stats(t: f64, state: u8, s: &Stats) -> String {
    format!(
        "[{t:5.0}s] st={state} rep {:3} ref {:3} in {:3} | wait {:4}/{:4} us enq {:4}/{:4} us | \
         sniff {:5.2} ms | gap {} (eff {}) mode {} gyro {} allow_sniff {}",
        s.accepted,
        s.refused,
        s.inputs,
        s.wait_avg_us,
        s.wait_max_us,
        s.enq_avg_us,
        s.enq_max_us,
        s.sniff_ms(),
        s.gap_ms,
        s.eff_gap_ms,
        s.mode,
        s.gyro,
        s.allow_sniff
    )
}

/// The live run: open the port, then script, send and print until the duration ends.
fn run(args: &Args) -> Result<(), String> {
    let mut port = serialport::new(&args.port, BAUD)
        .timeout(Duration::from_millis(1))
        .dtr_on_open(false)
        .open()
        .map_err(|e| format!("cannot open {}: {e}", args.port))?;
    let io_err = |e: serialport::Error| format!("serial error: {e}");
    port.write_data_terminal_ready(false).map_err(io_err)?;
    port.write_request_to_send(false).map_err(io_err)?;

    if args.reset {
        // EN is wired to RTS on the usual dev boards; DTR (GPIO0) stays low = high level = normal boot.
        port.write_request_to_send(true).map_err(io_err)?;
        std::thread::sleep(Duration::from_millis(100));
        port.write_request_to_send(false).map_err(io_err)?;
        std::thread::sleep(Duration::from_millis(50));
        port.clear(serialport::ClearBuffer::Input).map_err(io_err)?;
    }

    let start = Instant::now();
    let say = |text: &str| println!("[{:6.2}] {text}", start.elapsed().as_secs_f64());
    let mut decoder = FrameDecoder::new();
    let neutral = input_frame([0; 3]);
    let mut state: Option<u8> = None;
    let mut pair_done = !args.pair;
    let mut last_pair_try = -10.0_f64;
    let mut sets_pending = args.sets.iter();
    let mut commands = args.commands.iter().peekable();
    let mut held_name = String::new();
    let mut last_stats_print = -100.0_f64;
    let mut next_tick = start;
    let mut buf = [0u8; 512];

    say(&format!(
        "{} open; {} press script(s){}",
        args.port,
        args.presses.len(),
        if args.pair { ", pairing" } else { "" }
    ));
    loop {
        let t = start.elapsed().as_secs_f64();
        if args.duration > 0.0 && t >= args.duration {
            return Ok(());
        }

        let write = |port: &mut Box<dyn serialport::SerialPort>, bytes: &[u8]| {
            port.write_all(bytes)
                .map_err(|e| format!("serial error: {e}"))
        };
        if !pair_done && t - last_pair_try >= 1.0 {
            last_pair_try = t;
            write(&mut port, &encode_command(CMD_PAIR))?;
        }
        while let Some(&(_, byte)) = commands.next_if(|c| t >= c.0) {
            write(&mut port, &encode_command(byte))?;
            say(&format!("COMMAND 0x{byte:02X}"));
        }
        if t >= 0.3 {
            if let Some((name, key, value)) = sets_pending.next() {
                write(&mut port, &encode_config(*key, *value))?;
                say(&format!("CONFIG {name} (key 0x{key:02X}) = {value}"));
            }
        }

        let buttons = buttons_at(&args.presses, t);
        let held: Vec<&str> = args
            .presses
            .iter()
            .filter(|p| p.held_at(t))
            .map(|p| p.spec.as_str())
            .collect();
        let held = held.join("+");
        if held != held_name {
            say(&format!(
                "buttons: {}",
                if held.is_empty() { "none" } else { &held }
            ));
            held_name = held;
        }
        write(
            &mut port,
            &if buttons == [0; 3] {
                neutral
            } else {
                input_frame(buttons)
            },
        )?;

        next_tick += INPUT_PERIOD;
        loop {
            let waiting = port.bytes_to_read().map_err(io_err)? as usize;
            if waiting > 0 {
                let want = waiting.min(buf.len());
                let n = match port.read(&mut buf[..want]) {
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::TimedOut => 0,
                    Err(e) => return Err(format!("serial error: {e}")),
                };
                let now = start.elapsed().as_secs_f64();
                decoder.feed(&buf[..n], now, |ftype, payload| match ftype {
                    T_LOG if !payload.is_empty() => {
                        say(&format!("[esp32] {}", String::from_utf8_lossy(payload)));
                    }
                    T_STATUS if payload.len() == STATUS_LEN => {
                        if let Ok((new_state, leds)) = parse_status(payload) {
                            if state != Some(new_state) {
                                say(&format!(
                                    "STATUS {} ({new_state}), player LEDs 0x{leds:02X}",
                                    status_name(new_state).unwrap_or("?")
                                ));
                                if new_state == STATE_PAIRING {
                                    pair_done = true;
                                }
                            }
                            state = Some(new_state);
                        }
                    }
                    T_STATS if payload.len() == STATS_LEN => {
                        if !args.quiet_stats || now - last_stats_print >= 10.0 {
                            last_stats_print = now;
                            if let Ok(s) = parse_stats(payload) {
                                println!("{}", format_stats(now, state.unwrap_or(255), &s));
                            }
                        }
                    }
                    T_RUMBLE if !payload.is_empty() => say(&format!("RUMBLE {}", hex(payload))),
                    _ => {}
                });
            }
            let now = Instant::now();
            if now >= next_tick {
                if now - next_tick > Duration::from_millis(100) {
                    next_tick = now; // fell behind (a stall): do not burst to catch up
                }
                break;
            }
            if next_tick - now > Duration::from_millis(2) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("procon_input: {e}");
            return ExitCode::from(2);
        }
    };
    if args.help {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if let Some(n) = args.dump_frames {
        return match dump_frames(&args, n) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("procon_input: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            println!("{e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Result<Args, String> {
        parse_args(
            &line
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn rest_frame_is_the_documented_bytes() {
        let frame = hex(&input_frame([0; 3]));
        assert!(
            frame.starts_with("a5 5a 10 2d 00 00 00 00 08 80 00 08 80 50 fd 00 00 c6 0f"),
            "{frame}"
        );
    }

    #[test]
    fn buttons_join_with_plus_and_are_case_insensitive() {
        assert_eq!(parse_buttons("l+r").unwrap(), [0x40, 0x00, 0x40]);
        assert_eq!(parse_buttons("Home").unwrap(), [0x00, 0x10, 0x00]);
        assert!(parse_buttons("A+Nope")
            .unwrap_err()
            .contains("unknown button"));
    }

    #[test]
    fn modifiers_apply_to_the_last_press_and_need_one() {
        let a = args("--press A --at 3 --hold 0.5 --count 3 --period 2 --press B").unwrap();
        assert_eq!(a.presses.len(), 2);
        assert_eq!(
            (
                a.presses[0].at,
                a.presses[0].hold,
                a.presses[0].count,
                a.presses[0].period
            ),
            (3.0, 0.5, 3, 2.0)
        );
        assert_eq!((a.presses[1].at, a.presses[1].count), (1.0, 1));
        assert!(args("--at 3")
            .unwrap_err()
            .contains("needs a --press before it"));
    }

    #[test]
    fn press_windows_repeat_by_period() {
        let a = args("--press A --at 1 --hold 0.2 --count 2 --period 5").unwrap();
        let p = &a.presses[0];
        assert!(!p.held_at(0.9) && p.held_at(1.1) && !p.held_at(1.3));
        assert!(p.held_at(6.1) && !p.held_at(11.1));
        assert_eq!(buttons_at(&a.presses, 1.1), [0x08, 0, 0]);
        assert_eq!(buttons_at(&a.presses, 3.0), [0, 0, 0]);
    }

    #[test]
    fn set_checks_the_config_table() {
        assert_eq!(parse_set("sniff=0").unwrap(), ("sniff".to_owned(), 0x04, 0));
        assert_eq!(parse_set("reset").unwrap().1, CFG_RESET);
        assert!(parse_set("gap=500").unwrap_err().contains("must be"));
        assert!(parse_set("nope=1")
            .unwrap_err()
            .contains("expected key=value"));
        assert!(parse_set("gap").unwrap_err().contains("expected key=value"));
        assert!(parse_set("gap=x").unwrap_err().contains("needs a number"));
    }

    #[test]
    fn commands_parse_and_sort() {
        let a = args("--command 71@9 --command 70@30 --command 0x72@2").unwrap();
        assert_eq!(a.commands, vec![(2.0, 0x72), (9.0, 0x71), (30.0, 0x70)]);
        assert!(args("--command 70").is_err());
    }

    #[test]
    fn dump_frames_round_trips_through_the_decoder() {
        let a = args("--press A --at 0 --hold 0.01 --dump-frames 5").unwrap();
        assert_eq!(a.dump_frames, Some(5));
        dump_frames(&a, 5).unwrap();
    }

    #[test]
    fn stats_line_keeps_its_layout() {
        let s = Stats {
            accepted: 125,
            gap_ms: 8,
            eff_gap_ms: 8,
            ..Stats::default()
        };
        let line = format_stats(12.0, 4, &s);
        assert!(
            line.starts_with("[   12s] st=4 rep 125 ref   0 in   0 | wait    0/   0 us"),
            "{line}"
        );
        assert!(
            line.ends_with("gap 8 (eff 8) mode 0 gyro 0 allow_sniff 0"),
            "{line}"
        );
    }
}
