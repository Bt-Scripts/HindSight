use core::ffi::{CStr, c_void};
use core::ptr::{NonNull, null_mut};

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::core::{GUID, Interface};

use super::super::error::EncodeError;
use super::api::{
    API_VERSION, BUFFER_FORMAT_NV12, BUFFER_USAGE_INPUT_IMAGE, CODEC_H264, CONFIG_VER,
    CREATE_BITSTREAM_BUFFER_VER, DEVICE_TYPE_DIRECTX, INPUT_RESOURCE_TYPE_DIRECTX,
    LOCK_BITSTREAM_VER, MAP_INPUT_RESOURCE_VER, MEMORY_HEAP_AUTOSELECT, OPEN_SESSION_VER,
    PIC_FLAG_EOS, PIC_PARAMS_VER, PIC_STRUCT_FRAME, PRESET_CONFIG_VER, REGISTER_RESOURCE_VER,
};
use super::config::InitRequest;
use super::library::{Api, api};
use super::status;
use super::structs::{
    Config, CreateBitstreamBuffer, Handle, LockBitstream, MapInputResource, OpenSessionParams,
    PicParams, PresetConfig, RegisterResource,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegisteredInput(NonNull<c_void>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedInput(NonNull<c_void>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitstream(NonNull<c_void>);

pub struct Picture {
    pub input: MappedInput,
    pub output: Bitstream,
    pub width: u32,
    pub height: u32,
    pub pts: i64,
    pub duration: i64,
    pub flags: u32,
    pub frame_idx: u32,
}

pub struct Packet {
    pub data: Vec<u8>,
    pub timestamp: i64,
    pub picture_type: u32,
}

pub struct Session {
    api: &'static Api,
    encoder: NonNull<c_void>,
    _device: ID3D11Device,
}

unsafe impl Send for Session {}

impl Session {
    pub fn open(device: &ID3D11Device) -> Result<Self, EncodeError> {
        let api = api()?;
        api.reassert_client_version()?;
        let mut params = OpenSessionParams::zeroed();
        params.version = OPEN_SESSION_VER;
        params.device_type = DEVICE_TYPE_DIRECTX;
        params.device = device.as_raw();
        params.api_version = API_VERSION;
        let mut encoder: Handle = null_mut();
        let code = unsafe { (api.open_session_ex)(&mut params, &mut encoder) };
        let Some(encoder) = NonNull::new(encoder) else {
            status::check(code, "open encode session")?;
            return Err(missing("NvEncOpenEncodeSessionEx returned no encoder"));
        };
        let session = Self {
            api,
            encoder,
            _device: device.clone(),
        };
        session.check(code, "open encode session")?;
        Ok(session)
    }

    pub fn driver_max_version(&self) -> (u32, u32) {
        self.api.driver_max_version
    }

    pub fn preset_config(&self, preset: GUID, tuning: u32) -> Result<Config, EncodeError> {
        let mut preset_config = PresetConfig::zeroed();
        preset_config.version = PRESET_CONFIG_VER;
        preset_config.preset_cfg.version = CONFIG_VER;
        let code = unsafe {
            (self.api.preset_config_ex)(self.raw(), CODEC_H264, preset, tuning, &mut preset_config)
        };
        self.check(code, "get preset config")?;
        Ok(preset_config.preset_cfg)
    }

    pub fn initialize(&self, request: &mut InitRequest<'_>) -> Result<(), EncodeError> {
        let code = unsafe { (self.api.initialize)(self.raw(), request.params_mut()) };
        self.check(code, "initialize encoder")
    }

    pub fn register(
        &self,
        texture: &ID3D11Texture2D,
        width: u32,
        height: u32,
    ) -> Result<RegisteredInput, EncodeError> {
        let mut params = RegisterResource::zeroed();
        params.version = REGISTER_RESOURCE_VER;
        params.resource_type = INPUT_RESOURCE_TYPE_DIRECTX;
        params.width = width;
        params.height = height;
        params.resource_to_register = texture.as_raw();
        params.buffer_format = BUFFER_FORMAT_NV12;
        params.buffer_usage = BUFFER_USAGE_INPUT_IMAGE;
        let code = unsafe { (self.api.register_resource)(self.raw(), &mut params) };
        self.check(code, "register input texture")?;
        NonNull::new(params.registered_resource)
            .map(RegisteredInput)
            .ok_or_else(|| missing("NvEncRegisterResource returned no handle"))
    }

    pub fn unregister(&self, resource: RegisteredInput) -> Result<(), EncodeError> {
        let code = unsafe { (self.api.unregister_resource)(self.raw(), resource.0.as_ptr()) };
        self.check(code, "unregister input texture")
    }

    pub fn map(&self, resource: RegisteredInput) -> Result<MappedInput, EncodeError> {
        let mut params = MapInputResource::zeroed();
        params.version = MAP_INPUT_RESOURCE_VER;
        params.registered_resource = resource.0.as_ptr();
        let code = unsafe { (self.api.map_input)(self.raw(), &mut params) };
        self.check(code, "map input texture")?;
        NonNull::new(params.mapped_resource)
            .map(MappedInput)
            .ok_or_else(|| missing("NvEncMapInputResource returned no handle"))
    }

    pub fn unmap(&self, input: MappedInput) -> Result<(), EncodeError> {
        let code = unsafe { (self.api.unmap_input)(self.raw(), input.0.as_ptr()) };
        self.check(code, "unmap input texture")
    }

    pub fn create_bitstream(&self) -> Result<Bitstream, EncodeError> {
        let mut params = CreateBitstreamBuffer::zeroed();
        params.version = CREATE_BITSTREAM_BUFFER_VER;
        params.memory_heap = MEMORY_HEAP_AUTOSELECT;
        let code = unsafe { (self.api.create_bitstream)(self.raw(), &mut params) };
        self.check(code, "create bitstream buffer")?;
        NonNull::new(params.bitstream_buffer)
            .map(Bitstream)
            .ok_or_else(|| missing("NvEncCreateBitstreamBuffer returned no buffer"))
    }

    pub fn destroy_bitstream(&self, buffer: Bitstream) -> Result<(), EncodeError> {
        let code = unsafe { (self.api.destroy_bitstream)(self.raw(), buffer.0.as_ptr()) };
        self.check(code, "destroy bitstream buffer")
    }

    pub fn encode_picture(&self, picture: &Picture) -> Result<(), EncodeError> {
        let mut params = PicParams::zeroed();
        params.version = PIC_PARAMS_VER;
        params.input_width = picture.width;
        params.input_height = picture.height;
        params.input_pitch = picture.width;
        params.encode_pic_flags = picture.flags;
        params.frame_idx = picture.frame_idx;
        params.input_time_stamp = picture.pts as u64;
        params.input_duration = picture.duration as u64;
        params.input_buffer = picture.input.0.as_ptr();
        params.output_bitstream = picture.output.0.as_ptr();
        params.buffer_fmt = BUFFER_FORMAT_NV12;
        params.picture_struct = PIC_STRUCT_FRAME;
        let code = unsafe { (self.api.encode_picture)(self.raw(), &mut params) };
        self.check(code, "encode picture without frame buffering")
    }

    pub fn end_of_stream(&self) -> Result<(), EncodeError> {
        let mut params = PicParams::zeroed();
        params.version = PIC_PARAMS_VER;
        params.encode_pic_flags = PIC_FLAG_EOS;
        let code = unsafe { (self.api.encode_picture)(self.raw(), &mut params) };
        self.check(code, "send end of stream")
    }

    pub fn read_bitstream(&self, output: Bitstream) -> Result<Packet, EncodeError> {
        let mut lock = LockBitstream::zeroed();
        lock.version = LOCK_BITSTREAM_VER;
        lock.output_bitstream = output.0.as_ptr();
        let code = unsafe { (self.api.lock_bitstream)(self.raw(), &mut lock) };
        self.check(code, "lock bitstream")?;
        let data = copy_while_locked(&lock);
        let code = unsafe { (self.api.unlock_bitstream)(self.raw(), output.0.as_ptr()) };
        self.check(code, "unlock bitstream")?;
        Ok(Packet {
            data,
            timestamp: lock.output_time_stamp as i64,
            picture_type: lock.picture_type,
        })
    }

    fn raw(&self) -> Handle {
        self.encoder.as_ptr()
    }

    fn check(&self, code: u32, context: &'static str) -> Result<(), EncodeError> {
        status::check_with_detail(code, context, || self.last_error())
    }

    fn last_error(&self) -> String {
        let Some(last_error) = self.api.last_error else {
            return String::new();
        };
        let text = unsafe { last_error(self.raw()) };
        if text.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let code = unsafe { (self.api.destroy_encoder)(self.raw()) };
        if let Err(err) = status::check(code, "destroy encoder") {
            tracing::debug!("{err}");
        }
    }
}

fn copy_while_locked(lock: &LockBitstream) -> Vec<u8> {
    let size = usize::try_from(lock.bitstream_size_in_bytes).unwrap_or(0);
    if lock.bitstream_buffer_ptr.is_null() || size == 0 {
        return Vec::new();
    }
    unsafe { core::slice::from_raw_parts(lock.bitstream_buffer_ptr.cast::<u8>(), size) }.to_vec()
}

fn missing(what: &str) -> EncodeError {
    EncodeError::Unsupported(what.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_lock_copies_nothing() {
        let lock = LockBitstream::zeroed();
        assert!(copy_while_locked(&lock).is_empty());
    }

    #[test]
    fn locked_bytes_are_copied_out() {
        let bytes = [0u8, 0, 0, 1, 0x65, 0x88];
        let mut lock = LockBitstream::zeroed();
        lock.bitstream_buffer_ptr = bytes.as_ptr().cast_mut().cast();
        lock.bitstream_size_in_bytes = 6;
        assert_eq!(copy_while_locked(&lock), bytes.to_vec());
    }
}
