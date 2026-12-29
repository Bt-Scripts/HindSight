mod clipboard;
mod error;
mod fileops;
#[cfg(test)]
mod fixtures;
mod frame_grab;
mod level_cache;
mod level_decode;
mod levels;
mod player;
mod player_window;
mod probe;
#[cfg(test)]
mod probe_tests;
mod scan;
mod share_copy;
mod thumb_cache;
#[cfg(test)]
mod thumb_cache_tests;
mod thumb_key;
mod thumb_queue;
mod watcher;
mod wic;
mod win;

pub use clipboard::{copy_file_to_clipboard, dropfiles_bytes};
pub use error::{LibraryError, LibraryResult};
pub use fileops::{delete_to_recycle_bin, reveal_in_explorer};
pub use level_cache::{LevelCache, LevelsReady};
pub use level_decode::decode_levels;
pub use levels::{FLOOR_DB, LevelMap, Peak, PeakAccumulator, SLOT_MS, TrackLevels, db_of, level_of};
pub use player::{Player, PlayerEvent};
pub use probe::{Mp4Info, TrackInfo, probe_file, probe_reader};
pub use scan::{ClipEntry, clip_entry, is_clip_name, scan_clips, sort_newest_first};
pub use share_copy::ShareCopies;
pub use thumb_cache::{RemoteThumb, ThumbnailCache, ThumbnailReady};
pub use thumb_key::{THUMB_HEIGHT, THUMB_WIDTH, cache_key, key_for_file};
pub use thumb_queue::Thumbnail;
pub use watcher::{ClipWatcher, LibraryEvent};
