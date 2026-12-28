pub mod aac;
mod bits;
mod boxes;
#[cfg(test)]
mod e2e_tests;
pub mod error;
#[cfg(test)]
mod fixtures;
pub mod h264;
mod head;
mod join;
#[cfg(test)]
mod join_e2e_tests;
pub mod mixdown;
#[cfg(test)]
mod mixdown_tests;
mod moov;
pub mod plan;
pub mod read;
mod sample_entry;
mod stbl;
mod tables;
#[cfg(test)]
mod testkit;
mod timing;
pub mod trim;
#[cfg(test)]
mod trim_tests;
pub mod writer;

pub use error::Mp4Error;
pub use mixdown::mix_clip;
pub use plan::ClipPlan;
pub use trim::{TrimRange, trim_clip, trimmed_path};
pub use writer::{ClipStats, write_clip};
