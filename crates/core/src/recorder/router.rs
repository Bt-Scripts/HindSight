use std::collections::VecDeque;

use crate::buffer::index::VideoFormat;

pub const AUDIO_QUEUE_CAPACITY: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoSample {
    pub epoch: u32,
    pub pts: i64,
    pub duration: u32,
    pub keyframe: bool,
    pub data: Vec<u8>,
    pub format: Option<VideoFormat>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSample {
    pub track: u8,
    pub pts: i64,
    pub duration: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Seal,
    Open {
        epoch: u32,
        seq: u64,
        video: VideoFormat,
    },
    Video(VideoSample),
    Audio(AudioSample),
}

#[derive(Debug)]
pub struct AudioQueue {
    items: VecDeque<AudioSample>,
    capacity: usize,
    dropped: u64,
}

impl AudioQueue {
    pub fn with_capacity(capacity: usize) -> AudioQueue {
        AudioQueue {
            items: VecDeque::new(),
            capacity: capacity.max(1),
            dropped: 0,
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[cfg(test)]
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn push(&mut self, sample: AudioSample) {
        if self.items.len() >= self.capacity {
            self.items.pop_front();
            self.dropped += 1;
        }
        self.items.push_back(sample);
    }

    pub fn take_ready(&mut self, watermark: i64) -> Vec<AudioSample> {
        self.take_where(|s| s.pts <= watermark)
    }

    pub fn take_before(&mut self, boundary: i64) -> Vec<AudioSample> {
        self.take_where(|s| s.pts < boundary)
    }

    pub fn discard_before(&mut self, boundary: i64) -> usize {
        let discarded = self.take_before(boundary).len();
        self.dropped += discarded as u64;
        discarded
    }

    pub fn clear(&mut self) -> usize {
        let cleared = self.items.len();
        self.dropped += cleared as u64;
        self.items.clear();
        cleared
    }

    fn take_where(&mut self, ready: impl Fn(&AudioSample) -> bool) -> Vec<AudioSample> {
        if !self.items.iter().any(&ready) {
            return Vec::new();
        }
        let (taken, kept): (Vec<_>, Vec<_>) = self.items.drain(..).partition(|s| ready(s));
        self.items = kept.into();
        taken
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenChunk {
    pub epoch: u32,
    pub seq: u64,
}

#[derive(Debug)]
pub struct Router {
    queue: AudioQueue,
    open: Option<OpenChunk>,
    next_seq: u64,
    latest_video: Option<i64>,
    format: Option<(u32, VideoFormat)>,
    dropped_video: u64,
}

impl Router {
    pub fn new(first_seq: u64) -> Router {
        Router {
            queue: AudioQueue::with_capacity(AUDIO_QUEUE_CAPACITY),
            open: None,
            next_seq: first_seq,
            latest_video: None,
            format: None,
            dropped_video: 0,
        }
    }

    #[cfg(test)]
    pub fn open_chunk(&self) -> Option<OpenChunk> {
        self.open
    }

    #[cfg(test)]
    pub fn queued_audio(&self) -> usize {
        self.queue.len()
    }

    #[cfg(test)]
    pub fn dropped_video(&self) -> u64 {
        self.dropped_video
    }

    #[cfg(test)]
    pub fn dropped_audio(&self) -> u64 {
        self.queue.dropped()
    }

    pub fn on_video(&mut self, sample: VideoSample) -> Vec<Action> {
        if sample.keyframe {
            self.on_keyframe(sample)
        } else {
            self.on_delta(sample)
        }
    }

    pub fn on_audio(&mut self, sample: AudioSample) -> Vec<Action> {
        self.queue.push(sample);
        match (self.open, self.latest_video) {
            (Some(_), Some(latest)) => audio_actions(self.queue.take_ready(latest)),
            _ => Vec::new(),
        }
    }

    pub fn end_epoch(&mut self) -> Vec<Action> {
        let latest = self.latest_video.take();
        if self.open.take().is_none() {
            self.queue.clear();
            return Vec::new();
        }
        let mut actions =
            latest.map_or_else(Vec::new, |pts| audio_actions(self.queue.take_ready(pts)));
        actions.push(Action::Seal);
        self.queue.clear();
        actions
    }

    pub fn abort_chunk(&mut self) {
        self.open = None;
        self.latest_video = None;
    }

    fn on_keyframe(&mut self, mut sample: VideoSample) -> Vec<Action> {
        let Some(video) = self.format_for(&mut sample) else {
            self.dropped_video += 1;
            return Vec::new();
        };
        let mut actions = Vec::new();
        if self.open.is_some() {
            actions.extend(audio_actions(self.queue.take_before(sample.pts)));
            actions.push(Action::Seal);
        } else {
            self.queue.discard_before(sample.pts);
        }
        let open = OpenChunk {
            epoch: sample.epoch,
            seq: self.next_seq,
        };
        self.next_seq += 1;
        self.open = Some(open);
        actions.push(Action::Open {
            epoch: open.epoch,
            seq: open.seq,
            video,
        });
        self.push_video(sample, &mut actions);
        actions
    }

    fn on_delta(&mut self, sample: VideoSample) -> Vec<Action> {
        match self.open {
            Some(open) if open.epoch == sample.epoch => {
                let mut actions = Vec::new();
                self.push_video(sample, &mut actions);
                actions
            }
            _ => {
                self.dropped_video += 1;
                Vec::new()
            }
        }
    }

    fn push_video(&mut self, sample: VideoSample, actions: &mut Vec<Action>) {
        let pts = sample.pts;
        self.latest_video = Some(self.latest_video.map_or(pts, |prev| prev.max(pts)));
        actions.push(Action::Video(sample));
        actions.extend(audio_actions(self.queue.take_ready(pts)));
    }

    fn format_for(&mut self, sample: &mut VideoSample) -> Option<VideoFormat> {
        if let Some(format) = sample.format.take() {
            self.format = Some((sample.epoch, format.clone()));
            return Some(format);
        }
        match &self.format {
            Some((epoch, format)) if *epoch == sample.epoch => Some(format.clone()),
            _ => None,
        }
    }
}

fn audio_actions(samples: Vec<AudioSample>) -> Vec<Action> {
    samples.into_iter().map(Action::Audio).collect()
}
