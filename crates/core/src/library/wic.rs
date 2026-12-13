use std::fs;
use std::path::Path;
use std::sync::Arc;

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource,
    IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapInterpolationModeHighQualityCubic, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::{VARIANT, VT_R4};
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

use super::error::{LibraryError, LibraryResult, WinContext};
use super::frame_grab::RawFrame;
use super::thumb_queue::Thumbnail;
use super::win::{wide, wide_path};

pub const JPEG_QUALITY: f32 = 0.85;
const BYTES_PER_PIXEL: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverFit {
    pub scaled_width: u32,
    pub scaled_height: u32,
    pub x: u32,
    pub y: u32,
}

pub fn cover_fit(source: (u32, u32), target: (u32, u32)) -> CoverFit {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (tw, th) = (u64::from(target.0), u64::from(target.1));
    let (scaled_width, scaled_height) = if sw * th > sh * tw {
        ((sw * th).div_ceil(sh).max(tw), th)
    } else {
        (tw, (sh * tw).div_ceil(sw).max(th))
    };
    let narrow = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    CoverFit {
        scaled_width: narrow(scaled_width),
        scaled_height: narrow(scaled_height),
        x: narrow((scaled_width - tw) / 2),
        y: narrow((scaled_height - th) / 2),
    }
}

pub fn imaging_factory() -> LibraryResult<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
        .ctx("CoCreateInstance(WICImagingFactory)")
}

pub fn scale_cover(
    factory: &IWICImagingFactory,
    frame: &RawFrame,
    target: (u32, u32),
) -> LibraryResult<Thumbnail> {
    let fit = cover_fit((frame.width, frame.height), target);
    let stride = frame.width * BYTES_PER_PIXEL;
    unsafe {
        let bitmap = factory
            .CreateBitmapFromMemory(
                frame.width,
                frame.height,
                &GUID_WICPixelFormat32bppBGR,
                stride,
                &frame.bgra,
            )
            .ctx("CreateBitmapFromMemory")?;
        let scaler = factory.CreateBitmapScaler().ctx("CreateBitmapScaler")?;
        scaler
            .Initialize(
                &bitmap,
                fit.scaled_width,
                fit.scaled_height,
                WICBitmapInterpolationModeHighQualityCubic,
            )
            .ctx("IWICBitmapScaler::Initialize")?;
        let clipper = factory.CreateBitmapClipper().ctx("CreateBitmapClipper")?;
        let rect = wic_rect(fit.x, fit.y, target.0, target.1);
        clipper
            .Initialize(&scaler, &rect)
            .ctx("IWICBitmapClipper::Initialize")?;
        let source: IWICBitmapSource = clipper.cast().ctx("cast clipper")?;
        to_pbgra(factory, &source, target)
    }
}

pub fn save_jpeg(
    factory: &IWICImagingFactory,
    thumbnail: &Thumbnail,
    temp: &Path,
    dest: &Path,
) -> LibraryResult<()> {
    let written = write_jpeg(factory, thumbnail, temp);
    let result = written.and_then(|()| fs::rename(temp, dest).map_err(LibraryError::io(dest)));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn write_jpeg(
    factory: &IWICImagingFactory,
    thumbnail: &Thumbnail,
    path: &Path,
) -> LibraryResult<()> {
    let name = wide_path(path);
    unsafe {
        let stream = factory.CreateStream().ctx("CreateStream")?;
        stream
            .InitializeFromFilename(PCWSTR(name.as_ptr()), GENERIC_WRITE.0)
            .ctx("IWICStream::InitializeFromFilename")?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null::<GUID>())
            .ctx("CreateEncoder(JPEG)")?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .ctx("IWICBitmapEncoder::Initialize")?;
        let mut frame = None;
        let mut options = None;
        encoder
            .CreateNewFrame(&mut frame, &mut options)
            .ctx("CreateNewFrame")?;
        let frame = frame.ok_or(LibraryError::FrameLayout("no JPEG frame"))?;
        let options = options.ok_or(LibraryError::FrameLayout("no JPEG options"))?;
        set_quality(&options, JPEG_QUALITY)?;
        frame
            .Initialize(&options)
            .ctx("IWICBitmapFrameEncode::Initialize")?;
        frame
            .SetSize(thumbnail.width, thumbnail.height)
            .ctx("SetSize")?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format).ctx("SetPixelFormat")?;
        let bitmap = factory
            .CreateBitmapFromMemory(
                thumbnail.width,
                thumbnail.height,
                &GUID_WICPixelFormat32bppBGR,
                thumbnail.stride(),
                &thumbnail.bgra,
            )
            .ctx("CreateBitmapFromMemory")?;
        let converter = factory
            .CreateFormatConverter()
            .ctx("CreateFormatConverter")?;
        converter
            .Initialize(
                &bitmap,
                &format,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ctx("IWICFormatConverter::Initialize(JPEG)")?;
        frame
            .WriteSource(&converter, std::ptr::null())
            .ctx("WriteSource")?;
        frame.Commit().ctx("frame Commit")?;
        encoder.Commit().ctx("encoder Commit")?;
        stream.Commit(Default::default()).ctx("stream Commit")?;
    }
    Ok(())
}

fn set_quality(options: &IPropertyBag2, quality: f32) -> LibraryResult<()> {
    let mut name = wide("ImageQuality");
    let property = PROPBAG2 {
        pstrName: PWSTR(name.as_mut_ptr()),
        ..Default::default()
    };
    let mut value = VARIANT::default();
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_R4;
        inner.Anonymous.fltVal = quality;
        options.Write(1, &property, &value)
    }
    .ctx("IPropertyBag2::Write(ImageQuality)")
}

pub fn load_jpeg(factory: &IWICImagingFactory, path: &Path) -> LibraryResult<Thumbnail> {
    let name = wide_path(path);
    unsafe {
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(name.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ctx("CreateDecoderFromFilename")?;
        let frame = decoder.GetFrame(0).ctx("GetFrame")?;
        let (mut width, mut height) = (0u32, 0u32);
        frame.GetSize(&mut width, &mut height).ctx("GetSize")?;
        let source: IWICBitmapSource = frame.cast().ctx("cast frame")?;
        to_pbgra(factory, &source, (width, height))
    }
}

fn to_pbgra(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    size: (u32, u32),
) -> LibraryResult<Thumbnail> {
    let stride = size.0 * BYTES_PER_PIXEL;
    let mut pixels = vec![0u8; stride as usize * size.1 as usize];
    unsafe {
        let converter = factory
            .CreateFormatConverter()
            .ctx("CreateFormatConverter")?;
        converter
            .Initialize(
                source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ctx("IWICFormatConverter::Initialize(PBGRA)")?;
        let rect = wic_rect(0, 0, size.0, size.1);
        converter
            .CopyPixels(&rect, stride, &mut pixels)
            .ctx("CopyPixels")?;
    }
    Ok(Thumbnail {
        width: size.0,
        height: size.1,
        bgra: Arc::from(pixels),
    })
}

fn wic_rect(x: u32, y: u32, width: u32, height: u32) -> WICRect {
    let int = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    WICRect {
        X: int(x),
        Y: int(y),
        Width: int(width),
        Height: int(height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widescreen_source_fills_exactly() {
        let fit = cover_fit((1920, 1080), (384, 216));
        assert_eq!(
            fit,
            CoverFit {
                scaled_width: 384,
                scaled_height: 216,
                x: 0,
                y: 0
            }
        );
    }

    #[test]
    fn ultrawide_source_is_cropped_left_and_right() {
        let fit = cover_fit((2560, 1080), (384, 216));
        assert_eq!((fit.scaled_width, fit.scaled_height), (512, 216));
        assert_eq!((fit.x, fit.y), (64, 0));
    }

    #[test]
    fn portrait_source_is_cropped_top_and_bottom() {
        let fit = cover_fit((1080, 1920), (384, 216));
        assert_eq!((fit.scaled_width, fit.scaled_height), (384, 683));
        assert_eq!((fit.x, fit.y), (0, 233));
    }

    #[test]
    fn degenerate_sizes_do_not_panic() {
        let fit = cover_fit((0, 0), (384, 216));
        assert!(fit.scaled_width >= 384 && fit.scaled_height >= 216);
    }
}
