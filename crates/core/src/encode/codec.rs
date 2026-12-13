use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQualityVsSpeed,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount,
    CODECAPI_AVEncMPVGOPSize, CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
    ICodecAPI, IMFTransform, eAVEncCommonRateControlMode_CBR,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

use super::settings::EncoderSettings;

pub const QUALITY_VS_SPEED: u32 = 33;
const BITS_PER_KILOBIT: u32 = 1000;

struct Property {
    label: &'static str,
    key: GUID,
    value: VARIANT,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodecReport {
    pub applied: Vec<&'static str>,
    pub skipped: Vec<&'static str>,
}

impl CodecReport {
    pub fn gop_applied(&self) -> bool {
        self.applied.contains(&GOP_LABEL)
    }
}

const GOP_LABEL: &str = "AVEncMPVGOPSize";

fn properties(settings: &EncoderSettings) -> Vec<Property> {
    let rate_mode = eAVEncCommonRateControlMode_CBR.0 as u32;
    let bitrate = settings.bitrate_kbps.saturating_mul(BITS_PER_KILOBIT);
    vec![
        Property {
            label: "AVEncCommonRateControlMode",
            key: CODECAPI_AVEncCommonRateControlMode,
            value: rate_mode.into(),
        },
        Property {
            label: "AVEncCommonMeanBitRate",
            key: CODECAPI_AVEncCommonMeanBitRate,
            value: bitrate.into(),
        },
        Property {
            label: GOP_LABEL,
            key: CODECAPI_AVEncMPVGOPSize,
            value: settings.gop_frames.into(),
        },
        Property {
            label: "AVEncMPVDefaultBPictureCount",
            key: CODECAPI_AVEncMPVDefaultBPictureCount,
            value: 0u32.into(),
        },
        Property {
            label: "AVLowLatencyMode",
            key: CODECAPI_AVLowLatencyMode,
            value: true.into(),
        },
        Property {
            label: "AVEncCommonQualityVsSpeed",
            key: CODECAPI_AVEncCommonQualityVsSpeed,
            value: QUALITY_VS_SPEED.into(),
        },
    ]
}

pub fn codec_api(transform: &IMFTransform) -> Option<ICodecAPI> {
    transform.cast::<ICodecAPI>().ok()
}

pub fn apply(api: Option<&ICodecAPI>, settings: &EncoderSettings, encoder: &str) -> CodecReport {
    let mut report = CodecReport::default();
    let Some(api) = api else {
        tracing::warn!("{encoder} exposes no ICodecAPI; using its defaults");
        report.skipped = properties(settings).iter().map(|p| p.label).collect();
        return report;
    };
    for property in properties(settings) {
        match unsafe { api.SetValue(&property.key, &property.value) } {
            Ok(()) => report.applied.push(property.label),
            Err(err) => {
                tracing::info!("{encoder} rejected {}: {err}", property.label);
                report.skipped.push(property.label);
            }
        }
    }
    report
}

#[derive(Debug)]
pub struct KeyframeForcer {
    api: Option<ICodecAPI>,
    warned: bool,
}

impl KeyframeForcer {
    pub fn new(api: Option<ICodecAPI>) -> Self {
        Self { api, warned: false }
    }

    pub fn force(&mut self, encoder: &str) -> bool {
        let value = VARIANT::from(1u32);
        let result = match &self.api {
            Some(api) => unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &value) },
            None => Err(windows::core::Error::empty()),
        };
        match result {
            Ok(()) => true,
            Err(err) => {
                if !self.warned {
                    tracing::warn!("{encoder} cannot force a keyframe: {err}");
                    self.warned = true;
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> EncoderSettings {
        EncoderSettings {
            width: 1280,
            height: 720,
            fps: 30,
            bitrate_kbps: 8_000,
            gop_frames: 60,
        }
    }

    #[test]
    fn property_values_follow_settings() {
        let props = properties(&settings());
        let value = |label: &str| -> u32 {
            props
                .iter()
                .find(|p| p.label == label)
                .and_then(|p| u32::try_from(&p.value).ok())
                .unwrap_or(u32::MAX)
        };
        assert_eq!(value("AVEncCommonRateControlMode"), 0);
        assert_eq!(value("AVEncCommonMeanBitRate"), 8_000_000);
        assert_eq!(value(GOP_LABEL), 60);
        assert_eq!(value("AVEncMPVDefaultBPictureCount"), 0);
        assert_eq!(value("AVEncCommonQualityVsSpeed"), QUALITY_VS_SPEED);
    }

    #[test]
    fn low_latency_is_a_boolean_true() {
        let props = properties(&settings());
        let low_latency = props
            .iter()
            .find(|p| p.label == "AVLowLatencyMode")
            .map(|p| bool::try_from(&p.value));
        assert!(matches!(low_latency, Some(Ok(true))));
    }

    #[test]
    fn missing_codec_api_skips_everything() {
        let report = apply(None, &settings(), "test");
        assert!(report.applied.is_empty());
        assert_eq!(report.skipped.len(), 6);
        assert!(!report.gop_applied());
    }

    #[test]
    fn gop_flag_reflects_applied_list() {
        let report = CodecReport {
            applied: vec![GOP_LABEL],
            skipped: vec![],
        };
        assert!(report.gop_applied());
    }
}
