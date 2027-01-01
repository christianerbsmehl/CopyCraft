use std::time::Duration;

use thiserror::Error;

/// Data phase of one command.
pub enum Data<'a> {
    None,
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Good,
    CheckCondition,
    Other(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScsiReply {
    pub status: Status,
    /// Raw sense bytes, empty unless the drive sent some.
    pub sense: Vec<u8>,
    /// Bytes that really arrived.
    pub transferred: usize,
    pub duration: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TransportError {
    #[error("the command did not finish in time")]
    Timeout,
    #[error("the drive is gone")]
    Disconnected,
    #[error("the operating system refused access to the drive")]
    AccessDenied,
    #[error("command {0:#04x} is not on the list of allowed commands")]
    Blocked(u8),
    #[error("transport error {0}")]
    Os(i32),
}

/// The narrow seam to the operating system or the simulator (kernel-spec 3.2). Implementations
/// must refuse every command that [`crate::command::check`] refuses.
pub trait ScsiTransport {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
    ) -> Result<ScsiReply, TransportError>;

    /// Largest data phase the adapter accepts, in bytes.
    fn max_transfer(&self) -> usize {
        64 * 1024
    }
}

impl<T: ScsiTransport + ?Sized> ScsiTransport for Box<T> {
    fn execute(
        &mut self,
        cdb: &[u8],
        data: Data<'_>,
        timeout: Duration,
    ) -> Result<ScsiReply, TransportError> {
        (**self).execute(cdb, data, timeout)
    }

    fn max_transfer(&self) -> usize {
        (**self).max_transfer()
    }
}
