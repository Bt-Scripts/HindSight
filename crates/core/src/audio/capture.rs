use std::sync::Arc;
use std::thread::JoinHandle;

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

use super::PcmBlock;
use super::clock::{ClockConfig, ClockPacket, SampleClock};
use super::com::{ComApartment, Event, Mmcss, Wake, wait_any};
use super::error::{AudioError, AudioResult, WinContext};
use super::format::StreamFormat;
use super::notify::DeviceWatch;
use super::pipeline::PacketConverter;
use super::stats::{CaptureStats, CaptureStatsSnapshot};
use super::wasapi::{AudioSource, DeviceSession, RawPacket};

const DEFAULT_CAPACITY: usize = 200;
const WAIT_TIMEOUT_MS: u32 = 500;
const RETRY_DELAYS_MS: [u32; 3] = [500, 1_000, 2_000];

#[derive(Clone, Copy, Debug)]
pub struct CaptureConfig {
    pub source: AudioSource,
    pub channel_capacity: usize,
    pub clock: ClockConfig,
}

impl CaptureConfig {
    pub fn new(source: AudioSource) -> Self {
        Self {
            source,
            channel_capacity: DEFAULT_CAPACITY,
            clock: ClockConfig::default(),
        }
    }
}

pub struct AudioCapture {
    stop: Arc<Event>,
    stats: Arc<CaptureStats>,
    format: StreamFormat,
    thread: Option<JoinHandle<()>>,
}

impl AudioCapture {
    pub fn start(config: CaptureConfig) -> AudioResult<(Self, Receiver<PcmBlock>)> {
        let (sender, receiver) = bounded(config.channel_capacity.max(1));
        let (ready_tx, ready_rx) = bounded(1);
        let stop = Arc::new(Event::manual_reset()?);
        let stats = Arc::new(CaptureStats::default());
        let shared = (Arc::clone(&stop), Arc::clone(&stats));
        let thread = std::thread::Builder::new()
            .name(format!("audio-{}", config.source.name()))
            .spawn(move || thread_main(config, sender, shared, ready_tx))
            .map_err(AudioError::Spawn)?;
        let ready = ready_rx.recv().unwrap_or(Err(AudioError::StartupLost));
        match ready {
            Ok(format) => Ok((
                Self {
                    stop,
                    stats,
                    format,
                    thread: Some(thread),
                },
                receiver,
            )),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }

    pub fn device_format(&self) -> StreamFormat {
        self.format
    }

    pub fn stats(&self) -> CaptureStatsSnapshot {
        self.stats.snapshot()
    }

    pub fn stop(mut self) -> AudioResult<()> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> AudioResult<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let signaled = self.stop.signal();
        let joined = thread.join().map_err(|_| AudioError::ThreadPanicked);
        signaled.and(joined)
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

type Shared = (Arc<Event>, Arc<CaptureStats>);

fn thread_main(
    config: CaptureConfig,
    sender: Sender<PcmBlock>,
    shared: Shared,
    ready: Sender<AudioResult<StreamFormat>>,
) {
    let worker = Worker::new(config, sender, shared);
    match worker {
        Ok(mut worker) => {
            let format = worker.processor.converter.format().to_owned();
            if ready.send(Ok(format)).is_ok() {
                worker.run();
            }
        }
        Err(error) => {
            let _ = ready.send(Err(error));
        }
    }
}

struct Processor {
    converter: PacketConverter,
    clock: SampleClock,
    sender: Sender<PcmBlock>,
    stats: Arc<CaptureStats>,
    scratch: Vec<i16>,
    resync: bool,
    receiver_gone: bool,
}

impl Processor {
    fn handle(&mut self, packet: RawPacket<'_>) {
        self.stats.record_packet(&packet);
        let converted =
            self.converter
                .convert(packet.data, packet.frames, packet.silent, &mut self.scratch);
        let clock_packet = ClockPacket {
            pts: packet.qpc + converted.offset_ticks,
            samples: converted.samples,
            discontinuity: packet.discontinuity || std::mem::take(&mut self.resync),
            timestamp_error: packet.timestamp_error || packet.qpc == 0,
        };
        let (block, report) = self.clock.push(clock_packet);
        self.stats
            .record_clock(&report, self.clock.smoothed_drift_ticks());
        let Some(block) = block else {
            return;
        };
        let frames = block.frames() as u64;
        match self.sender.try_send(block) {
            Ok(()) => self.stats.record_sent(frames),
            Err(TrySendError::Full(_)) => self.stats.record_overflow(),
            Err(TrySendError::Disconnected(_)) => self.receiver_gone = true,
        }
    }

    fn switch_format(&mut self, format: StreamFormat) {
        if *self.converter.format() != format {
            self.converter = PacketConverter::new(format);
        }
        self.resync = true;
    }
}

struct Worker {
    source: AudioSource,
    session: Option<DeviceSession>,
    processor: Processor,
    capture_event: Event,
    device_changed: Arc<Event>,
    stop: Arc<Event>,
    retry: usize,
    _watch: DeviceWatch,
    enumerator: IMMDeviceEnumerator,
    _mmcss: Mmcss,
    _com: ComApartment,
}

impl Worker {
    fn new(
        config: CaptureConfig,
        sender: Sender<PcmBlock>,
        (stop, stats): Shared,
    ) -> AudioResult<Self> {
        let com = ComApartment::enter()?;
        let mmcss = Mmcss::register_audio();
        stats.set_mmcss(mmcss.is_registered());
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .ctx("CoCreateInstance MMDeviceEnumerator")?;
        let device_changed = Arc::new(Event::auto_reset()?);
        let watch = DeviceWatch::register(
            &enumerator,
            config.source.flow(),
            Arc::clone(&device_changed),
        )?;
        let capture_event = Event::auto_reset()?;
        let session = DeviceSession::open(&enumerator, config.source, &capture_event)?;
        let processor = Processor {
            converter: PacketConverter::new(session.format()),
            clock: SampleClock::new(config.clock),
            sender,
            stats,
            scratch: Vec::new(),
            resync: false,
            receiver_gone: false,
        };
        Ok(Self {
            source: config.source,
            session: Some(session),
            processor,
            capture_event,
            device_changed,
            stop,
            retry: 0,
            _watch: watch,
            enumerator,
            _mmcss: mmcss,
            _com: com,
        })
    }

    fn run(&mut self) {
        while !self.processor.receiver_gone {
            let keep_going = if self.session.is_some() {
                self.service()
            } else {
                self.reconnect()
            };
            if !keep_going {
                return;
            }
        }
    }

    fn service(&mut self) -> bool {
        let handles = [
            self.stop.handle(),
            self.device_changed.handle(),
            self.capture_event.handle(),
        ];
        match wait_any(&handles, WAIT_TIMEOUT_MS) {
            Wake::Signaled(0) => return false,
            Wake::Signaled(1) => self.drop_session(),
            Wake::Failed => {
                self.processor.stats.record_error();
                self.drop_session();
            }
            Wake::Signaled(_) | Wake::Timeout => {
                if let Err(error) = self.pump() {
                    self.on_error(&error);
                }
            }
        }
        true
    }

    fn pump(&mut self) -> AudioResult<()> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        session.keep_alive()?;
        let processor = &mut self.processor;
        session.drain(|packet| processor.handle(packet))?;
        Ok(())
    }

    fn on_error(&mut self, error: &AudioError) {
        if error.hresult() != Some(AUDCLNT_E_DEVICE_INVALIDATED) {
            self.processor.stats.record_error();
        }
        self.drop_session();
    }

    fn drop_session(&mut self) {
        self.session = None;
        self.retry = 0;
    }

    fn reconnect(&mut self) -> bool {
        match DeviceSession::open(&self.enumerator, self.source, &self.capture_event) {
            Ok(session) => {
                self.processor.switch_format(session.format());
                self.processor.stats.record_reopen();
                self.session = Some(session);
                true
            }
            Err(_) => {
                self.processor.stats.record_error();
                let delay = RETRY_DELAYS_MS[self.retry.min(RETRY_DELAYS_MS.len() - 1)];
                self.retry += 1;
                wait_any(&[self.stop.handle()], delay) != Wake::Signaled(0)
            }
        }
    }
}
