use core::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_MPEG_SEQUENCE_HEADER, MFCreateMemoryBuffer, MFCreateSample,
    MFSampleExtension_CleanPoint, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_TYPE, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
};

use super::EncodedFrame;
use super::codec::{KeyframeForcer, apply, codec_api};
use super::error::{EncodeError, WinContext};
use super::gop::{KeyframePolicy, PtsQueue};
use super::media_type::{renegotiate_output, set_types};
use super::nal::ParameterSets;
use super::settings::EncoderSettings;

const MAX_STREAM_CHANGES: usize = 4;

pub struct MftCore {
    pub transform: IMFTransform,
    pub name: String,
    input_id: u32,
    output_id: u32,
    provides_samples: bool,
    output_size: u32,
    min_output_size: u32,
    duration: i64,
    params: ParameterSets,
    pts: PtsQueue,
    policy: KeyframePolicy,
    forcer: KeyframeForcer,
    cleanpoint_mismatch_logged: bool,
}

impl MftCore {
    pub fn configure(
        transform: IMFTransform,
        settings: &EncoderSettings,
        name: String,
    ) -> Result<Self, EncodeError> {
        let (input_id, output_id) = stream_ids(&transform);
        let api = codec_api(&transform);
        let report = apply(api.as_ref(), settings, &name);
        let profile = set_types(&transform, settings, input_id, output_id)?;
        tracing::info!(
            "{name}: profile {profile:?}, codec properties set {:?}, rejected {:?}",
            report.applied,
            report.skipped
        );
        let mut core = Self {
            transform,
            name,
            input_id,
            output_id,
            provides_samples: false,
            output_size: 0,
            min_output_size: settings.media_values().nv12_bytes as u32,
            duration: settings.frame_duration(),
            params: ParameterSets::default(),
            pts: PtsQueue::default(),
            policy: KeyframePolicy::new(settings.gop_frames, report.gop_applied()),
            forcer: KeyframeForcer::new(api),
            cleanpoint_mismatch_logged: false,
        };
        core.refresh_output_info()?;
        tracing::info!("{}: keyframe mode {:?}", core.name, core.policy.mode());
        Ok(core)
    }

    pub fn begin_streaming(&self) -> Result<(), EncodeError> {
        self.send(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, "begin streaming")?;
        self.send(MFT_MESSAGE_NOTIFY_START_OF_STREAM, "start of stream")
    }

    pub fn send(
        &self,
        message: MFT_MESSAGE_TYPE,
        context: &'static str,
    ) -> Result<(), EncodeError> {
        unsafe { self.transform.ProcessMessage(message, 0) }.ctx(context)
    }

    pub fn pending(&self) -> usize {
        self.pts.len()
    }

    pub fn restart_gop(&mut self) {
        self.policy.restart();
    }

    pub fn submit(&mut self, sample: &IMFSample, pts: i64, force: bool) -> Result<(), EncodeError> {
        if self.policy.on_input(force) {
            self.forcer.force(&self.name);
        }
        unsafe { sample.SetSampleTime(pts) }.ctx("SetSampleTime")?;
        unsafe { sample.SetSampleDuration(self.duration) }.ctx("SetSampleDuration")?;
        unsafe { self.transform.ProcessInput(self.input_id, sample, 0) }.ctx("ProcessInput")?;
        self.pts.push(pts);
        Ok(())
    }

    pub fn pull(&mut self) -> Result<Option<EncodedFrame>, EncodeError> {
        for _ in 0..MAX_STREAM_CHANGES {
            let provided = if self.provides_samples {
                None
            } else {
                Some(self.output_sample()?)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output_id,
                pSample: ManuallyDrop::new(provided),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
            let [buffer] = buffers;
            drop(ManuallyDrop::into_inner(buffer.pEvents));
            let sample = ManuallyDrop::into_inner(buffer.pSample);
            match result {
                Ok(()) => return self.frame_from(sample),
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(err) if err.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    tracing::info!("{}: output stream changed, renegotiating", self.name);
                    renegotiate_output(&self.transform, self.output_id)?;
                    self.refresh_output_info()?;
                }
                Err(err) => return Err(EncodeError::from_windows("ProcessOutput", err)),
            }
        }
        Err(EncodeError::Timeout("settling the output type"))
    }

    fn refresh_output_info(&mut self) -> Result<(), EncodeError> {
        let info = unsafe { self.transform.GetOutputStreamInfo(self.output_id) }
            .ctx("GetOutputStreamInfo")?;
        let can_provide =
            (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        self.provides_samples = info.dwFlags & can_provide != 0;
        self.output_size = info.cbSize.max(self.min_output_size);
        self.seed_parameter_sets();
        Ok(())
    }

    fn seed_parameter_sets(&mut self) {
        let Ok(media) = (unsafe { self.transform.GetOutputCurrentType(self.output_id) }) else {
            return;
        };
        let Ok(size) = (unsafe { media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }) else {
            return;
        };
        let mut blob = vec![0u8; size as usize];
        if unsafe { media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None) }.is_ok() {
            self.params.observe(&blob);
        }
    }

    fn output_sample(&self) -> Result<IMFSample, EncodeError> {
        let sample = unsafe { MFCreateSample() }.ctx("MFCreateSample")?;
        let buffer =
            unsafe { MFCreateMemoryBuffer(self.output_size) }.ctx("MFCreateMemoryBuffer")?;
        unsafe { sample.AddBuffer(&buffer) }.ctx("AddBuffer")?;
        Ok(sample)
    }

    fn frame_from(
        &mut self,
        sample: Option<IMFSample>,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let Some(sample) = sample else {
            return Ok(None);
        };
        let buffer =
            unsafe { sample.ConvertToContiguousBuffer() }.ctx("ConvertToContiguousBuffer")?;
        let bytes = copy_buffer(&buffer)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let time = unsafe { sample.GetSampleTime() }.ok();
        let clean_point =
            unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.is_ok_and(|v| v != 0);
        let (annexb, info) = self.params.process(bytes);
        let keyframe = info.has_idr;
        self.note_cleanpoint(clean_point, keyframe);
        if self.policy.on_output(keyframe) {
            tracing::warn!(
                "{} ignored the GOP size; forcing IDR frames from now on",
                self.name
            );
        }
        let pts = self.pts.resolve(time).unwrap_or_default();
        Ok(Some(EncodedFrame {
            pts,
            duration: self.duration,
            keyframe,
            annexb,
        }))
    }

    fn note_cleanpoint(&mut self, clean_point: bool, idr: bool) {
        if clean_point != idr && !self.cleanpoint_mismatch_logged {
            tracing::warn!(
                "{}: CleanPoint={clean_point} but IDR={idr}; trusting the NAL type",
                self.name
            );
            self.cleanpoint_mismatch_logged = true;
        }
    }
}

fn stream_ids(transform: &IMFTransform) -> (u32, u32) {
    let mut input = [0u32];
    let mut output = [0u32];
    match unsafe { transform.GetStreamIDs(&mut input, &mut output) } {
        Ok(()) => (input[0], output[0]),
        Err(_) => (0, 0),
    }
}

fn copy_buffer(buffer: &IMFMediaBuffer) -> Result<Vec<u8>, EncodeError> {
    let mut data = core::ptr::null_mut();
    let mut length = 0u32;
    unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }.ctx("lock output buffer")?;
    let bytes = if data.is_null() {
        Vec::new()
    } else {
        unsafe { core::slice::from_raw_parts(data, length as usize) }.to_vec()
    };
    unsafe { buffer.Unlock() }.ctx("unlock output buffer")?;
    Ok(bytes)
}
