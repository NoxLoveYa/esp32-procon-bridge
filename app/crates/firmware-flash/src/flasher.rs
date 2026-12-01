//! The flash job: open the port, reach the ROM loader, check chip and flash, erase `nvs` when
//! asked, write the three images, verify, reset.
//!
//! espflash's `Connection` needs a real serial port, so the job logic runs against the small
//! [`Target`] trait. The real implementation wraps `espflash::flasher::Flasher`; the tests use a
//! fake that records every call.

use std::time::Duration;

use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::image_format::Segment;
use espflash::target::{Chip, ProgressCallbacks};

use crate::error::{classify_connect, classify_open, classify_write, FlashError};
use crate::images::FirmwareImages;
use crate::layout::{MIN_FLASH_SIZE, NVS};
use crate::plan::FlashPlan;
use crate::progress::{FlashProgress, ProgressMapper, Stage, MIN_UPDATE_INTERVAL};

/// The ROM loader always starts at this speed.
const CONNECT_BAUD: u32 = 115_200;
/// Speed after the stub is running (`upload_speed` of `firmware/platformio.ini`).
pub const FLASH_BAUD: u32 = 460_800;
/// Serial timeout while connecting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Everything a flash needs, checked before the bridge lets go of the port.
#[derive(Debug, Clone)]
pub struct FlashJob {
    /// What will be written and erased.
    pub plan: FlashPlan,
}

impl FlashJob {
    /// Build the plan for a set of images. Fails on any image or plan problem, so the caller can
    /// report it before stopping the bridge.
    pub fn new(images: &FirmwareImages, erase_nvs: bool) -> Result<FlashJob, FlashError> {
        Ok(FlashJob {
            plan: FlashPlan::build(images, erase_nvs)?,
        })
    }

    /// True when the job erases the pairing and the settings.
    pub fn erase_nvs(&self) -> bool {
        self.plan.erase_nvs
    }

    /// Firmware version of the images, when known.
    pub fn version(&self) -> Option<&str> {
        self.plan.version.as_deref()
    }
}

/// The port to flash: a COM port name such as `COM5`.
///
/// It must show up as a USB serial port in the OS list, because espflash picks its reset sequence
/// from the USB product id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashPort {
    /// `COM5`, `/dev/ttyUSB0`.
    pub name: String,
}

impl FlashPort {
    /// Port by name.
    pub fn new(name: impl Into<String>) -> FlashPort {
        FlashPort { name: name.into() }
    }
}

/// Flashes an ESP32 with espflash 4.7.0.
#[derive(Debug, Clone)]
pub struct EspFlasher {
    baud: u32,
}

impl Default for EspFlasher {
    fn default() -> Self {
        EspFlasher { baud: FLASH_BAUD }
    }
}

impl EspFlasher {
    /// Flasher with the project's upload speed (460800).
    pub fn new() -> EspFlasher {
        EspFlasher::default()
    }

    /// Run the job. `progress` gets every event, including `error` as the last one on a failure.
    ///
    /// The caller must have released the port first (the bridge closes it). Blocks until done:
    /// run it on the `flash-worker` thread.
    pub fn flash(
        &self,
        port: &FlashPort,
        job: &FlashJob,
        progress: &mut dyn FnMut(FlashProgress),
    ) -> Result<(), FlashError> {
        let result = self.flash_inner(port, job, progress);
        if let Err(err) = &result {
            progress(FlashProgress::with_message(Stage::Error, err.to_string()));
        }
        result
    }

    fn flash_inner(
        &self,
        port: &FlashPort,
        job: &FlashJob,
        progress: &mut dyn FnMut(FlashProgress),
    ) -> Result<(), FlashError> {
        job.plan.validate()?;
        progress(FlashProgress::stage(Stage::Connecting));

        let usb = usb_port_info(&port.name)?;
        let serial = serialport::new(&port.name, CONNECT_BAUD)
            .timeout(CONNECT_TIMEOUT)
            .open_native()
            .map_err(|e| classify_open(&port.name, &e))?;
        let connection = Connection::new(
            serial,
            usb,
            ResetAfterOperation::HardReset,
            ResetBeforeOperation::DefaultReset,
            CONNECT_BAUD,
        );
        // use_stub, verify, skip unchanged segments, only an original ESP32.
        let flasher = Flasher::connect(
            connection,
            true,
            true,
            true,
            Some(Chip::Esp32),
            Some(self.baud),
        )
        .map_err(classify_connect)?;

        let mut target = EspTarget(flasher);
        run_plan(&mut target, &job.plan, progress, MIN_UPDATE_INTERVAL)
    }
}

fn usb_port_info(name: &str) -> Result<serialport::UsbPortInfo, FlashError> {
    let ports = serialport::available_ports().map_err(|e| FlashError::PortOpen {
        port: name.to_string(),
        message: e.description,
    })?;
    ports
        .into_iter()
        .filter(|p| p.port_name.eq_ignore_ascii_case(name))
        .find_map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(info) => Some(info),
            _ => None,
        })
        .ok_or_else(|| FlashError::NotUsbPort {
            port: name.to_string(),
        })
}

/// What the job needs from a connected board.
pub(crate) trait Target {
    /// Name of the detected chip, as the ROM reported it.
    fn chip_name(&self) -> String;
    /// True for the original ESP32 (the only chip with Bluetooth Classic).
    fn is_esp32(&self) -> bool;
    /// Flash size when the board reports one.
    fn flash_size(&mut self) -> Option<u32>;
    /// Erase a flash range.
    fn erase_region(&mut self, offset: u32, size: u32) -> Result<(), FlashError>;
    /// Write images and reboot into them.
    fn write(
        &mut self,
        segments: &[Segment<'_>],
        progress: &mut dyn ProgressCallbacks,
    ) -> Result<(), FlashError>;
}

struct EspTarget(Flasher);

impl Target for EspTarget {
    fn chip_name(&self) -> String {
        self.0.chip().to_string()
    }

    fn is_esp32(&self) -> bool {
        self.0.chip() == Chip::Esp32
    }

    fn flash_size(&mut self) -> Option<u32> {
        match self.0.flash_detect() {
            Ok(size) => size.map(|s| s.size()),
            Err(err) => {
                tracing::warn!("flash size detection failed: {err}");
                None
            }
        }
    }

    fn erase_region(&mut self, offset: u32, size: u32) -> Result<(), FlashError> {
        self.0
            .erase_region(offset, size)
            .map_err(|e| FlashError::Erase(e.to_string()))
    }

    fn write(
        &mut self,
        segments: &[Segment<'_>],
        progress: &mut dyn ProgressCallbacks,
    ) -> Result<(), FlashError> {
        self.0
            .write_bins_to_flash(segments, progress)
            .map_err(classify_write)
    }
}

/// The job proper, on a connected board.
pub(crate) fn run_plan(
    target: &mut dyn Target,
    plan: &FlashPlan,
    emit: &mut dyn FnMut(FlashProgress),
    min_interval: Duration,
) -> Result<(), FlashError> {
    plan.validate()?;

    if !target.is_esp32() {
        return Err(FlashError::WrongChip {
            found: target.chip_name(),
        });
    }
    match target.flash_size() {
        Some(bytes) if bytes < MIN_FLASH_SIZE => return Err(FlashError::FlashTooSmall { bytes }),
        Some(_) => {}
        None => tracing::warn!("flash size unknown, assuming the 4 MB the firmware targets"),
    }

    for region in plan.erase_regions() {
        debug_assert_eq!(region, NVS);
        emit(FlashProgress::with_message(
            Stage::Erasing,
            "Erasing pairing and settings",
        ));
        target.erase_region(region.start, region.end - region.start)?;
    }

    let segments: Vec<Segment<'_>> = plan
        .writes
        .iter()
        .map(|w| Segment::new(w.offset, &w.data))
        .collect();
    {
        let mut mapper = ProgressMapper::new(plan, min_interval, emit);
        target.write(&segments, &mut mapper)?;
    }

    let total = plan.total_bytes();
    emit(FlashProgress {
        stage: Stage::Done,
        segment: None,
        done: total,
        total,
        message: plan
            .version
            .as_ref()
            .map(|v| format!("Firmware {v} written")),
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::BOOT_HINT;
    use crate::images::tests::good_images;

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Erase(u32, u32),
        Write(Vec<u32>),
    }

    struct Fake {
        chip: &'static str,
        esp32: bool,
        flash: Option<u32>,
        fail_write: Option<fn() -> FlashError>,
        calls: Vec<Call>,
        skip_all: bool,
    }

    impl Fake {
        fn board() -> Fake {
            Fake {
                chip: "esp32",
                esp32: true,
                flash: Some(4 * 1024 * 1024),
                fail_write: None,
                calls: Vec::new(),
                skip_all: false,
            }
        }
    }

    impl Target for Fake {
        fn chip_name(&self) -> String {
            self.chip.into()
        }
        fn is_esp32(&self) -> bool {
            self.esp32
        }
        fn flash_size(&mut self) -> Option<u32> {
            self.flash
        }
        fn erase_region(&mut self, offset: u32, size: u32) -> Result<(), FlashError> {
            self.calls.push(Call::Erase(offset, size));
            Ok(())
        }
        fn write(
            &mut self,
            segments: &[Segment<'_>],
            progress: &mut dyn ProgressCallbacks,
        ) -> Result<(), FlashError> {
            self.calls
                .push(Call::Write(segments.iter().map(|s| s.addr).collect()));
            if let Some(fail) = self.fail_write {
                progress.init(segments[0].addr, 2);
                progress.update(1);
                return Err(fail());
            }
            for seg in segments {
                if self.skip_all {
                    progress.finish(true);
                    continue;
                }
                progress.init(seg.addr, 3);
                for n in 1..=3 {
                    progress.update(n);
                }
                progress.verifying();
                progress.finish(false);
            }
            Ok(())
        }
    }

    fn run(target: &mut Fake, erase_nvs: bool) -> (Result<(), FlashError>, Vec<FlashProgress>) {
        let plan = FlashPlan::build(&good_images(), erase_nvs).unwrap();
        let mut events = Vec::new();
        let result = {
            let mut emit = |p: FlashProgress| events.push(p);
            run_plan(target, &plan, &mut emit, Duration::ZERO)
        };
        (result, events)
    }

    #[test]
    fn normal_flash_writes_three_images_and_never_erases() {
        let mut t = Fake::board();
        let (result, events) = run(&mut t, false);
        result.unwrap();
        assert_eq!(t.calls, vec![Call::Write(vec![0x1000, 0x8000, 0x10000])]);
        assert!(events.iter().all(|e| e.stage != Stage::Erasing));
        let last = events.last().unwrap();
        assert_eq!(last.stage, Stage::Done);
        assert_eq!(last.done, last.total);
        assert_eq!(last.message.as_deref(), Some("Firmware 0.2.0 written"));
        assert!(events.iter().any(|e| e.stage == Stage::Verifying));
        assert!(events.iter().any(|e| e.stage == Stage::Resetting));
    }

    #[test]
    fn erase_nvs_erases_exactly_the_nvs_range_before_writing() {
        let mut t = Fake::board();
        let (result, events) = run(&mut t, true);
        result.unwrap();
        assert_eq!(
            t.calls,
            vec![
                Call::Erase(0x9000, 0x6000),
                Call::Write(vec![0x1000, 0x8000, 0x10000])
            ]
        );
        let erasing = events
            .iter()
            .position(|e| e.stage == Stage::Erasing)
            .unwrap();
        let writing = events
            .iter()
            .position(|e| e.stage == Stage::Writing)
            .unwrap();
        assert!(erasing < writing);
    }

    #[test]
    fn written_segments_never_touch_nvs() {
        let mut t = Fake::board();
        run(&mut t, false).0.unwrap();
        let Call::Write(addrs) = &t.calls[0] else {
            panic!("no write")
        };
        let plan = FlashPlan::build(&good_images(), false).unwrap();
        for (addr, w) in addrs.iter().zip(&plan.writes) {
            assert_eq!(*addr, w.offset);
            assert!(!w.erase_region().overlaps(NVS));
        }
    }

    #[test]
    fn other_chips_are_refused_before_anything_is_written() {
        let mut t = Fake::board();
        t.esp32 = false;
        t.chip = "esp32s3";
        let (result, events) = run(&mut t, true);
        let err = result.unwrap_err();
        assert_eq!(err.kind(), "wrong-chip");
        assert!(err.to_string().contains("esp32s3"));
        assert!(err.to_string().contains("only the original ESP32"));
        assert!(t.calls.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn small_flash_is_refused_and_unknown_flash_is_allowed() {
        let mut t = Fake::board();
        t.flash = Some(2 * 1024 * 1024);
        let (result, _) = run(&mut t, false);
        assert_eq!(result.unwrap_err().kind(), "flash-too-small");
        assert!(t.calls.is_empty());

        let mut t = Fake::board();
        t.flash = Some(16 * 1024 * 1024);
        assert!(run(&mut t, false).0.is_ok());

        let mut t = Fake::board();
        t.flash = None;
        assert!(run(&mut t, false).0.is_ok());
    }

    #[test]
    fn write_and_verify_failures_are_reported_with_their_kind() {
        let mut t = Fake::board();
        t.fail_write = Some(|| FlashError::Verify);
        let (result, events) = run(&mut t, false);
        assert_eq!(result.unwrap_err().kind(), "verify");
        assert!(events.iter().all(|e| e.stage != Stage::Done));

        let mut t = Fake::board();
        t.fail_write = Some(|| FlashError::Write("timeout".into()));
        assert_eq!(run(&mut t, false).0.unwrap_err().kind(), "write");
    }

    #[test]
    fn an_all_unchanged_flash_still_finishes_with_done() {
        let mut t = Fake::board();
        t.skip_all = true;
        let (result, events) = run(&mut t, false);
        result.unwrap();
        let skipped = events
            .iter()
            .filter(|e| e.message.as_deref() == Some("unchanged, skipped"))
            .count();
        assert_eq!(skipped, 3);
        assert_eq!(events.last().unwrap().stage, Stage::Done);
    }

    #[test]
    fn a_broken_plan_stops_the_job_before_the_board_is_touched() {
        let mut plan = FlashPlan::build(&good_images(), false).unwrap();
        plan.writes[2].offset = 0x9000;
        let mut t = Fake::board();
        let mut emit = |_: FlashProgress| {};
        let err = run_plan(&mut t, &plan, &mut emit, Duration::ZERO).unwrap_err();
        assert_eq!(err.kind(), "plan");
        assert!(t.calls.is_empty());
    }

    #[test]
    fn espflash_errors_are_classified() {
        let err = classify_connect(espflash::Error::ChipMismatch(
            "esp32".into(),
            "esp32c3".into(),
        ));
        assert_eq!(err.kind(), "wrong-chip");

        let err = classify_connect(espflash::Error::Connection(Box::new(
            std::io::Error::other("no sync"),
        )));
        assert_eq!(err.kind(), "connect");
        assert_eq!(err.board_hint(), Some(BOOT_HINT));
        assert!(err.to_string().ends_with(BOOT_HINT));

        assert_eq!(
            classify_write(espflash::Error::VerifyFailed).kind(),
            "verify"
        );
        assert_eq!(
            classify_write(espflash::Error::FlashConnect).kind(),
            "write"
        );
    }

    #[test]
    fn open_errors_split_busy_from_the_rest() {
        let denied = serialport::Error::new(
            serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied),
            "Access is denied.",
        );
        assert_eq!(classify_open("COM5", &denied).kind(), "port-busy");
        let gone = serialport::Error::new(serialport::ErrorKind::NoDevice, "no such device");
        assert_eq!(classify_open("COM5", &gone).kind(), "port-open");
        assert!(classify_open("COM5", &denied).to_string().contains("COM5"));
    }

    #[test]
    fn a_missing_port_is_not_a_usb_port() {
        let err = usb_port_info("COM-does-not-exist").unwrap_err();
        assert_eq!(err.kind(), "not-usb-port");
    }

    #[test]
    fn job_new_surfaces_plan_errors_early() {
        let job = FlashJob::new(&good_images(), true).unwrap();
        assert!(job.erase_nvs());
        assert_eq!(job.version(), Some("0.2.0"));
    }
}
