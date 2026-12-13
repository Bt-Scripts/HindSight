use super::super::error::EncodeError;
use super::api::status;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    DeviceLost,
    SessionUnavailable,
    Other,
}

const SESSION_UNAVAILABLE: [u32; 4] = [
    status::OUT_OF_MEMORY,
    status::INCOMPATIBLE_CLIENT_KEY,
    status::NO_ENCODE_DEVICE,
    status::UNSUPPORTED_DEVICE,
];

pub fn classify(code: u32) -> Failure {
    if code == status::DEVICE_NOT_EXIST {
        Failure::DeviceLost
    } else if SESSION_UNAVAILABLE.contains(&code) {
        Failure::SessionUnavailable
    } else {
        Failure::Other
    }
}

pub fn check(code: u32, context: &'static str) -> Result<(), EncodeError> {
    check_with_detail(code, context, String::new)
}

pub fn check_with_detail(
    code: u32,
    context: &'static str,
    detail: impl FnOnce() -> String,
) -> Result<(), EncodeError> {
    if code == status::SUCCESS {
        return Ok(());
    }
    Err(to_error(code, context, &detail()))
}

pub fn to_error(code: u32, context: &'static str, detail: &str) -> EncodeError {
    let suffix = if detail.trim().is_empty() {
        String::new()
    } else {
        format!(": {}", detail.trim())
    };
    let name = status::name(code);
    match classify(code) {
        Failure::DeviceLost => EncodeError::DeviceLost { context, code },
        Failure::SessionUnavailable => EncodeError::NoEncoder(format!(
            "NVENC session unavailable during {context}: {name} (status {code}){suffix}"
        )),
        Failure::Other => EncodeError::Nvenc {
            context,
            status: code,
            name,
            detail: suffix,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_is_ok() {
        assert!(check(status::SUCCESS, "encode").is_ok());
    }

    #[test]
    fn missing_device_is_device_lost() {
        let err = to_error(status::DEVICE_NOT_EXIST, "encode picture", "");
        assert!(err.is_device_lost());
        assert!(matches!(
            err,
            EncodeError::DeviceLost {
                context: "encode picture",
                code: 5
            }
        ));
    }

    #[test]
    fn out_of_memory_and_session_limits_fall_back() {
        for code in SESSION_UNAVAILABLE {
            let err = to_error(code, "open session", "");
            assert!(!err.is_device_lost());
            assert!(matches!(err, EncodeError::NoEncoder(_)), "{code}");
        }
        let err = to_error(status::OUT_OF_MEMORY, "open session", "");
        assert_eq!(
            err.to_string(),
            "no usable H.264 encoder: NVENC session unavailable during open session: \
             NV_ENC_ERR_OUT_OF_MEMORY (status 10)"
        );
    }

    #[test]
    fn other_failures_keep_status_and_detail() {
        let err = to_error(8, "initialize", " bad gop ");
        assert!(matches!(
            err,
            EncodeError::Nvenc {
                context: "initialize",
                status: 8,
                name: "NV_ENC_ERR_INVALID_PARAM",
                ..
            }
        ));
        assert_eq!(
            err.to_string(),
            "NVENC initialize failed: NV_ENC_ERR_INVALID_PARAM (status 8): bad gop"
        );
    }

    #[test]
    fn detail_is_only_built_on_failure() {
        let mut built = false;
        let ok = check_with_detail(status::SUCCESS, "lock", || {
            built = true;
            String::new()
        });
        assert!(ok.is_ok());
        assert!(!built);
    }

    #[test]
    fn classification_covers_known_codes() {
        assert_eq!(classify(status::DEVICE_NOT_EXIST), Failure::DeviceLost);
        assert_eq!(classify(status::OUT_OF_MEMORY), Failure::SessionUnavailable);
        assert_eq!(classify(20), Failure::Other);
        assert_eq!(classify(15), Failure::Other);
    }
}
