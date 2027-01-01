//! FLAC and WAV files that are complete and read back before they get their names.

mod cover;
mod file;
mod flac;
mod output;
mod wav;

pub use cover::{Cover, CoverError};
pub use file::{Encoder, PendingFile, Saved, Tag};
pub use output::{
    prepare, remove_provisional, save_texts, Format, NewFolders, OutputError, Overwrite, Prepared,
    Target,
};
