use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::core::Interface;

use super::super::error::EncodeError;
use super::super::nal::ParameterSets;
use super::super::settings::EncoderSettings;
use super::super::texture::check_texture;
use super::super::{EncodedFrame, VideoEncoder};
use super::api::{PIC_FLAG_FORCE_IDR, PIC_FLAG_OUTPUT_SPSPPS, PIC_TYPE_IDR};
use super::config::{self, TUNING};
use super::registry::RegistrationCache;
use super::session::{Bitstream, MappedInput, Packet, Picture, RegisteredInput, Session};

const BITSTREAM_RING_SIZE: usize = 1;
const REGISTRATION_CAPACITY: usize = 64;
const FORCED_IDR_FLAGS: u32 = PIC_FLAG_FORCE_IDR | PIC_FLAG_OUTPUT_SPSPPS;

pub struct NvencEncoder {
    name: String,
    settings: EncoderSettings,
    device: ID3D11Device,
    registrations: RegistrationCache<ID3D11Texture2D, RegisteredInput>,
    ring: Vec<Bitstream>,
    next_output: usize,
    frame_idx: u32,
    force_next: bool,
    parameter_sets: ParameterSets,
    picture_type_mismatches: u64,
    session: Session,
}

unsafe impl Send for NvencEncoder {}

impl NvencEncoder {
    pub fn create(device: &ID3D11Device, settings: &EncoderSettings) -> Result<Self, EncodeError> {
        settings.validate()?;
        let session = Session::open(device)?;
        let preset = config::preset_for(settings);
        let mut encode_config = session.preset_config(preset.guid(), TUNING)?;
        config::apply_settings(&mut encode_config, settings);
        let mut request = config::initialize_request(settings, preset, &mut encode_config);
        session.initialize(&mut request)?;
        let ring = create_ring(&session)?;
        let (major, minor) = session.driver_max_version();
        Ok(Self {
            name: format!(
                "NVIDIA NVENC H.264 direct ({} low latency, driver API {major}.{minor})",
                preset.label()
            ),
            settings: *settings,
            device: device.clone(),
            registrations: RegistrationCache::with_capacity(REGISTRATION_CAPACITY),
            ring,
            next_output: 0,
            frame_idx: 0,
            force_next: false,
            parameter_sets: ParameterSets::default(),
            picture_type_mismatches: 0,
            session,
        })
    }

    fn encode_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, EncodeError> {
        let registered = self.registration(texture)?;
        let input = self.session.map(registered)?;
        let submitted = self.submit(input, pts, force_keyframe);
        let unmapped = self.session.unmap(input);
        let packet = submitted?;
        unmapped?;
        Ok(vec![self.frame_from(packet)])
    }

    fn submit(
        &mut self,
        input: MappedInput,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Packet, EncodeError> {
        let output = self.next_bitstream()?;
        let forced = force_keyframe || std::mem::take(&mut self.force_next);
        let picture = Picture {
            input,
            output,
            width: self.settings.width,
            height: self.settings.height,
            pts,
            duration: self.settings.frame_duration(),
            flags: if forced { FORCED_IDR_FLAGS } else { 0 },
            frame_idx: self.frame_idx,
        };
        self.frame_idx = self.frame_idx.wrapping_add(1);
        self.session.encode_picture(&picture)?;
        self.session.read_bitstream(output)
    }

    fn next_bitstream(&mut self) -> Result<Bitstream, EncodeError> {
        let buffer = self
            .ring
            .get(self.next_output % self.ring.len().max(1))
            .copied()
            .ok_or_else(|| EncodeError::Unsupported("NVENC bitstream ring is empty".into()))?;
        self.next_output = self.next_output.wrapping_add(1);
        Ok(buffer)
    }

    fn frame_from(&mut self, packet: Packet) -> EncodedFrame {
        let reported_idr = packet.picture_type == PIC_TYPE_IDR;
        let (annexb, info) = self.parameter_sets.process(packet.data);
        if reported_idr != info.has_idr {
            self.picture_type_mismatches += 1;
            if self.picture_type_mismatches == 1 {
                tracing::warn!(
                    "NVENC picture type {} disagrees with the bitstream (IDR NAL present: {}); trusting the bitstream",
                    packet.picture_type,
                    info.has_idr
                );
            }
        }
        EncodedFrame {
            pts: packet.timestamp,
            duration: self.settings.frame_duration(),
            keyframe: info.has_idr,
            annexb,
        }
    }

    fn registration(&mut self, texture: &ID3D11Texture2D) -> Result<RegisteredInput, EncodeError> {
        let key = texture.as_raw() as usize;
        if let Some(registered) = self.registrations.lookup(key) {
            return Ok(registered);
        }
        let registered =
            self.session
                .register(texture, self.settings.width, self.settings.height)?;
        if let Some(evicted) = self.registrations.insert(key, texture.clone(), registered) {
            self.release_registration(evicted.into_parts());
        }
        Ok(registered)
    }

    fn release_registration(&self, (texture, resource): (ID3D11Texture2D, RegisteredInput)) {
        log_release(self.session.unregister(resource));
        drop(texture);
    }

    fn escalate(&self, err: EncodeError) -> EncodeError {
        if err.is_device_lost() {
            return err;
        }
        match unsafe { self.device.GetDeviceRemovedReason() } {
            Err(removed) => {
                let lost = EncodeError::from_windows("NVENC device check", removed);
                if lost.is_device_lost() { lost } else { err }
            }
            Ok(()) => err,
        }
    }
}

impl VideoEncoder for NvencEncoder {
    fn name(&self) -> &str {
        &self.name
    }

    fn is_hardware(&self) -> bool {
        true
    }

    fn encode(
        &mut self,
        nv12: &ID3D11Texture2D,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, EncodeError> {
        check_texture(nv12, &self.settings)?;
        self.encode_texture(nv12, pts, force_keyframe)
            .map_err(|err| self.escalate(err))
    }

    fn flush(&mut self) -> Result<Vec<EncodedFrame>, EncodeError> {
        self.force_next = true;
        Ok(Vec::new())
    }
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        log_release(self.session.end_of_stream());
        for entry in self.registrations.drain() {
            self.release_registration(entry.into_parts());
        }
        for buffer in self.ring.drain(..) {
            log_release(self.session.destroy_bitstream(buffer));
        }
    }
}

fn create_ring(session: &Session) -> Result<Vec<Bitstream>, EncodeError> {
    let mut ring = Vec::with_capacity(BITSTREAM_RING_SIZE);
    for _ in 0..BITSTREAM_RING_SIZE {
        match session.create_bitstream() {
            Ok(buffer) => ring.push(buffer),
            Err(err) => {
                for buffer in ring {
                    log_release(session.destroy_bitstream(buffer));
                }
                return Err(err);
            }
        }
    }
    Ok(ring)
}

fn log_release(result: Result<(), EncodeError>) {
    if let Err(err) = result {
        tracing::debug!("NVENC teardown: {err}");
    }
}
