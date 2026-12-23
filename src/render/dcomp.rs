use windows::core::Interface;
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionRectangleClip, IDCompositionTarget,
    IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGIFactory6, IDXGISurface, IDXGISwapChain1,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_GPU_PREFERENCE_MINIMUM_POWER, DXGI_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

use super::animation::{EXPANDED_H_DIP, EXPANDED_W_DIP};
use crate::win32::RobiError;

pub struct DCompPipeline {
    pub d2d_factory: ID2D1Factory1,
    pub d2d_context: ID2D1DeviceContext,
    pub dwrite_factory: IDWriteFactory,
    pub dcomp_device: IDCompositionDevice,
    pub swap_chain: IDXGISwapChain1,
    clip: IDCompositionRectangleClip,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    _d3d_device: ID3D11Device,
    _d2d_device: ID2D1Device,
    target_bitmap: Option<ID2D1Bitmap1>,
    swap_w_px: u32,
    swap_h_px: u32,
}

impl DCompPipeline {
    pub fn new(hwnd: HWND, dpi_scale: f32) -> Result<Self, RobiError> {
        let d3d_device = create_low_power_d3d11_device()?;
        let dxgi_device: IDXGIDevice = d3d_device
            .cast()
            .map_err(|e| RobiError::from_hr("cast IDXGIDevice", e))?;

        // SAFETY: Creating a single-threaded D2D1 factory has no window lifetime dependencies.
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| RobiError::from_hr("D2D1CreateFactory", e))?;

        // SAFETY: dxgi_device is valid and shares the UI thread apartment.
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
            .map_err(|e| RobiError::from_hr("ID2D1Factory1::CreateDevice", e))?;

        // SAFETY: d2d_device is valid and created on the UI thread.
        let d2d_context =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
                .map_err(|e| RobiError::from_hr("CreateDeviceContext", e))?;

        // SAFETY: Creating shared DirectWrite factory on the UI thread.
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .map_err(|e| RobiError::from_hr("DWriteCreateFactory", e))?;

        // Fixed max expanded swap-chain size avoids ResizeBuffers thrashing during animations.
        let swap_w_px = (EXPANDED_W_DIP * dpi_scale).ceil().max(1.0) as u32;
        let swap_h_px = (EXPANDED_H_DIP * dpi_scale).ceil().max(1.0) as u32;

        // SAFETY: Creating DXGI factory2 with default flags.
        let dxgi_factory: IDXGIFactory2 =
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }
                .map_err(|e| RobiError::from_hr("CreateDXGIFactory2", e))?;

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: swap_w_px,
            Height: swap_h_px,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };

        // SAFETY: d3d_device matches dxgi_factory; composition swap chain requires no HWND.
        let swap_chain =
            unsafe { dxgi_factory.CreateSwapChainForComposition(&d3d_device, &desc, None) }
                .map_err(|e| RobiError::from_hr("CreateSwapChainForComposition", e))?;

        // SAFETY: dxgi_device is valid for DirectComposition device creation.
        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device) }
                .map_err(|e| RobiError::from_hr("DCompositionCreateDevice", e))?;

        // SAFETY: hwnd is a valid WS_EX_NOREDIRECTIONBITMAP window on this thread.
        let target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| RobiError::from_hr("CreateTargetForHwnd", e))?;

        // SAFETY: dcomp_device creates visual and clip objects owned by this struct.
        let visual = unsafe { dcomp_device.CreateVisual() }
            .map_err(|e| RobiError::from_hr("CreateVisual", e))?;
        // SAFETY: swap_chain is a valid composition swap chain.
        unsafe { visual.SetContent(&swap_chain) }
            .map_err(|e| RobiError::from_hr("SetContent", e))?;

        // SAFETY: Creates rounded rectangle clip attached to visual for zero-thrash morphing.
        let clip = unsafe { dcomp_device.CreateRectangleClip() }
            .map_err(|e| RobiError::from_hr("CreateRectangleClip", e))?;
        // SAFETY: Attaches clip to visual.
        unsafe { visual.SetClip(&clip) }.map_err(|e| RobiError::from_hr("SetClip", e))?;
        // SAFETY: Attaches visual tree root to the HWND composition target.
        unsafe { target.SetRoot(&visual) }.map_err(|e| RobiError::from_hr("SetRoot", e))?;

        let mut pipeline = Self {
            d2d_factory,
            d2d_context,
            dwrite_factory,
            dcomp_device,
            swap_chain,
            clip,
            _target: target,
            _visual: visual,
            _d3d_device: d3d_device,
            _d2d_device: d2d_device,
            target_bitmap: None,
            swap_w_px,
            swap_h_px,
        };
        pipeline.recreate_target_bitmap(dpi_scale)?;
        Ok(pipeline)
    }

    pub fn set_clip_rect_px(&self, left: f32, top: f32, right: f32, bottom: f32, radius: f32) {
        let r = radius
            .min((right - left) * 0.5)
            .min((bottom - top) * 0.5)
            .max(0.0);
        // SAFETY: clip is a valid IDCompositionRectangleClip owned by self on the UI thread.
        unsafe {
            let _ = self.clip.SetLeft2(left);
            let _ = self.clip.SetTop2(top);
            let _ = self.clip.SetRight2(right);
            let _ = self.clip.SetBottom2(bottom);
            let _ = self.clip.SetTopLeftRadiusX2(r);
            let _ = self.clip.SetTopLeftRadiusY2(r);
            let _ = self.clip.SetTopRightRadiusX2(r);
            let _ = self.clip.SetTopRightRadiusY2(r);
            let _ = self.clip.SetBottomLeftRadiusX2(r);
            let _ = self.clip.SetBottomLeftRadiusY2(r);
            let _ = self.clip.SetBottomRightRadiusX2(r);
            let _ = self.clip.SetBottomRightRadiusY2(r);
        }
    }

    pub fn resize_for_dpi(&mut self, dpi_scale: f32) -> Result<(), RobiError> {
        let new_w = (EXPANDED_W_DIP * dpi_scale).ceil().max(1.0) as u32;
        let new_h = (EXPANDED_H_DIP * dpi_scale).ceil().max(1.0) as u32;
        if new_w == self.swap_w_px && new_h == self.swap_h_px {
            let dpi = 96.0 * dpi_scale;
            // SAFETY: Setting DPI on our active UI-thread device context.
            unsafe { self.d2d_context.SetDpi(dpi, dpi) };
            return Ok(());
        }

        // Release target bitmap reference before resizing DXGI swap chain buffers.
        // SAFETY: Detaches target bitmap so no outstanding reference blocks ResizeBuffers.
        unsafe { self.d2d_context.SetTarget(None) };
        self.target_bitmap = None;

        // SAFETY: All back-buffer references have been released above.
        unsafe {
            self.swap_chain.ResizeBuffers(
                2,
                new_w,
                new_h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )
        }
        .map_err(|e| RobiError::from_hr("ResizeBuffers", e))?;

        self.swap_w_px = new_w;
        self.swap_h_px = new_h;
        self.recreate_target_bitmap(dpi_scale)
    }

    pub fn present_and_commit(&self) -> Result<bool, RobiError> {
        // SAFETY: Presenting back buffer 0 synchronously without spin loops.
        let present_hr = unsafe { self.swap_chain.Present(0, DXGI_PRESENT(0)) };
        if present_hr == DXGI_ERROR_DEVICE_REMOVED || present_hr == DXGI_ERROR_DEVICE_RESET {
            return Ok(false);
        }
        if present_hr.is_err() {
            return Err(RobiError::HResult {
                context: "IDXGISwapChain1::Present",
                code: present_hr.0,
            });
        }
        // SAFETY: Commits clip and swap-chain visual changes atomically.
        unsafe { self.dcomp_device.Commit() }
            .map_err(|e| RobiError::from_hr("IDCompositionDevice::Commit", e))?;
        Ok(true)
    }

    fn recreate_target_bitmap(&mut self, dpi_scale: f32) -> Result<(), RobiError> {
        let dpi = 96.0 * dpi_scale;
        // SAFETY: Retrieves buffer 0 as IDXGISurface from our active swap chain.
        let surface: IDXGISurface = unsafe { self.swap_chain.GetBuffer(0) }
            .map_err(|e| RobiError::from_hr("GetBuffer", e))?;

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };

        // SAFETY: surface matches BGRA premultiplied format and props lives on stack.
        let bmp = unsafe {
            self.d2d_context
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))
        }
        .map_err(|e| RobiError::from_hr("CreateBitmapFromDxgiSurface", e))?;

        // SAFETY: Binds bmp as active render target and sets matching monitor DPI.
        unsafe {
            self.d2d_context.SetTarget(&bmp);
            self.d2d_context.SetDpi(dpi, dpi);
        }
        self.target_bitmap = Some(bmp);
        Ok(())
    }
}

/// Strictly selects the minimum-power adapter (iGPU) to avoid waking a sleeping dGPU.
fn create_low_power_d3d11_device() -> Result<ID3D11Device, RobiError> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;

    if let Ok(factory6) =
        // SAFETY: Creating DXGI factory to query minimum-power adapter preference.
        unsafe { CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) }
    {
        if let Ok(adapter) =
            // SAFETY: Enumerates adapter index 0 using DXGI_GPU_PREFERENCE_MINIMUM_POWER.
            unsafe {
                factory6
                    .EnumAdapterByGpuPreference::<windows::Win32::Graphics::Dxgi::IDXGIAdapter1>(
                        0,
                        DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                    )
            }
        {
            let mut device = None;
            // SAFETY: Passing explicit adapter requires D3D_DRIVER_TYPE_UNKNOWN.
            let res = unsafe {
                D3D11CreateDevice(
                    &adapter,
                    D3D_DRIVER_TYPE_UNKNOWN,
                    HMODULE::default(),
                    flags,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
            };
            if res.is_ok() {
                if let Some(dev) = device {
                    return Ok(dev);
                }
            }
        }
    }

    // Fallback to WARP software rasterizer if hardware iGPU creation fails (e.g., headless RDP).
    let mut warp_device = None;
    // SAFETY: D3D_DRIVER_TYPE_WARP requires null adapter.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut warp_device),
            None,
            None,
        )
    }
    .map_err(|e| RobiError::from_hr("D3D11CreateDevice (WARP)", e))?;
    warp_device.ok_or(RobiError::Init("D3D11CreateDevice returned null device"))
}
