use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, s, w};

use super::super::error::EncodeError;
use super::api;
use super::status;
use super::structs::{
    CreateBitstreamFn, CreateInstanceFn, DestroyEncoderFn, EncodePictureFn, FunctionList,
    InitializeFn, LastErrorFn, LockBitstreamFn, MapInputFn, MaxVersionFn, OpenSessionExFn,
    PresetConfigExFn, RegisterResourceFn, ReleaseHandleFn,
};

type RawProc = unsafe extern "system" fn() -> isize;

pub struct Api {
    pub open_session_ex: OpenSessionExFn,
    pub preset_config_ex: PresetConfigExFn,
    pub initialize: InitializeFn,
    pub create_bitstream: CreateBitstreamFn,
    pub destroy_bitstream: ReleaseHandleFn,
    pub encode_picture: EncodePictureFn,
    pub lock_bitstream: LockBitstreamFn,
    pub unlock_bitstream: ReleaseHandleFn,
    pub map_input: MapInputFn,
    pub unmap_input: ReleaseHandleFn,
    pub register_resource: RegisterResourceFn,
    pub unregister_resource: ReleaseHandleFn,
    pub destroy_encoder: DestroyEncoderFn,
    pub last_error: Option<LastErrorFn>,
    pub driver_max_version: (u32, u32),
    create_instance: CreateInstanceFn,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();

pub fn api() -> Result<&'static Api, EncodeError> {
    API.get_or_init(load_for_process_lifetime)
        .as_ref()
        .map_err(|reason| EncodeError::NoEncoder(reason.clone()))
}

fn load_for_process_lifetime() -> Result<Api, String> {
    let module = open_driver_library()?;
    let reported = query_max_version(module)?;
    let (major, minor) = api::split_max_version(reported);
    if !api::driver_supports_api(reported) {
        return Err(format!(
            "NVIDIA driver supports NVENC API {major}.{minor}, Hindsight needs {}.{}",
            api::API_MAJOR,
            api::API_MINOR
        ));
    }
    let create = instance_factory(module)?;
    let list = fill_function_list(create).map_err(|err| err.to_string())?;
    let loaded = Api::from_list(&list, (major, minor), create)?;
    tracing::debug!("loaded nvEncodeAPI64.dll, driver NVENC API {major}.{minor}");
    Ok(loaded)
}

fn open_driver_library() -> Result<HMODULE, String> {
    unsafe { LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|err| format!("nvEncodeAPI64.dll is not available: {err}"))
}

fn symbol(module: HMODULE, name: PCSTR, label: &str) -> Result<RawProc, String> {
    unsafe { GetProcAddress(module, name) }
        .ok_or_else(|| format!("nvEncodeAPI64.dll does not export {label}"))
}

fn query_max_version(module: HMODULE) -> Result<u32, String> {
    let raw = symbol(
        module,
        s!("NvEncodeAPIGetMaxSupportedVersion"),
        "NvEncodeAPIGetMaxSupportedVersion",
    )?;
    let get_max = unsafe { core::mem::transmute::<RawProc, MaxVersionFn>(raw) };
    let mut reported = 0u32;
    let code = unsafe { get_max(&mut reported) };
    status::check(code, "query the maximum API version").map_err(|err| err.to_string())?;
    Ok(reported)
}

fn instance_factory(module: HMODULE) -> Result<CreateInstanceFn, String> {
    let raw = symbol(
        module,
        s!("NvEncodeAPICreateInstance"),
        "NvEncodeAPICreateInstance",
    )?;
    Ok(unsafe { core::mem::transmute::<RawProc, CreateInstanceFn>(raw) })
}

fn fill_function_list(create: CreateInstanceFn) -> Result<FunctionList, EncodeError> {
    let mut list = FunctionList::zeroed();
    list.version = api::FUNCTION_LIST_VER;
    let code = unsafe { create(&mut list) };
    status::check(code, "create the API instance")?;
    Ok(list)
}

fn required<T>(entry: Option<T>, name: &str) -> Result<T, String> {
    entry.ok_or_else(|| format!("NVENC function table has no {name}"))
}

impl Api {
    pub fn reassert_client_version(&self) -> Result<(), EncodeError> {
        fill_function_list(self.create_instance).map(drop)
    }

    fn from_list(
        list: &FunctionList,
        driver_max_version: (u32, u32),
        create_instance: CreateInstanceFn,
    ) -> Result<Self, String> {
        Ok(Self {
            open_session_ex: required(list.open_encode_session_ex, "NvEncOpenEncodeSessionEx")?,
            preset_config_ex: required(
                list.get_encode_preset_config_ex,
                "NvEncGetEncodePresetConfigEx",
            )?,
            initialize: required(list.initialize_encoder, "NvEncInitializeEncoder")?,
            create_bitstream: required(list.create_bitstream_buffer, "NvEncCreateBitstreamBuffer")?,
            destroy_bitstream: required(
                list.destroy_bitstream_buffer,
                "NvEncDestroyBitstreamBuffer",
            )?,
            encode_picture: required(list.encode_picture, "NvEncEncodePicture")?,
            lock_bitstream: required(list.lock_bitstream, "NvEncLockBitstream")?,
            unlock_bitstream: required(list.unlock_bitstream, "NvEncUnlockBitstream")?,
            map_input: required(list.map_input_resource, "NvEncMapInputResource")?,
            unmap_input: required(list.unmap_input_resource, "NvEncUnmapInputResource")?,
            register_resource: required(list.register_resource, "NvEncRegisterResource")?,
            unregister_resource: required(list.unregister_resource, "NvEncUnregisterResource")?,
            destroy_encoder: required(list.destroy_encoder, "NvEncDestroyEncoder")?,
            last_error: list.get_last_error_string,
            driver_max_version,
            create_instance,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::api::status as nv_status;
    use super::*;

    unsafe extern "system" fn refuse(_: *mut FunctionList) -> u32 {
        nv_status::UNSUPPORTED_DEVICE
    }

    #[test]
    fn empty_function_table_is_rejected() {
        let list = FunctionList::zeroed();
        let err = Api::from_list(&list, (12, 1), refuse).err();
        assert_eq!(
            err.as_deref(),
            Some("NVENC function table has no NvEncOpenEncodeSessionEx")
        );
    }

    #[test]
    fn loading_never_panics_without_an_nvidia_driver() {
        match api() {
            Ok(loaded) => assert!(loaded.driver_max_version.0 >= api::API_MAJOR),
            Err(err) => assert!(matches!(err, EncodeError::NoEncoder(_))),
        }
    }
}
