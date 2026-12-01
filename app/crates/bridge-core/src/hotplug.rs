//! `CM_Register_Notification` hot-plug callback that only sends `DevicesChanged` into the supervisor
//! channel (design section 7.4).
//!
//! Two registrations, for the HID device interface class (the pad, the SCUF receiver) and the COM port
//! class (the ESP32's USB-serial chip). The callback runs on a system thread: it calls the `notify`
//! closure and returns, nothing else (no enumeration, no lock the supervisor holds). Better Cam's
//! `capture/hotplug.rs` is the pattern.
//!
//! An arrival can precede usability (the driver is still binding), so the supervisor does not open
//! anything at the event: it starts a 2 s window of 250 ms searches, and it polls every 1-2 s while a
//! device is missing, so a missed notification never strands it. On other platforms [`HotplugWatcher::start`]
//! reports "unsupported" and the polling does all the work.

#[cfg(windows)]
pub use win::HotplugWatcher;

#[cfg(not(windows))]
pub use other::HotplugWatcher;

/// A device interface arrival or removal (the two `CM_NOTIFY_ACTION` values that matter).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_arrival_or_removal(action: i32) -> bool {
    // CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL = 0, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL = 1
    matches!(action, 0 | 1)
}

#[cfg(not(windows))]
mod other {
    /// No hot-plug notifications on this platform.
    pub struct HotplugWatcher;

    impl HotplugWatcher {
        pub fn start(_notify: impl Fn() + Send + Sync + 'static) -> Result<HotplugWatcher, String> {
            Err("hot-plug notifications are only implemented on Windows".to_string())
        }
    }
}

#[cfg(windows)]
mod win {
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::sync::Arc;

    use windows::core::GUID;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Register_Notification, CM_Unregister_Notification, CM_NOTIFY_ACTION,
        CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0,
        CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS, HCMNOTIFICATION,
    };

    use super::is_arrival_or_removal;

    /// `GUID_DEVINTERFACE_HID`.
    const GUID_HID: GUID = GUID::from_u128(0x4D1E55B2_F16F_11CF_88CB_001111000030);
    /// `GUID_DEVINTERFACE_COMPORT`.
    const GUID_COMPORT: GUID = GUID::from_u128(0x86E0D1E0_8089_11D0_9CE4_08003E301F73);

    type Notify = Arc<dyn Fn() + Send + Sync>;

    unsafe extern "system" fn callback(
        _handle: HCMNOTIFICATION,
        context: *const c_void,
        action: CM_NOTIFY_ACTION,
        _data: *const CM_NOTIFY_EVENT_DATA,
        _size: u32,
    ) -> u32 {
        if is_arrival_or_removal(action.0) && !context.is_null() {
            // SAFETY: `context` is the `Notify` the watcher leaked in `register`; it stays alive until
            // the registration is gone (`CM_Unregister_Notification` waits for running callbacks).
            let notify = unsafe { &*context.cast::<Notify>() };
            notify();
        }
        0 // ERROR_SUCCESS
    }

    /// Two live registrations; dropping the watcher removes them.
    pub struct HotplugWatcher {
        handles: Vec<HCMNOTIFICATION>,
        context: *mut Notify,
    }

    // SAFETY: the raw pointers are only touched in `Drop`; the callback reads `*context` through a shared
    // reference to an `Arc<dyn Fn + Send + Sync>`.
    unsafe impl Send for HotplugWatcher {}
    unsafe impl Sync for HotplugWatcher {}

    fn register(class: GUID, context: *const c_void) -> Result<HCMNOTIFICATION, String> {
        let filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: 0,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            Reserved: 0,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 { ClassGuid: class },
            },
        };
        let mut handle = HCMNOTIFICATION(std::ptr::null_mut());
        // SAFETY: `filter` outlives the call (the system copies it), `context` is valid for as long as the
        // registration lives, `handle` is a valid out pointer.
        let r = unsafe {
            CM_Register_Notification(&filter, Some(context), Some(callback), &mut handle)
        };
        if r == CR_SUCCESS {
            Ok(handle)
        } else {
            Err(format!(
                "CM_Register_Notification failed (CONFIGRET {})",
                r.0
            ))
        }
    }

    impl HotplugWatcher {
        /// Start watching. `notify` runs on a system thread for every arrival or removal of a HID or
        /// COM port interface: keep it to a channel send.
        pub fn start(notify: impl Fn() + Send + Sync + 'static) -> Result<HotplugWatcher, String> {
            let context: *mut Notify = Box::into_raw(Box::new(Arc::new(notify) as Notify));
            let mut watcher = HotplugWatcher {
                handles: Vec::new(),
                context,
            };
            for class in [GUID_HID, GUID_COMPORT] {
                // On failure the watcher drops: what was registered is undone and the context freed.
                let h = register(class, context.cast::<c_void>().cast_const())?;
                watcher.handles.push(h);
            }
            Ok(watcher)
        }
    }

    impl Drop for HotplugWatcher {
        fn drop(&mut self) {
            for h in self.handles.drain(..) {
                // SAFETY: a handle returned by `CM_Register_Notification`, unregistered once. This waits
                // for a callback that is running, so it must not be called from one (it is not).
                unsafe {
                    CM_Unregister_Notification(h);
                }
            }
            // SAFETY: allocated by `Box::into_raw` in `start`; no callback can run any more.
            drop(unsafe { Box::from_raw(self.context) });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[test]
        fn registering_and_dropping_leaves_nothing_behind() {
            // No device has to be plugged: this only registers with the PnP manager and unregisters.
            let seen = Arc::new(AtomicUsize::new(0));
            let s = Arc::clone(&seen);
            let w = HotplugWatcher::start(move || {
                s.fetch_add(1, Ordering::Relaxed);
            })
            .expect("CM_Register_Notification");
            assert_eq!(w.handles.len(), 2);
            drop(w);
            // two watchers at once, and a restart, are fine too
            let a = HotplugWatcher::start(|| {}).unwrap();
            let b = HotplugWatcher::start(|| {}).unwrap();
            drop(a);
            drop(b);
        }

        #[test]
        fn the_callback_forwards_arrivals_and_removals_only() {
            let seen = Arc::new(AtomicUsize::new(0));
            let s = Arc::clone(&seen);
            let notify: Notify = Arc::new(move || {
                s.fetch_add(1, Ordering::Relaxed);
            });
            let ctx = &notify as *const Notify as *const c_void;
            // SAFETY: calls the callback directly with a valid context, as the system would.
            unsafe {
                for action in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9] {
                    callback(
                        HCMNOTIFICATION(std::ptr::null_mut()),
                        ctx,
                        CM_NOTIFY_ACTION(action),
                        std::ptr::null(),
                        0,
                    );
                }
                // and a null context is ignored
                callback(
                    HCMNOTIFICATION(std::ptr::null_mut()),
                    std::ptr::null(),
                    CM_NOTIFY_ACTION(0),
                    std::ptr::null(),
                    0,
                );
            }
            assert_eq!(seen.load(Ordering::Relaxed), 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_interface_arrival_and_removal_count() {
        assert!(is_arrival_or_removal(0));
        assert!(is_arrival_or_removal(1));
        for other in 2..10 {
            assert!(!is_arrival_or_removal(other));
        }
    }
}
