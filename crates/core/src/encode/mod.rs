mod codec;
mod enumerate;
mod error;
mod gop;
mod hardware;
mod media_type;
mod mf;
pub mod nal;
mod nvenc;
mod select;
mod settings;
mod software;
mod texture;
mod transform;

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};

pub use error::EncodeError;
pub use mf::MfRuntime;
pub use settings::{EncoderSettings, HNS_PER_SECOND};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EncoderPreference {
    #[default]
    Auto,
    Hardware,
    Nvenc,
    Software,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedFrame {
    pub pts: i64,
    pub duration: i64,
    pub keyframe: bool,
    pub annexb: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderInfo {
    pub name: String,
    pub hardware: bool,
    pub vendor: Option<String>,
    pub adapter_luid: Option<LUID>,
    pub on_adapter: bool,
}

pub trait VideoEncoder: Send {
    fn name(&self) -> &str;
    fn is_hardware(&self) -> bool;
    fn encode(
        &mut self,
        nv12: &ID3D11Texture2D,
        pts: i64,
        force_keyframe: bool,
    ) -> Result<Vec<EncodedFrame>, EncodeError>;
    fn flush(&mut self) -> Result<Vec<EncodedFrame>, EncodeError>;
}

pub fn create_encoder(
    device: &ID3D11Device,
    adapter_luid: LUID,
    settings: &EncoderSettings,
    preference: EncoderPreference,
) -> Result<Box<dyn VideoEncoder>, EncodeError> {
    select::create_encoder(device, adapter_luid, settings, preference)
}

pub fn list_encoders(adapter_luid: LUID) -> Vec<EncoderInfo> {
    enumerate::list_encoders(adapter_luid)
}
