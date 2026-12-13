use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID};

const QUERY_ATTEMPTS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendlyName {
    pub gdi_device: String,
    pub name: String,
}

pub fn friendly_names() -> Vec<FriendlyName> {
    active_paths()
        .iter()
        .filter_map(|path| {
            let gdi_device = source_device(path.sourceInfo.adapterId, path.sourceInfo.id)?;
            let name = target_name(path.targetInfo.adapterId, path.targetInfo.id)?;
            Some(FriendlyName { gdi_device, name })
        })
        .collect()
}

pub fn lookup(names: &[FriendlyName], gdi_device: &str) -> Option<String> {
    names
        .iter()
        .find(|entry| entry.gdi_device.eq_ignore_ascii_case(gdi_device))
        .map(|entry| entry.name.clone())
}

fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    for _ in 0..QUERY_ATTEMPTS {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        let sized = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if sized != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let queried = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if queried == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            return paths;
        }
        if queried != ERROR_INSUFFICIENT_BUFFER {
            return Vec::new();
        }
    }
    Vec::new()
}

fn header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: std::mem::size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

fn source_device(adapter: LUID, id: u32) -> Option<String> {
    let mut request = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            adapter,
            id,
        ),
        ..Default::default()
    };
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    (status == 0).then(|| wide_to_string(&request.viewGdiDeviceName))
}

fn target_name(adapter: LUID, id: u32) -> Option<String> {
    let mut request = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: header::<DISPLAYCONFIG_TARGET_DEVICE_NAME>(
            DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            adapter,
            id,
        ),
        ..Default::default()
    };
    let status = unsafe { DisplayConfigGetDeviceInfo(&mut request.header) };
    let name = wide_to_string(&request.monitorFriendlyDeviceName);
    (status == 0 && !name.trim().is_empty()).then(|| name.trim().to_string())
}

pub fn wide_to_string(wide: &[u16]) -> String {
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_strings_stop_at_nul() {
        let mut wide: Vec<u16> = r"\\.\DISPLAY2".encode_utf16().collect();
        wide.extend([0, 65, 66]);
        assert_eq!(wide_to_string(&wide), r"\\.\DISPLAY2");
        assert_eq!(wide_to_string(&[]), "");
    }

    #[test]
    fn lookup_matches_device_case_insensitively() {
        let names = vec![FriendlyName {
            gdi_device: r"\\.\DISPLAY1".into(),
            name: "DELL U2720Q".into(),
        }];
        assert_eq!(lookup(&names, r"\\.\display1"), Some("DELL U2720Q".into()));
        assert_eq!(lookup(&names, r"\\.\DISPLAY2"), None);
    }
}
