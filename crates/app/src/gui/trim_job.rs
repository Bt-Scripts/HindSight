use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use hindsight_core::mp4::{TrimRange, trim_clip, trimmed_path};

const HUNDRED_NS_PER_SECOND: f64 = 10_000_000.0;

pub struct TrimJob {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub replace: bool,
    done: Receiver<Result<(), String>>,
}

pub enum Poll {
    Running,
    Finished(Result<(), String>),
}

impl TrimJob {
    pub fn start(source: PathBuf, replace: bool, start_s: f64, end_s: f64) -> std::io::Result<Self> {
        let dest = if replace { source.clone() } else { trimmed_path(&source) };
        let range = TrimRange {
            start_100ns: (start_s.max(0.0) * HUNDRED_NS_PER_SECOND) as i64,
            end_100ns: (end_s.max(0.0) * HUNDRED_NS_PER_SECOND) as i64,
        };
        let (tx, done) = mpsc::channel();
        let (from, to) = (source.clone(), dest.clone());
        thread::Builder::new().name("trim".into()).spawn(move || {
            let result = trim_clip(&from, &to, range).map(|_| ()).map_err(|e| e.to_string());
            if let Err(e) = &result {
                tracing::warn!("trimming {}: {e}", from.display());
            }
            let _ = tx.send(result);
        })?;
        Ok(Self { source, dest, replace, done })
    }

    pub fn poll(&self) -> Poll {
        match self.done.try_recv() {
            Ok(result) => Poll::Finished(result),
            Err(TryRecvError::Empty) => Poll::Running,
            Err(TryRecvError::Disconnected) => Poll::Finished(Err("the trim stopped unexpectedly".into())),
        }
    }
}
