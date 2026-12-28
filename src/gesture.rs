//! Option + close lid: arm for one close by holding Option while shutting the
//! lid.
//!
//! Holding Option is checked through CGEventSourceFlagsState, which reads the
//! current modifier state without any permission prompt. The hinge sensor
//! (Apple HID device "las", usage page 0x20, usage 0x8A) is only read while
//! Option is down. Because Option is also how æ, ø and å get typed, it only
//! fires when, during one Option hold, the lid has been seen above
//! `ARM_BELOW_DEGREES` and then drops below it, i.e. the lid is actually
//! swinging shut. Arming has to win the race against the latch: once the lid
//! is fully shut with lid sleep on, macOS sleeps straight away.

use std::ffi::c_void;
use std::thread::sleep;
use std::time::Duration;

use core_foundation::base::{kCFAllocatorDefault, CFAllocatorRef, TCFType};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;

/// Lid angle at which a closing lid with Option held arms the session.
pub const ARM_BELOW_DEGREES: u16 = 50;
const IDLE_POLL: Duration = Duration::from_millis(100);
const HELD_POLL: Duration = Duration::from_millis(15);

const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM: i32 = 1;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
const K_IOHID_REPORT_TYPE_FEATURE: u32 = 2;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDManagerCreate(allocator: CFAllocatorRef, options: u32) -> *mut c_void;
    fn IOHIDManagerSetDeviceMatching(manager: *mut c_void, matching: CFDictionaryRef);
    fn IOHIDManagerCopyDevices(manager: *mut c_void) -> *const c_void;
    fn IOHIDDeviceOpen(device: *mut c_void, options: u32) -> i32;
    fn IOHIDDeviceGetReport(
        device: *mut c_void,
        report_type: u32,
        report_id: isize,
        report: *mut u8,
        length: *mut isize,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFSetGetCount(set: *const c_void) -> isize;
    fn CFSetGetValues(set: *const c_void, values: *mut *const c_void);
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

pub fn option_held() -> bool {
    unsafe { CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM) & K_CG_EVENT_FLAG_MASK_ALTERNATE != 0 }
}

/// An opened handle to the hinge sensor.
pub struct LidAngleSensor {
    device: *mut c_void,
}

// The device is only ever used from the thread that owns the sensor.
unsafe impl Send for LidAngleSensor {}

impl LidAngleSensor {
    /// None on Macs without the sensor (older or non-MacBook models).
    pub fn open() -> Option<Self> {
        unsafe {
            let manager = IOHIDManagerCreate(kCFAllocatorDefault, 0);
            if manager.is_null() {
                return None;
            }
            let key = |k: &'static str| CFString::from_static_string(k);
            let matching = CFDictionary::from_CFType_pairs(&[
                (key("VendorID"), CFNumber::from(0x05AC)),
                (key("ProductID"), CFNumber::from(0x8104)),
                (key("PrimaryUsagePage"), CFNumber::from(0x20)),
                (key("PrimaryUsage"), CFNumber::from(0x8A)),
            ]);
            IOHIDManagerSetDeviceMatching(manager, matching.as_concrete_TypeRef());
            let set = IOHIDManagerCopyDevices(manager);
            let mut found = None;
            if !set.is_null() {
                let count = CFSetGetCount(set);
                let mut devices = vec![std::ptr::null(); count as usize];
                CFSetGetValues(set, devices.as_mut_ptr());
                for device in devices {
                    let device = device as *mut c_void;
                    if IOHIDDeviceOpen(device, 0) == 0 {
                        CFRetain(device);
                        let sensor = Self { device };
                        if sensor.degrees().is_some() {
                            found = Some(sensor);
                            break;
                        }
                    }
                }
                CFRelease(set);
            }
            CFRelease(manager);
            found
        }
    }

    /// Hinge angle in degrees: 0 shut, around 100-130 when in use. A fully
    /// shut lid can read just under 360 (358 observed), so anything past 180
    /// counts as shut.
    pub fn degrees(&self) -> Option<u16> {
        let mut report = [0u8; 8];
        let mut len = report.len() as isize;
        let kr = unsafe {
            IOHIDDeviceGetReport(self.device, K_IOHID_REPORT_TYPE_FEATURE, 1, report.as_mut_ptr(), &mut len)
        };
        (kr == 0 && len >= 3).then(|| match u16::from_le_bytes([report[1], report[2]]) {
            d if d > 180 => 0,
            d => d,
        })
    }
}

impl Drop for LidAngleSensor {
    fn drop(&mut self) {
        unsafe { CFRelease(self.device) };
    }
}

/// Whether this Mac has a hinge sensor that can be read, so Option + close works.
pub fn supported() -> bool {
    LidAngleSensor::open().is_some()
}

/// Blocks forever, calling `on_gesture` each time the lid is shut with Option
/// held. Returns immediately if this Mac has no hinge sensor.
pub fn watch(mut on_gesture: impl FnMut()) {
    let Some(sensor) = LidAngleSensor::open() else { return };
    loop {
        if !option_held() {
            sleep(IDLE_POLL);
            continue;
        }
        // One Option hold: wait to see the lid open, then closing past the
        // threshold. Fires at most once per hold.
        let mut seen_open = false;
        while option_held() {
            match sensor.degrees() {
                Some(d) if d >= ARM_BELOW_DEGREES => seen_open = true,
                Some(_) if seen_open => {
                    on_gesture();
                    while option_held() {
                        sleep(IDLE_POLL);
                    }
                    break;
                }
                _ => {}
            }
            sleep(HELD_POLL);
        }
    }
}
