use std::mem::ManuallyDrop;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0,
    D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoContext1,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL,
};

use super::error::{GpuError, WinContext};
use super::letterbox::{Rect, letterbox};

pub const MATRIX_BT709_BIT: u32 = 1 << 2;
pub const NOMINAL_RANGE_16_235: u32 = 1 << 4;
pub const INPUT_COLOR_SPACE_BITS: u32 = 0;
pub const OUTPUT_COLOR_SPACE_BITS: u32 = MATRIX_BT709_BIT | NOMINAL_RANGE_16_235;

pub struct Geometry {
    pub source: (u32, u32),
    pub output: (u32, u32),
    pub fps: u32,
}

pub struct Processor {
    source: (u32, u32),
    content: Option<(u32, u32)>,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    outputs: Vec<Option<ID3D11VideoProcessorOutputView>>,
}

impl Processor {
    pub fn new(
        video_device: &ID3D11VideoDevice,
        context: &VideoContexts,
        geometry: &Geometry,
        output_slots: usize,
    ) -> Result<Self, GpuError> {
        let desc = content_desc(geometry);
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&desc) }
            .ctx("CreateVideoProcessorEnumerator")?;
        require_format(&enumerator, DXGI_FORMAT_B8G8R8A8_UNORM, true)?;
        require_format(&enumerator, DXGI_FORMAT_NV12, false)?;
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }
            .ctx("CreateVideoProcessor")?;
        context.configure(&processor, geometry.output);
        Ok(Self {
            source: geometry.source,
            content: None,
            enumerator,
            processor,
            input: None,
            outputs: vec![None; output_slots],
        })
    }

    pub fn source(&self) -> (u32, u32) {
        self.source
    }

    pub fn set_content(
        &mut self,
        context: &VideoContexts,
        content: (u32, u32),
        output: (u32, u32),
    ) {
        let content = (content.0.min(self.source.0), content.1.min(self.source.1));
        if self.content == Some(content) {
            return;
        }
        let dest = letterbox(content.0, content.1, output.0, output.1);
        context.set_rects(&self.processor, Rect::full(content.0, content.1), dest);
        self.content = Some(content);
    }

    pub fn blt(
        &mut self,
        video_device: &ID3D11VideoDevice,
        context: &VideoContexts,
        source: &ID3D11Texture2D,
        target: (usize, &ID3D11Texture2D),
    ) -> Result<(), GpuError> {
        let input = self.input_view(video_device, source)?;
        let output = self.output_view(video_device, target)?;
        let stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        };
        let streams = [stream];
        let result = unsafe {
            context
                .video
                .VideoProcessorBlt(&self.processor, &output, 0, &streams)
        };
        let [stream] = streams;
        drop(ManuallyDrop::into_inner(stream.pInputSurface));
        result.ctx("VideoProcessorBlt")
    }

    fn input_view(
        &mut self,
        video_device: &ID3D11VideoDevice,
        source: &ID3D11Texture2D,
    ) -> Result<ID3D11VideoProcessorInputView, GpuError> {
        if let Some((texture, view)) = &self.input
            && texture == source
        {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut view = None;
        unsafe {
            video_device.CreateVideoProcessorInputView(
                source,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .ctx("CreateVideoProcessorInputView")?;
        let view = view.ok_or(GpuError::Missing("CreateVideoProcessorInputView"))?;
        self.input = Some((source.clone(), view.clone()));
        Ok(view)
    }

    fn output_view(
        &mut self,
        video_device: &ID3D11VideoDevice,
        (index, texture): (usize, &ID3D11Texture2D),
    ) -> Result<ID3D11VideoProcessorOutputView, GpuError> {
        if let Some(Some(view)) = self.outputs.get(index) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        unsafe {
            video_device.CreateVideoProcessorOutputView(
                texture,
                &self.enumerator,
                &desc,
                Some(&mut view),
            )
        }
        .ctx("CreateVideoProcessorOutputView")?;
        let view = view.ok_or(GpuError::Missing("CreateVideoProcessorOutputView"))?;
        if let Some(slot) = self.outputs.get_mut(index) {
            *slot = Some(view.clone());
        }
        Ok(view)
    }
}

pub struct VideoContexts {
    pub video: ID3D11VideoContext,
    pub video1: Option<ID3D11VideoContext1>,
}

impl VideoContexts {
    pub fn uses_color_space1(&self) -> bool {
        self.video1.is_some()
    }

    fn configure(&self, processor: &ID3D11VideoProcessor, output: (u32, u32)) {
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        let target = to_win_rect(Rect::full(output.0, output.1));
        unsafe {
            let vc = &self.video;
            vc.VideoProcessorSetStreamFrameFormat(
                processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            vc.VideoProcessorSetStreamOutputRate(
                processor,
                0,
                D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL,
                false,
                None,
            );
            vc.VideoProcessorSetStreamAutoProcessingMode(processor, 0, false);
            vc.VideoProcessorSetOutputBackgroundColor(processor, false, &black);
            vc.VideoProcessorSetOutputTargetRect(processor, true, Some(&target));
        }
        self.set_color_spaces(processor);
    }

    fn set_color_spaces(&self, processor: &ID3D11VideoProcessor) {
        match &self.video1 {
            Some(vc1) => unsafe {
                vc1.VideoProcessorSetStreamColorSpace1(
                    processor,
                    0,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                vc1.VideoProcessorSetOutputColorSpace1(
                    processor,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                );
            },
            None => unsafe {
                let input = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: INPUT_COLOR_SPACE_BITS,
                };
                let output = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: OUTPUT_COLOR_SPACE_BITS,
                };
                self.video
                    .VideoProcessorSetStreamColorSpace(processor, 0, &input);
                self.video
                    .VideoProcessorSetOutputColorSpace(processor, &output);
            },
        }
    }

    fn set_rects(&self, processor: &ID3D11VideoProcessor, source: Rect, dest: Rect) {
        let source = to_win_rect(source);
        let dest = to_win_rect(dest);
        unsafe {
            self.video
                .VideoProcessorSetStreamSourceRect(processor, 0, true, Some(&source));
            self.video
                .VideoProcessorSetStreamDestRect(processor, 0, true, Some(&dest));
        }
    }
}

fn content_desc(geometry: &Geometry) -> D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
    let rate = DXGI_RATIONAL {
        Numerator: geometry.fps,
        Denominator: 1,
    };
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: geometry.source.0,
        InputHeight: geometry.source.1,
        OutputFrameRate: rate,
        OutputWidth: geometry.output.0,
        OutputHeight: geometry.output.1,
        Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    }
}

fn require_format(
    enumerator: &ID3D11VideoProcessorEnumerator,
    format: DXGI_FORMAT,
    input: bool,
) -> Result<(), GpuError> {
    let flags =
        unsafe { enumerator.CheckVideoProcessorFormat(format) }.ctx("CheckVideoProcessorFormat")?;
    let (needed, name) = if input {
        (
            D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0 as u32,
            "BGRA input",
        )
    } else {
        (
            D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0 as u32,
            "NV12 output",
        )
    };
    if flags & needed == 0 {
        return Err(GpuError::Unsupported(name));
    }
    Ok(())
}

fn to_win_rect(rect: Rect) -> RECT {
    RECT {
        left: rect.left as i32,
        top: rect.top as i32,
        right: rect.right as i32,
        bottom: rect.bottom as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_color_space_is_bt709_limited() {
        assert_eq!(OUTPUT_COLOR_SPACE_BITS & 0b1, 0);
        assert_eq!(OUTPUT_COLOR_SPACE_BITS & MATRIX_BT709_BIT, MATRIX_BT709_BIT);
        assert_eq!((OUTPUT_COLOR_SPACE_BITS >> 4) & 0b11, 1);
    }

    #[test]
    fn input_color_space_is_full_range_rgb() {
        assert_eq!(INPUT_COLOR_SPACE_BITS & 0b10, 0);
    }

    #[test]
    fn win_rect_keeps_coordinates() {
        let r = to_win_rect(Rect {
            left: 96,
            top: 0,
            right: 1824,
            bottom: 1080,
        });
        assert_eq!((r.left, r.top, r.right, r.bottom), (96, 0, 1824, 1080));
    }
}
