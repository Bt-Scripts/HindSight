use std::ops::Deref;
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_VIDEO_ENCODER,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

use super::error::{GpuError, WinContext};

pub struct Pool<T> {
    items: Vec<T>,
    free_tx: Sender<usize>,
    free_rx: Receiver<usize>,
}

pub struct Pooled<T>(Arc<Slot<T>>);

struct Slot<T> {
    item: T,
    index: usize,
    home: Sender<usize>,
}

impl<T> Drop for Slot<T> {
    fn drop(&mut self) {
        let _ = self.home.send(self.index);
    }
}

impl<T> Clone for Pooled<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Deref for Pooled<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0.item
    }
}

impl<T> Pooled<T> {
    pub fn index(&self) -> usize {
        self.0.index
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: Clone> Pool<T> {
    pub fn new(items: Vec<T>) -> Self {
        let (free_tx, free_rx) = unbounded();
        for index in 0..items.len() {
            let _ = free_tx.send(index);
        }
        Self {
            items,
            free_tx,
            free_rx,
        }
    }

    pub fn acquire(&self) -> Option<Pooled<T>> {
        let index = self.free_rx.try_recv().ok()?;
        let item = self.items.get(index)?.clone();
        Some(Pooled(Arc::new(Slot {
            item,
            index,
            home: self.free_tx.clone(),
        })))
    }

    pub fn capacity(&self) -> usize {
        self.items.len()
    }

    pub fn available(&self) -> usize {
        self.free_rx.len()
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }
}

pub type Nv12Texture = Pooled<ID3D11Texture2D>;

const NV12_BIND_CHOICES: [u32; 3] = [
    D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_VIDEO_ENCODER.0 as u32,
    D3D11_BIND_RENDER_TARGET.0 as u32 | D3D11_BIND_SHADER_RESOURCE.0 as u32,
    D3D11_BIND_RENDER_TARGET.0 as u32,
];

pub fn create_nv12_textures(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    count: usize,
) -> Result<Vec<ID3D11Texture2D>, GpuError> {
    let bind = pick_nv12_bind_flags(device, width, height)?;
    (0..count)
        .map(|_| create_texture(device, &nv12_desc(width, height, bind)))
        .collect()
}

fn pick_nv12_bind_flags(device: &ID3D11Device, width: u32, height: u32) -> Result<u32, GpuError> {
    let mut last = None;
    for bind in NV12_BIND_CHOICES {
        match create_texture(device, &nv12_desc(width, height, bind)) {
            Ok(_) => return Ok(bind),
            Err(err) if err.is_device_lost() => return Err(err),
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or(GpuError::Unsupported("NV12 render target textures")))
}

fn nv12_desc(width: u32, height: u32, bind: u32) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    }
}

pub fn create_texture(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D, GpuError> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }.ctx("CreateTexture2D")?;
    texture.ok_or(GpuError::Missing("CreateTexture2D"))
}

pub fn texture_desc(texture: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    desc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_until_empty() {
        let pool = Pool::new(vec![10, 20, 30]);
        let a = pool.acquire();
        let b = pool.acquire();
        let c = pool.acquire();
        assert!(a.is_some() && b.is_some() && c.is_some());
        assert!(pool.acquire().is_none());
        assert_eq!(pool.available(), 0);
    }

    #[test]
    fn item_returns_only_after_last_handle_drops() {
        let pool = Pool::new(vec![7]);
        let first = pool.acquire().map(|h| (h.clone(), h));
        assert!(pool.acquire().is_none());
        let (one, two) = match first {
            Some(pair) => pair,
            None => panic!("pool should hand out its only item"),
        };
        assert!(one.ptr_eq(&two));
        drop(one);
        assert!(pool.acquire().is_none());
        drop(two);
        let again = pool.acquire();
        assert_eq!(again.as_deref(), Some(&7));
    }

    #[test]
    fn handles_report_their_slot_index() {
        let pool = Pool::new(vec!['a', 'b']);
        let handles: Vec<_> = std::iter::from_fn(|| pool.acquire()).collect();
        let mut indices: Vec<_> = handles.iter().map(Pooled::index).collect();
        indices.sort_unstable();
        assert_eq!(indices, vec![0, 1]);
        assert_eq!(*handles[0], pool.items()[handles[0].index()]);
    }

    #[test]
    fn dropping_pool_before_handle_is_safe() {
        let pool = Pool::new(vec![1u8]);
        let handle = pool.acquire();
        drop(pool);
        drop(handle);
    }
}
