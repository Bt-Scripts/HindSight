use std::sync::Arc;

use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice,
};
use windows::core::Interface;

use super::device::Device;
use super::error::{GpuError, WinContext};
use super::pool::{Nv12Texture, Pool, create_nv12_textures, texture_desc};
use super::processor::{Geometry, Processor, VideoContexts};

pub const DEFAULT_OUTPUT_WIDTH: u32 = 1920;
pub const DEFAULT_OUTPUT_HEIGHT: u32 = 1080;
pub const DEFAULT_POOL_SIZE: usize = 6;
pub const DEFAULT_FPS: u32 = 60;
const MAX_DIMENSION: u32 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConverterConfig {
    pub width: u32,
    pub height: u32,
    pub pool_size: usize,
    pub fps: u32,
}

impl Default for ConverterConfig {
    fn default() -> Self {
        Self {
            width: DEFAULT_OUTPUT_WIDTH,
            height: DEFAULT_OUTPUT_HEIGHT,
            pool_size: DEFAULT_POOL_SIZE,
            fps: DEFAULT_FPS,
        }
    }
}

impl ConverterConfig {
    pub fn validate(&self) -> Result<(), GpuError> {
        let even = self.width.is_multiple_of(2) && self.height.is_multiple_of(2);
        let in_range =
            (2..=MAX_DIMENSION).contains(&self.width) && (2..=MAX_DIMENSION).contains(&self.height);
        if !even || !in_range {
            return Err(GpuError::InvalidSize {
                width: self.width,
                height: self.height,
            });
        }
        if self.pool_size == 0 {
            return Err(GpuError::InvalidConfig("pool_size must be at least 1"));
        }
        if self.fps == 0 {
            return Err(GpuError::InvalidConfig("fps must be at least 1"));
        }
        Ok(())
    }
}

pub struct Converter {
    device: Arc<Device>,
    video_device: ID3D11VideoDevice,
    contexts: VideoContexts,
    pool: Pool<ID3D11Texture2D>,
    config: ConverterConfig,
    processor: Option<Processor>,
}

impl Converter {
    pub fn new(device: Arc<Device>, config: ConverterConfig) -> Result<Self, GpuError> {
        config.validate()?;
        let video_device: ID3D11VideoDevice = device
            .d3d_device()
            .cast()
            .ctx("ID3D11Device as ID3D11VideoDevice")?;
        let video: ID3D11VideoContext = device
            .context()
            .cast()
            .ctx("ID3D11DeviceContext as ID3D11VideoContext")?;
        let video1 = video.cast::<ID3D11VideoContext1>().ok();
        let textures = {
            let _lock = device.lock();
            create_nv12_textures(
                device.d3d_device(),
                config.width,
                config.height,
                config.pool_size,
            )?
        };
        Ok(Self {
            device,
            video_device,
            contexts: VideoContexts { video, video1 },
            pool: Pool::new(textures),
            config,
            processor: None,
        })
    }

    pub fn config(&self) -> ConverterConfig {
        self.config
    }

    pub fn device(&self) -> &Arc<Device> {
        &self.device
    }

    pub fn uses_color_space1(&self) -> bool {
        self.contexts.uses_color_space1()
    }

    pub fn free_textures(&self) -> usize {
        self.pool.available()
    }

    pub fn convert(
        &mut self,
        source: &ID3D11Texture2D,
        content: (u32, u32),
    ) -> Result<Option<Nv12Texture>, GpuError> {
        let Some(target) = self.pool.acquire() else {
            return Ok(None);
        };
        let device = Arc::clone(&self.device);
        let _lock = device.lock();
        match self.blt_locked(source, content, &target) {
            Ok(()) => Ok(Some(target)),
            Err(err) => Err(device.classify(err)),
        }
    }

    fn blt_locked(
        &mut self,
        source: &ID3D11Texture2D,
        content: (u32, u32),
        target: &Nv12Texture,
    ) -> Result<(), GpuError> {
        let desc = texture_desc(source);
        let source_size = (desc.Width, desc.Height);
        let output = (self.config.width, self.config.height);
        self.ensure_processor(source_size)?;
        let processor = self
            .processor
            .as_mut()
            .ok_or(GpuError::Missing("video processor"))?;
        processor.set_content(&self.contexts, content, output);
        processor.blt(
            &self.video_device,
            &self.contexts,
            source,
            (target.index(), target),
        )
    }

    fn ensure_processor(&mut self, source: (u32, u32)) -> Result<(), GpuError> {
        let stale = self.processor.as_ref().is_none_or(|p| p.source() != source);
        if stale {
            self.processor = None;
            let geometry = Geometry {
                source,
                output: (self.config.width, self.config.height),
                fps: self.config.fps,
            };
            let created = Processor::new(
                &self.video_device,
                &self.contexts,
                &geometry,
                self.pool.capacity(),
            )?;
            self.processor = Some(created);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_1080p60() {
        let c = ConverterConfig::default();
        assert_eq!((c.width, c.height, c.fps), (1920, 1080, 60));
        assert!(c.validate().is_ok());
    }

    #[test]
    fn odd_or_zero_sizes_are_rejected() {
        for (w, h) in [
            (1919, 1080),
            (1920, 1081),
            (0, 1080),
            (1920, 0),
            (9000, 1080),
        ] {
            let c = ConverterConfig {
                width: w,
                height: h,
                ..ConverterConfig::default()
            };
            assert!(c.validate().is_err(), "{w}x{h}");
        }
    }

    #[test]
    fn empty_pool_is_rejected() {
        let c = ConverterConfig {
            pool_size: 0,
            ..ConverterConfig::default()
        };
        assert!(c.validate().is_err());
    }
}
