use std::sync::Arc;

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, eConsole,
};
use windows::core::{PCWSTR, implement};

use super::com::Event;
use super::error::{AudioResult, WinContext};

#[implement(IMMNotificationClient)]
struct DefaultDeviceWatcher {
    flow: EDataFlow,
    changed: Arc<Event>,
}

impl IMMNotificationClient_Impl for DefaultDeviceWatcher_Impl {
    fn OnDeviceStateChanged(
        &self,
        _device: &PCWSTR,
        _state: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _device: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _device: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == self.flow && role == eConsole {
            return self
                .changed
                .signal()
                .map_err(|error| match error.hresult() {
                    Some(code) => windows::core::Error::from(code),
                    None => windows::core::Error::empty(),
                });
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _device: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

pub struct DeviceWatch {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl DeviceWatch {
    pub fn register(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        changed: Arc<Event>,
    ) -> AudioResult<Self> {
        let client: IMMNotificationClient = DefaultDeviceWatcher { flow, changed }.into();
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }
            .ctx("RegisterEndpointNotificationCallback")?;
        Ok(Self {
            enumerator: enumerator.clone(),
            client,
        })
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}
