use std::fs::{File, FileTimes};
use std::io::{Read, Write};
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::time::{Duration, UNIX_EPOCH};

use super::store::{Fingerprint, Link, now_secs};
use super::winhttp::WinHttp;
use super::{Sharer, endpoint};

const PART_SUFFIX: &str = ".hindsight-download";
const SPARE_BYTES: u64 = 64 * 1024 * 1024;
const GONE: &str = "This clip is no longer on the server.";

impl Sharer {
    pub fn fetch(&self, clip: &Path, on_percent: &dyn Fn(u8)) -> Result<(), String> {
        if clip.exists() {
            return Ok(());
        }
        let link = self.on_server(clip).ok_or_else(|| GONE.to_string())?;
        let address = endpoint::parse_link(&link.url)?;
        let part = part_path(clip)?;
        if let Some(dir) = clip.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("The clips folder could not be created: {e}"))?;
        }
        let saved = download(&address, &part, size_limit(link.bytes), on_percent).and_then(|()| put_in_place(&part, clip, &link));
        if saved.is_err() {
            discard(&part);
        }
        let print = saved?;
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let next = store.moved(clip, Link { bytes: print.bytes, modified: print.modified, hidden: false, ..link }, now_secs());
        if let Err(e) = next.save(&self.store_path) {
            tracing::warn!("saving the downloaded clip's link: {e:#}");
        }
        *store = next;
        Ok(())
    }

    pub(super) fn on_server(&self, clip: &Path) -> Option<Link> {
        let store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        store.on_server(clip, now_secs()).map(|(_, link)| link.clone())
    }
}

pub fn clear_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(PART_SUFFIX))
        .for_each(|entry| discard(&entry.path()));
}

fn discard(part: &Path) {
    if let Err(e) = std::fs::remove_file(part)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("removing {}: {e}", part.display());
    }
}

fn part_path(clip: &Path) -> Result<PathBuf, String> {
    let name = clip.file_name().ok_or_else(|| "The clip has no file name.".to_string())?;
    Ok(clip.with_file_name(format!("{}{PART_SUFFIX}", name.to_string_lossy())))
}

fn size_limit(recorded: u64) -> u64 {
    recorded.saturating_add(recorded / 4).saturating_add(SPARE_BYTES)
}

fn download(address: &endpoint::Endpoint, part: &Path, limit: u64, on_percent: &dyn Fn(u8)) -> Result<(), String> {
    let client = WinHttp::new(address)?;
    let mut file = File::create(part).map_err(write_failed)?;
    let mut shown = None;
    client.get(limit, &mut |bytes, received, total| {
        file.write_all(bytes).map_err(write_failed)?;
        let percent = total.filter(|t| *t > 0).map(|t| (u128::from(received) * 100 / u128::from(t)).min(100) as u8);
        if percent.is_some() && percent != shown {
            shown = percent;
            percent.into_iter().for_each(on_percent);
        }
        Ok(())
    })?;
    file.sync_all().map_err(write_failed)
}

fn write_failed(error: std::io::Error) -> String {
    format!("The clip could not be saved: {error}")
}

fn put_in_place(part: &Path, clip: &Path, link: &Link) -> Result<Fingerprint, String> {
    if !is_mp4(part) {
        return Err("The server sent back something that is not a clip.".to_string());
    }
    let modified = UNIX_EPOCH + Duration::from_secs(link.modified);
    let created = UNIX_EPOCH + Duration::from_secs(link.details.as_ref().map_or(link.modified, |d| d.created));
    let times = FileTimes::new().set_modified(modified).set_created(created);
    File::options().write(true).open(part).and_then(|file| file.set_times(times)).map_err(write_failed)?;
    let print = Fingerprint::of(part).map_err(write_failed)?;
    if clip.exists() {
        return Err("A clip with this name is already in the folder.".to_string());
    }
    std::fs::rename(part, clip).map_err(write_failed)?;
    Ok(print)
}

fn is_mp4(path: &Path) -> bool {
    let mut head = [0u8; 8];
    File::open(path).and_then(|mut file| file.read_exact(&mut head)).is_ok() && &head[4..] == b"ftyp"
}

#[cfg(test)]
mod tests {
    use super::super::store::LinkStore;
    use super::*;
    use crate::config::Share;
    use hindsight_core::library::ShareCopies;
    use std::cell::RefCell;
    use std::net::TcpListener;
    use std::sync::Arc;

    const NAME: &str = "Hindsight 2026-12-15 20-58-24 (10m).mp4";
    const MODIFIED: u64 = 1_765_713_600;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("hindsight-fetch-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn clip_bytes() -> Vec<u8> {
        let mut bytes = b"\0\0\0\x20ftypisom".to_vec();
        bytes.resize(200_000, 7);
        bytes
    }

    fn serve(status: &str, length: usize, body: Vec<u8>) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/u/a.mp4", listener.local_addr().unwrap().port());
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..read]);
            }
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
            String::from_utf8_lossy(&request).into_owned()
        });
        (url, server)
    }

    fn sharer(dir: &Path, url: String) -> Sharer {
        let link = Link::new(url, now_secs() + 86_400, Fingerprint { bytes: 99, modified: MODIFIED });
        LinkStore::default().with(&dir.join(NAME), link, 0).save(&dir.join("links.json")).expect("save");
        let settings = Share { server: "https://portal.example.test".into(), key: "secret-key".into() };
        Sharer::new(settings, dir.to_path_buf(), dir.join("links.json"), Arc::new(ShareCopies::new(dir.join("share"))))
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn brings_a_deleted_clip_back_with_its_date_and_link() {
        let dir = temp_dir("back");
        let (url, server) = serve("200 OK", clip_bytes().len(), clip_bytes());
        let sharer = sharer(&dir, url.clone());
        let clip = dir.join(NAME);
        let seen = RefCell::new(Vec::new());
        sharer.fetch(&clip, &|percent| seen.borrow_mut().push(percent)).expect("fetch");

        assert_eq!(std::fs::read(&clip).unwrap(), clip_bytes());
        assert_eq!(files(&dir), [NAME, "links.json"]);
        let meta = std::fs::metadata(&clip).unwrap();
        assert_eq!(meta.modified().unwrap(), UNIX_EPOCH + Duration::from_secs(MODIFIED));
        assert_eq!(meta.created().unwrap(), UNIX_EPOCH + Duration::from_secs(MODIFIED));
        assert_eq!(seen.borrow().last(), Some(&100));
        assert!(seen.borrow().is_sorted_by(|a, b| a < b));
        assert!(!server.join().unwrap().to_lowercase().contains("authorization"));

        let shared = sharer.share(&clip, &|_| {}).expect("link still known");
        assert!(shared.reused);
        assert_eq!(shared.url, url);
    }

    #[test]
    fn a_clip_only_on_the_server_can_still_be_linked() {
        let dir = temp_dir("link");
        let sharer = sharer(&dir, "https://cdn.example.test/u/a.mp4".into());
        let shared = sharer.share(&dir.join(NAME), &|_| {}).expect("link");
        assert!(shared.reused);
        assert_eq!(shared.url, "https://cdn.example.test/u/a.mp4");
    }

    #[test]
    fn a_failed_download_says_why_and_leaves_nothing_behind() {
        let cases = [
            ("404 Not Found", 4, b"gone".to_vec(), "no longer on the server"),
            ("500 Oops", 4, b"oops".to_vec(), "answered 500"),
            ("302 Found", 0, Vec::new(), "answered 302"),
            ("200 OK", 15, b"<html>no</html>".to_vec(), "not a clip"),
            ("200 OK", 400_000, clip_bytes(), "download"),
            ("200 OK", 100_000_000, clip_bytes(), "far more"),
        ];
        for (at, (status, length, body, expected)) in cases.into_iter().enumerate() {
            let dir = temp_dir(&format!("fail-{at}"));
            let (url, server) = serve(status, length, body);
            let err = sharer(&dir, url).fetch(&dir.join(NAME), &|_| {}).unwrap_err();
            assert!(err.to_lowercase().contains(expected), "{status}: {err} should mention {expected}");
            assert_eq!(files(&dir), ["links.json"], "{status}");
            server.join().unwrap();
        }
    }

    #[test]
    fn a_download_is_cut_off_at_its_limit_even_without_a_stated_size() {
        let dir = temp_dir("endless");
        let (url, server) = serve("200 OK\r\nTransfer-Encoding: chunked", 0, {
            let mut body = format!("{:x}\r\n", clip_bytes().len()).into_bytes();
            body.extend(clip_bytes());
            body.extend(b"\r\n0\r\n\r\n");
            body
        });
        let address = endpoint::parse_link(&url).unwrap();
        let err = download(&address, &dir.join("part"), 1_000, &|_| {}).unwrap_err();
        assert!(err.contains("far more"), "{err}");
        server.join().unwrap();
    }

    #[test]
    fn an_unknown_clip_is_not_on_the_server() {
        let dir = temp_dir("unknown");
        let sharer = sharer(&dir, "https://cdn.example.test/u/a.mp4".into());
        assert_eq!(sharer.fetch(&dir.join("other.mp4"), &|_| {}).unwrap_err(), GONE);
    }

    #[test]
    fn only_unfinished_downloads_are_cleared() {
        let dir = temp_dir("leftovers");
        std::fs::write(part_path(&dir.join(NAME)).unwrap(), b"half").unwrap();
        std::fs::write(dir.join("keep.mp4"), b"clip").unwrap();
        clear_leftovers(&dir);
        assert_eq!(files(&dir), ["keep.mp4"]);
    }
}
