use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::Duration,
};

use windows_sys::{
    core::BOOL,
    Win32::{
        Foundation::{FALSE, TRUE},
        System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT},
    },
};

type Callback = Box<dyn Fn() + Send + Sync>;

static CALLBACK: OnceLock<Callback> = OnceLock::new();
static ASKED: AtomicBool = AtomicBool::new(false);

/// Calls `callback` on Ctrl+C, Ctrl+Break and when the console window is closed, instead of ending
/// the program. A second time Windows ends it as usual, in case the drive hangs. Works once per
/// process.
pub fn on_interrupt(callback: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    CALLBACK
        .set(Box::new(callback))
        .map_err(|_| io::Error::from(io::ErrorKind::AlreadyExists))?;
    // SAFETY: `handler` has the required signature and lives as long as the process.
    if unsafe { SetConsoleCtrlHandler(Some(handler), TRUE) } == FALSE {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Windows calls this on a thread of its own.
unsafe extern "system" fn handler(event: u32) -> BOOL {
    if ASKED.swap(true, Ordering::AcqRel) {
        return FALSE;
    }
    if let Some(callback) = CALLBACK.get() {
        callback();
    }
    if event == CTRL_CLOSE_EVENT {
        // The process ends as soon as this returns, or after five seconds.
        std::thread::sleep(Duration::from_secs(5));
    }
    TRUE
}
