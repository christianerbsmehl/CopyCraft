use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread::{self, JoinHandle},
    time::Duration,
};

use copycraft_drive::{Clock, Drive};

use crate::{
    engine::RipParts, rip, CancelToken, EventSink, RipJob, RipOutcome, SectorStorage, Verifier,
};

/// The parts of a rip that runs on its own thread.
pub struct OwnedParts {
    pub drive: Box<dyn Drive + Send>,
    pub clock: Box<dyn Clock + Send>,
    pub verifier: Box<dyn Verifier + Send>,
    pub sink: Box<dyn EventSink + Send>,
    pub storage: Box<dyn SectorStorage>,
}

/// Answer to a cancel request.
pub enum CancelReply {
    /// The engine has stopped; drawer and log are done.
    Stopped(Box<RipOutcome>),
    /// A command still hangs. The rip ends as soon as the drive answers; until then the drive is
    /// busy. Keep the handle to get the outcome.
    StillStopping(RipHandle),
}

pub struct RipHandle {
    cancel: CancelToken,
    outcome: Receiver<RipOutcome>,
    thread: JoinHandle<()>,
}

/// Starts a rip on a thread of its own.
pub fn spawn(job: RipJob, mut parts: OwnedParts) -> RipHandle {
    let cancel = CancelToken::default();
    let token = cancel.clone();
    let (sender, outcome) = mpsc::channel();
    let thread = thread::spawn(move || {
        let result = rip(
            &job,
            RipParts {
                drive: &mut *parts.drive,
                clock: &*parts.clock,
                verifier: &mut *parts.verifier,
                sink: &mut *parts.sink,
                cancel: &token,
                storage: parts.storage,
            },
        );
        // Nobody waits any more if the handle was dropped.
        let _ = sender.send(result);
    });
    RipHandle {
        cancel,
        outcome,
        thread,
    }
}

impl RipHandle {
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// Asks the rip to stop and waits at most `patience` for it.
    pub fn cancel(self, patience: Duration) -> CancelReply {
        self.cancel.cancel();
        match self.outcome.recv_timeout(patience) {
            Ok(outcome) => CancelReply::Stopped(Box::new(outcome)),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                CancelReply::StillStopping(self)
            }
        }
    }

    /// Waits for the end of the rip. `None` if the engine panicked.
    pub fn join(self) -> Option<RipOutcome> {
        let outcome = self.outcome.recv().ok();
        let _ = self.thread.join();
        outcome
    }
}
