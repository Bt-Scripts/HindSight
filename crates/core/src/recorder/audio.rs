use std::sync::Arc;
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, TrySendError, never, select, unbounded};

use super::config::RecorderConfig;
use super::ptt::{MicGate, PushToTalk};
use super::router::AudioSample;
use super::shared::AudioHealth;
use super::writer::WriterMsg;
use crate::audio::{
    AacEncoder, AacFrame, AudioCapture, AudioError, AudioSource, CHANNELS, CaptureConfig, PcmBlock,
    SAMPLE_RATE,
};
use crate::buffer::index::AudioFormat;

const PRIMING_SAMPLES: u32 = 0;
const AAC_FRAME_TICKS: u32 = 213_333;

pub enum AudioCommand {
    Pause,
    Resume,
    Stop,
}

pub struct AudioTrack {
    pub label: String,
    pub format: AudioFormat,
    pub control: Sender<AudioCommand>,
    pub thread: JoinHandle<()>,
}

pub fn label_for(source: AudioSource) -> &'static str {
    match source {
        AudioSource::Loopback => "Desktop Audio",
        AudioSource::Microphone => "Microphone",
    }
}

pub fn enabled_sources(config: &RecorderConfig) -> Vec<AudioSource> {
    [
        (config.desktop_audio, AudioSource::Loopback),
        (config.microphone, AudioSource::Microphone),
    ]
    .into_iter()
    .filter_map(|(enabled, source)| enabled.then_some(source))
    .collect()
}

pub fn start_tracks(
    config: &RecorderConfig,
    writer: &Sender<WriterMsg>,
    health: &Arc<AudioHealth>,
    push_to_talk: &PushToTalk,
) -> Vec<AudioTrack> {
    let mut tracks = Vec::new();
    for source in enabled_sources(config) {
        let track = u8::try_from(tracks.len()).unwrap_or(u8::MAX);
        let context = TrackContext {
            source,
            track,
            kbps: config.audio_kbps,
            writer: writer.clone(),
            health: Arc::clone(health),
            gate: (source == AudioSource::Microphone).then(|| MicGate::new(push_to_talk.clone())),
        };
        match start_track(context) {
            Ok(started) => tracks.push(started),
            Err(err) => health.report(format!(
                "{} is unavailable, recording without it: {err}",
                label_for(source)
            )),
        }
    }
    tracks
}

struct TrackContext {
    source: AudioSource,
    track: u8,
    kbps: u32,
    writer: Sender<WriterMsg>,
    health: Arc<AudioHealth>,
    gate: Option<MicGate>,
}

type Ready = Sender<Result<Vec<u8>, AudioError>>;

fn start_track(context: TrackContext) -> Result<AudioTrack, AudioError> {
    let source = context.source;
    let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
    let (control_tx, control_rx) = unbounded();
    let thread = std::thread::Builder::new()
        .name(format!("hindsight-aac-{}", source.name()))
        .spawn(move || audio_thread(context, &control_rx, &ready_tx))
        .map_err(AudioError::Spawn)?;
    match ready_rx.recv() {
        Ok(Ok(asc)) => Ok(AudioTrack {
            label: label_for(source).to_string(),
            format: audio_format(asc),
            control: control_tx,
            thread,
        }),
        Ok(Err(err)) => {
            let _ = thread.join();
            Err(err)
        }
        Err(_) => {
            let _ = thread.join();
            Err(AudioError::StartupLost)
        }
    }
}

pub fn audio_format(asc: Vec<u8>) -> AudioFormat {
    AudioFormat {
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS as u16,
        audio_specific_config: asc,
        priming_samples: PRIMING_SAMPLES,
    }
}

fn audio_thread(context: TrackContext, control: &Receiver<AudioCommand>, ready: &Ready) {
    let encoder = match AacEncoder::new(context.kbps) {
        Ok(encoder) => encoder,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let capture = match AudioCapture::start(CaptureConfig::new(context.source)) {
        Ok(capture) => capture,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if ready
        .send(Ok(encoder.audio_specific_config().to_vec()))
        .is_err()
    {
        return;
    }
    let mut worker = AudioWorker {
        context,
        encoder,
        capture: Some(capture),
    };
    worker.run(control);
}

struct AudioWorker {
    context: TrackContext,
    encoder: AacEncoder,
    capture: Option<(AudioCapture, Receiver<PcmBlock>)>,
}

impl AudioWorker {
    fn run(&mut self, control: &Receiver<AudioCommand>) {
        loop {
            let pcm = self
                .capture
                .as_ref()
                .map_or_else(never, |(_, blocks)| blocks.clone());
            select! {
                recv(control) -> command => match command {
                    Ok(AudioCommand::Pause) => self.capture = None,
                    Ok(AudioCommand::Resume) => self.resume(),
                    Ok(AudioCommand::Stop) | Err(_) => return,
                },
                recv(pcm) -> block => match block {
                    Ok(mut block) => {
                        if let Some(gate) = self.context.gate.as_mut() {
                            gate.apply(&mut block.samples);
                        }
                        self.encode(&block);
                    }
                    Err(_) => {
                        self.capture = None;
                        self.report("capture thread stopped".into());
                    }
                },
            }
        }
    }

    fn resume(&mut self) {
        if self.capture.is_some() {
            return;
        }
        match AudioCapture::start(CaptureConfig::new(self.context.source)) {
            Ok(capture) => self.capture = Some(capture),
            Err(err) => self.report(format!("could not restart capture: {err}")),
        }
    }

    fn encode(&mut self, block: &PcmBlock) {
        match self.encoder.encode(block) {
            Ok(frames) => frames.into_iter().for_each(|frame| self.send(frame)),
            Err(err) => self.report(format!("AAC encoding failed: {err}")),
        }
    }

    fn send(&self, frame: AacFrame) {
        let sample = AudioSample {
            track: self.context.track,
            pts: frame.pts,
            duration: u32::try_from(frame.duration)
                .ok()
                .filter(|d| *d > 0)
                .unwrap_or(AAC_FRAME_TICKS),
            data: frame.data,
        };
        if let Err(TrySendError::Full(_)) = self.context.writer.try_send(WriterMsg::Audio(sample)) {
            self.context.health.record_drop();
        }
    }

    fn report(&self, message: String) {
        let label = label_for(self.context.source);
        self.context.health.report(format!("{label}: {message}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn mic_only_becomes_the_first_track() {
        let config = RecorderConfig {
            desktop_audio: false,
            microphone: true,
            ..RecorderConfig::new(PathBuf::from("b"))
        };
        assert_eq!(enabled_sources(&config), vec![AudioSource::Microphone]);
        assert_eq!(label_for(AudioSource::Microphone), "Microphone");
    }

    #[test]
    fn both_sources_keep_desktop_first() {
        let config = RecorderConfig {
            microphone: true,
            ..RecorderConfig::new(PathBuf::from("b"))
        };
        assert_eq!(
            enabled_sources(&config),
            vec![AudioSource::Loopback, AudioSource::Microphone]
        );
    }

    #[test]
    fn format_uses_48k_stereo_without_priming() {
        let format = audio_format(vec![0x11, 0x90]);
        assert_eq!(
            (format.sample_rate, format.channels, format.priming_samples),
            (48_000, 2, 0)
        );
    }
}
