use std::collections::VecDeque;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, TrySendError};

use super::config::RecorderConfig;
use super::error::RecorderError;
use super::router::VideoSample;
use super::shared::{EncoderLabel, VideoCounters};
use super::writer::WriterMsg;
use crate::buffer::index::VideoFormat;
use crate::capture::{
    CaptureError, CaptureSource, PacedFrame, Pacer, PacerConfig, PacerHandle, PacerStats,
    PacerStatus,
};
use crate::encode::{EncodedFrame, VideoEncoder, create_encoder};
use crate::gpu::Device;
use crate::mp4::h264::annexb_to_avcc;

const MAX_IN_FLIGHT: usize = 4;

pub struct VideoPipeline {
    encoder: Option<Box<dyn VideoEncoder>>,
    in_flight: VecDeque<PacedFrame>,
    frames: Receiver<PacedFrame>,
    pacer: Option<PacerHandle>,
    _device: Arc<Device>,
    epoch: u32,
    size: (u32, u32),
    frame_duration: u32,
    params: Option<(Vec<u8>, Vec<u8>)>,
    awaiting_idr: bool,
    force_keyframe: bool,
}

impl VideoPipeline {
    pub fn build(
        config: &RecorderConfig,
        source: CaptureSource,
        epoch: u32,
    ) -> Result<(VideoPipeline, EncoderLabel), RecorderError> {
        let device = Arc::new(device_for(source)?);
        let settings = config.encoder_settings();
        let encoder = create_encoder(
            device.d3d_device(),
            device.adapter_luid(),
            &settings,
            config.encoder,
        )?;
        let label = EncoderLabel {
            name: encoder.name().to_string(),
            hardware: encoder.is_hardware(),
        };
        let (pacer, frames) = Pacer::start(pacer_config(config, &device).with_target(source))?;
        let pipeline = VideoPipeline {
            encoder: Some(encoder),
            in_flight: VecDeque::new(),
            frames,
            pacer: Some(pacer),
            _device: device,
            epoch,
            size: (config.width, config.height),
            frame_duration: u32::try_from(settings.frame_duration()).unwrap_or(u32::MAX),
            params: None,
            awaiting_idr: false,
            force_keyframe: false,
        };
        Ok((pipeline, label))
    }

    pub fn frames(&self) -> Receiver<PacedFrame> {
        self.frames.clone()
    }

    pub fn pacer_stats(&self) -> PacerStats {
        self.pacer
            .as_ref()
            .map(PacerHandle::stats)
            .unwrap_or_default()
    }

    pub fn capture_closed(&self) -> bool {
        self.pacer
            .as_ref()
            .is_some_and(|pacer| pacer.status() == PacerStatus::CaptureClosed)
    }

    pub fn process(
        &mut self,
        frame: PacedFrame,
        writer: &Sender<WriterMsg>,
        counters: &VideoCounters,
    ) -> Result<(), RecorderError> {
        let force = std::mem::take(&mut self.force_keyframe);
        let Some(encoder) = self.encoder.as_mut() else {
            return Err(RecorderError::Restart("encoder is gone".into()));
        };
        let outputs = encoder.encode(&frame.texture, frame.pts, force)?;
        self.in_flight.push_back(frame);
        for output in outputs {
            self.release_through(output.pts);
            self.forward(output, writer, counters);
        }
        while self.in_flight.len() > MAX_IN_FLIGHT {
            self.in_flight.pop_front();
        }
        Ok(())
    }

    pub fn shutdown(mut self) -> (PacerStats, Option<CaptureError>) {
        let stats = self.pacer_stats();
        self.encoder = None;
        self.in_flight.clear();
        let error = self.pacer.take().and_then(|pacer| pacer.stop().err());
        (stats, error)
    }

    fn release_through(&mut self, pts: i64) {
        while self.in_flight.front().is_some_and(|f| f.pts <= pts) {
            self.in_flight.pop_front();
        }
    }

    fn forward(
        &mut self,
        output: EncodedFrame,
        writer: &Sender<WriterMsg>,
        counters: &VideoCounters,
    ) {
        let unit = annexb_to_avcc(&output.annexb);
        if let (Some(sps), Some(pps)) = (unit.sps, unit.pps) {
            self.params = Some((sps, pps));
        }
        let keyframe = unit.is_idr;
        if self.awaiting_idr && !keyframe {
            counters.record_writer_drop();
            return;
        }
        let format = if keyframe { self.video_format() } else { None };
        if keyframe && format.is_none() {
            tracing::warn!("IDR frame arrived without SPS/PPS; requesting another");
            self.force_keyframe = true;
        }
        let sample = VideoSample {
            epoch: self.epoch,
            pts: output.pts,
            duration: self.sample_duration(output.duration),
            keyframe,
            data: unit.data_avcc,
            format,
        };
        match writer.try_send(WriterMsg::Video(sample)) {
            Ok(()) => self.awaiting_idr &= !keyframe,
            Err(TrySendError::Full(_)) => {
                counters.record_writer_drop();
                self.awaiting_idr = true;
                self.force_keyframe = true;
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    fn video_format(&self) -> Option<VideoFormat> {
        self.params.as_ref().map(|(sps, pps)| VideoFormat {
            width: self.size.0,
            height: self.size.1,
            sps: sps.clone(),
            pps: pps.clone(),
        })
    }

    fn sample_duration(&self, duration: i64) -> u32 {
        u32::try_from(duration)
            .ok()
            .filter(|d| *d > 0)
            .unwrap_or(self.frame_duration)
    }
}

fn device_for(source: CaptureSource) -> Result<Device, RecorderError> {
    let device = match source {
        CaptureSource::Monitor(monitor) => Device::for_monitor(monitor.hmonitor())?,
        CaptureSource::Window(window) => Device::for_window(window.hwnd())?,
    };
    Ok(device)
}

fn pacer_config(config: &RecorderConfig, device: &Arc<Device>) -> PacerConfig {
    let mut pacer = PacerConfig::new(Arc::clone(device)).with_fps(config.fps);
    pacer.output_width = config.width;
    pacer.output_height = config.height;
    pacer.capture.cursor = config.capture_cursor;
    pacer
}
