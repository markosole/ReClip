//! A per-session high-resolution Windows waitable timer, interruptible by controller requests.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use ::windows::Win32::Foundation::{HANDLE, WAIT_FAILED};
use ::windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SetEvent, SetWaitableTimerEx, TIMER_ALL_ACCESS, WaitForMultipleObjects,
};
use ::windows::core::PCWSTR;

#[derive(Debug)]
pub(super) struct RecordingWake {
    event: OwnedHandle,
    timer: OwnedHandle,
}

impl RecordingWake {
    pub(super) fn new() -> Option<Self> {
        // SAFETY: both handles are unnamed and not shared with another process; successful
        // creation transfers their exclusive CloseHandle responsibility to OwnedHandle.
        unsafe {
            let event = CreateEventW(None, false, false, PCWSTR::null()).ok()?;
            let event = OwnedHandle::from_raw_handle(event.0);
            let timer = CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
            .ok()?;
            Some(Self {
                event,
                timer: OwnedHandle::from_raw_handle(timer.0),
            })
        }
    }

    pub(super) fn signal(&self) {
        // SAFETY: the auto-reset event stays owned through the signal and wakes one waiter.
        let _ = unsafe { SetEvent(HANDLE(self.event.as_raw_handle())) };
    }

    pub(super) fn wait(&self, duration: Duration) -> bool {
        let relative_ticks = -i64::try_from(duration.as_nanos().div_ceil(100))
            .unwrap_or(i64::MAX)
            .max(1);
        let timer = HANDLE(self.timer.as_raw_handle());
        // SAFETY: only the recording thread sets/waits on the timer. Both handles and the time
        // value remain valid throughout the calls. A negative due time is relative, in 100 ns.
        unsafe {
            SetWaitableTimerEx(timer, &raw const relative_ticks, 0, None, None, None, 0).is_ok()
                && WaitForMultipleObjects(
                    &[HANDLE(self.event.as_raw_handle()), timer],
                    false,
                    INFINITE,
                ) != WAIT_FAILED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_command_interrupts_a_long_recording_deadline() {
        let Some(wake) = RecordingWake::new() else {
            return; // The production path falls back to a condition variable on older systems.
        };
        wake.signal();
        let started = std::time::Instant::now();
        assert!(wake.wait(Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
