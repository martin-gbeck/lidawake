//! Display detection through CoreGraphics.

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayIsBuiltin(display: u32) -> u32;
}

/// Number of online displays that are not the built-in panel.
pub fn external_count() -> usize {
    let mut ids = [0u32; 16];
    let mut count = 0;
    let err = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        return 0;
    }
    ids[..count as usize]
        .iter()
        .filter(|&&id| unsafe { CGDisplayIsBuiltin(id) } == 0)
        .count()
}

/// Turn every display off now. Used when the lid closes with no external
/// display, since with lid sleep disabled the built-in panel would otherwise
/// stay lit under the lid. If "require password after sleep" is on, this also
/// locks the screen.
pub fn sleep_now() {
    let _ = std::process::Command::new("/usr/bin/pmset").arg("displaysleepnow").status();
}
