use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, EDataFlow,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoTaskMemFree};

use super::com::Event;
use super::error::{AudioResult, WinContext};
use super::format::{StreamFormat, TAG_EXTENSIBLE, WaveHeader};

const BUFFER_DURATION: i64 = 2_000_000;
const EXTENSIBLE_EXTRA_BYTES: u16 = 22;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioSource {
    Loopback,
    Microphone,
}

impl AudioSource {
    pub fn flow(self) -> EDataFlow {
        match self {
            Self::Loopback => eRender,
            Self::Microphone => eCapture,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::Microphone => "microphone",
        }
    }
}

pub struct RawPacket<'a> {
    pub data: &'a [u8],
    pub frames: usize,
    pub qpc: i64,
    pub silent: bool,
    pub discontinuity: bool,
    pub timestamp_error: bool,
}

struct MixFormat(*mut WAVEFORMATEX);

impl MixFormat {
    fn query(client: &IAudioClient) -> AudioResult<Self> {
        unsafe { client.GetMixFormat() }
            .ctx("IAudioClient::GetMixFormat")
            .map(Self)
    }

    fn header(&self) -> WaveHeader {
        let base = unsafe { self.0.read_unaligned() };
        let extensible = base.wFormatTag == TAG_EXTENSIBLE && base.cbSize >= EXTENSIBLE_EXTRA_BYTES;
        let ext =
            extensible.then(|| unsafe { self.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() });
        WaveHeader {
            tag: base.wFormatTag,
            channels: base.nChannels,
            rate: base.nSamplesPerSec,
            block_align: base.nBlockAlign,
            bits: base.wBitsPerSample,
            sub_tag: ext.map(|e| e.SubFormat.data1),
            channel_mask: ext.map(|e| e.dwChannelMask),
        }
    }
}

impl Drop for MixFormat {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast_const().cast())) };
    }
}

pub fn default_device(
    enumerator: &IMMDeviceEnumerator,
    source: AudioSource,
) -> AudioResult<IMMDevice> {
    unsafe { enumerator.GetDefaultAudioEndpoint(source.flow(), eConsole) }
        .ctx("GetDefaultAudioEndpoint")
}

pub struct DeviceSession {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    keepalive: Option<SilentRender>,
    format: StreamFormat,
}

impl DeviceSession {
    pub fn open(
        enumerator: &IMMDeviceEnumerator,
        source: AudioSource,
        event: &Event,
    ) -> AudioResult<Self> {
        let device = default_device(enumerator, source)?;
        let keepalive = match source {
            AudioSource::Loopback => Some(SilentRender::start(&device)?),
            AudioSource::Microphone => None,
        };
        let client: IAudioClient =
            unsafe { device.Activate(CLSCTX_ALL, None) }.ctx("IMMDevice::Activate")?;
        let mix = MixFormat::query(&client)?;
        let format = StreamFormat::from_header(&mix.header())?;
        let flags = match source {
            AudioSource::Loopback => {
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            }
            AudioSource::Microphone => AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        };
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_DURATION,
                0,
                mix.0,
                None,
            )
        }
        .ctx("IAudioClient::Initialize capture")?;
        unsafe { client.SetEventHandle(event.handle()) }.ctx("IAudioClient::SetEventHandle")?;
        let capture: IAudioCaptureClient =
            unsafe { client.GetService() }.ctx("GetService IAudioCaptureClient")?;
        unsafe { client.Start() }.ctx("IAudioClient::Start capture")?;
        Ok(Self {
            client,
            capture,
            keepalive,
            format,
        })
    }

    pub fn format(&self) -> StreamFormat {
        self.format
    }

    pub fn keep_alive(&self) -> AudioResult<()> {
        self.keepalive.as_ref().map_or(Ok(()), SilentRender::top_up)
    }

    pub fn drain(&self, mut sink: impl FnMut(RawPacket<'_>)) -> AudioResult<usize> {
        let mut count = 0;
        while unsafe { self.capture.GetNextPacketSize() }.ctx("GetNextPacketSize")? > 0 {
            self.read_one(&mut sink)?;
            count += 1;
        }
        Ok(count)
    }

    fn read_one(&self, sink: &mut impl FnMut(RawPacket<'_>)) -> AudioResult<()> {
        let mut data = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        let mut qpc = 0u64;
        unsafe {
            self.capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
        }
        .ctx("IAudioCaptureClient::GetBuffer")?;
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let len = frames as usize * self.format.block_align;
        let bytes = if data.is_null() || silent || len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(data, len) }
        };
        sink(RawPacket {
            data: bytes,
            frames: frames as usize,
            qpc: i64::try_from(qpc).unwrap_or(0),
            silent,
            discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
            timestamp_error: flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0,
        });
        unsafe { self.capture.ReleaseBuffer(frames) }.ctx("IAudioCaptureClient::ReleaseBuffer")
    }
}

impl Drop for DeviceSession {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

struct SilentRender {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
}

impl SilentRender {
    fn start(device: &IMMDevice) -> AudioResult<Self> {
        let client: IAudioClient =
            unsafe { device.Activate(CLSCTX_ALL, None) }.ctx("IMMDevice::Activate render")?;
        let mix = MixFormat::query(&client)?;
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, BUFFER_DURATION, 0, mix.0, None) }
            .ctx("IAudioClient::Initialize render")?;
        let buffer_frames = unsafe { client.GetBufferSize() }.ctx("IAudioClient::GetBufferSize")?;
        let render: IAudioRenderClient =
            unsafe { client.GetService() }.ctx("GetService IAudioRenderClient")?;
        let silent = Self {
            client,
            render,
            buffer_frames,
        };
        silent.write_silence(buffer_frames)?;
        unsafe { silent.client.Start() }.ctx("IAudioClient::Start render")?;
        Ok(silent)
    }

    fn top_up(&self) -> AudioResult<()> {
        let padding =
            unsafe { self.client.GetCurrentPadding() }.ctx("IAudioClient::GetCurrentPadding")?;
        self.write_silence(self.buffer_frames.saturating_sub(padding))
    }

    fn write_silence(&self, frames: u32) -> AudioResult<()> {
        if frames == 0 {
            return Ok(());
        }
        unsafe { self.render.GetBuffer(frames) }.ctx("IAudioRenderClient::GetBuffer")?;
        unsafe {
            self.render
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
        }
        .ctx("IAudioRenderClient::ReleaseBuffer")
    }
}

impl Drop for SilentRender {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}
