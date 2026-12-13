use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::audio::CHANNELS;

pub const RELEASE_TAIL: Duration = Duration::from_millis(200);
const KEY_DOWN_BIT: u16 = 0x8000;
const NO_KEY: u32 = 0;

#[derive(Clone, Debug, Default)]
pub struct PushToTalk(Arc<AtomicU32>);

impl PushToTalk {
    pub fn new(key: Option<u32>) -> Self {
        let ptt = Self::default();
        ptt.set(key);
        ptt
    }

    pub fn set(&self, key: Option<u32>) {
        self.0.store(key.unwrap_or(NO_KEY), Ordering::Relaxed);
    }

    pub fn key(&self) -> Option<u32> {
        match self.0.load(Ordering::Relaxed) {
            NO_KEY => None,
            vk => Some(vk),
        }
    }
}

pub fn key_held(vk: u32) -> bool {
    let Ok(code) = i32::try_from(vk) else {
        return false;
    };
    let state = unsafe { GetAsyncKeyState(code) } as u16;
    state & KEY_DOWN_BIT != 0
}

pub struct MicGate {
    ptt: PushToTalk,
    open_until: Option<Instant>,
    was_open: bool,
}

impl MicGate {
    pub fn new(ptt: PushToTalk) -> Self {
        Self { ptt, open_until: None, was_open: true }
    }

    pub fn apply(&mut self, samples: &mut [i16]) {
        let open = match self.ptt.key() {
            None => true,
            Some(vk) => self.update(key_held(vk), Instant::now()),
        };
        shape(samples, self.was_open, open);
        self.was_open = open;
    }

    fn update(&mut self, held: bool, now: Instant) -> bool {
        if held {
            self.open_until = Some(now + RELEASE_TAIL);
            return true;
        }
        self.open_until.is_some_and(|until| now < until)
    }
}

fn shape(samples: &mut [i16], was_open: bool, open: bool) {
    match (was_open, open) {
        (true, true) => {}
        (false, false) => samples.fill(0),
        (_, fading_in) => {
            let frames = (samples.len() / CHANNELS).max(1) as f32;
            for (frame, chunk) in samples.chunks_mut(CHANNELS).enumerate() {
                let step = (frame + 1) as f32 / frames;
                let gain = if fading_in { step } else { 1.0 - step };
                for sample in chunk {
                    *sample = (f32::from(*sample) * gain) as i16;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_key_is_shared_between_clones() {
        let ptt = PushToTalk::new(Some(0x4E));
        let clone = ptt.clone();
        assert_eq!(clone.key(), Some(0x4E));
        ptt.set(None);
        assert_eq!(clone.key(), None);
    }

    #[test]
    fn gate_stays_open_for_the_release_tail() {
        let mut gate = MicGate::new(PushToTalk::new(Some(0x4E)));
        let start = Instant::now();
        assert!(!gate.update(false, start));
        assert!(gate.update(true, start));
        assert!(gate.update(false, start + RELEASE_TAIL / 2));
        assert!(!gate.update(false, start + RELEASE_TAIL));
    }

    #[test]
    fn closed_blocks_are_silenced_and_open_blocks_untouched() {
        let mut quiet = vec![1000i16; 8];
        shape(&mut quiet, false, false);
        assert!(quiet.iter().all(|&s| s == 0));
        let mut loud = vec![1000i16; 8];
        shape(&mut loud, true, true);
        assert!(loud.iter().all(|&s| s == 1000));
    }

    #[test]
    fn transitions_fade_instead_of_clicking() {
        let mut opening = vec![1000i16; 8];
        shape(&mut opening, false, true);
        assert!(opening[0] < opening[6]);
        assert_eq!(opening[6], 1000);
        let mut closing = vec![1000i16; 8];
        shape(&mut closing, true, false);
        assert!(closing[0] > closing[6]);
        assert_eq!(closing[6], 0);
    }

    #[test]
    fn without_a_key_the_mic_is_always_open() {
        let mut gate = MicGate::new(PushToTalk::new(None));
        let mut samples = vec![500i16; 4];
        gate.apply(&mut samples);
        assert!(samples.iter().all(|&s| s == 500));
    }
}
