//! Sends a real console event to a copy of this test program.

use std::{
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use windows_sys::Win32::System::{
    Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT},
    Threading::CREATE_NEW_PROCESS_GROUP,
};

const CHILD: &str = "COPYCRAFT_TEST_INTERRUPT";
const STOPPED: i32 = 42;

#[test]
fn an_interrupt_reaches_the_program_instead_of_ending_it() {
    if std::env::var_os(CHILD).is_some() {
        let (sender, asked) = mpsc::channel();
        copycraft_scsi_win::on_interrupt(move || sender.send(()).unwrap()).unwrap();
        assert!(copycraft_scsi_win::on_interrupt(|| ()).is_err());
        eprintln!("ready");
        asked.recv_timeout(Duration::from_secs(30)).unwrap();
        std::process::exit(STOPPED);
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .creation_flags(CREATE_NEW_PROCESS_GROUP)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap() == "ready"));
    // SAFETY: no pointers; the group is the one of the child just started and still held.
    let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) };
    if sent == 0 {
        // Without a console, as in some services, there are no such events either.
        let _ = child.kill();
        let _ = child.wait();
        eprintln!("skipped: {}", std::io::Error::last_os_error());
        return;
    }
    assert_eq!(child.wait().unwrap().code(), Some(STOPPED));
}
