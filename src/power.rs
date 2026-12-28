//! macOS power management: the lid-sleep switch, sleep assertions, lid state,
//! battery and thermal pressure.
//!
//! The lid-sleep switch is IOPMrootDomain user-client selector 12
//! (kPMSetClamshellSleepState). It is a single global flag in the kernel: it
//! does not reset when the process that set it exits, only when something sets
//! it back or the Mac reboots. `session.rs` sets it back, and
//! its top comment lists every case.

use std::ffi::{c_char, c_void, CString};

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{kCFAllocatorDefault, CFAllocatorRef, CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};

type IoObject = u32;
type IoConnect = u32;
type KernReturn = i32;

const KERN_SUCCESS: KernReturn = 0;
const K_PM_SET_CLAMSHELL_SLEEP_STATE: u32 = 12;
const K_IOPM_ASSERTION_LEVEL_ON: u32 = 255;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> IoObject;
    fn IOServiceOpen(service: IoObject, owning_task: u32, kind: u32, connect: *mut IoConnect) -> KernReturn;
    fn IOServiceClose(connect: IoConnect) -> KernReturn;
    fn IOObjectRelease(object: IoObject) -> KernReturn;
    fn IOConnectCallScalarMethod(
        connection: IoConnect,
        selector: u32,
        input: *const u64,
        input_count: u32,
        output: *mut u64,
        output_count: *mut u32,
    ) -> KernReturn;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CFStringRef,
        allocator: CFAllocatorRef,
        options: u32,
    ) -> CFTypeRef;
    fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> KernReturn;
    fn IOPMAssertionCreateWithProperties(properties: CFDictionaryRef, id: *mut u32) -> KernReturn;
    fn IOPMAssertionRelease(id: u32) -> KernReturn;
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
    fn IOPSGetPowerSourceDescription(blob: CFTypeRef, source: CFTypeRef) -> CFDictionaryRef;
}

extern "C" {
    static mach_task_self_: u32;
    fn notify_register_check(name: *const c_char, token: *mut i32) -> u32;
    fn notify_get_state(token: i32, state: *mut u64) -> u32;
}

/// Owned handle to IOPMrootDomain, released on drop.
struct RootDomain(IoObject);

impl RootDomain {
    fn get() -> Result<Self, String> {
        let name = CString::new("IOPMrootDomain").unwrap();
        // Port 0 is kIOMainPortDefault.
        let service = unsafe { IOServiceGetMatchingService(0, IOServiceMatching(name.as_ptr())) };
        if service == 0 {
            return Err("IOPMrootDomain not found".into());
        }
        Ok(Self(service))
    }

    fn bool_property(&self, key: &str) -> Option<bool> {
        let key = CFString::new(key);
        let value = unsafe {
            IORegistryEntryCreateCFProperty(self.0, key.as_concrete_TypeRef(), kCFAllocatorDefault, 0)
        };
        if value.is_null() {
            return None;
        }
        let value = unsafe { CFType::wrap_under_create_rule(value) };
        value.downcast::<CFBoolean>().map(bool::from)
    }
}

impl Drop for RootDomain {
    fn drop(&mut self) {
        unsafe { IOObjectRelease(self.0) };
    }
}

/// Turn "sleep when the lid closes" off (`disabled = true`) or back on.
pub fn set_lid_sleep_disabled(disabled: bool) -> Result<(), String> {
    let root = RootDomain::get()?;
    let mut connect: IoConnect = 0;
    let kr = unsafe { IOServiceOpen(root.0, mach_task_self_, 0, &mut connect) };
    if kr != KERN_SUCCESS {
        return Err(format!("IOServiceOpen failed: {kr:#x}"));
    }
    let input: u64 = disabled.into();
    let kr = unsafe {
        IOConnectCallScalarMethod(
            connect,
            K_PM_SET_CLAMSHELL_SLEEP_STATE,
            &input,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    unsafe { IOServiceClose(connect) };
    if kr != KERN_SUCCESS {
        return Err(format!("setting lid sleep failed: {kr:#x}"));
    }
    Ok(())
}

pub fn lid_closed() -> Option<bool> {
    RootDomain::get().ok()?.bool_property("AppleClamshellState")
}

/// Holds a PreventUserIdleSystemSleep assertion until dropped, so idle sleep
/// does not kick in while the lid is closed.
pub struct IdleSleepAssertion(u32);

impl IdleSleepAssertion {
    pub fn take() -> Result<Self, String> {
        let kind = CFString::from_static_string("PreventUserIdleSystemSleep");
        let name = CFString::from_static_string("lidawake: running with the lid closed");
        let mut id = 0;
        let kr = unsafe {
            IOPMAssertionCreateWithName(
                kind.as_concrete_TypeRef(),
                K_IOPM_ASSERTION_LEVEL_ON,
                name.as_concrete_TypeRef(),
                &mut id,
            )
        };
        if kr != KERN_SUCCESS {
            return Err(format!("sleep assertion failed: {kr:#x}"));
        }
        Ok(Self(id))
    }
}

impl Drop for IdleSleepAssertion {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

/// Holds a PreventSystemSleep assertion that also covers battery power and
/// a shut lid, released on drop. The lid-sleep switch alone is not enough:
/// when a docked Mac is unplugged with the lid shut, macOS turns the external
/// displays off, drops into dark wake and sleeps a few seconds later with
/// reason "Clamshell Sleep" in the pmset log. So this is taken before the
/// switch is flipped. `SensorsActive` is a key powerd reads. Adding
/// `AppliesToLimitedPower` gets the assertion refused with
/// kIOReturnNotPrivileged, so it is left out. powerd drops the assertion
/// automatically if this process dies.
pub struct PowerTransitionAssertion(u32);

impl PowerTransitionAssertion {
    pub fn take() -> Result<Self, String> {
        let key = |k: &'static str| CFString::from_static_string(k);
        let props = CFDictionary::from_CFType_pairs(&[
            (key("AssertType"), CFString::from_static_string("PreventSystemSleep").as_CFType()),
            (key("AssertName"), CFString::from_static_string("lidawake: staying awake with the lid closed").as_CFType()),
            (key("AssertLevel"), CFNumber::from(K_IOPM_ASSERTION_LEVEL_ON as i32).as_CFType()),
            (key("SensorsActive"), CFBoolean::true_value().as_CFType()),
        ]);
        let mut id = 0;
        let kr = unsafe { IOPMAssertionCreateWithProperties(props.as_concrete_TypeRef(), &mut id) };
        if kr != KERN_SUCCESS {
            return Err(format!("power transition assertion failed: {kr:#x}"));
        }
        Ok(Self(id))
    }
}

impl Drop for PowerTransitionAssertion {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

pub struct Battery {
    pub percent: i64,
    pub on_battery: bool,
}

/// Internal battery charge and whether the Mac is running off it. None on
/// machines without a battery.
pub fn battery() -> Option<Battery> {
    unsafe {
        let blob = IOPSCopyPowerSourcesInfo();
        if blob.is_null() {
            return None;
        }
        let blob = CFType::wrap_under_create_rule(blob);
        let list = IOPSCopyPowerSourcesList(blob.as_CFTypeRef());
        if list.is_null() {
            return None;
        }
        let list: CFArray<CFType> = CFArray::wrap_under_create_rule(list);
        for source in list.iter() {
            let desc = IOPSGetPowerSourceDescription(blob.as_CFTypeRef(), source.as_CFTypeRef());
            if desc.is_null() {
                continue;
            }
            let desc: CFDictionary<CFString, CFType> = CFDictionary::wrap_under_get_rule(desc);
            let number = |key: &'static str| {
                desc.find(&CFString::from_static_string(key))
                    .and_then(|v| v.downcast::<CFNumber>())
                    .and_then(|n| n.to_i64())
            };
            let (Some(current), Some(max)) = (number("Current Capacity"), number("Max Capacity")) else {
                continue;
            };
            let state = desc
                .find(&CFString::from_static_string("Power Source State"))
                .and_then(|v| v.downcast::<CFString>())
                .map(|s| s.to_string());
            return Some(Battery {
                percent: if max > 0 { current * 100 / max } else { current },
                on_battery: state.as_deref() == Some("Battery Power"),
            });
        }
        None
    }
}

/// System thermal pressure: 0 nominal, 1 moderate, 2 heavy, 3 trapping,
/// 4 sleeping. Same signal ProcessInfo.thermalState is built on.
///
/// The libnotify token is registered once and reused: registering on every
/// call leaks a registration each time, and after a few thousand reads
/// libnotify traps and kills the app.
pub fn thermal_pressure() -> Option<u64> {
    static TOKEN: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    let token = (*TOKEN.get_or_init(|| {
        let name = CString::new("com.apple.system.thermalpressurelevel").unwrap();
        let mut token = 0;
        let ok = unsafe { notify_register_check(name.as_ptr(), &mut token) } == 0;
        ok.then_some(token)
    }))?;
    let mut state = 0;
    if unsafe { notify_get_state(token, &mut state) } != 0 {
        return None;
    }
    Some(state)
}

pub fn thermal_label(level: u64) -> &'static str {
    match level {
        0 => "nominal",
        1 => "moderate",
        2 => "heavy",
        3 => "trapping",
        _ => "critical",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The armed loop reads thermal pressure twice a second, so a few hours
    /// armed is tens of thousands of reads. Each one must not leak a
    /// libnotify registration, or libnotify ends up killing the app.
    #[test]
    fn thermal_pressure_survives_many_reads() {
        for _ in 0..50_000 {
            assert!(thermal_pressure().is_some());
        }
    }
}
