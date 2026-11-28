#[cfg(any(not(windows), test))]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
pub(in crate::editor::profiler) fn wall_time() -> String {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

    let mut time = SYSTEMTIME::default();
    // GetLocalTime writes a calendar timestamp into the supplied structure.
    unsafe { GetLocalTime(&mut time) };
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        time.wHour, time.wMinute, time.wSecond, time.wMilliseconds
    )
}

#[cfg(not(windows))]
pub(in crate::editor::profiler) fn wall_time() -> String {
    let now = SystemTime::now();
    #[cfg(unix)]
    if let Some(local) = local_time(now) {
        return local;
    }
    utc_time(now)
}

#[cfg(unix)]
fn local_time(time: SystemTime) -> Option<String> {
    let duration = time.duration_since(UNIX_EPOCH).ok()?;
    let seconds = libc::time_t::try_from(duration.as_secs()).ok()?;
    let mut parts = std::mem::MaybeUninit::<libc::tm>::uninit();
    // localtime_r initializes the caller-owned result only on success.
    if unsafe { libc::localtime_r(&seconds, parts.as_mut_ptr()) }.is_null() {
        return None;
    }
    let parts = unsafe { parts.assume_init() };
    Some(format!(
        "{:02}:{:02}:{:02}.{:03}",
        parts.tm_hour,
        parts.tm_min,
        parts.tm_sec,
        duration.subsec_millis()
    ))
}

#[cfg(any(not(windows), test))]
fn utc_time(time: SystemTime) -> String {
    let millis = match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i128,
        Err(error) => -(error.duration().as_nanos().div_ceil(1_000_000) as i128),
    }
    .rem_euclid(86_400_000);
    format!(
        "{:02}:{:02}:{:02}.{:03} UTC",
        millis / 3_600_000,
        millis / 60_000 % 60,
        millis / 1_000 % 60,
        millis % 1_000
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn console_utc_fallback_labels_the_zone_and_wraps_at_midnight() {
        assert_eq!(
            utc_time(UNIX_EPOCH + Duration::from_millis(86_401_234)),
            "00:00:01.234 UTC"
        );
        assert_eq!(
            utc_time(UNIX_EPOCH - Duration::from_micros(1)),
            "23:59:59.999 UTC"
        );
    }
}
