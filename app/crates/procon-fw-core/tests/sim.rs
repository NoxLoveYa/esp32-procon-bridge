//! Host simulation of the whole core: the scenarios S01..S15 of docs/V2-DESIGN.md 3.12.3.
//!
//! Each scenario runs a `Bridge<FakePlatform>` under the `Sim` scheduler (virtual clock, the firmware's
//! tasks, a Switch that pairs, handshakes, sleeps, refuses). The expectations are the behaviour of
//! the C firmware's `bt_hid.c` as the README and the code describe it: event and action sequences with their
//! timings. Where the C quantises (a hold of 45 ms is `now_ms() + 45`, so 44..45 ms; the manager polls
//! every 200 ms) the bounds say so.

mod common;

use std::cell::Cell;
use std::rc::Rc;

use procon_fw_core::bridge::{
    retry_delay_ms, Bridge, STATE_CONNECTING, STATE_HANDSHAKE, STATE_IDLE, STATE_PAIRING,
    STATE_STREAMING,
};
use procon_fw_core::hal::{
    hidd_status, report_type, ConnState, GapEvent, HandshakeRsp, HidEvent, L2cState, PmState,
    QuirkOp, Visibility,
};
use procon_fw_core::identity::COD_VALUE;
use procon_fw_core::testkit::*;
use procon_protocol::{encode_frame, T_INFO, T_RUMBLE, T_STATS, T_STATUS};

const MS: i64 = 1000;
const STREAM_LINE: &str = "handshake done, streaming 0x30: min gap 6 ms, mode 1";

// ---- helpers ----

fn logs(s: &Sim) -> Vec<(i64, String)> {
    s.p().host.logs()
}

/// Times of the LOG lines equal to `text`.
fn times(s: &Sim, text: &str) -> Vec<i64> {
    logs(s)
        .into_iter()
        .filter(|(_, t)| t == text)
        .map(|(t, _)| t)
        .collect()
}

/// Times of the LOG lines that start with `prefix`.
fn times_starting(s: &Sim, prefix: &str) -> Vec<i64> {
    logs(s)
        .into_iter()
        .filter(|(_, t)| t.starts_with(prefix))
        .map(|(t, _)| t)
        .collect()
}

fn first(s: &Sim, text: &str) -> i64 {
    *times(s, text)
        .first()
        .unwrap_or_else(|| panic!("no LOG line {text:?} in {:#?}", s.logs()))
}

fn first_starting(s: &Sim, prefix: &str) -> i64 {
    *times_starting(s, prefix)
        .first()
        .unwrap_or_else(|| panic!("no LOG line starting {prefix:?} in {:#?}", s.logs()))
}

/// How many LOG lines start with `prefix`.
fn n(s: &Sim, prefix: &str) -> usize {
    times_starting(s, prefix).len()
}

fn calls_of(s: &Sim, f: impl Fn(&Call) -> bool) -> Vec<Rec<Call>> {
    s.p().calls_where(f)
}

fn call_times(s: &Sim, f: impl Fn(&Call) -> bool) -> Vec<i64> {
    calls_of(s, f).into_iter().map(|r| r.t_us).collect()
}

fn n_calls(s: &Sim, f: impl Fn(&Call) -> bool) -> usize {
    calls_of(s, f).len()
}

fn connects(s: &Sim) -> Vec<i64> {
    call_times(s, |c| matches!(c, Call::Connect(_)))
}

fn statuses(s: &Sim) -> Vec<(u8, u8)> {
    s.p().host.statuses()
}

/// A booted firmware with the Switch's address stored: it pages the Switch (state 2).
fn with_stored_host() -> Sim {
    let s = Sim::new();
    s.p().store.put_addr("host", SWITCH_ADDR);
    s
}

/// A pad payload with the A button held (right byte 0x08).
fn held_a(k: u32) -> [u8; 45] {
    let mut p = Sim::pad_payload(k);
    p[0] = 0x08;
    p
}

/// A button-A frame.
fn press_a() -> [u8; 45] {
    held_a(0)
}

// ---- S01 ----

#[test]
fn s01_boot_without_host_pairs_and_scans_discoverable() {
    let mut s = Sim::new();
    s.boot();
    assert_eq!(
        s.bridge.state(),
        STATE_IDLE,
        "idle until the app registered"
    );
    s.run_for_ms(5);

    // Frames, in order: RUMBLE neutral, INFO, the boot LOG lines, the Bluetooth set-up lines, the
    // link policy, STATUS 0 -> 1 and the pairing line.
    let frames = s.p().host.frames();
    let seq: Vec<(u8, String)> = frames
        .iter()
        .map(|r| {
            (
                r.what.ftype,
                r.what.text().unwrap_or_else(|| "<bin>".into()),
            )
        })
        .collect();
    let want: Vec<(u8, &str)> = vec![
        (T_RUMBLE, "<bin>"),
        (T_INFO, "<bin>"),
        (0x22, "procon-bridge 0.4.0 boot, reset reason 1"),
        (0x22, "settings: gap=6 mode=1 gyro=2 sniff=0"),
        (
            0x22,
            "bt: sleep_disable 0x0, tx power set 0x0 (levels 4..7, +9 dBm is 7)",
        ),
        (0x22, "auth-complete hook installed"),
        (0x22, "bd addr 7C:BB:8A:13:D7:21"),
        (
            0x22,
            "link policy 0x000F: sniff allowed while the link comes up",
        ),
        (T_STATUS, "<bin>"),
        (
            0x22,
            "pairing: discoverable as 'Pro Controller' (open Change Grip/Order on the Switch)",
        ),
    ];
    assert_eq!(
        seq.iter()
            .map(|(t, s)| (*t, s.as_str()))
            .collect::<Vec<_>>(),
        want
    );
    assert_eq!(
        frames[0].what.payload,
        [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40]
    );
    assert_eq!(frames[8].what.payload, [STATE_PAIRING, 0], "STATUS 0 -> 1");

    // INFO before the boot LOG, with the address zero: Bluetooth did not run when it was sent.
    let info = &frames[1].what.payload;
    assert_eq!(info[..6], [0x01, 0x02, 0x00, 0x04, 0x00, 0x00]);
    assert_eq!(info[12..18], [0; 6]);
    assert_eq!(&info[19..31], b"esp32-devkit");

    // The scan action: connectable + GENERAL discoverable.
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert!(!s.bridge.has_host());
    let vis: Vec<Visibility> = s
        .p()
        .calls()
        .into_iter()
        .filter_map(|c| match c.what {
            Call::SetVisibility(v) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(vis, vec![Visibility::Discoverable]);
    assert!(calls_of(&s, |c| *c == Call::SetDefaultPolicy(0x000F)).len() == 1);
}

#[test]
fn s01_boot_with_stored_host_reconnects_connectable() {
    let mut s = with_stored_host();
    s.p()
        .store
        .put_addr("bdaddr", [0x7C, 0xBB, 0x8A, 0xAA, 0xBB, 0xCC]);
    s.boot();
    s.run_for_ms(5);
    assert!(s.bridge.has_host());
    assert_eq!(s.bridge.host(), SWITCH_ADDR);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    first(&s, "reconnect to stored host 48:F1:EB:11:22:33");
    // The scan mode of connecting: connectable, not discoverable.
    let last_vis = calls_of(&s, |c| matches!(c, Call::SetVisibility(_)))
        .pop()
        .unwrap();
    assert_eq!(last_vis.what, Call::SetVisibility(Visibility::Connectable));
    // INFO of the boot carries the stored address (the stack's own is not known yet).
    let info = &s.p().host.of_type(T_INFO)[0].what.payload;
    assert_eq!(info[12..18], [0x7C, 0xBB, 0x8A, 0xAA, 0xBB, 0xCC]);
    // Reconnect after 300 ms: the manager's first connect.
    s.run_for_ms(600);
    let c = connects(&s);
    assert_eq!(c.len(), 1);
    assert!((300 * MS..=520 * MS).contains(&c[0]), "{c:?}");
}

#[test]
fn s01_command_status_and_unknown_command() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(5);
    let before = statuses(&s).len();
    s.command_at(s.now() + MS, 0x02);
    s.command_at(s.now() + 2 * MS, 0x55);
    s.run_for_ms(10);
    assert_eq!(statuses(&s).len(), before + 1, "COMMAND 0x02 pushes STATUS");
    assert_eq!(*statuses(&s).last().unwrap(), (STATE_PAIRING, 0));
    first(&s, "command: unknown 0x55");
}

#[test]
fn s01_status_every_second_and_stats_only_while_connected() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(3_500);
    // Pairing: STATUS each second, never STATS (states 3 and 4 only).
    assert_eq!(s.p().host.of_type(T_STATS).len(), 0);
    let st = s.p().host.of_type(T_STATUS);
    let times: Vec<i64> = st.iter().map(|r| r.t_us).collect();
    // STATUS 1 from entering pairing, then ticks at 1.001 s, 2.001 s, 3.001 s.
    assert_eq!(times.len(), 4, "{times:?}");
    for w in times[1..].windows(2) {
        assert_eq!(w[1] - w[0], 1_000_000);
    }
}

// ---- S02 ----

#[test]
fn s02_fresh_pairing_and_handshake() {
    let mut s = Sim::new();
    s.pair_and_stream();
    assert_eq!(s.bridge.state(), STATE_STREAMING);

    // STATUS 1 -> 3 -> 4; the lights change to 1 pushes STATUS in between.
    let st = statuses(&s);
    assert_eq!(st[..4], [(1, 0), (3, 0), (3, 1), (4, 1)], "{st:?}");

    // connected ... then handshake done, in that order.
    let t_conn = first_starting(&s, "connected to ");
    assert!(times(&s, "connected to 48:F1:EB:11:22:33").len() == 1);
    let t_done = first(&s, STREAM_LINE);
    assert!(t_conn < t_done);
    assert_eq!(n(&s, "handshake done"), 1);

    // The subcommands are logged, the first 40 per connection (15 here).
    assert_eq!(n(&s, "sub 0x"), 15);
    first(&s, "sub 0x10 spi read 00006000 len 16");
    first(&s, "sub 0x02");
    first(&s, "sub 0x21");

    // The cadence before streaming: first report 100 ms after OPEN, then a fixed tick of 66 ms (66 ms
    // plus the wake latency each, a late tick never brings the next sooner).
    let reports: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|t| *t < t_done)
        .collect();
    assert!(reports.len() >= 9, "{reports:?}");
    assert!(
        (100 * MS..=100 * MS + 400).contains(&(reports[0] - t_conn)),
        "first report {} us after OPEN",
        reports[0] - t_conn
    );
    for w in reports.windows(2) {
        let d = w[1] - w[0];
        assert!(
            (66 * MS..=66 * MS + 300).contains(&d),
            "{d} us between handshake reports"
        );
    }

    // One 0x21 reply per subcommand; the first is the device info reply.
    let replies = s.p().reports(0x21);
    assert_eq!(replies.len(), 15);
    assert!(replies.iter().all(|r| r.2));
    let dev = &replies[0].1;
    assert_eq!(dev[12..14], [0x82, 0x02]);
    assert_eq!(
        dev[14..18],
        [0x03, 0x48, 0x03, 0x02],
        "firmware 3.72, Pro Controller"
    );
    assert_eq!(dev[18..24], OWN_ADDR);
    assert_eq!(dev[24..26], [0x01, 0x01]);
}

/// The 0x21 replies the bridge sends are the replies the frozen C fixtures hold, for every session of
/// the fixtures: same bytes, same RUMBLE, same STATUS pushes (docs/V2-DESIGN.md S02).
#[test]
fn s02_replies_are_byte_equal_to_the_frozen_c_fixtures() {
    use common::{cases_from_json, Kind, STEP_IN, STEP_OUT};

    let cases = cases_from_json(include_str!("golden/c_parity_report.json"));
    let sessions: Vec<_> = cases
        .iter()
        .filter(|c| c.kind == Kind::ReportSession)
        .collect();
    assert!(sessions.len() >= 20, "{} sessions", sessions.len());

    let mut replies_checked = 0usize;
    let mut rumbles_checked = 0usize;
    let mut resets = 0usize;
    for (case_no, case) in sessions.iter().enumerate() {
        let addr: [u8; 6] = case.input[0].bytes().try_into().unwrap();
        let mut s = Sim::new();
        s.p().stack.local.set(addr);
        s.p().store.put_addr("host", SWITCH_ADDR);
        s.boot();
        s.run_for_ms(2);
        // Connect the link directly (the bridge under test is the same object a firmware has).
        let open = |s: &Sim| {
            s.p().set_ctx(Ctx::Btc);
            s.bridge.on_hid_event(HidEvent::Open {
                status: 0,
                conn: ConnState::Connected,
                addr: SWITCH_ADDR,
            });
        };
        open(&s);

        let steps_in = &case.input[1..];
        for (k, (step, out)) in steps_in
            .chunks(STEP_IN)
            .zip(case.output.chunks(STEP_OUT))
            .enumerate()
        {
            let report_id = step[0].int();
            // The timer byte of the report is `esp_timer / 5000`: pick a time that gives the fixture's.
            let timer = step[3].int() as u8;
            let now = (1_000 + k as i64) * 256 * 5000 + i64::from(timer) * 5000 + 10;
            s.p().clock.set(now);
            let frames_before = s.p().host.frames().len();
            let calls_before = s.p().mark();

            if report_id == 0x100 {
                // A session reset: the link drops and the Switch connects again.
                s.p().set_ctx(Ctx::Btc);
                s.bridge.on_hid_event(HidEvent::Close {
                    conn: ConnState::Disconnected,
                });
                open(&s);
                resets += 1;
                continue;
            }

            let in45: [u8; 45] = step[2].bytes().try_into().unwrap();
            s.p().set_ctx(Ctx::Rx);
            s.bridge.on_input(&in45);
            s.p().set_ctx(Ctx::Btc);
            s.bridge.on_hid_event(HidEvent::IntrData {
                report_id: report_id as u8,
                data: step[1].bytes(),
            });

            let new_calls = s.p().since(calls_before);
            let new_frames: Vec<_> = s.p().host.frames().split_off(frames_before);
            let at = format!("session {case_no} step {k}");

            // The reply: has_reply, reply_id, reply
            let sent: Vec<_> = new_calls
                .iter()
                .filter_map(|c| match &c.what {
                    Call::SendReport { id, body, ok } => Some((*id, *body, *ok)),
                    _ => None,
                })
                .collect();
            if out[0].int() == 1 {
                assert_eq!(sent.len(), 1, "{at}");
                assert_eq!(sent[0].0 as i64, out[1].int(), "{at}: reply id");
                assert_eq!(
                    sent[0].1.to_vec(),
                    out[2].bytes().to_vec(),
                    "{at}: reply bytes"
                );
                replies_checked += 1;
            } else {
                assert!(sent.is_empty(), "{at}: no reply expected");
            }
            // The rumble: rumble_changed, rumble
            let rumbles: Vec<_> = new_frames
                .iter()
                .filter(|f| f.what.ftype == T_RUMBLE)
                .collect();
            if out[3].int() == 1 {
                assert_eq!(rumbles.len(), 1, "{at}");
                assert_eq!(
                    rumbles[0].what.payload,
                    out[4].bytes().to_vec(),
                    "{at}: rumble"
                );
                rumbles_checked += 1;
            } else {
                assert!(rumbles.is_empty(), "{at}: no rumble expected");
            }
            // The lights: lights_changed -> a STATUS push carrying player_lights
            let st: Vec<_> = new_frames
                .iter()
                .filter(|f| f.what.ftype == T_STATUS)
                .collect();
            if out[5].int() == 1 {
                assert_eq!(st.len(), 1, "{at}");
                assert_eq!(st[0].what.payload[1] as i64, out[10].int(), "{at}: lights");
            } else {
                assert!(st.is_empty(), "{at}: no STATUS expected");
            }
            assert_eq!(s.bridge.player_lights() as i64, out[10].int(), "{at}");
            // request_disconnect: closing from now on
            if out[6].int() == 1 {
                assert!(s.bridge.is_closing(), "{at}");
            }
        }
    }
    assert!(replies_checked > 200, "{replies_checked} replies checked");
    assert!(rumbles_checked > 20, "{rumbles_checked} rumbles checked");
    assert!(resets > 0, "no session with a reset in the fixtures");
}

// ---- S03 ----

#[test]
fn s03_streaming_10s_at_250hz() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let t_stream = first(&s, STREAM_LINE);
    s.run_until(t_stream + 12 * 1_000_000);

    // STATS of the ten full seconds after the stream started.
    let stats: Vec<_> = s
        .p()
        .host
        .stats()
        .into_iter()
        .filter(|(t, _)| *t > t_stream + 1_000_000 && *t <= t_stream + 11_000_000)
        .collect();
    assert_eq!(stats.len(), 10, "{stats:#?}");
    for (t, st) in &stats {
        assert!(
            (124..=126).contains(&st.accepted),
            "accepted {} at {t}",
            st.accepted
        );
        assert_eq!(st.refused, 0);
        assert!((248..=252).contains(&st.inputs), "inputs {}", st.inputs);
        assert!(st.wait_avg_us < 400, "wait average {} us", st.wait_avg_us);
        assert_eq!(
            (st.gap_ms, st.eff_gap_ms, st.mode, st.gyro, st.allow_sniff),
            (6, 6, 1, 2, 0)
        );
        assert_eq!(st.sniff_slots, 0);
    }

    // No two sends closer than the gap.
    let sends: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|t| *t > t_stream)
        .collect();
    assert!(sends.len() > 1200);
    let min = sends.windows(2).map(|w| w[1] - w[0]).min().unwrap();
    assert!(min >= 6_000, "closest sends {min} us apart");
}

#[test]
fn s03_mode_0_sends_on_a_fixed_tick_of_the_gap() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.config_at(s.now() + MS, 0x02, 0);
    s.config_at(s.now() + 2 * MS, 0x01, 8);
    s.run_for_ms(1_500);
    let t0 = s.now();
    s.run_for_ms(2_000);
    let sends: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|t| *t > t0)
        .collect();
    // 8 ms ticks: 125 a second, every interval the gap (plus the wake latency of a late tick).
    for w in sends.windows(2) {
        let d = w[1] - w[0];
        assert!((8_000..=8_300).contains(&d), "{d}");
    }
    assert!((248..=252).contains(&sends.len()), "{}", sends.len());
}

// ---- S04 ----

/// A streaming link, steady for 2 s, then the stack refuses for `spell_us`. Returns the sim, the time
/// the spell started and the times of the refused calls.
fn refusal_spell(spell_us: i64) -> (Sim, i64, Vec<i64>) {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(2_000);
    let t0 = s.now();
    s.p().stack.refuse_until_us.set(t0 + spell_us);
    s.run_for_ms(1_500);
    let refused: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|t| *t >= t0 && *t < t0 + spell_us)
        .collect();
    (s, t0, refused)
}

#[test]
fn s04_refusal_spell_of_150ms_doubles_once_and_recovers_after_400ms() {
    let (s, t0, refused) = refusal_spell(150 * MS);
    assert!(refused.len() >= 3 && refused.len() <= 5, "{refused:?}");

    // One doubling, 6 -> 12, with the refusal detail of the event.
    assert_eq!(n(&s, "send refused ("), 1, "{:#?}", logs(&s));
    let t_ref = first(&s, "send refused (status 1 reason 8), gap now 12 ms");
    // At the first refusal event: 100 us after the first call of the spell (a report every 8 ms).
    assert_eq!(t_ref, refused[0] + 100);
    assert!(
        t_ref >= t0 && t_ref < t0 + 10 * MS,
        "{t_ref} vs spell start {t0}"
    );

    // Each refused report holds the next one for 45 ms (now_ms() + 45: 44..45 ms; the arrival alignment
    // may then wait up to 3.5 ms for the next INPUT); the unsent report's motion goes into the next.
    for w in refused.windows(2) {
        let d = w[1] - w[0];
        assert!((44 * MS..=49 * MS).contains(&d), "{d} us after a refusal");
    }

    // Recovery: 400 ms after the LAST refusal event, the gap halves back to the configured 6 ms.
    let t_rec = first(&s, "no refusal for 400 ms, gap back to 6 ms");
    let last_event = refused.last().unwrap() + 100; // the send-complete event, 100 us after the call
    assert!(
        (last_event + 400 * MS..=last_event + 420 * MS).contains(&t_rec),
        "recovered {} us after the last refusal",
        t_rec - last_event
    );
    assert_eq!(n(&s, "no refusal for"), 1);
    assert_eq!(s.bridge.effective_gap_ms(), 6);

    // STATS shows the refusals (and the doubled gap while it lasted).
    let refused_total: u32 = s
        .p()
        .host
        .stats()
        .iter()
        .filter(|(t, _)| *t > t0)
        .map(|(_, st)| u32::from(st.refused))
        .sum();
    assert_eq!(refused_total as usize, refused.len());
}

#[test]
fn s04_a_long_spell_doubles_up_to_the_ceiling_not_per_refusal() {
    // 3 s of refusals: the gap doubles once per 200 ms window at most, 6 -> 12 -> 24 -> 48 -> 96 -> 100.
    let (s, _t0, _refused) = refusal_spell(3_000 * MS);
    let lines: Vec<String> = s
        .logs()
        .into_iter()
        .filter(|t| t.starts_with("send refused ("))
        .collect();
    let gaps: Vec<&str> = lines
        .iter()
        .map(|l| l.rsplit("gap now ").next().unwrap())
        .collect();
    assert_eq!(
        gaps[..4],
        ["12 ms", "24 ms", "48 ms", "96 ms"],
        "{lines:#?}"
    );
}

#[test]
fn s04_a_failed_call_holds_45ms_and_does_not_back_off() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(2_000);
    let t0 = s.now();
    s.p().stack.send_fails.set(true);
    s.run_for_ms(200);
    s.p().stack.send_fails.set(false);
    s.run_for_ms(300);

    let failed: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .filter(|r| !r.2 && r.0 >= t0)
        .map(|r| r.0)
        .collect();
    assert!(failed.len() >= 4, "{failed:?}");
    // The hold is `now_ms() + 45` (44..45 ms); at its end the frame that waits is old, so the arrival
    // alignment may wait for the next INPUT, at most 3.5 ms: 44..49 ms between two failed calls.
    for w in failed.windows(2) {
        let d = w[1] - w[0];
        assert!(
            (44 * MS..=49 * MS).contains(&d),
            "{d} us between failed calls"
        );
    }
    // A failed call is not a refusal event: the gap stays, no line.
    assert_eq!(n(&s, "send refused ("), 0);
    assert_eq!(s.bridge.effective_gap_ms(), 6);
    // ... and the stream goes on afterwards.
    let last_ok = s
        .p()
        .reports(0x30)
        .iter()
        .filter(|r| r.2)
        .map(|r| r.0)
        .max()
        .unwrap();
    assert!(last_ok > t0 + 250 * MS);
}

#[test]
fn s04_a_failed_call_leaves_the_frame_unsent_so_its_wait_counts_from_arrival() {
    // The pad stops: the only pending frame is the last one. The call for it fails, is held for 45 ms,
    // and the retry carries the frame: its wait sample is the 45 ms, from the ORIGINAL arrival (F22).
    let mut s = Sim::new();
    s.pair_and_stream_with(3_000_000, Sim::pad_payload);
    s.run_for_ms(4_000); // the pad has been quiet for a while
    let t0 = s.now();
    s.p().stack.send_fails.set(true);
    s.input_at(t0 + MS, Sim::pad_payload(1));
    s.run_for_ms(10);
    s.p().stack.send_fails.set(false);
    s.run_for_ms(1_200);
    let max_wait = s
        .p()
        .host
        .stats()
        .iter()
        .filter(|(t, _)| *t > t0)
        .map(|(_, st)| st.wait_max_us)
        .max()
        .unwrap();
    assert!(
        (43_000..=47_000).contains(&max_wait),
        "wait max {max_wait} us"
    );
}

// ---- S05 ----

fn rumble_out(s: &mut Sim, after: i64, rumble: [u8; 8]) {
    s.hid(
        after,
        OwnedHid::IntrData {
            report_id: 0x10,
            data: FakeSwitch::output_10(1, rumble),
        },
    );
}

#[test]
fn s05_rumble_is_forwarded_on_change_only() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let base = s.p().host.rumbles().len();
    let a = [0x10, 0x20, 0x40, 0x40, 0x10, 0x20, 0x40, 0x40];
    let b = [0x00, 0x01, 0x50, 0x41, 0x00, 0x01, 0x50, 0x41];
    for (i, r) in [a, a, b, b, a].into_iter().enumerate() {
        rumble_out(&mut s, (i as i64 + 1) * 10 * MS, r);
    }
    s.run_for_ms(100);
    let got = s.p().host.rumbles();
    assert_eq!(got[base..], [a.to_vec(), b.to_vec(), a.to_vec()]);
}

#[test]
fn s05_the_cache_is_cleared_after_a_neutral_rumble() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let b = [0x00, 0x01, 0x50, 0x41, 0x00, 0x01, 0x50, 0x41];
    rumble_out(&mut s, MS, b);
    s.run_for_ms(10);
    let base = s.p().host.rumbles().len();
    rumble_out(&mut s, MS, b);
    s.run_for_ms(10);
    assert_eq!(s.p().host.rumbles().len(), base, "unchanged: not forwarded");

    // A forget sends the neutral RUMBLE (motors off) and forgets the cache with it.
    s.command_at(s.now() + MS, 0x01);
    s.run_for_ms(300);
    let neutral = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];
    assert_eq!(s.p().host.rumbles()[base], neutral.to_vec());
    let after_neutral = s.p().host.rumbles().len();
    rumble_out(&mut s, MS, b);
    s.run_for_ms(10);
    let r = s.p().host.rumbles();
    assert_eq!(r.len(), after_neutral + 1, "the same rumble is sent again");
    assert_eq!(r[after_neutral], b.to_vec());
}

#[test]
fn s05_a_drop_sends_neutral_rumble_and_a_new_connection_forwards_again() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let b = [0x00, 0x01, 0x50, 0x41, 0x00, 0x01, 0x50, 0x41];
    rumble_out(&mut s, MS, b);
    s.run_for_ms(10);
    let base = s.p().host.rumbles().len();
    // The link drops (the Switch's reason 0x13): neutral RUMBLE once.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    assert_eq!(s.p().host.rumbles().len(), base + 1);
    assert_eq!(
        s.p().host.rumbles()[base],
        [0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40].to_vec()
    );
    // A duplicate close event does not send it again.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    assert_eq!(s.p().host.rumbles().len(), base + 1);
    // The reconnection forwards the same rumble again.
    s.switch_opens(0, SWITCH_ADDR);
    rumble_out(&mut s, 10 * MS, b);
    s.run_for_ms(50);
    assert_eq!(s.p().host.rumbles().last().unwrap(), &b.to_vec());
}

// ---- S06 ----

#[test]
fn s06_config_replies_ranges_reset_and_nvs_from_the_manager_only() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(10);
    let t = s.now();
    let frames: [(u8, u16); 10] = [
        (0x01, 8),   // cfg 0x01=8
        (0x01, 0),   // rejected: below 1
        (0x01, 101), // rejected: above 100
        (0x02, 0),   // cfg 0x02=0
        (0x03, 1),   // cfg 0x03=1
        (0x04, 1),   // cfg 0x04=1
        (0x04, 3),   // rejected: auto is 2
        (0x77, 5),   // rejected: unknown key
        (0x03, 3),   // rejected
        (0x04, 2),   // cfg 0x04=2 (auto)
    ];
    for (i, (k, v)) in frames.iter().enumerate() {
        s.config_at(t + (i as i64 + 1) * MS, *k, *v);
    }
    s.run_for_ms(500);
    let cfg_lines: Vec<String> = s
        .logs()
        .into_iter()
        .filter(|l| l.starts_with("cfg "))
        .collect();
    assert_eq!(
        cfg_lines,
        [
            "cfg 0x01=8",
            "cfg 0x01 rejected",
            "cfg 0x01 rejected",
            "cfg 0x02=0",
            "cfg 0x03=1",
            "cfg 0x04=1",
            "cfg 0x04 rejected",
            "cfg 0x77 rejected",
            "cfg 0x03 rejected",
            "cfg 0x04=2"
        ]
    );
    // Live at once.
    let live = s.bridge.settings().get();
    assert_eq!(
        (
            live.min_gap_ms,
            live.send_mode,
            live.gyro_mode,
            live.allow_sniff
        ),
        (8, 0, 1, 2)
    );

    // NVS: only the manager writes it; only the keys set explicitly are stored.
    let writes = calls_of(&s, |c| {
        matches!(
            c,
            Call::StoreSetU16 { .. } | Call::StoreErase(_) | Call::StoreCommit
        )
    });
    assert!(!writes.is_empty());
    assert!(writes.iter().all(|w| w.ctx == Ctx::Mgr), "{writes:?}");
    assert_eq!(s.p().store.u16_of("c_gap"), Some(8));
    assert_eq!(s.p().store.u16_of("c_mode"), Some(0));
    assert_eq!(s.p().store.u16_of("c_gyro"), Some(1));
    assert_eq!(s.p().store.u16_of("c_sniff"), Some(2));

    // 0xFF: the defaults back, the stored keys erased.
    s.config_at(s.now() + MS, 0xFF, 0);
    s.run_for_ms(500);
    first(&s, "cfg 0xFF reset: gap=6 mode=1 gyro=2 sniff=0");
    for k in ["c_gap", "c_mode", "c_gyro", "c_sniff"] {
        assert_eq!(s.p().store.u16_of(k), None, "{k}");
    }
    let live = s.bridge.settings().get();
    assert_eq!(
        (
            live.min_gap_ms,
            live.send_mode,
            live.gyro_mode,
            live.allow_sniff
        ),
        (6, 1, 2, 0)
    );
    let writes = calls_of(&s, |c| {
        matches!(
            c,
            Call::StoreSetU16 { .. } | Call::StoreErase(_) | Call::StoreCommit
        )
    });
    assert!(writes.iter().all(|w| w.ctx == Ctx::Mgr));
}

#[test]
fn s06_a_gap_or_reset_config_ends_the_backoff_and_any_config_wakes_the_send_task() {
    // The spell is over, the gap is still doubled (recovery is 400 ms after the last refusal): a CONFIG
    // of the gap ends it at once.
    let mut s2 = Sim::new();
    s2.pair_and_stream();
    s2.run_for_ms(1_000);
    s2.p().stack.refuse_until_us.set(s2.now() + 150 * MS);
    s2.run_for_ms(200);
    assert_eq!(s2.bridge.effective_gap_ms(), 12);
    let mark = s2.p().mark();
    s2.config_at(s2.now() + MS, 0x01, 10);
    s2.run_for_ms(5);
    assert_eq!(
        s2.bridge.effective_gap_ms(),
        10,
        "no back-off: the configured gap"
    );
    let after = s2.p().since(mark);
    assert!(after
        .iter()
        .any(|c| c.what == Call::WakeSend && c.ctx == Ctx::Rx));
    assert!(after
        .iter()
        .any(|c| c.what == Call::WakeMgr && c.ctx == Ctx::Rx));
    s2.run_for_ms(1_000);
    assert_eq!(
        n(&s2, "no refusal for"),
        0,
        "the back-off was ended by the CONFIG"
    );

    // Key 0xFF ends it too (and the configured gap is the default again).
    let mut s = Sim::new();
    s.pair_and_stream();
    s.config_at(s.now() + MS, 0x01, 9);
    s.run_for_ms(500);
    s.p().stack.refuse_until_us.set(s.now() + 150 * MS);
    s.run_for_ms(200);
    assert_eq!(s.bridge.effective_gap_ms(), 18, "9 ms doubled once");
    s.config_at(s.now() + MS, 0xFF, 0);
    s.run_for_ms(5);
    assert_eq!(s.bridge.effective_gap_ms(), 6);

    // A rejected CONFIG wakes nobody.
    let mark = s.p().mark();
    s.config_at(s.now() + MS, 0x01, 0);
    s.run_for_ms(1);
    assert!(s
        .p()
        .since(mark)
        .iter()
        .all(|c| c.what != Call::WakeSend && c.what != Call::WakeMgr));
}

#[test]
fn s06_a_sniff_config_posts_the_policy_change_to_the_stack_task() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let mark = s.p().mark();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(20);
    let after = s.p().since(mark);
    // Posted from the RX task, run in the stack's task: default policy, then the live link.
    assert!(after.iter().any(|c| c.what
        == Call::Post {
            op: QuirkOp::ApplyPolicy,
            queued: true
        }
        && c.ctx == Ctx::Rx));
    assert!(after
        .iter()
        .any(|c| c.what == Call::SetDefaultPolicy(0x000F) && c.ctx == Ctx::Btc));
    first(&s, "sniff allowed again on this link (key 0x04 = 1)");
    assert!(after.iter().any(|c| c.what
        == Call::SetPeerSniff {
            allow: true,
            peer: SWITCH_ADDR
        }));

    // The message cannot be queued: the change applies at the next connection.
    s.p().stack.post_ok.set(false);
    s.config_at(s.now() + MS, 0x04, 0);
    s.run_for_ms(20);
    first(
        &s,
        "sniff policy change not queued: applies at the next connection",
    );
    assert_eq!(s.bridge.settings().allow_sniff(), 0);
}

/// CONFIG 0x04 and 0xFF ask for a policy change in the stack's own task. Before `bt_started` (the stack is
/// still coming up) or after a failed Bluetooth start there is no such task: posting would abort the
/// firmware (`osi_thread_post` on a null thread). The bridge must not post, and says so.
#[test]
fn s06_a_sniff_or_reset_config_before_bluetooth_is_up_is_not_posted() {
    for early in [true, false] {
        for (key, value) in [(0x04u8, 1u16), (0x04, 0), (0xFF, 0)] {
            let mut s = Sim::new();
            s.boot_without_bt(early);
            s.run_for_ms(10);
            assert!(!s.bridge.bt_is_up());
            let mark = s.p().mark();
            s.config_at(s.now() + MS, key, value);
            s.run_for_ms(20);
            let after = s.p().since(mark);
            assert!(
                after.iter().all(|c| !matches!(c.what, Call::Post { .. })),
                "key 0x{key:02X} (early {early}): nothing is posted to a stack task that does not exist"
            );
            first(
                &s,
                "sniff policy change not queued: applies at the next connection",
            );
            // The setting itself still applies (and is saved by the manager); the stack reads it at OPEN.
            if key == 0x04 {
                assert_eq!(s.bridge.settings().allow_sniff(), u32::from(value));
            }
            assert!(after.iter().any(|c| c.what == Call::WakeMgr));
        }
    }
}

// ---- S07 ----

#[test]
fn s07_the_first_sniff_entry_before_streaming_holds_reports_for_250ms_once() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.switch_opens(MS, SWITCH_ADDR);
    s.run_for_ms(60);
    let t_open = first_starting(&s, "connected to ");
    // The Switch asks for sniff (24 slots) 60 ms after the link opened, then again.
    let t_sniff = s.now();
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.gap(
        150 * MS,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.run_for_ms(700);

    // No report during the pause; the first one after it; and the line says how long it was.
    let reports: Vec<i64> = s.p().reports(0x30).iter().map(|r| r.0).collect();
    assert!(
        reports
            .iter()
            .all(|t| *t < t_sniff || *t >= t_sniff + 250 * MS),
        "{reports:?}"
    );
    let first_after = *reports.iter().find(|t| **t >= t_sniff).unwrap();
    assert!(
        first_after - t_sniff <= 250 * MS + 400,
        "{} us",
        first_after - t_sniff
    );
    let line = logs(&s)
        .into_iter()
        .find(|(_, l)| l.starts_with("sniff pause over: reports held "))
        .unwrap();
    assert!(
        line.1 == "sniff pause over: reports held 250 ms (configured 250 ms)"
            || line.1 == "sniff pause over: reports held 251 ms (configured 250 ms)",
        "{}",
        line.1
    );
    assert_eq!(line.0, first_after);
    // The second entry (before streaming) holds nothing: one pause per connection.
    assert_eq!(n(&s, "sniff pause over"), 1);
    // The first report (100 ms after OPEN) was held back by the pause as well.
    assert!(t_sniff - t_open < 100 * MS);
}

#[test]
fn s07_sniff_is_allowed_at_setup_and_cleared_only_once_streaming_runs() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let t_stream = first(&s, STREAM_LINE);
    // The default policy always allows sniff (0x000F), at registration and again when it is applied.
    let defaults = call_times(&s, |c| *c == Call::SetDefaultPolicy(0x000F));
    assert_eq!(defaults.len(), 2, "{defaults:?}");
    // No clear on the live link before the handshake is done ...
    let clears = calls_of(&s, |c| matches!(c, Call::SetPeerSniff { allow: false, .. }));
    assert_eq!(clears.len(), 1);
    assert!(
        clears[0].t_us >= t_stream,
        "cleared at {} before streaming {}",
        clears[0].t_us,
        t_stream
    );
    assert!(clears[0].t_us < t_stream + 2 * MS);
    assert_eq!(
        clears[0].ctx,
        Ctx::Btc,
        "from the stack's own task, never core 1"
    );
    // ... through a posted operation: streaming start posts ApplyPolicy.
    assert!(calls_of(&s, |c| *c
        == Call::Post {
            op: QuirkOp::ApplyPolicy,
            queued: true
        })
    .iter()
    .all(|c| c.t_us >= t_stream));
    first(
        &s,
        "sniff cleared in the link policy on this link (key 0x04 = 0)",
    );
    // Nothing at OPEN: apply_peer_sniff_policy found sniff allowed for a link that is not streaming.
    assert_eq!(n(&s, "sniff cleared"), 1);
}

#[test]
fn s07_with_key_04_set_sniff_stays_allowed_and_is_never_enforced() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(50);
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.run_for_ms(3_000);
    assert_eq!(s.bridge.sniff_interval(), 24);
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::EnforceSniff,
                ..
            }
        )),
        0
    );
    assert_eq!(n(&s, "sniff 24 slots although refused"), 0);
}

#[test]
fn s07_enforcer_posts_every_400ms_while_the_link_is_in_sniff_and_logs_ten_tries() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(500);
    let t_sniff = s.now();
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.run_for_ms(6_500);

    let posts = call_times(&s, |c| {
        matches!(
            c,
            Call::Post {
                op: QuirkOp::EnforceSniff,
                ..
            }
        )
    });
    assert!(posts.len() >= 15, "{posts:?}");
    assert!(
        posts[0] >= t_sniff && posts[0] < t_sniff + 250 * MS,
        "first {} after {}",
        posts[0],
        t_sniff
    );
    for w in posts.windows(2) {
        let d = w[1] - w[0];
        assert!(
            (399 * MS..=401 * MS).contains(&d),
            "{d} us between enforcements"
        );
    }
    // The LOG line for the first ten tries only, numbered.
    let tries: Vec<String> = logs(&s)
        .into_iter()
        .map(|(_, l)| l)
        .filter(|l| l.starts_with("sniff 24 slots although refused"))
        .collect();
    assert_eq!(tries.len(), 10);
    assert_eq!(
        tries[0],
        "sniff 24 slots although refused: clearing the link policy again (try 1)"
    );
    assert_eq!(
        tries[9],
        "sniff 24 slots although refused: clearing the link policy again (try 10)"
    );

    // Each posted operation, run in the stack's task: the power manager's state, the policy cleared
    // again, the link forced active.
    first(
        &s,
        "pm: acl 0x80 state 0x00 interval 0, power command pending on 0xFFFF",
    );
    assert!(n_calls(&s, |c| *c == Call::ForceActive) >= 15);
    assert!(n_calls(&s, |c| matches!(c, Call::SetPeerSniff { allow: false, .. })) >= 15);

    // The link wakes: no more enforcement.
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: false,
            interval: 0,
        },
    );
    s.run_for_ms(100);
    let n_before = n_calls(&s, |c| {
        matches!(
            c,
            Call::Post {
                op: QuirkOp::EnforceSniff,
                ..
            }
        )
    });
    s.run_for_ms(2_000);
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::EnforceSniff,
                ..
            }
        )),
        n_before
    );
}

#[test]
fn s07_enforcement_failures_are_logged_and_the_link_mode_line_is_once_a_second() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.p().stack.force_active_ok.set(false);
    s.p().stack.pm.set(PmState {
        known: false,
        pend_handle: 0x0081,
        ..PmState::default()
    });
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.gap(
        MS,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.run_for_ms(1_200);
    first(&s, "pm: no ACL record, pending on 0x81");
    first(&s, "exit sniff command not sent");
    // The sniff entries: one line per second, only when the count changed. The policy was cleared on this
    // link, so the Switch "forced" it.
    assert_eq!(
        n(&s, "link mode: "),
        1,
        "{:?}",
        s.logs()
            .iter()
            .filter(|l| l.starts_with("link mode"))
            .collect::<Vec<_>>()
    );
    // Like every LOG line, cut at 120 bytes (vsnprintf into text[121] in the C): the "forced" suffix is
    // what is left of the room.
    let full = "link mode: 2 sniff entries (+2), now sniff 24 slots (15.00 ms), entered although sniff is cleared on this link: the Switch forced it";
    assert!(full.len() > 120);
    first(&s, &full[..120]);
    // Back to active mode, one more entry later.
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: false,
            interval: 0,
        },
    );
    s.gap(
        10 * MS,
        GapEvent::ModeChange {
            sniff: true,
            interval: 12,
        },
    );
    s.gap(
        20 * MS,
        GapEvent::ModeChange {
            sniff: false,
            interval: 0,
        },
    );
    s.run_for_ms(1_100);
    first(
        &s,
        "link mode: 3 sniff entries (+1), now active, sniff entered although cleared on this link: the Switch forced it",
    );
}

#[test]
fn s07_the_link_mode_line_without_the_forced_suffix() {
    // Sniff allowed (key 0x04 = 1): nothing was cleared, nothing is "forced".
    let mut s = Sim::new();
    s.pair_and_stream();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(50);
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.run_for_ms(1_100);
    first(
        &s,
        "link mode: 1 sniff entries (+1), now sniff 24 slots (15.00 ms)",
    );
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 9,
        },
    );
    s.gap(
        MS,
        GapEvent::ModeChange {
            sniff: false,
            interval: 0,
        },
    );
    s.run_for_ms(1_100);
    // 9 slots = 5.625 ms: shown as 5.62 (integer 1/100 ms, as the C).
    first(&s, "link mode: 2 sniff entries (+1), now active");
    // No new entry: no line.
    let lines = n(&s, "link mode: ");
    s.run_for_ms(3_000);
    assert_eq!(n(&s, "link mode: "), lines);
}

// ---- S08 ----

/// A streaming link in which the Switch asks to sleep.
fn sleeping() -> (Sim, i64) {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(500);
    let t = s.now();
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_for_ms(1_000);
    (s, t)
}

#[test]
fn s08_subcommand_06_closes_disconnects_and_idles() {
    let (s, t) = sleeping();
    let t_sub = t + MS;
    // Closing at once; no 0x30 from then on, not even the one that was due.
    assert!(s.bridge.is_closing());
    let late: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|x| *x > t_sub)
        .collect();
    assert!(
        late.is_empty(),
        "{late:?} after the sleep request at {t_sub}"
    );
    // The manager asks the stack to disconnect (not a plain drop of the link).
    let dis = call_times(&s, |c| *c == Call::Disconnect);
    assert_eq!(dis.len(), 1);
    assert!(
        dis[0] > t_sub && dis[0] < t_sub + 5 * MS,
        "the manager is woken at once"
    );
    let t_log = first(&s, "Switch asked to disconnect");
    assert!(t_log <= dis[0]);
    // The drop leaves us idle: state 0, connectable but not discoverable, no reconnect.
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert!(s.bridge.is_asleep());
    assert!(!s.bridge.is_connected());
    first(
        &s,
        "disconnected, Switch asleep: idle until a button is pressed",
    );
    assert_eq!(n(&s, "disconnected"), 1, "only the sleep line");
    let vis = calls_of(&s, |c| matches!(c, Call::SetVisibility(_)))
        .pop()
        .unwrap();
    assert_eq!(vis.what, Call::SetVisibility(Visibility::Connectable));
    assert_eq!(
        *statuses(&s).iter().rev().find(|(st, _)| *st != 4).unwrap(),
        (STATE_IDLE, 1)
    );
    // The motors are stopped, and nobody pages the Switch.
    assert!(s
        .p()
        .host
        .rumbles()
        .iter()
        .any(|r| r == &vec![0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40]));
    assert_eq!(connects(&s).len(), 0);
}

#[test]
fn s08_closing_is_set_by_the_request_itself_before_the_manager_runs() {
    // `res.request_disconnect` sets closing in the stack's task, at once: the manager (woken by it) has not
    // run yet, and a 0x30 that is due in that window must not go out.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(500);
    let t = s.now();
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_until(t + MS + 10);
    assert!(s.bridge.is_closing(), "the event is handled");
    assert_eq!(
        n_calls(&s, |c| *c == Call::Disconnect),
        0,
        "the manager has not run"
    );
    assert_eq!(n(&s, "Switch asked to disconnect"), 0);
    s.run_for_ms(20);
    assert_eq!(n_calls(&s, |c| *c == Call::Disconnect), 1);
}

#[test]
fn s08_buttons_0x40_and_0x80_do_not_wake_but_a_button_does() {
    let (mut s, _) = sleeping();
    // The unused bit 0x40 and the charging-grip bit 0x80 of the shared byte: no wake-up.
    for (i, b) in [0x40u8, 0x80, 0xC0].into_iter().enumerate() {
        let mut p = Sim::pad_payload(0);
        p[1] = b;
        s.input_at(s.now() + (i as i64 + 1) * 10 * MS, p);
    }
    s.run_for_ms(1_000);
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(n(&s, "button pressed while idle"), 0);
    assert_eq!(connects(&s).len(), 0);

    // Button A (right byte 0x08): wake, reconnect (state 2) at once.
    let t = s.now();
    s.input_at(t + MS, press_a());
    s.run_for_ms(20);
    let t_wake = first(&s, "button pressed while idle: reconnecting");
    assert!(t_wake >= t + MS && t_wake < t + 5 * MS);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    assert!(!s.bridge.is_asleep());
    // The page goes out in the same manager pass (the wake needs no retry delay).
    assert_eq!(connects(&s).len(), 1);
    assert!(connects(&s)[0] < t + 5 * MS);
    // The Switch answers: the connection comes back.
    s.run_for_ms(500);
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
    assert_eq!(connects(&s).len(), 1);
}

#[test]
fn s08_other_buttons_each_wake_the_firmware() {
    for (idx, bit) in [
        (0usize, 0x01u8),
        (0, 0x80),
        (1, 0x01),
        (1, 0x20),
        (2, 0x01),
        (2, 0x80),
    ] {
        let (mut s, _) = sleeping();
        let mut p = Sim::pad_payload(0);
        p[idx] = bit;
        s.input_at(s.now() + MS, p);
        s.run_for_ms(20);
        assert_eq!(
            s.bridge.state(),
            STATE_CONNECTING,
            "byte {idx} bit {bit:#x}"
        );
    }
}

#[test]
fn s08_a_wake_that_the_switch_does_not_answer_gives_up_after_30s() {
    let (mut s, _) = sleeping();
    // The Switch does not answer our pages.
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    let t = s.now();
    s.input_at(t + MS, press_a());
    s.run_for_ms(29_500);
    assert_eq!(s.bridge.state(), STATE_CONNECTING, "still trying at 29.5 s");
    assert_eq!(n(&s, "no reconnect after"), 0);
    s.run_for_ms(1_000);
    let t_give = first(
        &s,
        "no reconnect after 30 s: idle until a button is pressed",
    );
    // The 30 s run from the manager's pass that handled the press (the press wakes it at once).
    let t_wake = first(&s, "button pressed while idle: reconnecting");
    assert!(
        (t_wake + 30_000 * MS..=t_wake + 30_200 * MS).contains(&t_give),
        "gave up {} ms after the wake",
        (t_give - t_wake) / MS
    );
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert!(s.bridge.is_asleep());
    let vis = calls_of(&s, |c| matches!(c, Call::SetVisibility(_)))
        .pop()
        .unwrap();
    assert_eq!(vis.what, Call::SetVisibility(Visibility::Connectable));
    // Idle again: no more pages ...
    let pages = connects(&s).len();
    s.run_for_ms(3_000);
    assert_eq!(connects(&s).len(), pages);
    // ... until the next button press.
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(50);
    assert_eq!(n(&s, "button pressed while idle"), 2);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
}

#[test]
fn s08_a_failed_disconnect_call_resumes_the_stream() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.p().stack.disconnect_err.set(Some(0x103));
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_for_ms(300);
    // The stack refused: no drop will follow, so the next one is not a sleep, and the stream resumes.
    assert!(!s.bridge.is_closing());
    let t = s.now();
    s.run_for_ms(300);
    assert!(s.p().reports(0x30).iter().any(|r| r.0 > t));
    // A later plain drop reconnects by itself after 1 s.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(100);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    assert!(!s.bridge.is_asleep());
    first(&s, "disconnected");
    s.run_for_ms(1_500);
    assert_eq!(connects(&s).len(), 1);
}

#[test]
fn s08_a_plain_drop_reconnects_after_one_second() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(1_000);
    let t = s.now();
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(3_000);
    let c = connects(&s);
    assert_eq!(c.len(), 1);
    // 1 s after the drop, on the manager's 200 ms grid.
    assert!(
        (t + 1_000 * MS..=t + 1_300 * MS).contains(&c[0]),
        "{} ms",
        (c[0] - t) / MS
    );
    assert_eq!(
        s.bridge.state(),
        STATE_HANDSHAKE,
        "the Switch answers, the handshake restarts"
    );
}

// ---- S09 ----

#[test]
fn s09_a_cod_without_the_limited_bit_is_rewritten_and_the_scan_relatched() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(250);
    assert_eq!(n_calls(&s, |c| *c == Call::SetCod), 0, "the CoD was right");
    // Bluedroid clears the limited-discoverable bit when the mode changes.
    let t = s.now();
    let mut scan = s.p().stack.scan.get();
    scan.cod = 0x000508;
    s.p().stack.scan.set(scan);
    s.run_for_ms(1_000);

    let sets = call_times(&s, |c| *c == Call::SetCod);
    assert_eq!(sets.len(), 1);
    assert!(sets[0] > t && sets[0] <= t + 200 * MS, "manager poll");
    assert_eq!(s.p().stack.scan.get().cod, COD_VALUE);
    // LOG once.
    assert_eq!(times(&s, "cod 0x000508 -> 0x002508 (rc 0x0)").len(), 1);
    // 150 ms later (on the next manager pass): HCI Write Scan Enable 0, then the previous value (3 =
    // inquiry + page scan while pairing), back to back.
    let hci = calls_of(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. }));
    assert_eq!(hci.len(), 2, "{hci:?}");
    assert_eq!(
        hci[0].what,
        Call::Hci {
            opcode: 0x0C1A,
            params: vec![0]
        }
    );
    assert_eq!(
        hci[1].what,
        Call::Hci {
            opcode: 0x0C1A,
            params: vec![3]
        }
    );
    assert_eq!(
        hci[1].seq,
        hci[0].seq + 1,
        "queued in order, nothing between"
    );
    let d = hci[0].t_us - sets[0];
    assert!(
        (150 * MS..=250 * MS).contains(&d),
        "{d} us after the rewrite"
    );

    // The cycle's answers are not logged (the C firmware passed no callback; hardware parity H01).
    assert_eq!(n(&s, "hci 0x0C1A"), 0);

    // It happens again (a mode change): rewritten and relatched again, but the line only once.
    let mut scan = s.p().stack.scan.get();
    scan.cod = 0x000508;
    s.p().stack.scan.set(scan);
    s.run_for_ms(1_000);
    assert_eq!(n_calls(&s, |c| *c == Call::SetCod), 2);
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. })),
        4
    );
    assert_eq!(n(&s, "cod 0x"), 1);
}

#[test]
fn s09_a_failed_rewrite_is_logged_every_time_and_a_failed_cycle_says_so() {
    // A rewrite that fails is logged every time (not just the first), and the relatch is pushed back
    // by each retry (the C sets `s_cod_rescan_at_ms` on every enforcement): no cycle while it fails.
    let mut s = Sim::new();
    s.boot();
    let mut scan = s.p().stack.scan.get();
    scan.cod = 0x000508;
    s.p().stack.scan.set(scan);
    s.p().stack.set_cod_err.set(Some(0x103));
    s.run_for_ms(1_000);
    let lines = times(&s, "cod 0x000508 -> 0x002508 (rc 0x103)");
    assert!(lines.len() >= 4, "{lines:?}");
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. })),
        0
    );
    // It works again: one cycle, and a cycle that cannot be sent says so.
    s.p().stack.set_cod_err.set(None);
    s.p().stack.hci_ok.set(false);
    s.run_for_ms(1_000);
    first(&s, "scan enable cycle not sent");
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. })),
        1,
        "the second command is not sent after the first failed"
    );
    // Not scanning (hidden): nothing to relatch.
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(10);
    s.hid(
        MS,
        OwnedHid::Open {
            status: 0,
            conn: ConnState::Connected,
            addr: SWITCH_ADDR,
        },
    );
    s.run_for_ms(10);
    let mut scan = s.p().stack.scan.get();
    scan.cod = 0x000508;
    s.p().stack.scan.set(scan);
    s.run_for_ms(1_000);
    assert_eq!(s.p().stack.scan.get().cod, COD_VALUE);
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. })),
        0
    );
}

#[test]
fn s09_pairing_probes_the_controller_500ms_after_entering_pairing() {
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(1_500);
    let t_pair = first(
        &s,
        "pairing: discoverable as 'Pro Controller' (open Change Grip/Order on the Switch)",
    );
    let t_cod = first(&s, "class of device 0x002508 (want 0x002508)");
    assert!(
        t_cod >= t_pair + 500 * MS && t_cod <= t_pair + 700 * MS,
        "{} ms",
        (t_cod - t_pair) / MS
    );
    first(&s, "bd addr 7C:BB:8A:13:D7:21");
    first(
        &s,
        "btm: disc 2 inq 18/2048 conn 1 page 18/2048 cod 0x002508",
    );
    // The four reads, 40 ms apart in the manager task, answered as LOG lines.
    let ops: Vec<u16> = calls_of(&s, |c| matches!(c, Call::Hci { .. }))
        .iter()
        .filter_map(|c| match &c.what {
            Call::Hci { opcode, .. } => Some(*opcode),
            _ => None,
        })
        .collect();
    assert_eq!(ops, [0x0C19, 0x0C38, 0x0C39, 0x0C23]);
    assert_eq!(n_calls(&s, |c| *c == Call::Delay(40)), 4);
    first(&s, "hci 0x0C39 status 0x00: 01 33 8B 9E ");
    first(&s, "hci 0x0C23 status 0x00: 08 25 00 ");
    // The stack's HCI task has a small stack: it only queues the answer. The LOG line is formatted and sent
    // by the manager, in the C order and with the C text.
    let hci_lines: Vec<_> = s
        .p()
        .host
        .frames()
        .into_iter()
        .filter(|r| r.what.text().is_some_and(|t| t.starts_with("hci 0x")))
        .collect();
    assert_eq!(hci_lines.len(), 4);
    assert!(hci_lines.iter().all(|r| r.ctx == Ctx::Mgr), "{hci_lines:?}");
    let texts: Vec<_> = hci_lines.iter().filter_map(|r| r.what.text()).collect();
    assert_eq!(
        texts,
        [
            "hci 0x0C19 status 0x00: 03 ",
            "hci 0x0C38 status 0x00: 01 ",
            "hci 0x0C39 status 0x00: 01 33 8B 9E ",
            "hci 0x0C23 status 0x00: 08 25 00 ",
        ]
    );
}

// ---- S10 ----

/// A streaming link, then the PC's forget command.
fn forgetting() -> (Sim, i64) {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(500);
    let t = s.now();
    s.command_at(t + MS, 0x01);
    (s, t + MS)
}

#[test]
fn s10_forget_clears_the_host_unplugs_removes_bonds_and_pairs() {
    let (mut s, t_cmd) = forgetting();
    s.run_for_ms(1_000);
    first(&s, "command: forget host");
    let t_clear = first(&s, "forget: host cleared");
    assert!(
        t_clear >= t_cmd && t_clear < t_cmd + 5 * MS,
        "the manager is woken"
    );
    // In order: the NVS key erased (and committed), the motors stopped, the virtual cable unplugged.
    let calls = s.p().calls();
    let at = |f: &dyn Fn(&Call) -> bool| calls.iter().position(|c| f(&c.what)).unwrap();
    let erase = at(&|c| *c == Call::StoreErase("host".into()));
    let unplug = at(&|c| *c == Call::VcUnplug);
    let bonds = at(&|c| *c == Call::RemoveBonds);
    assert!(erase < unplug && unplug < bonds);
    assert_eq!(calls[erase].ctx, Ctx::Mgr);
    assert_eq!(calls[erase + 1].what, Call::StoreCommit);
    assert_eq!(s.p().store.addr_of("host"), None);
    assert!(
        s.p()
            .host
            .rumbles()
            .iter()
            .filter(|r| **r == vec![0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40])
            .count()
            >= 2
    );
    // Then pairing: state 1, discoverable, no host, no more pages.
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert!(!s.bridge.has_host());
    let vis = calls_of(&s, |c| matches!(c, Call::SetVisibility(_)))
        .pop()
        .unwrap();
    assert_eq!(vis.what, Call::SetVisibility(Visibility::Discoverable));
    assert_eq!(connects(&s).len(), 0);
    // No 0x30 once the forget started.
    assert!(s.p().reports(0x30).iter().all(|r| r.0 <= t_clear));
    // The PC resends the command until the host is gone: the second is ignored while it runs.
}

#[test]
fn s10_a_forget_command_during_a_forget_is_ignored() {
    let (mut s, t_cmd) = forgetting();
    s.p().stack.unplug_silent.set(true);
    s.command_at(t_cmd + 100 * MS, 0x01);
    s.command_at(t_cmd + 200 * MS, 0x01);
    s.run_for_ms(1_000);
    assert_eq!(n(&s, "command: forget host"), 1);
    assert_eq!(n(&s, "forget: host cleared"), 1);
}

#[test]
fn s10_an_unplug_that_does_not_complete_restarts_after_3s() {
    let (mut s, t_cmd) = forgetting();
    s.p().stack.unplug_silent.set(true);
    s.run_for_ms(4_000);
    let t_clear = first(&s, "forget: host cleared");
    assert!(t_clear < t_cmd + 5 * MS);
    let t_fail = first(&s, "forget: unplug failed, restarting");
    // 3 s after the forget started, on the manager's grid.
    assert!(
        (t_clear + 3_000 * MS..=t_clear + 3_250 * MS).contains(&t_fail),
        "{} ms",
        (t_fail - t_clear) / MS
    );
    // Neutral RUMBLE and the bonds first, then the 100 ms wait, then the restart.
    let calls = s.p().calls();
    let restart = calls.iter().position(|c| c.what == Call::Restart).unwrap();
    assert_eq!(calls[restart - 1].what, Call::Delay(100));
    assert!(
        calls
            .iter()
            .position(|c| c.what == Call::RemoveBonds)
            .unwrap()
            < restart
    );
    assert!(s.halted());
    assert_eq!(s.p().restarts(), 1);
}

#[test]
fn s10_an_unplug_call_that_fails_restarts_at_once() {
    let (mut s, t_cmd) = forgetting();
    s.p().stack.unplug_err.set(Some(0x103));
    s.run_for_ms(500);
    first(&s, "forget: unplug failed, restarting");
    assert!(s.halted());
    let t = s.p().calls_where(|c| *c == Call::Restart)[0].t_us;
    assert!(t < t_cmd + 5 * MS);
}

#[test]
fn s10_three_failed_authentications_against_the_stored_host_forget_it() {
    let mut s = with_stored_host();
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    s.boot();
    s.run_for_ms(500);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    let fail = |addr| GapEvent::AuthComplete { status: 5, addr };
    // Another device does not count; an auth ok resets the count.
    s.gap(MS, fail([1, 2, 3, 4, 5, 6]));
    s.gap(2 * MS, fail(SWITCH_ADDR));
    s.gap(3 * MS, fail(SWITCH_ADDR));
    s.gap(
        4 * MS,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.gap(5 * MS, fail(SWITCH_ADDR));
    s.gap(6 * MS, fail(SWITCH_ADDR));
    s.run_for_ms(500);
    assert_eq!(n(&s, "stored Switch keeps refusing"), 0);
    assert!(s.bridge.has_host());
    // The third in a row.
    s.gap(MS, fail(SWITCH_ADDR));
    s.run_for_ms(1_000);
    assert_eq!(n(&s, "auth failed, status 5"), 6);
    first(&s, "stored Switch keeps refusing our key, forgetting it");
    first(&s, "forget: host cleared");
    assert!(!s.bridge.has_host());
    assert_eq!(s.p().store.addr_of("host"), None);
    assert_eq!(s.bridge.state(), STATE_PAIRING);
}

#[test]
fn s10_the_switch_removing_us_erases_the_host_and_pairs() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(500);
    assert!(
        s.p().store.addr_of("host").is_some(),
        "saved on the first connection"
    );
    let t = s.now();
    s.hid(MS, OwnedHid::VcUnplug { status: 0 });
    s.run_for_ms(500);
    let t_log = first(&s, "Switch unplugged us; waiting for pairing");
    assert!(t_log < t + 5 * MS);
    assert_eq!(s.p().store.addr_of("host"), None);
    assert!(!s.bridge.has_host());
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert!(
        s.p().reports(0x30).iter().all(|r| r.0 <= t + MS),
        "closing: no 0x30"
    );
    assert!(s
        .p()
        .host
        .rumbles()
        .iter()
        .any(|r| r == &vec![0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40]));
}

#[test]
fn s10_the_host_is_saved_on_the_first_connection_by_the_manager() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let saves = calls_of(&s, |c| matches!(c, Call::StoreSetAddr { .. }));
    assert_eq!(saves.len(), 1);
    assert_eq!(
        saves[0].what,
        Call::StoreSetAddr {
            key: "host".into(),
            value: SWITCH_ADDR
        }
    );
    assert_eq!(saves[0].ctx, Ctx::Mgr);
    // A reconnection of the same host writes nothing.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(2_500);
    assert_eq!(n_calls(&s, |c| matches!(c, Call::StoreSetAddr { .. })), 1);
}

// ---- S11 ----

#[test]
fn s11_the_hid_flags_are_reset_in_the_stack_task_before_every_connect_call() {
    let mut s = with_stored_host();
    // Three attempts that fail, then one that works.
    for _ in 0..3 {
        s.p()
            .stack
            .connect_plan
            .borrow_mut()
            .push_back(ConnectPlan::Fail {
                status: 1,
                after_us: 30 * MS,
            });
    }
    s.boot();
    s.run_until_true(30_000_000, |s| s.bridge.is_connected());
    let calls = s.p().calls();
    let idx: Vec<usize> = (0..calls.len())
        .filter(|i| matches!(calls[*i].what, Call::Connect(_)))
        .collect();
    assert_eq!(idx.len(), 4);
    for i in idx {
        assert_eq!(
            calls[i - 1].what,
            Call::Post {
                op: QuirkOp::ResetHidFlags,
                queued: true
            },
            "the reset is queued right before the connect call"
        );
        assert_eq!(calls[i - 1].ctx, Ctx::Mgr);
        // ... and the operation runs in the stack's task.
    }
    let resets = calls_of(&s, |c| *c == Call::ResetHidFlagsIfIdle);
    assert!(resets.len() >= 4);
    assert!(resets.iter().all(|r| r.ctx == Ctx::Btc));
    // Posted before connect: the operation ran (BTC) before the OPEN of that attempt.
    let first_connect = connects(&s)[0];
    assert!(resets[0].t_us > first_connect);
}

#[test]
fn s11_a_closed_link_resets_the_flags_and_open_clears_a_stale_congested_flag() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let mark = s.p().mark();
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    // At CLOSE: the HID layer's flags, directly (we are in its task).
    let after = s.p().since(mark);
    assert!(after
        .iter()
        .any(|c| c.what == Call::ResetHidFlagsIfIdle && c.ctx == Ctx::Btc));
    // A flag the stack kept from the previous link: cleared at OPEN, with a line.
    s.p().stack.congested.set(true);
    s.switch_opens(1_000, SWITCH_ADDR);
    s.run_for_ms(1_500);
    first(&s, "hid: stale congested flag cleared at connect");
    assert!(!s.p().stack.congested.get());
    // A clean one: no line again.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    s.switch_opens(1_000, SWITCH_ADDR);
    s.run_for_ms(100);
    assert_eq!(n(&s, "hid: stale congested flag cleared"), 1);
}

// ---- S12 ----

/// A reconnected link whose every report the stack refuses (the Switch never gets one): the stuck
/// link. Returns the sim and the time of the manager's first pass with the link up (the spell start).
fn stuck_link() -> (Sim, i64) {
    let mut s = with_stored_host();
    s.p().stack.refuse_until_us.set(i64::MAX / 2);
    s.boot();
    s.run_until_true(3_000_000, |s| s.bridge.is_connected());
    let t_open = s.now();
    // The watchdog's spell starts at the first manager pass that finds the link up.
    s.run_for_ms(250);
    let spell = *s.mgr_passes.iter().find(|t| **t >= t_open).unwrap();
    (s, spell)
}
#[test]
fn s12_stuck_link_repairs_at_1_5s_disconnects_at_2_5s_restarts_at_4_5s() {
    let (mut s, spell) = stuck_link();
    s.p().stack.acl_silent.set(true); // the Switch no longer acks: the link stays
    s.p().stack.congested.set(true);
    s.p().stack.pm_stale.set(true);
    s.run_for_ms(6_000);

    let t_rep = first_starting(&s, "watchdog: link stuck, repair: ");
    let t_dis = first_starting(&s, "watchdog: no report accepted");
    let t_res = first(&s, "watchdog: link stuck again, restarting the firmware");
    // Stages at 1.5 / 2.5 / 4.5 s without a healthy window, polled every 200 ms.
    assert!(
        (spell + 1_500 * MS..spell + 1_700 * MS).contains(&t_rep),
        "repair {} ms",
        (t_rep - spell) / MS
    );
    assert!(
        (spell + 2_500 * MS..spell + 2_700 * MS).contains(&t_dis),
        "disconnect {} ms",
        (t_dis - spell) / MS
    );
    assert!(
        (spell + 4_500 * MS..spell + 4_700 * MS).contains(&t_res),
        "restart {} ms",
        (t_res - spell) / MS
    );

    // The repair, run in the stack's task, with the exact diagnostics (the first line is cut at 120).
    let full = "watchdog: link stuck, repair: HID congested flag was set, cleared, power manager was stale (state 0x00, interval 0, command pending on 0xFFFF); last refusal status 1 reason 8 type 1";
    first(&s, &full[..120]);
    first(&s, "watchdog: hid layer: flags 0x00 conn state 4 device state 3, ctrl cid 0x0041 intr cid 0x0040");
    first(&s, "watchdog: l2cap: controller window 8 of 8 buffers, link known: 0 in flight of quota 8, partial 0, state 2");
    assert!(n_calls(&s, |c| *c == Call::PmRepair) == 1);
    assert!(calls_of(&s, |c| *c == Call::ClearCongested)
        .iter()
        .any(|c| c.ctx == Ctx::Btc && c.t_us >= t_rep));
    assert!(n_calls(&s, |c| *c == Call::Trace(true)) >= 1);
    // The disconnect: HCI disconnect of the ACL link through the stack's task.
    first(
        &s,
        "watchdog: no report accepted for 2500 ms, dropping the link (1)",
    );
    assert_eq!(n_calls(&s, |c| *c == Call::AclDisconnect), 1);
    // The restart: neutral RUMBLE, 100 ms, restart.
    let calls = s.p().calls();
    let r = calls.iter().position(|c| c.what == Call::Restart).unwrap();
    assert_eq!(calls[r - 1].what, Call::Delay(100));
    assert!(s.halted());
}

#[test]
fn s12_the_second_strike_without_streaming_between_restarts_at_once() {
    let (mut s, spell) = stuck_link();
    // The ACL disconnect works: the link drops, the stored host is paged again, the new link is stuck too.
    s.run_for_ms(8_000);
    let t_dis = first(
        &s,
        "watchdog: no report accepted for 2500 ms, dropping the link (1)",
    );
    assert!((spell + 2_500 * MS..spell + 2_700 * MS).contains(&t_dis));
    let t_res = first(&s, "watchdog: link stuck again, restarting the firmware");
    // The second link: a new spell from its OPEN; the second strike restarts at 2.5 s, not 4.5 s.
    let t_open2 = call_times(&s, |c| matches!(c, Call::Connect(_)))[1];
    assert!(t_res > t_open2);
    let spell2 = *s
        .mgr_passes
        .iter()
        .find(|t| **t > t_open2 + 40 * MS)
        .unwrap();
    assert!(
        (spell2 + 2_500 * MS..spell2 + 2_700 * MS).contains(&t_res),
        "restart {} ms after the second spell began",
        (t_res - spell2) / MS
    );
    assert_eq!(
        n(&s, "watchdog: no report accepted"),
        1,
        "no line for the restarting strike"
    );
    assert_eq!(
        n(&s, "watchdog: link stuck, repair"),
        2,
        "each spell repairs first"
    );
    assert!(s.halted());
}

#[test]
fn s12_streaming_between_the_drops_resets_the_strike_count() {
    let (mut s, _spell) = stuck_link();
    s.run_for_ms(3_500);
    first(
        &s,
        "watchdog: no report accepted for 2500 ms, dropping the link (1)",
    );
    // The Switch comes back and the stack works: streaming runs.
    s.p().stack.refuse_until_us.set(0);
    let t = s.now();
    s.pad(t, t + 60_000_000, 4_000, 200);
    let last = s.switch_handshake(2_000_000, 30_000);
    s.run_until(last + 1_000_000);
    s.run_until_true(10_000_000, |s| s.bridge.state() == STATE_STREAMING);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    // Stuck again: the first strike of a fresh count, not a restart.
    s.p().stack.refuse_until_us.set(i64::MAX / 2);
    s.run_for_ms(4_000);
    assert!(!s.halted(), "{:#?}", s.logs());
    assert_eq!(n(&s, "watchdog: no report accepted"), 2);
    let lines: Vec<String> = s
        .logs()
        .into_iter()
        .filter(|l| l.starts_with("watchdog: no report"))
        .collect();
    assert!(
        lines[0].ends_with("(1)") && lines[1].ends_with("(1)"),
        "{lines:?}"
    );
}

#[test]
fn s12_a_healthy_window_ends_the_spell() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(6_000);
    // 125 reports a second: no stage in six seconds of streaming.
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::WatchRepair,
                ..
            }
        )),
        0
    );
    // Refusals for 0.5 s (the gap doubles up to 48 ms meanwhile), then healthy again: 10 reports are
    // accepted in the window before 1.5 s are over, so no stage runs.
    s.p().stack.refuse_until_us.set(s.now() + 500 * MS);
    s.run_for_ms(5_000);
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::WatchRepair,
                ..
            }
        )),
        0
    );
    assert_eq!(n(&s, "watchdog:"), 0);
    // An outage of 1.6 s: the repair stage runs once (the ramp-up after it is slow, so a later stage
    // may follow: the watchdog is deliberately impatient). The stream is healthy again afterwards.
    s.p().stack.refuse_until_us.set(s.now() + 1_600 * MS);
    s.run_for_ms(8_000);
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::WatchRepair,
                ..
            }
        )),
        1
    );
    assert!(!s.halted(), "{:#?}", s.logs());
}

#[test]
fn s12_the_watchdog_sleeps_while_closing_forgetting_or_asleep() {
    // The Switch sleeps: no reports are sent, but nothing is stuck.
    let (mut s, _) = sleeping();
    s.run_for_ms(10_000);
    assert_eq!(n(&s, "watchdog:"), 0);
    assert!(!s.halted());
}

// ---- S13 ----

#[test]
fn s13_the_retry_delay_function() {
    let d: Vec<u32> = (0..=5).map(retry_delay_ms).collect();
    assert_eq!(d, [1500, 1500, 3000, 3000, 3000, 5000]);
    assert_eq!(retry_delay_ms(6), 5000);
    assert_eq!(retry_delay_ms(1000), 5000);
}

#[test]
fn s13_failed_attempts_retry_after_1_5_3_3_3_5_5_s() {
    let mut s = with_stored_host();
    for _ in 0..7 {
        s.p()
            .stack
            .connect_plan
            .borrow_mut()
            .push_back(ConnectPlan::Fail {
                status: 1,
                after_us: 40 * MS,
            });
    }
    s.boot();
    s.run_for_ms(60_000);
    let c = connects(&s);
    assert!(c.len() >= 7, "{c:?}");
    // The first page is 300 ms after registration (manager grid); each failure (the OPEN failed event
    // 40 ms after the call) retries after retry_delay_ms(fails), seen on the manager's 200 ms grid.
    let delays = [1500, 3000, 3000, 3000, 5000, 5000];
    for (i, want) in delays.iter().enumerate() {
        let d = c[i + 1] - c[i] - 40 * MS;
        assert!(
            (want * MS..=want * MS + 250 * MS).contains(&d),
            "attempt {}: {} ms after the failure, wanted {want} ms",
            i + 2,
            d / MS
        );
    }
    // "connect failed (status N)" for the first three only (and every 10th).
    assert_eq!(n(&s, "connect failed (status 1)"), 3);
    // The eighth attempt (no plan left: the Switch answers) connects.
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
}

#[test]
fn s13_a_connect_call_that_fails_at_the_call_retries_with_the_same_delays() {
    let mut s = with_stored_host();
    s.p().stack.connect_err.set(Some(0x103));
    s.boot();
    s.run_for_ms(40_000);
    let c = connects(&s);
    // do_connect counts the failure itself: fails 1, 2, 3, 4, 5 -> 1.5, 3, 3, 3, 5, 5 s.
    let delays = [1500, 3000, 3000, 3000, 5000, 5000];
    for (i, want) in delays.iter().enumerate() {
        let d = c[i + 1] - c[i];
        assert!(
            (want * MS..=want * MS + 250 * MS).contains(&d),
            "attempt {}: {} ms, wanted {want} ms",
            i + 2,
            d / MS
        );
    }
}

#[test]
fn s13_a_connect_stuck_for_12s_counts_as_a_failure_and_retries() {
    let mut s = with_stored_host();
    s.p()
        .stack
        .connect_plan
        .borrow_mut()
        .push_back(ConnectPlan::Silent);
    s.boot();
    s.run_for_ms(20_000);
    let c = connects(&s);
    assert_eq!(c.len(), 2, "{c:?}");
    // Stuck more than 12 s (strictly), on the manager's grid; then the 1.5 s of the first failure.
    let d = c[1] - c[0];
    assert!(
        (13_500 * MS..=13_900 * MS).contains(&d),
        "{} ms between the attempts",
        d / MS
    );
    // The second attempt works: the Switch answers.
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
}

#[test]
fn s13_five_busy_results_in_a_row_restart_the_firmware() {
    let mut s = with_stored_host();
    for _ in 0..5 {
        s.p()
            .stack
            .connect_plan
            .borrow_mut()
            .push_back(ConnectPlan::Fail {
                status: hidd_status::BUSY,
                after_us: 40 * MS,
            });
    }
    s.boot();
    s.run_for_ms(60_000);
    assert_eq!(connects(&s).len(), 5);
    let t = first(&s, "hid layer stuck busy, restarting");
    assert!(s.halted());
    let t_fifth = connects(&s)[4];
    assert!(
        t > t_fifth + 40 * MS && t < t_fifth + 300 * MS,
        "restart {} ms after the 5th attempt",
        (t - t_fifth) / MS
    );
    let calls = s.p().calls();
    let r = calls.iter().position(|c| c.what == Call::Restart).unwrap();
    assert_eq!(calls[r - 1].what, Call::Delay(100));
    // Four BUSY results are not enough.
    let mut s = with_stored_host();
    for _ in 0..4 {
        s.p()
            .stack
            .connect_plan
            .borrow_mut()
            .push_back(ConnectPlan::Fail {
                status: hidd_status::BUSY,
                after_us: 40 * MS,
            });
    }
    s.boot();
    s.run_for_ms(60_000);
    assert!(!s.halted());
    assert_eq!(
        s.bridge.state(),
        STATE_HANDSHAKE,
        "the fifth attempt connects"
    );
}

#[test]
fn s13_a_non_busy_result_breaks_the_run() {
    let mut s = with_stored_host();
    let busy = ConnectPlan::Fail {
        status: hidd_status::BUSY,
        after_us: 40 * MS,
    };
    let other = ConnectPlan::Fail {
        status: hidd_status::ERROR,
        after_us: 40 * MS,
    };
    // 4 BUSY, 1 other, 4 BUSY: never 5 in a row.
    for p in [busy, busy, busy, busy, other, busy, busy, busy, busy] {
        s.p().stack.connect_plan.borrow_mut().push_back(p);
    }
    s.boot();
    s.run_for_ms(120_000);
    assert!(!s.halted(), "{:#?}", s.logs());
    assert_eq!(n(&s, "hid layer stuck busy"), 0);
    assert_eq!(connects(&s).len(), 10, "the tenth attempt connects");
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
    // The fifth BUSY of a run does restart.
    let mut s = with_stored_host();
    for p in [busy, busy, busy, busy, other, busy, busy, busy, busy, busy] {
        s.p().stack.connect_plan.borrow_mut().push_back(p);
    }
    s.boot();
    s.run_for_ms(120_000);
    assert!(s.halted());
    first(&s, "hid layer stuck busy, restarting");
}

#[test]
fn s13_a_duplicate_failure_event_counts_once() {
    // Bluedroid reports a failed attempt as an OPEN and/or a CLOSE: only the first counts.
    let mut s = with_stored_host();
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    s.boot();
    s.run_until_true(2_000_000, |s| !connects(s).is_empty());
    s.hid(
        MS,
        OwnedHid::Open {
            status: 1,
            conn: ConnState::Disconnected,
            addr: SWITCH_ADDR,
        },
    );
    s.hid(
        2 * MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.hid(
        3 * MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(1_000);
    // fails = 1: the next page is 1.5 s after the failure, not later (a double count would be 3 s).
    s.run_for_ms(2_000);
    assert_eq!(connects(&s).len(), 2);
}

// ---- S14 ----

#[test]
fn s14_no_input_for_100ms_gives_a_neutral_report_and_input_again_logs_active() {
    let mut s = Sim::new();
    // A pad holding A for 3 s after the link opens, then silence.
    s.pair_and_stream_with(3_000_000, held_a);
    first(&s, "input: active");
    assert_eq!(n(&s, "input: "), 1);
    let last_input = {
        // The last frame arrived about 3 s after the link opened.
        let t_conn = first_starting(&s, "connected to ");
        t_conn + 3_000_000
    };
    s.run_until(last_input + 2_000_000);
    // 100 ms after the last INPUT: the next report is neutral and the line says so, once.
    let t_neutral = first(&s, "input: none for 100 ms, neutral");
    assert!(
        (last_input + 100 * MS..=last_input + 130 * MS).contains(&t_neutral),
        "{} ms after the last INPUT",
        (t_neutral - last_input) / MS
    );
    assert_eq!(n(&s, "input: none"), 1);
    let reports = s.p().reports(0x30);
    let active = reports.iter().rev().find(|r| r.0 < t_neutral).unwrap();
    assert_eq!(active.1[2], 0x08, "the last report before carried A");
    let neutral = reports.iter().find(|r| r.0 >= t_neutral).unwrap();
    assert_eq!(neutral.1[2..5], [0, 0, 0], "no buttons");
    assert_eq!(neutral.1[5..8], [0x00, 0x08, 0x80]);
    assert_eq!(neutral.1[8..11], [0x00, 0x08, 0x80]);
    // IMU: accel (-688, 0, 4038), gyro 0, in all three samples.
    for i in 0..3 {
        assert_eq!(
            neutral.1[12 + i * 12..24 + i * 12],
            [0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F, 0, 0, 0, 0, 0, 0],
            "sample {i}"
        );
    }
    // Keep-alives go on, all neutral.
    assert!(reports.iter().filter(|r| r.0 >= t_neutral).count() > 10);

    // INPUT again: active.
    let t = s.now();
    s.pad_with(t + MS, t + 500 * MS, 4_000, 0, held_a);
    s.run_for_ms(550);
    let t_active = *times(&s, "input: active").last().unwrap();
    assert!(t_active > t_neutral && t_active < t + 30 * MS);
    assert_eq!(n(&s, "input: "), 3);
    let back = s
        .p()
        .reports(0x30)
        .into_iter()
        .find(|r| r.0 >= t_active)
        .unwrap();
    assert_eq!(back.1[2], 0x08);
}

// ---- S15 ----

#[test]
fn s15_command_03_sends_info_byte_equal_to_section_4_4() {
    const RUST_FRAME: [u8; 44] = [
        0xA5, 0x5A, 0x25, 0x27, 0x01, 0x02, 0x00, 0x04, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x2D,
        0x01, 0x7C, 0xBB, 0x8A, 0x13, 0xD7, 0x21, 0x0C, 0x65, 0x73, 0x70, 0x33, 0x32, 0x2D, 0x64,
        0x65, 0x76, 0x6B, 0x69, 0x74, 0x07, 0x38, 0x39, 0x35, 0x30, 0x62, 0x38, 0x34, 0x7A,
    ];
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(10);
    let before = s.p().host.of_type(T_INFO).len();
    s.command_at(s.now() + MS, 0x03);
    s.run_for_ms(10);
    let infos = s.p().host.of_type(T_INFO);
    assert_eq!(infos.len(), before + 1);
    let mut frame = [0u8; 300];
    let n = encode_frame(T_INFO, &infos.last().unwrap().what.payload, &mut frame).unwrap();
    assert_eq!(frame[..n], RUST_FRAME, "{:02X?}", &frame[..n]);
    // At boot (before Bluetooth) the address was still zero; the request after it carries the stack's.
    assert_eq!(infos[0].what.payload[12..18], [0; 6]);
    // INFO is sent after the neutral RUMBLE and before the boot LOG.
    let types: Vec<u8> = s
        .p()
        .host
        .frames()
        .iter()
        .map(|f| f.what.ftype)
        .take(3)
        .collect();
    assert_eq!(types, [T_RUMBLE, T_INFO, 0x22]);
    // A debug build's identity flows through (flag bit 0, capability bit 1).
}

// ---- cross-cutting: handshake answers and the report types ----

#[test]
fn get_report_0x30_is_answered_with_a_full_report_and_others_with_an_error() {
    let mut s = Sim::new();
    s.pair_and_stream();
    let mark = s.p().mark();
    s.hid(
        MS,
        OwnedHid::GetReport {
            report_type: report_type::INPUT,
            report_id: 0x30,
        },
    );
    s.hid(
        2 * MS,
        OwnedHid::GetReport {
            report_type: report_type::INPUT,
            report_id: 0x21,
        },
    );
    s.hid(
        3 * MS,
        OwnedHid::GetReport {
            report_type: report_type::FEATURE,
            report_id: 0x30,
        },
    );
    s.hid(
        4 * MS,
        OwnedHid::SetReport {
            report_type: report_type::OUTPUT,
            report_id: 0x01,
            data: FakeSwitch::output_01(7, [0; 8], 0x30, &[0x02]),
        },
    );
    s.hid(
        5 * MS,
        OwnedHid::SetReport {
            report_type: report_type::FEATURE,
            report_id: 0x01,
            data: vec![0; 12],
        },
    );
    s.run_for_ms(10);
    let c = s.p().since(mark);
    let hs: Vec<_> = c
        .iter()
        .filter_map(|c| match &c.what {
            Call::Handshake(h) => Some(*h),
            _ => None,
        })
        .collect();
    assert_eq!(
        hs,
        [
            HandshakeRsp::InvalidReportId,
            HandshakeRsp::InvalidReportId,
            HandshakeRsp::Success,
            HandshakeRsp::Success
        ]
    );
    // The SET_REPORT output was handled (lights 2) and answered with 0x21.
    assert_eq!(s.bridge.player_lights(), 2);
    assert!(c
        .iter()
        .any(|c| matches!(c.what, Call::SendReport { id: 0x21, .. })));
    // GET_REPORT 0x30: a full report outside the pacing.
    assert!(c
        .iter()
        .any(|c| matches!(c.what, Call::SendReport { id: 0x30, .. })
            && c.t_us < s.now() - 5 * MS + 2 * MS));
}

#[test]
fn a_refused_0x21_reply_holds_reports_but_does_not_back_off() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(1_000);
    let t = s.now();
    // A subcommand reply that the stack refuses (event for report id 0x21).
    s.p().stack.refuse_until_us.set(t + 2 * MS);
    s.switch_sub(MS, 0x55, 0x02, &[]);
    s.p().stack.refuse_until_us.set(t + 3 * MS);
    s.run_for_ms(500);
    assert_eq!(n(&s, "send refused ("), 0, "only 0x30 drives the back-off");
    assert_eq!(s.bridge.effective_gap_ms(), 6);
    // ... but it held the stream for 45 ms.
    let sends: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|x| *x > t - 50 * MS)
        .collect();
    let gap = sends.windows(2).map(|w| w[1] - w[0]).max().unwrap();
    assert!(gap >= 40 * MS, "longest pause {gap} us");
}

#[test]
fn closed_link_events_stop_the_stream_even_before_the_drop() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(300);
    let t = s.now();
    // CLOSE event with a connection that is still "disconnecting": closing, but no drop handling yet.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnecting,
        },
    );
    s.run_for_ms(200);
    assert!(s.bridge.is_closing());
    assert!(s.bridge.is_connected());
    assert!(s.p().reports(0x30).iter().all(|r| r.0 <= t + MS));
}

// ---- gyro scaling, the wait bound, report-type-0 events ----

/// A pad whose three IMU samples all carry gyro X = 1500.
fn gyro_pad(k: u32) -> [u8; 45] {
    let mut p = Sim::pad_payload(k);
    for i in 0..3 {
        let o = 9 + i * 12 + 6;
        p[o..o + 2].copy_from_slice(&1500i16.to_le_bytes());
    }
    p
}

fn gyro_x(report: &[u8; 48], sample: usize) -> i16 {
    i16::from_le_bytes([report[12 + sample * 12 + 6], report[12 + sample * 12 + 7]])
}

/// The expected gyro for `mode` after `elapsed_us` (capped at 100 ms, the Switch assumes 15 ms,
/// rounded half away from zero).
fn scaled(mode: u16, elapsed_us: i64) -> i16 {
    let e = elapsed_us.min(100_000);
    let scale = mode == 2 || (mode == 1 && e > 15_000);
    if scale {
        ((1500 * e + 7_500) / 15_000) as i16
    } else {
        1500
    }
}

#[test]
fn s03_the_gyro_is_scaled_by_the_real_time_since_the_last_report() {
    for mode in [0u16, 1, 2] {
        let mut s = Sim::new();
        s.p().store.put_u16("c_gyro", mode);
        s.pair_and_stream_with(8_000_000, gyro_pad);
        let t_stream = first(&s, STREAM_LINE);
        let t_conn = first_starting(&s, "connected to ");
        let pad_end = t_conn + 8_000_000;
        s.run_until(pad_end + 500 * MS);

        let reports = s.p().reports(0x30);
        // Streaming reports in the middle of the run, and the keep-alives of the 100 ms after the pad
        // stopped (they still carry the last frame): every one is scaled by the time since the one before.
        let mut checked = 0;
        let mut long = 0;
        for w in reports.windows(2) {
            let (prev, cur) = (w[0].0, w[1]);
            let in_stream = cur.0 > t_stream + 1_000_000 && cur.0 < pad_end - 50 * MS;
            let keepalive = cur.0 > pad_end + 10 * MS && cur.0 < pad_end + 90 * MS;
            if !(in_stream || keepalive) {
                continue;
            }
            let want = scaled(mode, cur.0 - prev);
            for i in 0..3 {
                assert_eq!(
                    gyro_x(&cur.1, i),
                    want,
                    "mode {mode}: elapsed {} us, sample {i}",
                    cur.0 - prev
                );
            }
            // The accel is never scaled.
            assert_eq!(
                cur.1[12..18],
                [0x50, 0xFD, 0x00, 0x00, 0xC6, 0x0F],
                "{mode}: the accel stays as received"
            );
            checked += 1;
            long += usize::from(cur.0 - prev > 15_000);
        }
        assert!(checked > 400, "mode {mode}: {checked} reports checked");
        assert!(
            long >= 3,
            "mode {mode}: the keep-alive path ({long}) was exercised"
        );
    }
}

#[test]
fn s03_the_gyro_of_a_report_with_no_report_before_it_is_nominal() {
    // The first report of a connection: nothing was sent yet, so the nominal time (the handshake
    // interval) stands: with mode 2 the gyro is 66 ms / 15 ms, capped by int16 at the saturation (1500 *
    // 66/15 = 6600). The IMU is zero until the Switch enables it, so use GET_REPORT after enabling it.
    let mut s = Sim::new();
    s.pair_and_stream_with(60_000_000, gyro_pad);
    let mark = s.p().mark();
    s.run_for_ms(1_000);
    s.hid(
        MS,
        OwnedHid::GetReport {
            report_type: report_type::INPUT,
            report_id: 0x30,
        },
    );
    s.run_for_ms(5);
    let c = s.p().since(mark);
    let get = c
        .iter()
        .filter_map(|c| match &c.what {
            Call::SendReport { id: 0x30, body, .. } => Some((c.t_us, *body)),
            _ => None,
        })
        .find(|(t, _)| *t >= s.now() - 4 * MS)
        .unwrap();
    // Streaming: nominal = the effective gap (6 ms): 1500 * 6/15 = 600.
    assert_eq!(gyro_x(&get.1, 0), 600);
}

#[test]
fn s03_the_wait_bound_is_max_of_gap_and_wait_plus_20ms() {
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(3_000);
    let t_stream = first(&s, STREAM_LINE);
    assert!(s.waits.len() > 500);
    let mut streaming = 0;
    for (t, timer_us, bound_ms, _gap) in &s.waits {
        assert!(*timer_us > 0);
        // Handshake: the gap is the 66 ms tick; streaming: the configured 6 ms.
        let handshake = (*timer_us / 1000).max(66) + 20;
        let stream = (*timer_us / 1000).max(6) + 20;
        if *t > t_stream + MS {
            assert_eq!(*bound_ms, stream, "at {t}: timer {timer_us} us");
            streaming += 1;
        } else {
            assert!(*bound_ms == handshake || *bound_ms == stream, "at {t}");
        }
    }
    assert!(streaming > 300);
}

#[test]
fn s04_a_refusal_event_of_type_0_counts_in_stats_but_does_not_back_off() {
    // A send refused early in the BTC task (BUSY, not initialised) reports report_type 0: the timing
    // queue is advanced, the back-off is not driven (F39).
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(2_000);
    let t0 = s.now();
    s.p().stack.event_report_type.set(report_type::OTHER);
    s.p().stack.refuse_status.set(hidd_status::BUSY);
    s.p().stack.refuse_until_us.set(t0 + 400 * MS);
    s.run_for_ms(500);
    assert_eq!(n(&s, "send refused ("), 0);
    assert_eq!(s.bridge.effective_gap_ms(), 6);
    // No hold either: the stream goes on at its pace.
    let sends: Vec<i64> = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .filter(|t| *t >= t0)
        .collect();
    assert!(sends.windows(2).all(|w| w[1] - w[0] < 20 * MS));
    // The events were counted (STATS refused) and the pairing queue stayed in step: after the spell the
    // enqueue time of the accepted reports is the event latency again, not a stale call time.
    s.p().stack.event_report_type.set(report_type::INPUT);
    s.run_for_ms(3_000);
    let stats = s.p().host.stats();
    let refused: u32 = stats
        .iter()
        .filter(|(t, _)| *t > t0)
        .map(|(_, st)| u32::from(st.refused))
        .sum();
    assert!(refused >= 40, "{refused}");
    let last = stats.last().unwrap().1;
    assert_eq!(last.enq_avg_us, 100);
    assert_eq!(last.refused, 0);
}

#[test]
fn s04_stats_pair_each_call_with_its_event() {
    // The enqueue time of STATS is the time from the send call to its send-complete event (100 us in
    // the simulation): the 16-entry queue of calls is matched with the events in order, 0x21 replies
    // included, and reset per connection.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.run_for_ms(2_000);
    let stats = s.p().host.stats();
    let last = stats.last().unwrap().1;
    assert_eq!(last.enq_avg_us, 100, "call and event paired");
    assert_eq!(last.enq_max_us, 100);
}

// ---- the re-auth race hook, the subcommand log limit, the new connection ----

#[test]
fn s11_a_reconnecting_stored_host_is_marked_authenticated_a_stranger_is_not() {
    let mut s = with_stored_host();
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    s.boot();
    s.run_for_ms(50);
    s.gap(
        0,
        GapEvent::AclConnected {
            ok: true,
            addr: [9, 9, 9, 9, 9, 9],
        },
    );
    s.gap(
        MS,
        GapEvent::AclConnected {
            ok: false,
            addr: SWITCH_ADDR,
        },
    );
    s.run_for_ms(10);
    assert_eq!(n_calls(&s, |c| matches!(c, Call::MarkAuthenticated(_))), 0);
    s.gap(
        0,
        GapEvent::AclConnected {
            ok: true,
            addr: SWITCH_ADDR,
        },
    );
    s.run_for_ms(10);
    let marks = calls_of(&s, |c| matches!(c, Call::MarkAuthenticated(_)));
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].what, Call::MarkAuthenticated(SWITCH_ADDR));
    assert_eq!(marks[0].ctx, Ctx::Btc);
    // Without a stored host nobody is marked (a fresh pairing is handled by the BTM hook).
    let mut s = Sim::new();
    s.boot();
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AclConnected {
            ok: true,
            addr: SWITCH_ADDR,
        },
    );
    s.run_for_ms(10);
    assert_eq!(n_calls(&s, |c| matches!(c, Call::MarkAuthenticated(_))), 0);
    // acl disconnected, with the whole reason value the stack reports (0x100 | HCI reason), as the C
    // firmware prints it: the Switch terminating the link is `0x113`, not `0x13`.
    s.gap(0, GapEvent::AclDisconnected { reason: 0x113 });
    s.run_for_ms(10);
    first(&s, "acl disconnected, reason 0x113");
}

#[test]
fn s02_only_the_first_40_subcommands_of_a_connection_are_logged() {
    let mut s = Sim::new();
    s.pair_and_stream();
    for i in 0..60 {
        s.switch_sub((i + 1) * 5 * MS, i as u8, 0x02, &[]);
    }
    s.run_for_ms(500);
    assert_eq!(n(&s, "sub 0x"), 40);
    // Every one was answered all the same: 15 + 60 replies.
    assert_eq!(s.p().reports(0x21).len(), 75);
    // A new connection counts from zero again.
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    s.switch_opens(MS, SWITCH_ADDR);
    s.run_for_ms(10);
    for i in 0..5 {
        s.switch_sub((i + 1) * 5 * MS, i as u8, 0x02, &[]);
    }
    s.run_for_ms(100);
    assert_eq!(n(&s, "sub 0x"), 45);
}

#[test]
fn s02_a_new_connection_resets_the_session() {
    let mut s = Sim::new();
    s.pair_and_stream();
    // Dirty everything a connection owns: a sniff entry, a doubled gap, the lights, closing.
    s.gap(
        0,
        GapEvent::ModeChange {
            sniff: true,
            interval: 24,
        },
    );
    s.p().stack.refuse_until_us.set(s.now() + 100 * MS);
    s.run_for_ms(300);
    assert!(s.bridge.effective_gap_ms() > 6);
    assert_eq!(s.bridge.sniff_interval(), 24);
    assert_eq!(s.bridge.player_lights(), 1);
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(1_300);
    let t_open = s.now();
    s.switch_opens(MS, SWITCH_ADDR);
    s.run_for_ms(10);
    // Everything starts over: state 3, session lights 0, the configured gap, no stream yet, no sniff.
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
    assert_eq!(s.bridge.player_lights(), 0);
    assert_eq!(s.bridge.effective_gap_ms(), 6);
    assert_eq!(s.bridge.sniff_interval(), 0);
    assert!(!s.bridge.is_streaming() && !s.bridge.is_closing() && s.bridge.is_connected());
    assert_eq!(*statuses(&s).last().unwrap(), (STATE_HANDSHAKE, 0));
    // The first report comes 100 ms after OPEN, not earlier.
    s.run_for_ms(300);
    let first_report = s
        .p()
        .reports(0x30)
        .iter()
        .map(|r| r.0)
        .find(|t| *t > t_open + MS)
        .unwrap();
    assert!(
        (100 * MS..=101 * MS).contains(&(first_report - t_open - MS)),
        "{} us",
        first_report - t_open - MS
    );
    // The old sniff entry is not counted again: no "link mode" line for the new connection.
    let lines = n(&s, "link mode: ");
    s.run_for_ms(2_000);
    assert_eq!(n(&s, "link mode: "), lines);
}

// ---- the debug commands (feature `debug-cmds`) ----

#[cfg(feature = "debug-cmds")]
#[test]
fn debug_commands_0x70_to_0x77() {
    // 0x76: switch the stale-flag fixes off, to reproduce the bug they cure.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.command_at(s.now() + MS, 0x76);
    s.run_for_ms(10);
    first(&s, "debug: stale-flag fixes OFF");
    let mark = s.p().mark();
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(10);
    assert!(
        s.p()
            .since(mark)
            .iter()
            .all(|c| c.what != Call::ResetHidFlagsIfIdle),
        "no reset with the fixes off"
    );
    s.command_at(s.now() + MS, 0x76);
    s.run_for_ms(10);
    first(&s, "debug: stale-flag fixes on");

    // 0x75 sets the congested flag by hand, 0x73 fakes a stuck power manager, 0x77 drops the ACL link.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.command_at(s.now() + MS, 0x75);
    s.command_at(s.now() + 2 * MS, 0x73);
    s.run_for_ms(10);
    first(&s, "debug: setting the HID congested flag");
    first(&s, "debug: faking a stuck power manager");
    assert!(s.p().stack.congested.get());
    s.command_at(s.now() + MS, 0x77);
    s.run_for_ms(50);
    first(&s, "debug: raw ACL disconnect");
    assert_eq!(n_calls(&s, |c| *c == Call::AclDisconnect), 1);

    // 0x70: a graceful disconnect (the manager asks the stack); the Switch is paged again.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.command_at(s.now() + MS, 0x70);
    s.run_for_ms(3_000);
    first(&s, "debug: disconnect now");
    assert_eq!(n_calls(&s, |c| *c == Call::Disconnect), 1);
    assert_eq!(connects(&s).len(), 1);

    // 0x72: disconnect, then no paging for 20 s.
    let mut s = Sim::new();
    s.pair_and_stream();
    let t = s.now();
    s.command_at(t + MS, 0x72);
    s.run_for_ms(25_000);
    first(&s, "debug: disconnect now, no paging for 20 s");
    let c = connects(&s);
    assert_eq!(c.len(), 1);
    assert!(
        c[0] >= t + 20_000 * MS,
        "paged {} ms after the command",
        (c[0] - t) / MS
    );

    // 0x71: flip the live link's policy every 250 ms for 20 s.
    let mut s = Sim::new();
    s.pair_and_stream();
    let t = s.now();
    s.command_at(t + MS, 0x71);
    s.run_for_ms(21_000);
    first(&s, "debug: pm stress for 20 s");
    first(&s, "debug: pm stress over");
    let flips = n_calls(&s, |c| {
        matches!(
            c,
            Call::Post {
                op: QuirkOp::StressFlip,
                ..
            }
        )
    });
    // Polled by the manager every 200 ms: every 250 ms of the C is the next pass after it, 400 ms.
    assert!((48..=52).contains(&flips), "{flips}");

    // 0x74: keep faking it for 40 s.
    let mut s = Sim::new();
    s.pair_and_stream();
    s.command_at(s.now() + MS, 0x74);
    s.run_for_ms(41_000);
    first(&s, "debug: persistent fake for 40 s");
    first(&s, "debug: persistent fake over");
    assert!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::FakePmPending,
                ..
            }
        )) >= 150
    );
}

/// The debug commands that post to the stack's task are refused (and logged) while Bluetooth is not up.
#[cfg(feature = "debug-cmds")]
#[test]
fn debug_commands_that_post_are_not_posted_before_bluetooth_is_up() {
    for early in [true, false] {
        let mut s = Sim::new();
        s.boot_without_bt(early);
        s.run_for_ms(10);
        for command in [0x73u8, 0x75, 0x77] {
            s.command_at(s.now() + MS, command);
        }
        s.run_for_ms(50);
        first(&s, "debug: raw ACL disconnect");
        assert_eq!(
            n_calls(&s, |c| matches!(c, Call::Post { .. })),
            0,
            "early {early}"
        );
    }
}

// ---- the inventory table of bridge/README.md ----

/// Every F-id of the inventory that belongs to the core is in `bridge/README.md` with a function and a
/// test, and every test it names exists (docs/V2-DESIGN.md WP12 acceptance).
#[test]
fn readme_lists_every_core_f_id_with_a_function_and_an_existing_test() {
    let readme = include_str!("../src/bridge/README.md");
    let sources = [
        include_str!("sim.rs"),
        include_str!("../src/bridge/mod.rs"),
        include_str!("../src/bridge/cmd.rs"),
        include_str!("../src/bridge/conn.rs"),
        include_str!("../src/bridge/events.rs"),
        include_str!("../src/bridge/input.rs"),
        include_str!("../src/bridge/mgr.rs"),
        include_str!("../src/bridge/send.rs"),
        include_str!("../src/bridge/sniff.rs"),
        include_str!("../src/bridge/state.rs"),
        include_str!("../src/bridge/status.rs"),
    ];
    // "Platform-only" ids, listed in the README under their own heading.
    let platform_section = readme
        .split("## Platform-only ids")
        .nth(1)
        .expect("a section `## Platform-only ids`");
    let core_section = readme.split("## Platform-only ids").next().unwrap();

    let mut platform_only = Vec::new();
    for n in 17..=81 {
        let id = format!("F{n:02}");
        if platform_section.contains(&id) {
            platform_only.push(n);
            continue;
        }
        let row = core_section
            .lines()
            .find(|l| l.starts_with('|') && l.contains(&format!("| {id} ")))
            .unwrap_or_else(|| {
                panic!("{id} is neither in the table nor in the platform-only list")
            });
        let cols: Vec<&str> = row.split('|').map(str::trim).collect();
        // | F17 | behaviour | `function` | `test`, `test` |
        assert!(cols.len() >= 6, "{row}");
        let functions = cols[3];
        let tests = cols[4];
        assert!(functions.contains('`'), "{id}: no function named");
        let names: Vec<&str> = tests.split('`').skip(1).step_by(2).collect();
        assert!(!names.is_empty(), "{id}: no test named");
        for name in names {
            let needle = format!("fn {name}(");
            assert!(
                sources.iter().any(|s| s.contains(&needle)),
                "{id}: test {name} does not exist"
            );
        }
    }
    // The platform-only ids are the ones with no decision in the core: the descriptor registration, the GAP
    // callback set-up, the shim's private-struct hack, the debug log drain.
    assert_eq!(platform_only, [31, 48, 54, 80]);
}

// ---- S16: host presence and standby ----
//
// The Switch sees the controller only while the PC streams INPUT. These run a release build's tunables
// (`Sim::standby()`, `host_idle_ms` 2000); S01..S15 above run with the rule off (`host_idle_ms` 0).

const RELEASED: &str = "standby: no input from the PC for 2 s, Switch link released";

fn standby_host() -> Sim {
    let s = Sim::standby();
    s.p().store.put_addr("host", SWITCH_ADDR);
    s
}

fn visibilities(s: &Sim) -> Vec<Visibility> {
    calls_of(s, |c| matches!(c, Call::SetVisibility(_)))
        .into_iter()
        .filter_map(|r| match r.what {
            Call::SetVisibility(v) => Some(v),
            _ => None,
        })
        .collect()
}

/// A release-build firmware with the Switch stored: 10 s of standby (no INPUT), then a pad for
/// `pad_for_us` pages the Switch, which connects and runs the handshake. Returns the simulation, once
/// streaming, and the time the pad ends.
fn standby_streaming(pad_for_us: i64) -> (Sim, i64) {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(10_000);
    let t0 = s.now();
    s.pad(t0 + MS, t0 + pad_for_us, 4 * MS, 200);
    assert!(
        s.run_until_true(2_000 * MS, |s| s.bridge.is_connected()),
        "the first INPUT pages the Switch and it connects"
    );
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    (s, t0 + pad_for_us)
}

/// The pad of `standby_streaming`, again from now for `for_us`.
fn pad_again(s: &mut Sim, for_us: i64) {
    let t = s.now();
    s.pad(t + MS, t + for_us, 4 * MS, 200);
}

#[test]
fn s16_boot_with_a_stored_host_and_no_input_never_pages_the_switch() {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(10_000);

    assert!(s.bridge.has_host(), "the bond is kept");
    assert!(s.bridge.is_standby());
    assert!(!s.bridge.host_present());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(connects(&s).len(), 0, "no page for 10 s");
    assert_eq!(n(&s, "standby: waiting for input from the PC"), 1);
    assert_eq!(n(&s, "reconnect to stored host"), 0);
    assert_eq!(n(&s, "connected to"), 0);
    // Not connectable, not discoverable: the only scan mode ever set is hidden.
    assert_eq!(visibilities(&s), vec![Visibility::Hidden]);
    // STATUS 0 the whole time, once a second.
    let st = statuses(&s);
    assert!(st.len() >= 9, "{st:?}");
    assert!(st.iter().all(|(state, _)| *state == STATE_IDLE), "{st:?}");
    assert_eq!(s.p().restarts(), 0);
}

#[test]
fn s16_the_first_input_pages_the_switch_and_it_connects() {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(10_000);
    let t = s.now();
    s.pad(t + MS, t + 6_000 * MS, 4 * MS, 200);
    s.run_for_ms(600);

    let c = connects(&s);
    assert_eq!(c.len(), 1, "{c:?}");
    assert!(
        (t..=t + 20 * MS).contains(&c[0]),
        "the page follows the first INPUT at once, not after the 200 ms poll: {} ms",
        (c[0] - t) / MS
    );
    let t_log = first(&s, "input from the PC: connecting to the Switch");
    assert!(t_log >= t && t_log < t + 20 * MS);
    assert_eq!(n(&s, "input from the PC: connecting to the Switch"), 1);
    assert!(!s.bridge.is_standby());
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE, "connected");
    assert_eq!(
        visibilities(&s),
        vec![
            Visibility::Hidden,
            Visibility::Connectable,
            Visibility::Hidden
        ]
    );
}

#[test]
fn s16_input_that_arrives_while_bluetooth_starts_pages_at_boot() {
    let mut s = standby_host();
    s.boot();
    s.input_at(s.now() + 500, Sim::pad_payload(0)); // before the HID app registers (1 ms)
    s.run_for_ms(700);
    assert!(!s.bridge.is_standby());
    assert_eq!(n(&s, "standby: waiting for input from the PC"), 0);
    first(&s, "reconnect to stored host 48:F1:EB:11:22:33");
    assert_eq!(connects(&s).len(), 1, "paged 300 ms after the registration");
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE, "and connected");
}

#[test]
fn s16_streaming_then_input_stops_releases_the_link_after_2s_and_does_not_page_again() {
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.run_until(t_end + 30_000 * MS);

    let t_rel = first(&s, RELEASED);
    assert_eq!(n(&s, "standby: no input"), 1, "{:#?}", s.logs());
    assert!(
        (t_end + 1_995 * MS..=t_end + 2_300 * MS).contains(&t_rel),
        "released {} ms after the last INPUT",
        (t_rel - t_end) / MS
    );
    // A plain ACL disconnect, posted to the stack's task once: no virtual-cable unplug, bond kept.
    assert_eq!(
        n_calls(&s, |c| *c
            == Call::Post {
                op: QuirkOp::ReleaseLink,
                queued: true
            }),
        1
    );
    assert_eq!(n_calls(&s, |c| *c == Call::AclDisconnect), 1);
    assert_eq!(n_calls(&s, |c| *c == Call::VcUnplug), 0);
    assert_eq!(n_calls(&s, |c| *c == Call::RemoveBonds), 0);
    assert_eq!(n_calls(&s, |c| matches!(c, Call::StoreErase(_))), 0);
    assert!(s.bridge.has_host());
    assert_eq!(s.p().store.addr_of("host"), Some(SWITCH_ADDR));
    // The link dropped, the Switch was told nothing more, and nobody pages it for 28 s.
    assert_eq!(n(&s, "acl disconnected"), 1);
    assert!(!s.bridge.is_connected());
    assert!(s.bridge.is_standby());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(statuses(&s).last().map(|x| x.0), Some(STATE_IDLE));
    assert_eq!(connects(&s).len(), 1, "only the page that started the link");
    assert_eq!(s.p().restarts(), 0);
    assert_eq!(n(&s, "watchdog"), 0);
    // No 0x30 after the release; the motors are told to stop.
    assert!(s.p().reports(0x30).iter().all(|r| r.0 < t_rel + 10 * MS));
    assert!(s
        .p()
        .host
        .rumbles()
        .iter()
        .any(|r| r == &vec![0, 1, 0x40, 0x40, 0, 1, 0x40, 0x40]));
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Hidden);
}

#[test]
fn s16_input_resuming_in_standby_reconnects() {
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.run_until(t_end + 30_000 * MS);
    assert!(s.bridge.is_standby());
    let pages = connects(&s).len();

    pad_again(&mut s, 8_000 * MS);
    assert!(
        s.run_until_true(2_000 * MS, |s| s.bridge.is_connected()),
        "paged again"
    );
    assert_eq!(connects(&s).len(), pages + 1);
    assert_eq!(n(&s, "input from the PC: connecting to the Switch"), 2);
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    assert!(!s.bridge.is_standby());
    // The stored host is the same one: no NVS write of a new host.
    assert_eq!(s.p().store.addr_of("host"), Some(SWITCH_ADDR));
    assert_eq!(n_calls(&s, |c| *c == Call::VcUnplug), 0);
}

#[test]
fn s16_input_that_stops_while_the_switch_is_being_paged_stops_the_pages() {
    let mut s = standby_host();
    s.p().stack.default_connect.set(ConnectPlan::Silent); // the Switch does not answer
    s.boot();
    s.run_for_ms(1_000);
    let t = s.now();
    s.pad(t + MS, t + 1_000 * MS, 4 * MS, 0);
    s.run_for_ms(1_100);
    assert_eq!(connects(&s).len(), 1, "paged once, no answer");
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    s.run_for_ms(2_400); // 2 s after the last INPUT
    first(
        &s,
        "standby: no input from the PC for 2 s, not paging the Switch",
    );
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert!(s.bridge.is_standby());
    let pages = connects(&s).len();
    s.run_for_ms(60_000); // past the 12 s connect timeout: no retry, no restart
    assert_eq!(connects(&s).len(), pages);
    assert_eq!(s.p().restarts(), 0);
    assert_eq!(n(&s, "connect failed"), 0);
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Hidden);
}

#[test]
fn s16_pairing_mode_is_discoverable_without_input() {
    // No stored host: pairing from boot, 10 s with no INPUT.
    let mut s = Sim::standby();
    s.boot();
    s.run_for_ms(10_000);
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert!(!s.bridge.is_standby());
    assert_eq!(visibilities(&s), vec![Visibility::Discoverable]);
    assert_eq!(n(&s, "standby"), 0);

    // A stored host in standby, then COMMAND 0x01 (Pair): discoverable until paired or cancelled.
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(5_000);
    assert!(s.bridge.is_standby());
    let t = s.now();
    s.command_at(t + MS, 0x01);
    s.run_for_ms(1_000);
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert!(!s.bridge.is_standby());
    assert!(!s.bridge.has_host(), "forgotten");
    s.run_for_ms(20_000); // no INPUT at all
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Discoverable);
    assert_eq!(n(&s, "standby: no input"), 0);
}

#[test]
fn s16_the_pairing_link_streams_once_then_the_rule_applies() {
    // Pairing with no controller at all: the Switch connects and the handshake runs through, the app
    // sees STATUS 4. The PC is absent, so the link is released as soon as it streamed.
    let mut s = Sim::standby();
    s.boot();
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.switch_opens(1_000, SWITCH_ADDR);
    s.switch_handshake(300 * MS, 30 * MS);
    assert!(
        s.run_until_true(3_000 * MS, |s| s.bridge.state() == STATE_STREAMING),
        "the handshake runs through with no INPUT"
    );
    assert_eq!(
        n(&s, "standby: no input"),
        0,
        "not released before it streamed"
    );
    assert!(statuses(&s).iter().any(|(st, _)| *st == STATE_STREAMING));

    s.run_for_ms(1_000);
    first(&s, RELEASED);
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert!(s.bridge.is_standby());
    assert!(s.bridge.has_host(), "the pairing left a bond");
    assert_eq!(n_calls(&s, |c| *c == Call::VcUnplug), 0);
    s.run_for_ms(20_000);
    assert_eq!(connects(&s).len(), 0, "nobody pages the Switch");
}

#[test]
fn s16_a_sleeping_switch_still_needs_a_button_not_just_frames() {
    let (mut s, _) = standby_streaming(60_000 * MS);
    s.switch_sub(MS, 0x99, 0x06, &[0x00]); // the Switch goes to sleep
    s.run_for_ms(1_000);
    assert!(s.bridge.is_asleep());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(
        n(&s, "standby: no input"),
        0,
        "the PC is present: asleep, not standby"
    );

    // INPUT frames keep coming at 250 Hz with nothing pressed: no page.
    s.run_for_ms(8_000);
    assert_eq!(connects(&s).len(), 1, "only the page that started the link");
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(n(&s, "button pressed while idle"), 0);
    assert_eq!(n(&s, "input from the PC"), 1, "the first page only");

    // A button does.
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(20);
    first(&s, "button pressed while idle: reconnecting");
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    assert_eq!(connects(&s).len(), 2);
}

#[test]
fn s16_a_switch_that_slept_and_a_pc_that_left_wait_for_a_button_after_the_pc_returns() {
    let (mut s, _) = standby_streaming(4_000 * MS);
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_for_ms(1_000);
    assert!(s.bridge.is_asleep());
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Connectable);

    // The pad ends: standby, still asleep, hidden.
    s.run_for_ms(8_000);
    first(
        &s,
        "standby: no input from the PC for 2 s, not paging the Switch",
    );
    assert!(s.bridge.is_standby() && s.bridge.is_asleep());
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Hidden);
    assert_eq!(s.bridge.state(), STATE_IDLE);

    // The PC returns with nothing pressed: the Switch is not paged.
    pad_again(&mut s, 3_000 * MS);
    s.run_for_ms(2_000);
    first(
        &s,
        "input from the PC: Switch asleep, idle until a button is pressed",
    );
    assert!(!s.bridge.is_standby() && s.bridge.is_asleep());
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Connectable);
    assert_eq!(connects(&s).len(), 1);

    // A button pages it.
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(20);
    first(&s, "button pressed while idle: reconnecting");
    assert_eq!(connects(&s).len(), 2);
}

#[test]
fn s16_the_watchdog_never_restarts_in_standby() {
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.run_until(t_end + 120_000 * MS);
    assert_eq!(s.p().restarts(), 0);
    assert!(!s.halted());
    assert_eq!(n(&s, "watchdog"), 0);
    assert_eq!(n_calls(&s, |c| *c == Call::PmRepair), 0);
    assert_eq!(s.bridge.state(), STATE_IDLE);
}

#[test]
fn s16_a_link_that_ignores_the_acl_disconnect_is_closed_through_the_hid_layer_without_a_restart() {
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.p().stack.acl_silent.set(true); // the controller does not drop the link on the ACL disconnect
    s.run_until(t_end + 6_000 * MS);

    // Tries at 0, 1 and 2 s; the third also asks the HID layer to close, which works.
    let t_rel = first(&s, RELEASED);
    assert_eq!(n_calls(&s, |c| *c == Call::AclDisconnect), 3);
    let hid = call_times(&s, |c| *c == Call::Disconnect);
    assert_eq!(hid.len(), 1, "the HID close, once");
    assert!(
        (t_rel + 2_000 * MS..=t_rel + 2_050 * MS).contains(&hid[0]),
        "{} ms after the first try",
        (hid[0] - t_rel) / MS
    );
    assert_eq!(
        n(&s, "standby: Switch link still up, releasing it again"),
        1
    );
    assert_eq!(
        n(
            &s,
            "standby: Switch link still up, closing the HID link as well"
        ),
        1
    );
    assert!(!s.bridge.is_connected(), "closed");
    assert!(s.bridge.is_standby());
    assert_eq!(s.p().restarts(), 0);
    assert_eq!(n(&s, "watchdog"), 0, "closing keeps the watchdog asleep");

    // The PC is back: the link comes up again.
    pad_again(&mut s, 8_000 * MS);
    assert!(s.run_until_true(2_000 * MS, |s| s.bridge.is_connected()));
    assert_eq!(connects(&s).len(), 2);
}

#[test]
fn s16_a_link_that_never_drops_restarts_the_firmware_after_10s_with_the_pc_back_or_not() {
    for pc_back in [true, false] {
        let (mut s, t_end) = standby_streaming(8_000 * MS);
        s.p().stack.acl_silent.set(true);
        s.p().stack.disconnect_silent.set(true); // and the HID layer's close does nothing either
        if pc_back {
            s.pad(t_end + 3_000 * MS, t_end + 30_000 * MS, 4 * MS, 0);
        }
        s.run_until(t_end + 20_000 * MS);

        let t_rel = first(&s, RELEASED);
        let t_res = first(
            &s,
            "standby: Switch link still up after 10 s, restarting the firmware",
        );
        assert!(
            (t_rel + 10_000 * MS..=t_rel + 10_300 * MS).contains(&t_res),
            "pc_back {pc_back}: restarted {} ms after the first try",
            (t_res - t_rel) / MS
        );
        assert!(s.halted(), "pc_back {pc_back}");
        assert_eq!(s.p().restarts(), 1);
        let calls = s.p().calls();
        let r = calls.iter().position(|c| c.what == Call::Restart).unwrap();
        assert_eq!(
            calls[r - 1].what,
            Call::Delay(100),
            "the LOG frames leave first"
        );
        // The log is not flooded by a link that stays up: a few lines for 10 tries.
        assert!(
            n(&s, "standby: Switch link still up") <= 5,
            "pc_back {pc_back}: {:#?}",
            s.logs()
        );
        assert_eq!(n(&s, "watchdog"), 0);
        // The bond is in NVS: the boot path takes it from there.
        assert_eq!(s.p().store.addr_of("host"), Some(SWITCH_ADDR));
    }
}

#[test]
fn s16_a_release_with_no_acl_record_tries_the_hid_close_then_restarts_after_2s() {
    // The stack has no ACL record for the link the HID layer holds: the ACL disconnect cannot be sent.
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.p().stack.acl_disconnect_ok.set(false);
    s.p().stack.disconnect_silent.set(true);
    s.run_until(t_end + 6_000 * MS);
    let t_rel = first(&s, RELEASED);
    first(&s, "standby: ACL disconnect not sent");
    let t_res = first(
        &s,
        "standby: Switch link still up after 2 s, restarting the firmware",
    );
    assert!(
        (t_rel + 2_000 * MS..=t_rel + 2_300 * MS).contains(&t_res),
        "{} ms",
        (t_res - t_rel) / MS
    );
    assert!(
        n_calls(&s, |c| *c == Call::Disconnect) >= 1,
        "the HID close was tried"
    );
    assert!(s.halted());

    // When the HID close works the link drops after a second and nothing restarts.
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    s.p().stack.acl_disconnect_ok.set(false);
    s.run_until(t_end + 6_000 * MS);
    assert!(!s.bridge.is_connected());
    assert!(s.bridge.is_standby());
    assert_eq!(s.p().restarts(), 0);
}

#[test]
fn s16_the_idle_time_is_a_tunable_and_zero_switches_the_rule_off() {
    use procon_fw_core::bridge::BridgeConfig;
    use procon_fw_core::tunables::Tunables;

    // 500 ms: released after half a second, the line says so.
    let cfg = BridgeConfig {
        tunables: Tunables {
            host_idle_ms: 500,
            ..Tunables::DEFAULT
        },
        ..standby_config()
    };
    let mut s = Sim::with(cfg, SimOpts::default());
    s.p().store.put_addr("host", SWITCH_ADDR);
    s.boot();
    s.run_for_ms(1_000);
    let t = s.now();
    s.pad(t + MS, t + 4_000 * MS, 4 * MS, 0);
    assert!(s.run_until_true(2_000 * MS, |s| s.bridge.is_connected()));
    s.run_until(t + 4_000 * MS + 1_000 * MS);
    let t_rel = first(
        &s,
        "standby: no input from the PC for 500 ms, Switch link released",
    );
    assert!(
        (t + 4_000 * MS + 495 * MS..=t + 4_000 * MS + 750 * MS).contains(&t_rel),
        "{} ms after the last INPUT",
        (t_rel - (t + 4_000 * MS)) / MS
    );

    // 0: as firmware 0.4.0: pages at boot with no INPUT, never releases.
    let mut s = with_stored_host();
    s.boot();
    s.run_for_ms(5_000);
    assert!(s.bridge.host_present());
    assert!(!s.bridge.is_standby());
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE, "paged and connected");
    s.run_for_ms(60_000);
    assert!(s.bridge.is_connected());
    assert_eq!(n(&s, "standby"), 0);
}

// ---- S16: the stack's task against the manager ----
//
// On the ESP32 the stack's task (BTC, core 0) and the manager (core 1) run at the same time. The
// simulation plays one task at a time, so these tests put a manager pass, with the PC's INPUT just in,
// at every point where the stack's task calls into the platform (a frame, a stack call) while it handles
// one event. Whatever the order, the end state must be consistent: the scan mode matches the state, and a
// PC that is present is paged.

/// A second core: one manager pass at one point of the stack's task.
#[derive(Default)]
struct Race {
    /// Time the window opened, 0 = not yet.
    armed_at: Cell<i64>,
    /// Points seen since the window opened.
    seen: Cell<usize>,
    fired: Cell<bool>,
    busy: Cell<bool>,
}

type Arm = fn(&Probe<'_>, &Bridge<FakePlatform>) -> bool;

/// Open the window at the first stack-task point `arm` accepts, keep it open `window_us`, and at point
/// number `target` of it (counting the first as 0) run `on_input` (if `fresh`) and a manager pass.
fn install_race(s: &Sim, target: Option<usize>, fresh: bool, arm: Arm, window_us: i64) -> Rc<Race> {
    let race = Rc::new(Race::default());
    let weak = Rc::downgrade(&s.bridge);
    let r = Rc::clone(&race);
    s.p().set_probe(move |probe: &Probe<'_>| {
        let Some(b) = weak.upgrade() else { return };
        let p = b.platform();
        if r.busy.get() || p.ctx() != Ctx::Btc {
            return;
        }
        if r.armed_at.get() == 0 {
            if !arm(probe, &b) {
                return;
            }
            r.armed_at.set(p.clock.get().max(1));
        } else if p.clock.get() > r.armed_at.get() + window_us {
            return;
        }
        let k = r.seen.get();
        r.seen.set(k + 1);
        if Some(k) == target && !r.fired.get() {
            r.fired.set(true);
            r.busy.set(true);
            if fresh {
                p.set_ctx(Ctx::Rx);
                b.on_input(&Sim::pad_payload(7));
            }
            p.set_ctx(Ctx::Mgr);
            b.mgr_poll();
            p.set_ctx(Ctx::Btc);
            r.busy.set(false);
        }
    });
    race
}

/// The scan mode as the stack holds it: `(connectable, discoverable)`.
fn scan(s: &Sim) -> (bool, bool) {
    let v = s.p().stack.scan.get();
    (v.conn_mode != 0, v.disc_mode != 0)
}

/// Not stranded: linked, or paging with the scan mode that goes with it (connectable).
fn assert_paging_or_linked(s: &Sim, what: &str) {
    let ok = s.bridge.is_connected()
        || (s.bridge.state() == STATE_CONNECTING && scan(s) == (true, false));
    assert!(
        ok,
        "{what}: state {} connected {} standby {} scan {:?}\n{:#?}",
        s.bridge.state(),
        s.bridge.is_connected(),
        s.bridge.is_standby(),
        scan(s),
        s.logs()
    );
    assert!(!s.bridge.is_standby(), "{what}: the PC is present");
}

/// The point where the stack's task starts to handle a close.
fn at_close_handler(p: &Probe<'_>, b: &Bridge<FakePlatform>) -> bool {
    matches!(p, Probe::Call(Call::ResetHidFlagsIfIdle)) && b.is_connected()
}

/// A streaming link that the PC left 2 s ago: the release is under way, and the PC comes back at the
/// very moment the close arrives (`target`: where the manager pass runs inside the close handler).
fn release_race(target: Option<usize>) -> (Sim, Rc<Race>) {
    let (mut s, t_end) = standby_streaming(8_000 * MS);
    // The page of the pass inside the handler goes unanswered, so the state it leaves is the end state.
    s.p()
        .stack
        .connect_plan
        .borrow_mut()
        .push_back(ConnectPlan::Silent);
    let race = install_race(
        &s,
        target,
        true,
        |p, b| at_close_handler(p, b) && b.is_standby(),
        20 * MS,
    );
    s.pad(t_end + 2_300 * MS, t_end + 60_000 * MS, 4 * MS, 0);
    s.run_until(t_end + 6_000 * MS);
    (s, race)
}

#[test]
fn s16_a_manager_pass_anywhere_in_the_close_handler_never_strands_a_released_link() {
    let (_, dry) = release_race(None);
    let points = dry.seen.get();
    assert!(points >= 3, "the close handler has {points} points");
    for k in 0..points {
        let (s, race) = release_race(Some(k));
        assert!(race.fired.get(), "point {k}");
        assert_paging_or_linked(&s, &format!("pass at point {k} of {points}"));
        assert!(connects(&s).len() >= 2, "point {k}: paged again");
    }
}

/// Boot with a stored host and no INPUT; the first INPUT arrives at point `target` of the registration.
fn boot_race(target: Option<usize>) -> (Sim, Rc<Race>) {
    let mut s = standby_host();
    s.p()
        .stack
        .connect_plan
        .borrow_mut()
        .push_back(ConnectPlan::Silent);
    let race = install_race(
        &s,
        target,
        true,
        |p, _| matches!(p, Probe::Call(Call::SetDefaultPolicy(_))),
        MS,
    );
    s.boot();
    let t0 = s.now();
    s.pad(t0 + 3 * MS, t0 + 60_000 * MS, 4 * MS, 0); // the PC streams from just after the registration
    s.run_for_ms(3_000);
    (s, race)
}

#[test]
fn s16_a_manager_pass_anywhere_in_the_registration_never_strands_the_boot() {
    let (_, dry) = boot_race(None);
    let points = dry.seen.get();
    assert!(points >= 2, "the registration has {points} points");
    for k in 0..points {
        let (s, race) = boot_race(Some(k));
        assert!(race.fired.get(), "point {k}");
        assert_paging_or_linked(&s, &format!("pass at point {k} of {points}"));
        assert_eq!(connects(&s).len(), 1, "point {k}: one page, no answer");
    }
}

/// A pad length for `standby_streaming` for which 2.005 s after its last frame the manager has not released
/// the link yet: its passes are on a 200 ms grid, so most lengths leave a gap, and the run is deterministic.
fn pad_with_a_gap_before_the_release() -> i64 {
    (0..40)
        .map(|i| 8_000 * MS + i * 13 * MS)
        .find(|&len| {
            let (mut s, t_end) = standby_streaming(len);
            s.run_until(t_end + 2_005 * MS);
            !s.bridge.is_standby()
        })
        .expect("a pad length with a gap before the release pass")
}

/// A streaming link; the Switch drops it plain (not our release) at the moment the PC counts as gone, and
/// the manager pass (the PC absent) runs at point `target` of the close handler.
fn leaving_race(target: Option<usize>) -> (Sim, Rc<Race>) {
    let (mut s, t_end) = standby_streaming(pad_with_a_gap_before_the_release());
    let race = install_race(
        &s,
        target,
        false,
        |p, b| at_close_handler(p, b) && !b.is_standby(),
        20 * MS,
    );
    s.run_until(t_end + 2_005 * MS);
    assert!(!s.bridge.is_standby(), "the release has not run yet");
    s.hid(
        0,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_until(t_end + 8_000 * MS);
    (s, race)
}

#[test]
fn s16_a_manager_pass_anywhere_while_a_dropped_link_is_re_paged_ends_in_a_hidden_standby() {
    let (_, dry) = leaving_race(None);
    let points = dry.seen.get();
    assert!(points >= 4, "the close handler has {points} points");
    for k in 0..points {
        let (s, race) = leaving_race(Some(k));
        assert!(race.fired.get(), "point {k}");
        let what = format!("pass at point {k} of {points}");
        assert!(s.bridge.is_standby(), "{what}\n{:#?}", s.logs());
        assert_eq!(s.bridge.state(), STATE_IDLE, "{what}");
        assert!(!s.bridge.is_connected(), "{what}");
        assert_eq!(scan(&s), (false, false), "{what}: hidden in standby");
        assert_eq!(connects(&s).len(), 1, "{what}: nobody pages the Switch");
        assert_eq!(s.p().restarts(), 0, "{what}");
    }
}
// ---- S16: links nobody asked for, and the paths around standby ----

/// The STATUS states sent from `t_us` on.
fn status_states_from(s: &Sim, t_us: i64) -> Vec<u8> {
    s.p()
        .host
        .of_type(T_STATUS)
        .iter()
        .filter(|r| r.t_us >= t_us)
        .map(|r| r.what.payload[0])
        .collect()
}

#[test]
fn s16_a_page_the_switch_answers_after_the_pc_left_is_released_at_once_without_a_phantom_controller(
) {
    let mut s = standby_host();
    // The Switch answers the page 2.5 s after it, the pad stops after 0.1 s.
    s.p().stack.default_connect.set(ConnectPlan::Open {
        after_us: 2_500 * MS,
    });
    s.boot();
    s.run_for_ms(1_000);
    let t = s.now();
    s.pad(t + MS, t + 100 * MS, 4 * MS, 0);
    s.run_for_ms(6_000);

    first(
        &s,
        "standby: no input from the PC for 2 s, not paging the Switch",
    );
    let t_open = first(&s, "connected to 48:F1:EB:11:22:33");
    assert!(
        t_open >= t + 2_500 * MS,
        "the Switch answers after the standby"
    );
    let t_notice = first(
        &s,
        "standby: Switch link opened while the PC is absent, releasing it",
    );
    assert!((t_open - MS..=t_open + MS).contains(&t_notice));
    // The ACL disconnect is asked for in the same event (the stack's task, no post to its own queue),
    // before anything is announced.
    let acl = calls_of(&s, |c| *c == Call::AclDisconnect);
    assert_eq!(acl.len(), 1);
    assert_eq!(acl[0].ctx, Ctx::Btc);
    assert!(
        (t_open - MS..=t_open + MS).contains(&acl[0].t_us),
        "{acl:?}"
    );
    assert_eq!(
        n_calls(&s, |c| matches!(
            c,
            Call::Post {
                op: QuirkOp::ReleaseLink,
                ..
            }
        )),
        0
    );
    // No STATUS 3 or 4 push, no 0x30, no reply to the Switch's handshake.
    assert!(
        status_states_from(&s, t_open - 10 * MS)
            .iter()
            .all(|st| *st == STATE_IDLE),
        "{:?}",
        status_states_from(&s, t_open - 10 * MS)
    );
    assert!(s.p().reports(0x30).is_empty(), "no phantom controller");
    // The link is gone, the bridge is in a hidden standby, the stored Switch is the same one.
    assert!(!s.bridge.is_connected());
    assert!(s.bridge.is_standby());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(scan(&s), (false, false));
    assert_eq!(s.p().store.addr_of("host"), Some(SWITCH_ADDR));
    assert_eq!(connects(&s).len(), 1);
    assert_eq!(s.p().restarts(), 0);
    assert_eq!(n(&s, "watchdog"), 0);
}

#[test]
fn s16_a_link_the_switch_opens_in_standby_is_released_within_200ms_and_never_shows_as_connected() {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(5_000);
    assert!(s.bridge.is_standby());
    let t = s.now();
    s.switch_opens(MS, SWITCH_ADDR);
    s.run_for_ms(400);

    let t_open = t + MS;
    let acl = call_times(&s, |c| *c == Call::AclDisconnect);
    assert_eq!(acl.len(), 1);
    assert!(
        acl[0] - t_open < 200 * MS,
        "released {} ms after the open",
        (acl[0] - t_open) / MS
    );
    assert!(!s.bridge.is_connected(), "the link is gone");
    first(&s, "acl disconnected, reason 0x116");
    assert!(
        status_states_from(&s, t).iter().all(|st| *st == STATE_IDLE),
        "no STATUS 3 or 4: {:?}",
        status_states_from(&s, t)
    );
    assert!(s.p().reports(0x30).is_empty());
    assert!(s.bridge.is_standby());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(scan(&s), (false, false));
    assert_eq!(connects(&s).len(), 0, "nobody pages the Switch back");

    // A link of another device in the same race does not replace the stored Switch.
    let t = s.now();
    s.switch_opens(MS, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
    s.run_for_ms(400);
    assert_eq!(s.p().store.addr_of("host"), Some(SWITCH_ADDR));
    assert_eq!(s.bridge.host(), SWITCH_ADDR);
    assert!(!s.bridge.is_connected());
    assert!(status_states_from(&s, t).iter().all(|st| *st == STATE_IDLE));
    assert_eq!(s.p().restarts(), 0);
}

#[test]
fn s16_a_wake_attempt_that_the_pc_leaves_keeps_the_switch_asleep() {
    let (mut s, t_end) = standby_streaming(14_000 * MS);
    s.switch_sub(MS, 0x99, 0x06, &[0x00]); // the Switch goes to sleep
    s.run_for_ms(1_000);
    assert!(s.bridge.is_asleep());
    // A button wakes the firmware; the Switch does not answer, the 30 s wake attempt runs.
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(100);
    first(&s, "button pressed while idle: reconnecting");
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
    assert!(!s.bridge.is_asleep());
    let pages = connects(&s).len();

    // The pad ends 2 s before: the PC leaves in the middle of the attempt.
    s.run_until(t_end + 3_000 * MS);
    first(
        &s,
        "standby: no input from the PC for 2 s, not paging the Switch",
    );
    assert!(s.bridge.is_standby());
    assert!(
        s.bridge.is_asleep(),
        "the wake attempt ends asleep, not awake"
    );
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(scan(&s), (false, false));
    // The attempt does not end by itself later, and nothing pages the Switch.
    s.run_until(t_end + 50_000 * MS);
    assert_eq!(n(&s, "no reconnect after"), 0);
    assert_eq!(connects(&s).len(), pages);
    assert!(s.bridge.is_standby() && s.bridge.is_asleep());

    // The PC returns with nothing pressed: connectable, still waiting for a button.
    pad_again(&mut s, 3_000 * MS);
    s.run_for_ms(1_000);
    first(
        &s,
        "input from the PC: Switch asleep, idle until a button is pressed",
    );
    assert!(!s.bridge.is_standby() && s.bridge.is_asleep());
    assert_eq!(scan(&s), (true, false), "connectable");
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(connects(&s).len(), pages);
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(100);
    assert_eq!(n(&s, "button pressed while idle: reconnecting"), 2);
    assert_eq!(connects(&s).len(), pages + 1);
}

#[test]
fn s16_a_sleep_request_in_the_same_poll_as_the_release_wins_and_leaves_the_switch_asleep() {
    let (mut s, t_end) = standby_streaming(pad_with_a_gap_before_the_release());
    s.run_until(t_end + 2_005 * MS);
    assert!(!s.bridge.is_standby(), "the release has not run yet");
    // 0x06 wakes the manager at once: the PC is absent by now, so the pass that closes the link for the
    // sleep is also the one that would release it.
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_until(t_end + 6_000 * MS);

    assert_eq!(n(&s, RELEASED), 0, "the sleep path owns the close");
    assert_eq!(n_calls(&s, |c| *c == Call::Disconnect), 1);
    assert_eq!(
        n_calls(&s, |c| *c == Call::AclDisconnect),
        0,
        "no second close"
    );
    first(
        &s,
        "disconnected, Switch asleep: idle until a button is pressed",
    );
    first(
        &s,
        "standby: no input from the PC for 2 s, not paging the Switch",
    );
    assert!(s.bridge.is_standby() && s.bridge.is_asleep());
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert_eq!(scan(&s), (false, false));
    assert_eq!(s.p().restarts(), 0);
    assert_eq!(connects(&s).len(), 1);
}

#[test]
fn s16_the_switch_removing_us_in_standby_opens_pairing_mode_without_the_pc() {
    // Kept on purpose: a Switch that unplugs the virtual cable means "forget this controller", with the
    // PC or without it. The bond is gone, so there is nothing to page and the ESP32 waits to be paired.
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(3_000);
    assert!(s.bridge.is_standby());
    s.hid(MS, OwnedHid::VcUnplug { status: 0 });
    s.run_for_ms(2_000);

    first(&s, "Switch unplugged us; waiting for pairing");
    assert!(!s.bridge.has_host());
    assert_eq!(s.p().store.addr_of("host"), None);
    assert!(!s.bridge.is_standby(), "pairing ignores the PC");
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert_eq!(scan(&s), (true, true), "discoverable and connectable");
    s.run_for_ms(20_000); // no INPUT at all
    assert_eq!(s.bridge.state(), STATE_PAIRING);
    assert_eq!(*visibilities(&s).last().unwrap(), Visibility::Discoverable);
    assert_eq!(connects(&s).len(), 0);
}

// The rules of S08, S12 and S13 with the real defaults and a pad that runs the whole time (the PC is
// present, so standby never starts): the host-presence code must not disturb them.

#[test]
fn s16_the_watchdog_stages_with_the_real_defaults_and_a_pad() {
    let mut s = standby_host();
    s.p().stack.refuse_until_us.set(i64::MAX / 2);
    s.p().stack.acl_silent.set(true);
    s.boot();
    let t0 = s.now();
    s.pad(t0 + 3 * MS, t0 + 30_000 * MS, 4 * MS, 0);
    s.run_for_ms(8_000);

    let t_open = first(&s, "connected to 48:F1:EB:11:22:33");
    let at = |t: i64| (t - t_open) / MS;
    let t_rep = first_starting(&s, "watchdog: link stuck, repair: ");
    let t_dis = first_starting(&s, "watchdog: no report accepted");
    let t_res = first(&s, "watchdog: link stuck again, restarting the firmware");
    assert!(
        (1_500..1_800).contains(&at(t_rep)),
        "repair {} ms",
        at(t_rep)
    );
    assert!(
        (2_500..2_800).contains(&at(t_dis)),
        "disconnect {} ms",
        at(t_dis)
    );
    assert!(
        (4_500..4_800).contains(&at(t_res)),
        "restart {} ms",
        at(t_res)
    );
    assert!(s.halted());
    assert!(!s.bridge.is_standby(), "the PC was present all along");
    assert_eq!(n(&s, "standby: no input"), 0);
}

#[test]
fn s16_failed_pages_retry_after_1_5_3_3_3_5_5_s_with_the_real_defaults_and_a_pad() {
    let mut s = standby_host();
    for _ in 0..7 {
        s.p()
            .stack
            .connect_plan
            .borrow_mut()
            .push_back(ConnectPlan::Fail {
                status: 1,
                after_us: 40 * MS,
            });
    }
    s.boot();
    let t0 = s.now();
    s.pad(t0 + 3 * MS, t0 + 70_000 * MS, 4 * MS, 0);
    s.run_for_ms(60_000);
    let c = connects(&s);
    assert!(c.len() >= 7, "{c:?}");
    let delays = [1500, 3000, 3000, 3000, 5000, 5000];
    for (i, want) in delays.iter().enumerate() {
        let d = c[i + 1] - c[i] - 40 * MS;
        assert!(
            (want * MS..=want * MS + 250 * MS).contains(&d),
            "attempt {}: {} ms after the failure, wanted {want} ms",
            i + 2,
            d / MS
        );
    }
    assert_eq!(n(&s, "connect failed (status 1)"), 3);
    assert_eq!(s.bridge.state(), STATE_HANDSHAKE);
    assert!(!s.bridge.is_standby(), "the PC was present all along");
    assert_eq!(n(&s, "standby: no input"), 0);
}

#[test]
fn s16_a_wake_the_switch_does_not_answer_gives_up_after_30s_with_the_real_defaults_and_a_pad() {
    let (mut s, _) = standby_streaming(80_000 * MS);
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_for_ms(1_000);
    assert!(s.bridge.is_asleep());
    s.p().stack.default_connect.set(ConnectPlan::Silent);
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(29_500);
    assert_eq!(s.bridge.state(), STATE_CONNECTING, "still trying at 29.5 s");
    assert_eq!(n(&s, "no reconnect after"), 0);
    s.run_for_ms(1_000);
    let t_give = first(
        &s,
        "no reconnect after 30 s: idle until a button is pressed",
    );
    let t_wake = first(&s, "button pressed while idle: reconnecting");
    assert!(
        (t_wake + 30_000 * MS..=t_wake + 30_200 * MS).contains(&t_give),
        "gave up {} ms after the wake",
        (t_give - t_wake) / MS
    );
    assert_eq!(s.bridge.state(), STATE_IDLE);
    assert!(s.bridge.is_asleep());
    assert!(!s.bridge.is_standby(), "the PC is present");
    assert_eq!(scan(&s), (true, false));
    s.input_at(s.now() + MS, press_a());
    s.run_for_ms(50);
    assert_eq!(n(&s, "button pressed while idle"), 2);
    assert_eq!(s.bridge.state(), STATE_CONNECTING);
}

#[test]
fn s16_standby_ends_the_strike_count_of_the_watchdog() {
    // A stuck link: the watchdog drops it (strike 1). The PC leaves (standby), comes back, the next link
    // is stuck too: that is the first strike of a new count, not a restart.
    let mut s = standby_host();
    s.p().stack.refuse_until_us.set(i64::MAX / 2);
    s.boot();
    let t0 = s.now();
    s.pad(t0 + 3 * MS, t0 + 3_000 * MS, 4 * MS, 0);
    s.run_until(t0 + 12_000 * MS);
    assert_eq!(
        n(
            &s,
            "watchdog: no report accepted for 2500 ms, dropping the link (1)"
        ),
        1,
        "{:#?}",
        s.logs()
    );
    first(&s, RELEASED);
    assert!(s.bridge.is_standby());
    assert!(!s.halted());

    // Back for good: the next link is stuck again.
    let t = s.now();
    s.pad(t + MS, t + 30_000 * MS, 4 * MS, 0);
    s.run_for_ms(6_000);
    assert_eq!(
        n(
            &s,
            "watchdog: no report accepted for 2500 ms, dropping the link (1)"
        ),
        2,
        "the count started over: {:#?}",
        s.logs()
    );
    assert_eq!(s.p().restarts(), 0);
}

#[test]
fn s16_standby_logs_the_controllers_own_scan_enable_as_proof_and_never_cycles_it() {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(3_000);
    assert!(s.bridge.is_standby());
    // Read Scan Enable: 00 = neither inquiry nor page scan.
    first(&s, "hci 0x0C19 status 0x00: 00 ");
    first(
        &s,
        "btm: disc 0 inq 18/2048 conn 0 page 18/2048 cod 0x002508",
    );
    assert_eq!(visibilities(&s), vec![Visibility::Hidden]);

    // A CoD rewrite while hidden: the scan-enable cycle (which switches scanning back on from BTM's
    // possibly stale view) is not run in standby.
    s.p().stack.scan.set(procon_fw_core::hal::ScanState {
        cod: 0x000508,
        ..s.p().stack.scan.get()
    });
    assert!(s.run_until_true(400 * MS, |s| n_calls(s, |c| *c == Call::SetCod) > 0));
    let mut v = s.p().stack.scan.get();
    v.conn_mode = 1; // a stale view of the scan mode
    s.p().stack.scan.set(v);
    s.run_for_ms(1_000);
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::Hci { opcode: 0x0C1A, .. })),
        0,
        "no scan-enable cycle in standby"
    );
    assert_eq!(scan(&s), (false, false), "and the standby hid it again");
}

#[test]
fn s16_a_scan_mode_call_that_fails_in_standby_is_logged_and_tried_again() {
    let mut s = standby_host();
    s.p().stack.visibility_err.set(Some(0x103));
    s.boot();
    s.run_for_ms(1_000);
    first(&s, "standby: set_scan_mode(hidden) failed 0x103");
    s.p().stack.visibility_err.set(None);
    // The stack still holds the scan mode of the boot (connectable): the manager hides it on a later pass.
    let mut v = s.p().stack.scan.get();
    v.conn_mode = 1;
    s.p().stack.scan.set(v);
    s.run_for_ms(500);
    assert_eq!(scan(&s), (false, false));
}

#[cfg(feature = "debug-cmds")]
#[test]
fn s16_debug_command_0x77_in_standby_does_not_blame_the_watchdog() {
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(1_000);
    s.p().stack.acl_disconnect_ok.set(false);
    s.command_at(s.now() + MS, 0x77);
    s.run_for_ms(500);
    first(&s, "standby: ACL disconnect not sent");
    assert_eq!(n(&s, "watchdog: ACL disconnect not sent"), 0);
}

// ---- S17: sniff, key 0x04 = 2 (auto, the default of 0.5.1) ----
//
// The Switch asks for a sniff interval of 8 slots when this is its only controller, and ends the link when
// that is refused while Bluetooth audio plays: it asks for 24 slots then (measured, logs of 2026-12-01 and 02: every one
// of 12 links whose first sniff was 24 slots, with key 0x04 = 0, ended after 2 to 33 s, 11 of them within 9 s, reason 0x113). `Sim::auto()` runs the new
// default; `Sim::new()` (S01..S15) runs key 0x04 = 0, the 0.5.0 behaviour.

const ACCEPTED_24: &str =
    "sniff 24 slots: the Switch needs the air time (Bluetooth audio?), accepted (power saving auto)";
const ACTIVE_AGAIN: &str = "link active again: full report rate";
const LEARNED_2: &str = "sniff accepted on the next links: the Switch ended 2 links within 60 s after sniff was refused (power saving auto)";

fn sniff(slots: u16) -> GapEvent {
    GapEvent::ModeChange {
        sniff: true,
        interval: slots,
    }
}

fn active_mode() -> GapEvent {
    GapEvent::ModeChange {
        sniff: false,
        interval: 0,
    }
}

/// How often the policy of the live link was cleared (`allow: false`) or allowed again.
fn clears(s: &Sim) -> usize {
    n_calls(s, |c| matches!(c, Call::SetPeerSniff { allow: false, .. }))
}

fn unclears(s: &Sim) -> usize {
    n_calls(s, |c| matches!(c, Call::SetPeerSniff { allow: true, .. }))
}

fn enforcements(s: &Sim) -> usize {
    n_calls(s, |c| {
        matches!(
            c,
            Call::Post {
                op: QuirkOp::EnforceSniff,
                ..
            }
        )
    })
}

fn forced_active(s: &Sim) -> usize {
    n_calls(s, |c| *c == Call::ForceActive)
}

/// An auto firmware streaming, with a pad that outlasts the scenario.
fn auto_streaming() -> Sim {
    let mut s = Sim::auto();
    s.pair_and_stream_with(300_000 * MS, Sim::pad_payload);
    s.run_for_ms(300);
    s
}

/// The Switch ends the link (HCI reason 0x13: `acl disconnected, reason 0x113`) and the stack reports the
/// close.
fn switch_ends_link(s: &mut Sim) {
    s.gap(0, GapEvent::AclDisconnected { reason: 0x113 });
    s.hid(
        MS,
        OwnedHid::Close {
            conn: ConnState::Disconnected,
        },
    );
    s.run_for_ms(50);
}

/// The firmware pages again, the Switch answers and the handshake runs up to streaming.
fn relink(s: &mut Sim) {
    assert!(
        s.run_until_true(3_000 * MS, |s| s.bridge.is_connected()),
        "paged again"
    );
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    s.run_for_ms(300);
}

/// Two links that the Switch ended after a refused 8-slot sniff, 5 s apart: auto accepts sniff from now on.
/// Returns with the third link streaming.
fn learn_to_accept(s: &mut Sim) {
    for _ in 0..2 {
        s.gap(0, sniff(8));
        s.run_for_ms(3_000);
        switch_ends_link(s);
        relink(s);
    }
    first(s, LEARNED_2);
}

#[test]
fn s17_auto_accepts_a_24_slot_sniff_that_comes_after_streaming_started() {
    let mut s = auto_streaming();
    // As with key 0: refused from the streaming start, the interval is not known yet.
    assert_eq!(clears(&s), 1);
    let n_statuses = statuses(&s).len();
    let t = s.now();
    s.gap(0, sniff(24));
    s.run_for_ms(4_000);

    let t_acc = first(&s, ACCEPTED_24);
    assert!(t_acc >= t && t_acc < t + 5 * MS);
    assert_eq!(n(&s, "sniff 24 slots: "), 1, "one decision, one line");
    // The clear is undone in the stack's task; nothing is enforced, nothing is forced active.
    let allowed = calls_of(&s, |c| matches!(c, Call::SetPeerSniff { allow: true, .. }));
    assert_eq!(allowed.len(), 1);
    assert_eq!(allowed[0].ctx, Ctx::Btc);
    first(&s, "sniff allowed again on this link (key 0x04 = 2)");
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert_eq!(n(&s, "sniff 24 slots although refused"), 0);
    // The link stays: STATUS 4 for good, no drop, no reconnect.
    assert_eq!(s.bridge.sniff_interval(), 24);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    assert!(s.bridge.is_connected() && !s.bridge.is_closing());
    let st = statuses(&s);
    assert_eq!(st.last().map(|x| x.0), Some(STATE_STREAMING));
    assert!(
        st[n_statuses..].iter().all(|x| x.0 == STATE_STREAMING),
        "STATUS 4 stays: {st:?}"
    );
    assert_eq!(connects(&s).len(), 0, "no new page");
    assert_eq!(n(&s, "acl disconnected"), 0);
    // Reports keep going (the simulated stack does not model the sniff pacing).
    assert!(s.p().reports(0x30).iter().any(|r| r.0 > t + 3_000 * MS));
}

#[test]
fn s17_auto_never_clears_when_the_24_slot_sniff_comes_before_streaming() {
    let mut s = Sim::auto();
    s.boot();
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.switch_opens(1_000, SWITCH_ADDR);
    let t0 = s.now();
    s.pad(t0 + 2_000, t0 + 60_000 * MS, 4_000, 200);
    s.gap(200 * MS, sniff(24)); // during the handshake, as the log shows it
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    s.run_for_ms(3_000);

    assert_eq!(s.bridge.state(), STATE_STREAMING);
    assert!(first(&s, ACCEPTED_24) < first(&s, STREAM_LINE));
    assert_eq!(
        n_calls(&s, |c| matches!(c, Call::SetPeerSniff { .. })),
        0,
        "the policy is never touched on this link"
    );
    assert_eq!(n(&s, "sniff cleared"), 0);
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert!(s.bridge.is_connected());
}

#[test]
fn s17_auto_still_clears_an_8_slot_sniff_like_key_0() {
    let mut s = auto_streaming();
    s.gap(0, sniff(8));
    s.run_for_ms(6_500);
    // The enforcer of key 0: every 400 ms, ten numbered lines, the link forced active.
    assert!(enforcements(&s) >= 15, "{}", enforcements(&s));
    assert!(forced_active(&s) >= 15);
    assert_eq!(n(&s, "sniff 8 slots although refused"), 10);
    assert!(
        n(&s, "sniff cleared in the link policy") >= 15,
        "cleared again on every try"
    );
    // Nothing was accepted, so nothing is announced.
    assert_eq!(n(&s, "sniff 8 slots"), 10);
    assert_eq!(unclears(&s), 0);
    assert_eq!(n(&s, "link active again"), 0);
    // The link wakes: no more enforcement.
    s.gap(0, active_mode());
    s.run_for_ms(100);
    let before = enforcements(&s);
    s.run_for_ms(2_000);
    assert_eq!(enforcements(&s), before);
    assert_eq!(n(&s, "link active again"), 0, "nothing was accepted");
}

#[test]
fn s17_the_threshold_is_in_slots_15_is_refused_16_is_accepted() {
    for (slots, accepted) in [(15u16, false), (16, true), (17, true)] {
        let mut s = auto_streaming();
        s.gap(0, sniff(slots));
        s.run_for_ms(1_000);
        assert_eq!(
            n(&s, &format!("sniff {slots} slots: the Switch needs")),
            usize::from(accepted),
            "{slots} slots"
        );
        assert_eq!(enforcements(&s) == 0, accepted, "{slots} slots");
    }
}

#[test]
fn s17_key_0_keeps_todays_behaviour_for_a_24_slot_sniff() {
    // The default is auto; the user turns it off: always active, as 0.5.0.
    let mut s = auto_streaming();
    s.config_at(s.now() + MS, 0x04, 0);
    s.run_for_ms(50);
    s.gap(0, sniff(24));
    s.run_for_ms(1_500);
    assert!(enforcements(&s) >= 3);
    assert!(forced_active(&s) >= 3);
    first(
        &s,
        "sniff 24 slots although refused: clearing the link policy again (try 1)",
    );
    assert_eq!(n(&s, "sniff 24 slots: the Switch needs"), 0);
    assert_eq!(unclears(&s), 0);
}

#[test]
fn s17_key_1_allows_every_sniff_and_makes_no_decision() {
    let mut s = auto_streaming();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(50);
    first(&s, "sniff allowed again on this link (key 0x04 = 1)");
    s.gap(0, sniff(24));
    s.gap(100 * MS, active_mode());
    s.gap(200 * MS, sniff(8));
    s.run_for_ms(3_000);
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert_eq!(n(&s, "sniff 24 slots: the Switch needs"), 0);
    assert_eq!(n(&s, "link active again"), 0);
    assert_eq!(s.bridge.sniff_interval(), 8);
}

#[test]
fn s17_the_switch_leaving_sniff_runs_active_again_and_is_never_pushed_back() {
    let mut s = auto_streaming();
    s.gap(0, sniff(24));
    s.gap(300 * MS, sniff(24)); // BTA repeats a mode change: one line
    s.run_for_ms(2_000);
    assert_eq!(n(&s, ACCEPTED_24), 1);
    // The audio stops: the Switch takes the link back to active mode.
    s.gap(0, active_mode());
    s.gap(50 * MS, active_mode());
    s.run_for_ms(2_000);
    assert_eq!(times(&s, ACTIVE_AGAIN).len(), 1, "once per change");
    assert_eq!(s.bridge.sniff_interval(), 0);
    let t = s.now();
    s.run_for_ms(1_000);
    // The full report rate is back (no sniff pacing in the simulated stack: the report gap is the 6 ms of the
    // settings, 250 inputs a second give 125 reports).
    let reports = s.p().reports(0x30).iter().filter(|r| r.0 >= t).count();
    assert!((120..=130).contains(&reports), "{reports} reports in 1 s");
    // Not forced, not enforced, policy open for the rest of the link.
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert_eq!(s.bridge.effective_gap_ms(), 6);
    let stats = s.p().host.stats();
    assert_eq!(stats.last().map(|x| x.1.sniff_slots), Some(0));
    // The audio comes back: accepted again, announced again, and active again once more.
    s.gap(0, sniff(24));
    s.run_for_ms(500);
    s.gap(0, active_mode());
    s.run_for_ms(500);
    assert_eq!(times(&s, ACCEPTED_24).len(), 2);
    assert_eq!(times(&s, ACTIVE_AGAIN).len(), 2);
    assert_eq!(enforcements(&s), 0);
}

#[test]
fn s17_the_stats_carry_the_new_default() {
    let mut s = auto_streaming();
    s.run_for_ms(1_500);
    let stats = s.p().host.stats();
    assert_eq!(stats.last().map(|x| x.1.allow_sniff), Some(2));
}

#[test]
fn s17_two_drops_after_a_refused_sniff_teach_auto_to_accept_sniff() {
    let mut s = auto_streaming();
    // Link 1: a short sniff is refused, the Switch ends the link 3 s later (audio on, 8 slots asked).
    s.gap(0, sniff(8));
    s.run_for_ms(3_000);
    switch_ends_link(&mut s);
    let strike1 = logs(&s)
        .into_iter()
        .find(|(_, l)| l.starts_with("the Switch ended the link "))
        .unwrap()
        .1;
    assert!(
        strike1.ends_with(" ms after sniff was refused (1 of 2)"),
        "{strike1}"
    );
    assert_eq!(
        n(&s, "sniff accepted on the next links"),
        0,
        "one is not enough"
    );
    let c = clears(&s);
    relink(&mut s);
    assert_eq!(
        clears(&s),
        c + 1,
        "the next link still refuses at the streaming start"
    );

    // Link 2: the same.
    s.gap(0, sniff(8));
    s.run_for_ms(3_000);
    switch_ends_link(&mut s);
    assert_eq!(n(&s, "the Switch ended the link "), 2);
    first(&s, LEARNED_2);
    let c = clears(&s);
    relink(&mut s);

    // Link 3: sniff is not cleared at the streaming start, a short sniff is accepted, nothing is forced.
    assert_eq!(clears(&s), c, "not cleared at the streaming start");
    let (enf, forced) = (enforcements(&s), forced_active(&s));
    s.gap(0, sniff(8));
    s.run_for_ms(4_000);
    first(
        &s,
        "sniff 8 slots accepted: the Switch ended links after a refused sniff (power saving auto)",
    );
    assert_eq!(enforcements(&s), enf);
    assert_eq!(forced_active(&s), forced);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    assert!(s.bridge.is_connected());
    assert_eq!(
        n(&s, "acl disconnected"),
        2,
        "no third drop: the link holds"
    );
}

#[test]
fn s17_a_drop_that_the_refusal_did_not_cause_is_not_counted() {
    // Another reason than the Switch ending the link.
    let mut s = auto_streaming();
    s.gap(0, sniff(8));
    s.run_for_ms(2_000);
    s.gap(0, GapEvent::AclDisconnected { reason: 0x108 }); // connection timeout
    s.run_for_ms(50);
    assert_eq!(n(&s, "the Switch ended the link"), 0);

    // Longer than 10 s after the last clear.
    let mut s = auto_streaming();
    s.run_for_ms(12_000);
    switch_ends_link(&mut s);
    assert_eq!(n(&s, "the Switch ended the link"), 0);

    // The Switch's own sleep request ends the link with 0x113 as well: not a refusal.
    let mut s = auto_streaming();
    s.switch_sub(MS, 0x99, 0x06, &[0x00]);
    s.run_for_ms(1);
    s.gap(0, GapEvent::AclDisconnected { reason: 0x113 });
    s.run_for_ms(1_500);
    assert_eq!(n(&s, "the Switch ended the link"), 0);

    // The 24-slot sniff was accepted: nothing is refused on that link, so its end is not blamed on it.
    let mut s = auto_streaming();
    s.gap(0, sniff(24));
    s.run_for_ms(1_000);
    switch_ends_link(&mut s);
    assert_eq!(n(&s, "the Switch ended the link"), 0);
    relink(&mut s);
    assert_eq!(
        clears(&s),
        2,
        "the next link decides again: refused until it asks for more"
    );
}

#[test]
fn s17_strikes_more_than_60_s_apart_do_not_add_up() {
    let mut s = auto_streaming();
    s.gap(0, sniff(8));
    s.run_for_ms(3_000);
    switch_ends_link(&mut s);
    relink(&mut s);
    s.run_for_ms(58_000); // the second refusal comes more than 60 s after the first strike
    s.gap(0, sniff(8));
    s.run_for_ms(3_000);
    switch_ends_link(&mut s);
    let strikes: Vec<String> = s
        .logs()
        .into_iter()
        .filter(|l| l.starts_with("the Switch ended the link "))
        .collect();
    assert_eq!(strikes.len(), 2);
    assert!(
        strikes.iter().all(|l| l.ends_with("(1 of 2)")),
        "{strikes:?}"
    );
    assert_eq!(n(&s, "sniff accepted on the next links"), 0);
}

#[test]
fn s17_a_learned_link_the_switch_holds_active_for_30_s_enforces_active_mode_again() {
    let mut s = auto_streaming();
    learn_to_accept(&mut s);
    // The third link: sniff 8 accepted, then the Switch leaves sniff on its own.
    s.gap(0, sniff(8));
    s.run_for_ms(1_000);
    s.gap(0, active_mode());
    s.run_for_ms(1_000);
    first(&s, ACTIVE_AGAIN);
    s.run_for_ms(27_000);
    assert_eq!(
        n(&s, "power saving auto: sniff refused again"),
        0,
        "28 s: not yet"
    );
    let c = clears(&s);
    s.run_for_ms(3_000);
    first(
        &s,
        "power saving auto: sniff refused again (the Switch kept the link active)",
    );
    assert_eq!(n(&s, "power saving auto: sniff refused again"), 1);
    // The live link is cleared again, in the stack's task, and a short sniff is refused again.
    assert_eq!(clears(&s), c + 1);
    s.gap(0, sniff(8));
    s.run_for_ms(1_000);
    assert!(enforcements(&s) >= 1);
    assert!(forced_active(&s) >= 1);
    // A learned firmware that sees the link in sniff again waits for the Switch to leave it, not for the clock.
    let mut s = auto_streaming();
    learn_to_accept(&mut s);
    s.gap(0, sniff(8));
    s.run_for_ms(40_000);
    assert_eq!(
        n(&s, "power saving auto: sniff refused again"),
        0,
        "in sniff the whole time"
    );
}

#[test]
fn s17_a_learned_link_that_never_sniffs_gets_enforcement_back_after_30_s() {
    let mut s = auto_streaming();
    learn_to_accept(&mut s);
    s.run_for_ms(31_000);
    assert_eq!(n(&s, "power saving auto: sniff refused again"), 1);
}

#[test]
fn s17_a_config_of_key_4_or_0xff_forgets_what_auto_learned() {
    for (key, value) in [(0x04u8, 2u16), (0xFF, 0)] {
        let mut s = auto_streaming();
        learn_to_accept(&mut s);
        let c = clears(&s);
        s.config_at(s.now() + MS, key, value);
        s.run_for_ms(100);
        first(
            &s,
            "power saving auto: sniff refused again (the setting changed)",
        );
        assert_eq!(
            clears(&s),
            c + 1,
            "key 0x{key:02X}: the live link is cleared again"
        );
        switch_ends_link(&mut s);
        relink(&mut s);
        assert_eq!(
            clears(&s),
            c + 2,
            "and so is the next one at streaming start"
        );
    }
}

#[test]
fn s17_standby_forgets_what_auto_learned() {
    // A release build (host presence on) with auto, the default: learned over two drops, then the PC leaves.
    let mut s = standby_host();
    s.boot();
    s.run_for_ms(10_000);
    let t0 = s.now();
    s.pad(t0 + MS, t0 + 200_000 * MS, 4 * MS, 200);
    assert!(s.run_until_true(2_000 * MS, |s| s.bridge.is_connected()));
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    s.run_for_ms(300);
    learn_to_accept(&mut s);
    s.gap(0, sniff(8)); // accepted, and the link stays in sniff: nothing but standby ends the learning
    s.run_for_ms(500);
    // The PC's pad ends: the link is released after 2 s and the learned state goes with it.
    s.run_until(t0 + 200_000 * MS + 3_000 * MS);
    first(&s, RELEASED);
    first(
        &s,
        "power saving auto: sniff refused again (the PC released the link)",
    );
    assert!(s.bridge.is_standby());
    let c = clears(&s); // (the link that was being released still saw the enforcer once)
                        // The PC is back: the next link refuses sniff from the streaming start again.
    pad_again(&mut s, 60_000 * MS);
    assert!(s.run_until_true(3_000 * MS, |s| s.bridge.is_connected()));
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    assert_eq!(clears(&s), c + 1);
}

#[test]
fn s17_a_new_firmware_starts_without_having_learned_anything() {
    // A reset is a new power-on session: the learned state is RAM only, never in NVS.
    let mut s = auto_streaming();
    learn_to_accept(&mut s);
    assert_eq!(s.p().store.u16_of("c_sniff"), None, "nothing is stored");
    let s2 = auto_streaming();
    assert_eq!(clears(&s2), 1);
    assert_eq!(n(&s2, "sniff accepted on the next links"), 0);
}

#[test]
fn s17_each_link_decides_again() {
    // Link 1 asked for 24 slots and was accepted; the next link starts refusing again at the streaming
    // start, and an 8-slot sniff on it is enforced.
    let mut s = auto_streaming();
    s.gap(0, sniff(24));
    s.run_for_ms(500);
    s.gap(0, active_mode());
    s.run_for_ms(500);
    switch_ends_link(&mut s);
    relink(&mut s);
    assert_eq!(clears(&s), 2);
    s.gap(0, sniff(8));
    s.run_for_ms(1_000);
    assert!(enforcements(&s) >= 1);
}

// ---- S18: the first hardware test of auto with Bluetooth headphones (logs of 2026-12-02, 18:31..18:33Z) ----
//
// Three things the trace showed: an 18-slot sniff that auto refused (a CONFIG made auto the key while the link
// already sniffed), a link that was accepted before streaming and refused after (a CONFIG of key 0 in between: the
// app's own toggling), and, twice, a link that went from "link active again" to a stuck controller (window 0 of 9
// buffers) 1.5 s later, with BTA's power manager asking for its own 10..18 slot sniff after every report.

/// An L2CAP state with every buffer of the controller on this link and none returned (the stuck links).
fn full_window() -> L2cState {
    L2cState {
        known: true,
        window: 0,
        buffers: 9,
        sent_not_acked: 9,
        quota: 9,
        partial: 0,
        link_state: 4,
    }
}

fn pm_quiets(s: &Sim) -> usize {
    n_calls(s, |c| matches!(c, Call::PmQuiet(_)))
}

/// The accepted-before-streaming link of the log: key 2, a 24-slot sniff in the handshake, streaming.
fn auto_sniffing_before_streaming() -> Sim {
    let mut s = Sim::auto();
    s.boot();
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.switch_opens(1_000, SWITCH_ADDR);
    let t0 = s.now();
    s.pad(t0 + 2_000, t0 + 600_000 * MS, 4_000, 200);
    s.gap(200 * MS, sniff(24));
    let last = s.switch_handshake(300 * MS, 30 * MS);
    s.run_until(last + 500 * MS);
    s.run_for_ms(300);
    assert_eq!(s.bridge.state(), STATE_STREAMING);
    s
}

/// Problem 1 (18:31:52Z..18:32:31Z): key 1, the Switch asks for 18 slots (no decision is made, key 1 allows
/// everything), then a CONFIG makes auto the key. The link is in a long sniff; auto used to judge only mode changes
/// that arrive while auto is the key, so it cleared the policy, enforced active mode ("sniff 18 slots although
/// refused ... (try 2)") and the Switch ended the link 38 s later (0x113).
#[test]
fn s18_a_config_to_auto_on_a_link_that_already_sniffs_18_slots_accepts_it() {
    let mut s = auto_streaming();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(50);
    first(&s, "sniff allowed again on this link (key 0x04 = 1)");
    s.gap(0, sniff(18));
    s.run_for_ms(300);
    assert_eq!(n(&s, "sniff 18 slots: "), 0, "key 1 makes no decision");
    assert_eq!(s.bridge.sniff_interval(), 18);

    s.config_at(s.now() + MS, 0x04, 2);
    s.run_for_ms(3_000);
    // Judged by the CONFIG: accepted, the policy stays allowed, nothing is enforced, nothing forced active.
    assert_eq!(n(&s, "sniff 18 slots: the Switch needs the air time"), 1);
    assert_eq!(n(&s, "sniff 18 slots although refused"), 0);
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert_eq!(clears(&s), 1, "only the clear of the streaming start");
    assert!(s.bridge.is_connected() && !s.bridge.is_closing());
    assert_eq!(connects(&s).len(), 0);
}

/// The same CONFIG on a link whose sniff is short: refused, as before.
#[test]
fn s18_a_config_to_auto_on_a_link_that_sniffs_8_slots_still_refuses_it() {
    let mut s = auto_streaming();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(50);
    s.gap(0, sniff(8));
    s.run_for_ms(300);
    s.config_at(s.now() + MS, 0x04, 2);
    s.run_for_ms(1_500);
    assert_eq!(n(&s, "sniff 8 slots: the Switch needs"), 0);
    assert!(enforcements(&s) >= 1);
}

/// The mid-link path: auto refuses an 8-slot sniff ("try 1", "try 2" in progress), then the Switch asks for
/// 18. The enforcer must stop at once, with no further refusal line and no further force-active.
#[test]
fn s18_a_long_sniff_during_a_refusal_in_progress_ends_the_enforcement() {
    let mut s = auto_streaming();
    s.gap(0, sniff(8));
    s.run_for_ms(900);
    assert!(enforcements(&s) >= 2);
    let (e, f, l) = (enforcements(&s), forced_active(&s), n(&s, "sniff 8 slots"));
    s.gap(0, sniff(18));
    s.run_for_ms(3_000);
    assert_eq!(n(&s, "sniff 18 slots: the Switch needs the air time"), 1);
    assert_eq!(n(&s, "sniff 18 slots although refused"), 0);
    // At most the post that was already on its way.
    assert!(enforcements(&s) <= e + 1, "{} > {e} + 1", enforcements(&s));
    assert!(forced_active(&s) <= f + 1);
    assert_eq!(n(&s, "sniff 8 slots"), l);
    first(&s, "sniff allowed again on this link (key 0x04 = 2)");
}

/// The Switch alternates 24 and 8 slots on a link that auto accepted (18:33:06Z..18:33:30Z): the 8-slot sniff
/// is no news and is never refused, which would end the link (0x113).
#[test]
fn s18_an_8_slot_sniff_on_an_accepted_link_is_not_refused() {
    let mut s = auto_streaming();
    s.gap(0, sniff(24));
    s.run_for_ms(500);
    let c = clears(&s);
    for _ in 0..3 {
        s.gap(0, active_mode());
        s.run_for_ms(300);
        s.gap(0, sniff(8));
        s.run_for_ms(1_500);
        s.gap(0, sniff(24));
        s.run_for_ms(1_500);
    }
    assert_eq!(clears(&s), c, "the policy is never cleared again");
    assert_eq!(enforcements(&s), 0);
    assert_eq!(forced_active(&s), 0);
    assert_eq!(n(&s, "sniff 8 slots"), 0);
    // Each return of the Switch to 24 slots after active mode is told once; the 8 slots are never news.
    assert_eq!(n(&s, "sniff 24 slots: the Switch needs"), 4);
    assert!(s.bridge.is_connected() && !s.bridge.is_closing());
}

/// ... and on a link of a learned firmware, which accepts every sniff.
#[test]
fn s18_an_8_slot_sniff_on_a_learned_link_is_not_refused() {
    let mut s = auto_streaming();
    learn_to_accept(&mut s);
    let (c, e, f) = (clears(&s), enforcements(&s), forced_active(&s));
    s.gap(0, sniff(8));
    s.gap(500 * MS, active_mode());
    s.gap(900 * MS, sniff(24));
    s.run_for_ms(3_000);
    assert_eq!(clears(&s), c);
    assert_eq!(enforcements(&s), e);
    assert_eq!(forced_active(&s), f);
}

/// Problem 2 (18:32:43Z..18:32:50Z), the sequence of the log: 24 slots accepted before streaming, streaming (the
/// policy step of the streaming start leaves it alone), then the app's own CONFIG of key 0 (a user toggle: that
/// is the "although refused (try 1)" line), key 2 again ("sniff allowed again"), an 18-slot sniff. The acceptance
/// of the link survives all of it.
#[test]
fn s18_the_acceptance_before_streaming_survives_the_streaming_start_and_a_key_toggle() {
    let mut s = auto_sniffing_before_streaming();
    first(&s, ACCEPTED_24);
    assert!(first(&s, ACCEPTED_24) < first(&s, STREAM_LINE));
    s.run_for_ms(2_500);
    // Streaming started: no clear, no enforcement, the streaming-start step of the policy changed nothing.
    assert_eq!(clears(&s), 0);
    assert_eq!(enforcements(&s), 0);
    assert_eq!(n(&s, "sniff 24 slots although refused"), 0);

    // The user toggles the key in the app: 0 refuses (and it says so), 2 allows again.
    s.config_at(s.now() + MS, 0x04, 0);
    s.run_for_ms(1_000);
    first(
        &s,
        "sniff 24 slots although refused: clearing the link policy again (try 1)",
    );
    assert!(clears(&s) >= 1, "cleared, and again on every try");
    s.config_at(s.now() + MS, 0x04, 2);
    s.run_for_ms(300);
    first(&s, "sniff allowed again on this link (key 0x04 = 2)");
    let (c, e, f) = (clears(&s), enforcements(&s), forced_active(&s));
    s.gap(0, sniff(18)); // BTA's own 18 slots, then the Switch's 24 / 8
    s.run_for_ms(500);
    s.gap(0, sniff(8));
    s.run_for_ms(3_000);
    assert_eq!(enforcements(&s), e, "nothing is refused any more");
    assert_eq!(forced_active(&s), f);
    assert_eq!(clears(&s), c);
    assert!(s.bridge.is_connected() && !s.bridge.is_closing());
}

/// Problem 3, the root: with sniff allowed (keys 1 and 2) Bluedroid's own power manager is kept out of the
/// mode changes of the link as soon as it opens, and again after every time the policy was put back; key 0 never
/// does it (it holds the link active anyway).
#[test]
fn s18_the_power_manager_of_the_stack_is_kept_out_of_an_allowed_link() {
    let mut s = Sim::auto();
    s.pair_and_stream_with(300_000 * MS, Sim::pad_payload);
    s.run_for_ms(300);
    // At the open of the link (BTC task), before anything else.
    let q = calls_of(&s, |c| matches!(c, Call::PmQuiet(_)));
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].ctx, Ctx::Btc);
    assert!(q[0].t_us < first(&s, STREAM_LINE));
    first(
        &s,
        "pm: sniff is left to the Switch, our power manager makes no mode change (key 0x04 = 2)",
    );
    // The streaming start refuses (interval unknown): cleared, no quiet. A long sniff undoes it, and the
    // quiet follows the allow, which put sniff back into BTA's own record.
    assert_eq!(clears(&s), 1);
    s.gap(0, sniff(24));
    s.run_for_ms(500);
    let seq: Vec<&'static str> = s
        .p()
        .calls()
        .iter()
        .filter_map(|r| match r.what {
            Call::SetPeerSniff { allow: false, .. } => Some("clear"),
            Call::SetPeerSniff { allow: true, .. } => Some("allow"),
            Call::PmQuiet(_) => Some("quiet"),
            _ => None,
        })
        .collect();
    assert_eq!(seq, ["quiet", "clear", "allow", "quiet"]);
    // A short sniff on a refusing link: still cleared, no quiet.
    let mut s = auto_streaming();
    s.gap(0, sniff(8));
    s.run_for_ms(1_500);
    assert_eq!(pm_quiets(&s), 1, "only the one of the link's open");

    // Key 0: never.
    let mut s = Sim::new();
    s.pair_and_stream_with(300_000 * MS, Sim::pad_payload);
    s.gap(0, sniff(24));
    s.run_for_ms(3_000);
    assert_eq!(pm_quiets(&s), 0);
    assert_eq!(n(&s, "pm: sniff is left to the Switch"), 0);

    // Key 1: allowed from the open of the link.
    let mut s = Sim::new();
    s.boot();
    s.config_at(s.now() + MS, 0x04, 1);
    s.run_for_ms(10);
    s.gap(
        0,
        GapEvent::AuthComplete {
            status: 0,
            addr: SWITCH_ADDR,
        },
    );
    s.switch_opens(1_000, SWITCH_ADDR);
    s.run_for_ms(100);
    assert_eq!(pm_quiets(&s), 1);
    first(
        &s,
        "pm: sniff is left to the Switch, our power manager makes no mode change (key 0x04 = 1)",
    );
}

/// The report times (Âµs) after `from`.
fn report_times(s: &Sim, from: i64) -> Vec<i64> {
    s.p()
        .reports(0x30)
        .iter()
        .filter(|r| r.0 >= from)
        .map(|r| r.0)
        .collect()
}

fn min_gap_us(t: &[i64]) -> i64 {
    t.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(i64::MAX)
}

/// Problem 3, the load: a link in a 24-slot sniff (15 ms) carries one report per interval; at 6 ms nine
/// reports fill all 9 ACL buffers of the controller within 54 ms. The pace stays for a second after the link
/// left sniff (the Switch put it back within 100 ms in the trace), then the full rate returns.
#[test]
fn s18_reports_follow_the_sniff_interval_and_the_pace_is_kept_for_a_second_after_it() {
    let mut s = auto_streaming();
    s.gap(0, sniff(24));
    s.run_for_ms(500);
    let t = s.now();
    s.run_for_ms(2_000);
    let r = report_times(&s, t);
    assert!(min_gap_us(&r) >= 15 * MS, "gap {} us", min_gap_us(&r));
    assert!((120..=140).contains(&r.len()), "{} reports in 2 s", r.len());
    assert_eq!(
        s.bridge.effective_gap_ms(),
        6,
        "the back-off is not involved"
    );

    // The link leaves sniff: 15 ms for 1 s more, then 6 ms again.
    s.gap(0, active_mode());
    let t_act = s.now();
    s.run_for_ms(1_000);
    let r = report_times(&s, t_act + 5 * MS);
    assert!(min_gap_us(&r) >= 15 * MS, "gap {} us", min_gap_us(&r));
    s.run_for_ms(300);
    let t = s.now();
    s.run_for_ms(1_000);
    let r = report_times(&s, t);
    assert!((115..=135).contains(&r.len()), "{} reports in 1 s", r.len());

    // 8 slots (5 ms) is below the min gap: nothing changes.
    s.gap(0, sniff(8));
    s.run_for_ms(300);
    let t = s.now();
    s.run_for_ms(1_000);
    let r = report_times(&s, t);
    assert!((115..=135).contains(&r.len()), "{} reports in 1 s", r.len());
}

/// Key 0 keeps its rate: the link is held active and the pace never applies.
#[test]
fn s18_key_0_is_not_paced() {
    let mut s = Sim::new();
    s.pair_and_stream_with(300_000 * MS, Sim::pad_payload);
    s.run_for_ms(300);
    s.gap(0, sniff(24));
    s.run_for_ms(300);
    let t = s.now();
    s.run_for_ms(1_000);
    let r = report_times(&s, t);
    assert!(r.len() >= 115, "{} reports in 1 s", r.len());
}

/// Problem 3, the watchdog: the repair finds window 0 of 9 buffers with 9 in flight; the controller returns
/// nothing, the HCI disconnect of the next stage is never answered (five of five in the traces), so the firmware
/// restarts at 2.5 s, not at 4.5 s.
#[test]
fn s18_a_link_whose_controller_returns_no_packet_restarts_at_2_5s_without_the_futile_drop() {
    let (mut s, spell) = stuck_link();
    s.p().stack.acl_silent.set(true); // the HCI disconnect is never answered
    s.p().stack.l2c.set(full_window());
    s.run_for_ms(6_000);
    let t_rep = first_starting(&s, "watchdog: link stuck, repair: ");
    let t_res = first_starting(
        &s,
        "watchdog: no report accepted for 2500 ms, the controller returns no packet: restarting the firmware",
    );
    assert!((spell + 1_500 * MS..spell + 1_700 * MS).contains(&t_rep));
    assert!(
        (spell + 2_500 * MS..spell + 2_700 * MS).contains(&t_res),
        "restart {} ms",
        (t_res - spell) / MS
    );
    first(&s, "watchdog: l2cap: controller window 0 of 9 buffers, link known: 9 in flight of quota 9, partial 0, state 4");
    assert_eq!(
        n_calls(&s, |c| *c == Call::AclDisconnect),
        0,
        "no futile drop"
    );
    assert_eq!(n(&s, "watchdog: link stuck again"), 0);
    let calls = s.p().calls();
    let r = calls.iter().position(|c| c.what == Call::Restart).unwrap();
    assert_eq!(calls[r - 1].what, Call::Delay(100));
    assert!(s.halted());
}

/// Window 0 with buffers of the link not all in flight (or a link L2CAP does not know) is not this: the
/// normal escalation, drop at 2.5 s, restart at 4.5 s.
#[test]
fn s18_a_window_that_is_not_full_of_this_link_keeps_the_normal_escalation() {
    for l2c in [
        L2cState {
            sent_not_acked: 3,
            ..full_window()
        },
        L2cState {
            window: 2,
            sent_not_acked: 7,
            ..full_window()
        },
        L2cState {
            known: false,
            ..full_window()
        },
    ] {
        let (mut s, spell) = stuck_link();
        s.p().stack.acl_silent.set(true);
        s.p().stack.l2c.set(l2c);
        s.run_for_ms(6_000);
        let t_dis = first_starting(&s, "watchdog: no report accepted for 2500 ms, dropping");
        let t_res = first(&s, "watchdog: link stuck again, restarting the firmware");
        assert!((spell + 2_500 * MS..spell + 2_700 * MS).contains(&t_dis));
        assert!((spell + 4_500 * MS..spell + 4_700 * MS).contains(&t_res));
        assert_eq!(n_calls(&s, |c| *c == Call::AclDisconnect), 1);
    }
}
