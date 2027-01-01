//! What CopyCraft needs from Windows. The only crate of the workspace that may contain `unsafe`.

mod interrupt;
mod pass_through;

pub use interrupt::on_interrupt;
pub use pass_through::{drive_letters, WinDrive};
