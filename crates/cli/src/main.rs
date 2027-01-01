use std::{io, process::ExitCode};

use copycraft_cli::{may_ask, run, Exit, Hardware, Io};
use copycraft_drive::ScsiTransport;
use copycraft_rip::{CancelToken, NoVerifier, Verifier};
use copycraft_session::online;

struct Computer;

#[cfg(windows)]
impl Hardware for Computer {
    fn letters(&self) -> Vec<char> {
        copycraft_scsi_win::drive_letters()
    }

    fn open(&self, letter: char) -> io::Result<Box<dyn ScsiTransport>> {
        Ok(Box::new(copycraft_scsi_win::WinDrive::open(letter)?))
    }
}

/// Only simulated drives there.
#[cfg(not(windows))]
impl Hardware for Computer {
    fn letters(&self) -> Vec<char> {
        Vec::new()
    }

    fn open(&self, _: char) -> io::Result<Box<dyn ScsiTransport>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

fn main() -> ExitCode {
    let cancel = CancelToken::default();
    #[cfg(windows)]
    {
        let token = cancel.clone();
        // Without it Ctrl+C still ends the program, only less tidily.
        let _ = copycraft_scsi_win::on_interrupt(move || token.cancel());
    }
    let args: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect();
    let library = copycraft_library::default_path();
    let exit = match args {
        Ok(args) => {
            let mut verifier: Box<dyn Verifier> = if may_ask(&args) {
                Box::new(online(library.as_deref()))
            } else {
                Box::new(NoVerifier)
            };
            run(
                &args,
                Io {
                    out: &mut io::stdout().lock(),
                    err: &mut io::stderr().lock(),
                    cancel: &cancel,
                    hardware: &Computer,
                    verifier: &mut *verifier,
                    library: library.as_deref(),
                },
            )
        }
        Err(arg) => {
            eprintln!("copycraft: not valid Unicode: {}", arg.to_string_lossy());
            Exit::Usage
        }
    };
    ExitCode::from(exit as u8)
}
