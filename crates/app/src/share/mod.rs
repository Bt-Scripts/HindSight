mod catalog;
mod endpoint;
mod fetch;
mod store;
mod upload;
mod winhttp;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock, TryLockError};

use hindsight_core::control::{ErrorCode, SaveFailure};
use hindsight_core::library::{ShareCopies, clip_entry, scan_clips};

use crate::config::Share;
use endpoint::Endpoint;
use store::{Fingerprint, Link, LinkStore};

pub use catalog::RemoteClip;
pub use fetch::clear_leftovers;
pub use store::now_secs;
use upload::Transport;

const NOT_SET: &str = "Set share.server and share.key in the settings file to upload clips.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub url: String,
    pub expires_at: u64,
    pub reused: bool,
    pub dm_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareError {
    pub code: ErrorCode,
    pub message: String,
}

impl ShareError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UploadFailed, message)
    }
}

impl From<ShareError> for SaveFailure {
    fn from(error: ShareError) -> Self {
        SaveFailure { code: error.code, message: error.message }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareStage {
    Preparing,
    Sending(u8),
    Finishing,
}

impl ShareStage {
    fn at(sent: u64, total: u64) -> Self {
        if sent >= total {
            return Self::Finishing;
        }
        Self::Sending((u128::from(sent) * 100 / u128::from(total)) as u8)
    }
}

type Connect = dyn Fn(&Endpoint) -> Result<Box<dyn Transport>, String> + Send + Sync;

pub struct Sharer {
    settings: RwLock<Share>,
    clips_dir: RwLock<PathBuf>,
    store_path: PathBuf,
    store: Mutex<LinkStore>,
    uploading: Mutex<()>,
    copies: Arc<ShareCopies>,
    connect: Box<Connect>,
}

impl Sharer {
    pub fn new(settings: Share, clips_dir: PathBuf, store_path: PathBuf, copies: Arc<ShareCopies>) -> Self {
        let connect: Box<Connect> =
            Box::new(|endpoint| winhttp::WinHttp::new(endpoint).map(|t| Box::new(t) as Box<dyn Transport>));
        Self::with_connect(settings, clips_dir, store_path, copies, connect)
    }

    fn with_connect(
        settings: Share,
        clips_dir: PathBuf,
        store_path: PathBuf,
        copies: Arc<ShareCopies>,
        connect: Box<Connect>,
    ) -> Self {
        let store = LinkStore::load(&store_path);
        Self {
            settings: RwLock::new(settings),
            clips_dir: RwLock::new(clips_dir),
            store_path,
            store: Mutex::new(store),
            uploading: Mutex::new(()),
            copies,
            connect,
        }
    }

    pub fn configure(&self, settings: Share) {
        *self.settings.write().unwrap_or_else(PoisonError::into_inner) = settings;
    }

    pub fn set_clips_dir(&self, dir: PathBuf) {
        *self.clips_dir.write().unwrap_or_else(PoisonError::into_inner) = dir;
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.uploading.try_lock(), Err(TryLockError::WouldBlock))
    }

    pub fn latest_clip(&self) -> Result<PathBuf, ShareError> {
        let dir = self.clips_dir.read().unwrap_or_else(PoisonError::into_inner).clone();
        let clips = scan_clips(&dir).map_err(|e| ShareError::failed(format!("The clips folder could not be read: {e}")))?;
        clips
            .into_iter()
            .max_by_key(|clip| clip.created)
            .map(|clip| clip.path)
            .ok_or_else(|| ShareError::new(ErrorCode::NoClips, "There are no clips to upload yet."))
    }

    pub fn share(&self, clip: &Path, on_stage: &dyn Fn(ShareStage)) -> Result<Shared, ShareError> {
        if !clip.exists()
            && let Some(link) = self.on_server(clip)
        {
            return Ok(Shared { url: link.url, expires_at: link.expires_at, reused: true, dm_error: None });
        }
        let settings = self.settings.read().unwrap_or_else(PoisonError::into_inner).clone();
        if !settings.is_set() {
            return Err(ShareError::new(ErrorCode::NotConfigured, NOT_SET));
        }
        let endpoint = endpoint::parse(&settings.server).map_err(|e| ShareError::new(ErrorCode::NotConfigured, e))?;
        let _one_at_a_time = self.uploading.lock().unwrap_or_else(PoisonError::into_inner);
        let print = Fingerprint::of(clip).map_err(|e| ShareError::failed(format!("The clip could not be read: {e}")))?;
        if let Some(link) = self.known(clip, print) {
            return Ok(Shared { url: link.url, expires_at: link.expires_at, reused: true, dm_error: None });
        }
        on_stage(ShareStage::Preparing);
        let ready = self.copies.prepare(clip).map_err(|e| ShareError::failed(format!("The clip could not be prepared: {e}")))?;
        let transport = (self.connect)(&endpoint).map_err(ShareError::failed)?;
        let opened = File::open(&ready).and_then(|file| Ok((file.metadata()?.len(), file)));
        let (total, mut file) = opened.map_err(|e| ShareError::failed(format!("The clip could not be opened: {e}")))?;
        let name = clip.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "clip.mp4".to_string());
        tracing::info!("uploading {} ({} bytes)", ready.display(), total);
        let mut stage = ShareStage::Sending(0);
        on_stage(stage);
        let mut progress = |sent: u64| {
            let next = ShareStage::at(sent, total);
            if next != stage {
                stage = next;
                on_stage(next);
            }
        };
        let uploaded = upload::upload(transport.as_ref(), &settings.key, &name, total, &mut file, &mut progress)
            .map_err(ShareError::failed)?;
        if Fingerprint::of(clip).ok() != Some(print) {
            return Err(ShareError::failed("The clip changed while it was uploading. Upload it again."));
        }
        self.remember(clip, Link::new(uploaded.url.clone(), uploaded.expires_at, print));
        Ok(Shared { url: uploaded.url, expires_at: uploaded.expires_at, reused: false, dm_error: uploaded.dm_error })
    }

    fn known(&self, clip: &Path, print: Fingerprint) -> Option<Link> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner).get(clip, print, now_secs()).cloned()
    }

    fn remember(&self, clip: &Path, link: Link) {
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let added = store.with(clip, link, now_secs());
        let next = clip_entry(clip).map_or_else(|_| added.clone(), |entry| catalog::describe(&added, &[entry]));
        if let Err(e) = next.save(&self.store_path) {
            tracing::warn!("saving uploaded links: {e:#}");
        }
        *store = next;
    }
}

#[cfg(test)]
mod tests {
    use super::upload::Reply;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Canned(Vec<u8>);

    impl Transport for Canned {
        fn post(&self, _headers: &[(&str, String)], _body: &[u8], _sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
            Ok(Reply { status: 201, body: self.0.clone() })
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hindsight-share-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn settings() -> Share {
        Share { server: "https://portal.example.test".into(), key: "k".repeat(64) }
    }

    fn copies(dir: &Path) -> Arc<ShareCopies> {
        Arc::new(ShareCopies::new(dir.join("share")))
    }

    fn sharer(dir: &Path, connects: Arc<AtomicUsize>) -> Sharer {
        let body = br#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2099-01-01T00:00:00Z","dm":"sent"}"#.to_vec();
        let connect: Box<Connect> = Box::new(move |_| {
            connects.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Canned(body.clone())) as Box<dyn Transport>)
        });
        Sharer::with_connect(settings(), dir.to_path_buf(), dir.join("links.json"), copies(dir), connect)
    }

    #[test]
    fn uploads_once_then_reuses_the_link_until_the_file_changes() {
        let dir = temp_dir("reuse");
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"0123456789").expect("clip");
        let connects = Arc::new(AtomicUsize::new(0));
        let sharer = sharer(&dir, connects.clone());

        let first = sharer.share(&clip, &|_| {}).expect("first upload");
        assert!(!first.reused);
        assert_eq!(first.url, "https://cdn.example.test/u/a.mp4");
        let second = sharer.share(&clip, &|_| {}).expect("second share");
        assert!(second.reused);
        assert_eq!(connects.load(Ordering::SeqCst), 1);
        let saved = LinkStore::load(&dir.join("links.json"));
        let details = saved.on_server(&clip, 0).and_then(|(_, link)| link.details.clone()).expect("details saved with the upload");
        assert_eq!(details.name, "clip.mp4");

        let reopened = Sharer::with_connect(settings(), dir.clone(), dir.join("links.json"), copies(&dir), Box::new(|_| Err("offline".into())));
        assert!(reopened.share(&clip, &|_| {}).expect("remembered across restarts").reused);

        std::fs::write(&clip, b"0123456789abc").expect("trimmed clip");
        assert!(!sharer.share(&clip, &|_| {}).expect("re-upload").reused);
        assert_eq!(connects.load(Ordering::SeqCst), 2);
    }

    struct Steps(Vec<u8>);

    impl Transport for Steps {
        fn post(&self, _headers: &[(&str, String)], body: &[u8], sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
            (1..=body.len()).for_each(sent);
            Ok(Reply { status: 201, body: self.0.clone() })
        }
    }

    #[test]
    fn reports_each_whole_percent_once_and_then_finishing() {
        let dir = temp_dir("stages");
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, vec![0u8; 1_000]).expect("clip");
        let body = br#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2099-01-01T00:00:00Z","dm":"sent"}"#.to_vec();
        let connect: Box<Connect> = Box::new(move |_| Ok(Box::new(Steps(body.clone())) as Box<dyn Transport>));
        let sharer = Sharer::with_connect(settings(), dir.clone(), dir.join("links.json"), copies(&dir), connect);
        let seen = std::cell::RefCell::new(Vec::new());
        sharer.share(&clip, &|stage| seen.borrow_mut().push(stage)).expect("upload");
        let expected: Vec<ShareStage> = std::iter::once(ShareStage::Preparing)
            .chain((0..100).map(ShareStage::Sending))
            .chain(std::iter::once(ShareStage::Finishing))
            .collect();
        assert_eq!(seen.into_inner(), expected);
    }

    struct Gate {
        started: std::sync::mpsc::Sender<()>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        body: Vec<u8>,
    }

    impl Transport for Gate {
        fn post(&self, _headers: &[(&str, String)], _body: &[u8], _sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
            let _ = self.started.send(());
            let _ = self.release.lock().unwrap().recv();
            Ok(Reply { status: 201, body: self.body.clone() })
        }
    }

    #[test]
    fn reports_busy_while_an_upload_runs() {
        let dir = temp_dir("busy");
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"0123").expect("clip");
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let gate = Mutex::new(Some(Gate {
            started: started_tx,
            release: Mutex::new(release_rx),
            body: br#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2099-01-01T00:00:00Z","dm":"sent"}"#.to_vec(),
        }));
        let connect: Box<Connect> = Box::new(move |_| {
            gate.lock().unwrap().take().map(|g| Box::new(g) as Box<dyn Transport>).ok_or_else(|| "used".to_string())
        });
        let sharer = Arc::new(Sharer::with_connect(settings(), dir.clone(), dir.join("links.json"), copies(&dir), connect));
        assert!(!sharer.is_busy());
        let worker = {
            let sharer = Arc::clone(&sharer);
            let clip = clip.clone();
            std::thread::spawn(move || sharer.share(&clip, &|_| {}))
        };
        started_rx.recv().expect("upload started");
        assert!(sharer.is_busy());
        release_tx.send(()).expect("release");
        assert!(worker.join().expect("join").is_ok());
        assert!(!sharer.is_busy());
    }

    struct Rewrites(PathBuf);

    impl Transport for Rewrites {
        fn post(&self, _headers: &[(&str, String)], _body: &[u8], _sent: &mut dyn FnMut(usize)) -> Result<Reply, String> {
            std::fs::write(&self.0, b"a different, longer clip").map_err(|e| e.to_string())?;
            let body = br#"{"done":true,"url":"https://cdn.example.test/u/a.mp4","expiresAt":"2099-01-01T00:00:00Z","dm":"sent"}"#;
            Ok(Reply { status: 201, body: body.to_vec() })
        }
    }

    #[test]
    fn a_clip_that_changes_mid_upload_fails_and_is_not_remembered() {
        let dir = temp_dir("changed");
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"0123").expect("clip");
        let target = clip.clone();
        let connect: Box<Connect> = Box::new(move |_| Ok(Box::new(Rewrites(target.clone())) as Box<dyn Transport>));
        let sharer = Sharer::with_connect(settings(), dir.clone(), dir.join("links.json"), copies(&dir), connect);
        let err = sharer.share(&clip, &|_| {}).unwrap_err();
        assert_eq!(err.code, ErrorCode::UploadFailed);
        assert!(err.message.contains("changed while it was uploading"));
        assert!(!dir.join("links.json").exists());
    }

    #[test]
    fn says_what_to_set_when_sharing_is_not_configured() {
        let dir = temp_dir("unset");
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"x").expect("clip");
        let sharer = sharer(&dir, Arc::new(AtomicUsize::new(0)));
        sharer.configure(Share::default());
        let err = sharer.share(&clip, &|_| {}).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotConfigured);
        assert!(err.message.contains("share.server"));
        sharer.configure(Share { server: "http://portal.example.test".into(), key: "k".into() });
        assert_eq!(sharer.share(&clip, &|_| {}).unwrap_err().code, ErrorCode::NotConfigured);
    }

    #[test]
    fn a_missing_clip_or_an_offline_server_is_an_upload_failure() {
        let dir = temp_dir("fail");
        let sharer = sharer(&dir, Arc::new(AtomicUsize::new(0)));
        assert_eq!(sharer.share(&dir.join("gone.mp4"), &|_| {}).unwrap_err().code, ErrorCode::UploadFailed);
        let clip = dir.join("clip.mp4");
        std::fs::write(&clip, b"x").expect("clip");
        let offline = Sharer::with_connect(settings(), dir.clone(), dir.join("other.json"), copies(&dir), Box::new(|_| Err("no network".into())));
        let err = offline.share(&clip, &|_| {}).unwrap_err();
        assert_eq!(err.code, ErrorCode::UploadFailed);
        assert_eq!(err.message, "no network");
    }

    #[test]
    fn an_empty_clips_folder_has_no_latest_clip() {
        let dir = temp_dir("empty");
        let sharer = sharer(&dir, Arc::new(AtomicUsize::new(0)));
        assert_eq!(sharer.latest_clip().unwrap_err().code, ErrorCode::NoClips);
        sharer.set_clips_dir(dir.join("not-there"));
        assert_eq!(sharer.latest_clip().unwrap_err().code, ErrorCode::NoClips);
    }

    #[test]
    fn failures_become_control_failures_with_the_same_code() {
        let failure: SaveFailure = ShareError::new(ErrorCode::NoClips, "none").into();
        assert_eq!(failure.code, ErrorCode::NoClips);
        assert_eq!(failure.message, "none");
    }
}
