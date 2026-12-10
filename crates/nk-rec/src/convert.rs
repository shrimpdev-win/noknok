use crate::{
    bad,
    capture::{box2d, compile_shader, texture, Capture},
    required,
};
use parking_lot::{Condvar, Mutex};
use std::{
    cell::Cell,
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{s, Interface, Result},
    Win32::{
        Foundation::{HANDLE, RECT},
        Graphics::{
            Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, Direct3D11::*, Dxgi::Common::*,
        },
        Media::MediaFoundation::*,
    },
};

pub(crate) const MAX_WIDTH: u32 = 4096;
pub(crate) const MAX_HEIGHT: u32 = 2304;
pub(crate) const MIN_ENCODED: u32 = 64;
const NV12_POOL_LIMIT: usize = 12;
const POOL_WAIT_TIMEOUT: Duration = Duration::from_millis(40);
const CLICK_BACKUP_SIZE: u32 = 64;
const CLICK_RADIUS: f32 = 20.0;
const CLICK_MARGIN: i32 = 24;

const CLICK_OVERLAY_HLSL: &str = r#"
cbuffer ClickParams : register(b0) {
    float center_x;
    float center_y;
    float radius;
    float alpha;
    float inv_w;
    float inv_h;
    float _pad0;
    float _pad1;
};

struct VSOut {
    float4 pos : SV_Position;
    float2 px  : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID) {
    float cx = ((id & 1) != 0) ? 1.0 : -1.0;
    float cy = ((id & 2) != 0) ? 1.0 : -1.0;
    float extent = radius + 2.0;
    float2 p = float2(center_x, center_y) + float2(cx, cy) * extent;
    float2 ndc = float2(p.x * inv_w * 2.0 - 1.0, 1.0 - p.y * inv_h * 2.0);
    VSOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.px = p;
    return o;
}

float4 ps_main(VSOut inp) : SV_Target {
    float2 d = inp.px - float2(center_x, center_y);
    float dist = length(d);
    float outer = 1.0 - smoothstep(radius - 0.75, radius + 0.75, dist);
    if (outer <= 0.001) {
        discard;
    }
    float inner_edge = smoothstep(radius - 2.5, radius - 1.5, dist);
    float ring_alpha = lerp(70.0 / 255.0, 180.0 / 255.0, inner_edge);
    return float4(1.0, 195.0 / 255.0, 34.0 / 255.0, ring_alpha * alpha * outer);
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct ClickParams {
    center_x: f32,
    center_y: f32,
    radius: f32,
    alpha: f32,
    inv_w: f32,
    inv_h: f32,
    _pad0: f32,
    _pad1: f32,
}

pub(crate) fn dimensions(w: u32, h: u32) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= MAX_WIDTH && h <= MAX_HEIGHT) {
        return (w, h);
    }
    let max_w = u64::from(MAX_WIDTH);
    let max_h = u64::from(MAX_HEIGHT);
    let wu = u64::from(w);
    let hu = u64::from(h);
    if max_w * hu <= max_h * wu {
        let nh = (((hu * max_w + wu) / (wu * 2)) * 2).clamp(2, max_h) as u32;
        (MAX_WIDTH, nh)
    } else {
        let nw = (((wu * max_h + hu) / (hu * 2)) * 2).clamp(2, max_w) as u32;
        (nw, MAX_HEIGHT)
    }
}
pub(crate) fn even(v: u32) -> u32 {
    v + (v & 1)
}
pub(crate) fn encoded_size(w: u32, h: u32) -> (u32, u32) {
    (even(w).max(MIN_ENCODED), even(h).max(MIN_ENCODED))
}

fn click_backup_box(cx: i32, cy: i32, cap_w: u32, cap_h: u32) -> Option<(u32, u32, u32, u32)> {
    let max_w = cap_w as i32;
    let max_h = cap_h as i32;
    if max_w <= 0 || max_h <= 0 {
        return None;
    }
    let x = (cx - CLICK_MARGIN).clamp(0, max_w) as u32;
    let y = (cy - CLICK_MARGIN).clamp(0, max_h) as u32;
    let x1 = (cx + CLICK_MARGIN + 1).clamp(0, max_w) as u32;
    let y1 = (cy + CLICK_MARGIN + 1).clamp(0, max_h) as u32;
    let w = x1.saturating_sub(x);
    let h = y1.saturating_sub(y);
    if w == 0 || h == 0 || w > CLICK_BACKUP_SIZE || h > CLICK_BACKUP_SIZE {
        return None;
    }
    Some((x, y, w, h))
}

struct MappedGuard<'a> {
    ctx: &'a ID3D11DeviceContext,
    res: &'a ID3D11Texture2D,
}
impl Drop for MappedGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.ctx.Unmap(self.res, 0);
        }
    }
}

/// GPU-only click highlight renderer with a 64x64 VRAM backup texture (zero CPU `Map(READ)`).
struct GpuClickOverlay {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    cbuf: ID3D11Buffer,
    backup_tex: ID3D11Texture2D,
}

struct ClickRestoreGuard<'a> {
    ctx: &'a ID3D11DeviceContext,
    canvas: &'a ID3D11Texture2D,
    backup: ID3D11Texture2D,
    rect: (u32, u32, u32, u32),
}

impl Drop for ClickRestoreGuard<'_> {
    fn drop(&mut self) {
        let (x, y, w, h) = self.rect;
        unsafe {
            self.ctx.CopySubresourceRegion(
                self.canvas,
                0,
                x,
                y,
                0,
                &self.backup,
                0,
                Some(&box2d(0, 0, w, h)),
            );
        }
    }
}

impl GpuClickOverlay {
    fn new(dev: &ID3D11Device) -> Result<Self> {
        let vs_code = compile_shader(CLICK_OVERLAY_HLSL, s!("vs_main"), s!("vs_4_0"))?;
        let ps_code = compile_shader(CLICK_OVERLAY_HLSL, s!("ps_main"), s!("ps_4_0"))?;
        unsafe {
            let mut vs = None;
            dev.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            let vs = required(vs)?;

            let mut ps = None;
            dev.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            let ps = required(ps)?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_SRC_ALPHA,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut blend = None;
            dev.CreateBlendState(&blend_desc, Some(&mut blend))?;
            let blend = required(blend)?;

            let rs_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            dev.CreateRasterizerState(&rs_desc, Some(&mut raster))?;
            let raster = required(raster)?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<ClickParams>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            dev.CreateBuffer(&cb_desc, None, Some(&mut cbuf))?;
            let cbuf = required(cbuf)?;

            let backup_desc = D3D11_TEXTURE2D_DESC {
                Width: CLICK_BACKUP_SIZE,
                Height: CLICK_BACKUP_SIZE,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: 0,
                CPUAccessFlags: 0,
                ..Default::default()
            };
            let mut backup_tex = None;
            dev.CreateTexture2D(&backup_desc, None, Some(&mut backup_tex))?;
            let backup_tex = required(backup_tex)?;

            Ok(Self {
                vs,
                ps,
                blend,
                raster,
                cbuf,
                backup_tex,
            })
        }
    }

    fn draw<'a>(&self, cap: &'a Capture, (cx, cy): (i32, i32)) -> Option<ClickRestoreGuard<'a>> {
        let rect @ (x, y, w, h) = click_backup_box(cx, cy, cap.w, cap.h)?;
        unsafe {
            // 1. GPU-to-GPU background backup into 64x64 VRAM texture (0 CPU stalls).
            cap.ctx.CopySubresourceRegion(
                &self.backup_tex,
                0,
                0,
                0,
                0,
                &cap.canvas,
                0,
                Some(&box2d(x, y, w, h)),
            );

            // 2. Render anti-aliased click ring directly onto cap.canvas via HLSL alpha blend.
            let params = ClickParams {
                center_x: cx as f32 + 0.5,
                center_y: cy as f32 + 0.5,
                radius: CLICK_RADIUS,
                alpha: 1.0,
                inv_w: 1.0 / (cap.canvas_w.max(1) as f32),
                inv_h: 1.0 / (cap.canvas_h.max(1) as f32),
                _pad0: 0.0,
                _pad1: 0.0,
            };
            cap.ctx.UpdateSubresource(
                &self.cbuf,
                0,
                None,
                (&params as *const ClickParams).cast(),
                0,
                0,
            );
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: cap.canvas_w as f32,
                Height: cap.canvas_h as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let scissor = RECT {
                left: 0,
                top: 0,
                right: cap.w as i32,
                bottom: cap.h as i32,
            };
            cap.ctx
                .OMSetRenderTargets(Some(&[Some(cap.view.clone())]), None);
            cap.ctx.OMSetBlendState(&self.blend, None, 0xFFFF_FFFF);
            cap.ctx.RSSetState(&self.raster);
            cap.ctx.RSSetViewports(Some(&[vp]));
            cap.ctx.RSSetScissorRects(Some(&[scissor]));
            cap.ctx.IASetInputLayout(None);
            cap.ctx
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            cap.ctx.VSSetShader(&self.vs, None);
            cap.ctx.PSSetShader(&self.ps, None);
            cap.ctx
                .VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            cap.ctx
                .PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            cap.ctx.Draw(4, 0);

            // Unbind RTV/blend/shaders/cbufs/scissor/viewports so VideoProcessorBlt & HW MFT see clean D3D11 state.
            cap.ctx.PSSetShaderResources(0, Some(&[None]));
            cap.ctx.PSSetSamplers(0, Some(&[None]));
            cap.ctx.VSSetConstantBuffers(0, Some(&[None]));
            cap.ctx.PSSetConstantBuffers(0, Some(&[None]));
            cap.ctx.OMSetRenderTargets(None, None);
            cap.ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
            cap.ctx.VSSetShader(None, None);
            cap.ctx.PSSetShader(None, None);
            cap.ctx.RSSetScissorRects(None);
            cap.ctx.RSSetViewports(None);
            cap.ctx.RSSetState(None);
        }
        Some(ClickRestoreGuard {
            ctx: &cap.ctx,
            canvas: &cap.canvas,
            backup: self.backup_tex.clone(),
            rect,
        })
    }
}

enum OverlayState {
    Pending,
    Ready(GpuClickOverlay),
    Unavailable,
}

impl OverlayState {
    fn apply<'a>(
        &mut self,
        cap: &'a Capture,
        click: Option<(i32, i32)>,
    ) -> Option<ClickRestoreGuard<'a>> {
        let pos = click?;
        if matches!(self, Self::Pending) {
            match GpuClickOverlay::new(&cap.dev) {
                Ok(ov) => *self = Self::Ready(ov),
                Err(e) => {
                    log::warn!("GPU 클릭 하이라이트 셰이더 초기화 실패(스킵): {e}");
                    *self = Self::Unavailable;
                    return None;
                }
            }
        }
        match self {
            Self::Ready(ov) => ov.draw(cap, pos),
            Self::Pending | Self::Unavailable => None,
        }
    }
}

#[allow(dead_code)]
mod tracked {
    use parking_lot::{Condvar, Mutex};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use windows::{
        core::{implement, Error, Ref, Result},
        Win32::{
            Foundation::E_NOTIMPL,
            Media::MediaFoundation::{IMFAsyncCallback, IMFAsyncCallback_Impl, IMFAsyncResult},
        },
    };

    #[implement(IMFAsyncCallback)]
    pub(super) struct SlotReleaseCallback {
        pub(super) in_use: Arc<AtomicBool>,
        pub(super) epoch: Arc<(Mutex<u64>, Condvar)>,
    }

    impl IMFAsyncCallback_Impl for SlotReleaseCallback_Impl {
        fn GetParameters(&self, _pdwflags: *mut u32, _pdwqueue: *mut u32) -> Result<()> {
            Err(Error::from_hresult(E_NOTIMPL))
        }

        fn Invoke(&self, _pasyncresult: Ref<IMFAsyncResult>) -> Result<()> {
            self.in_use.store(false, Ordering::Release);
            {
                let mut gen = self.epoch.0.lock();
                *gen = gen.wrapping_add(1);
            }
            self.epoch.1.notify_all();
            Ok(())
        }
    }
}

struct SlotLeaseGuard {
    in_use: Arc<AtomicBool>,
    epoch: Arc<(Mutex<u64>, Condvar)>,
    armed: bool,
}

impl SlotLeaseGuard {
    fn new(in_use: Arc<AtomicBool>, epoch: Arc<(Mutex<u64>, Condvar)>) -> Self {
        Self {
            in_use,
            epoch,
            armed: true,
        }
    }

    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for SlotLeaseGuard {
    fn drop(&mut self) {
        if self.armed {
            self.in_use.store(false, Ordering::Release);
            {
                let mut gen = self.epoch.0.lock();
                *gen = gen.wrapping_add(1);
            }
            self.epoch.1.notify_all();
        }
    }
}

struct PoolSlot<T> {
    res: T,
    in_use: Arc<AtomicBool>,
}

struct SlotPool<T> {
    slots: Vec<PoolSlot<T>>,
    limit: usize,
    cursor: usize,
    epoch: Arc<(Mutex<u64>, Condvar)>,
}

impl<T> SlotPool<T> {
    fn new(limit: usize) -> Self {
        Self {
            slots: Vec::with_capacity(limit),
            limit,
            cursor: 0,
            epoch: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    fn try_claim_idle(&mut self) -> Option<(usize, SlotLeaseGuard)> {
        let len = self.slots.len();
        for offset in 0..len {
            let idx = (self.cursor + offset) % len;
            if self.slots[idx]
                .in_use
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.cursor = (idx + 1) % len;
                let guard = SlotLeaseGuard::new(
                    Arc::clone(&self.slots[idx].in_use),
                    Arc::clone(&self.epoch),
                );
                return Some((idx, guard));
            }
        }
        None
    }

    fn acquire<E>(
        &mut self,
        timeout: Duration,
        alloc: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<Option<(usize, SlotLeaseGuard)>, E> {
        if let Some(found) = self.try_claim_idle() {
            return Ok(Some(found));
        }
        if self.slots.len() < self.limit {
            let res = alloc()?;
            let in_use = Arc::new(AtomicBool::new(true));
            let guard = SlotLeaseGuard::new(Arc::clone(&in_use), Arc::clone(&self.epoch));
            let idx = self.slots.len();
            self.slots.push(PoolSlot { res, in_use });
            self.cursor = (idx + 1) % self.slots.len();
            return Ok(Some((idx, guard)));
        }
        // Pool is saturated at `self.limit`: wait on release notifications up to `timeout`
        // without ever allocating a slot beyond the VRAM ceiling.
        let deadline = Instant::now() + timeout;
        loop {
            let observed = *self.epoch.0.lock();
            if let Some(found) = self.try_claim_idle() {
                return Ok(Some(found));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let mut gen = self.epoch.0.lock();
            if *gen == observed {
                let _ = self.epoch.1.wait_until(&mut gen, deadline);
            }
        }
    }
}

pub(crate) struct DxgiLock<'a> {
    manager: &'a IMFDXGIDeviceManager,
    handle: HANDLE,
    _device: Option<ID3D11Device>,
}

impl<'a> DxgiLock<'a> {
    fn acquire(manager: &'a IMFDXGIDeviceManager, slot: &Cell<HANDLE>) -> Result<Self> {
        unsafe {
            let mut handle = slot.get();
            if handle.is_invalid() {
                handle = manager.OpenDeviceHandle()?;
                slot.set(handle);
            }
            let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
            match manager.LockDevice(handle, &ID3D11Device::IID, &mut raw, true) {
                Ok(()) => Ok(Self {
                    manager,
                    handle,
                    _device: (!raw.is_null()).then(|| ID3D11Device::from_raw(raw)),
                }),
                Err(e) if e.code() == MF_E_DXGI_NEW_VIDEO_DEVICE => {
                    // Device was reset via IMFDXGIDeviceManager::ResetDevice after OpenDeviceHandle;
                    // close the stale handle, reopen a fresh handle, and acquire the lock once more.
                    slot.set(HANDLE::default());
                    let _ = manager.CloseDeviceHandle(handle);
                    handle = manager.OpenDeviceHandle()?;
                    slot.set(handle);
                    raw = std::ptr::null_mut();
                    manager.LockDevice(handle, &ID3D11Device::IID, &mut raw, true)?;
                    Ok(Self {
                        manager,
                        handle,
                        _device: (!raw.is_null()).then(|| ID3D11Device::from_raw(raw)),
                    })
                }
                Err(e) => Err(e),
            }
        }
    }
}

impl Drop for DxgiLock<'_> {
    fn drop(&mut self) {
        self._device = None;
        unsafe {
            let _ = self.manager.UnlockDevice(self.handle, false);
        }
    }
}

struct GpuSlot {
    _tex: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    buf: IMFMediaBuffer,
    len: u32,
}

pub(crate) enum FrameOut {
    Sample(IMFSample),
    Busy,
}

pub(crate) struct Gpu {
    device: ID3D11VideoDevice,
    ctx: ID3D11VideoContext,
    unit: ID3D11VideoProcessor,
    config: ID3D11VideoProcessorEnumerator,
    input: ID3D11VideoProcessorInputView,
    manager: IMFDXGIDeviceManager,
    device_handle: Cell<HANDLE>,
    reset_token: u32,
    w: u32,
    h: u32,
    pool: SlotPool<GpuSlot>,
    overlay: OverlayState,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        let handle = self.device_handle.get();
        if !handle.is_invalid() {
            unsafe {
                let _ = self.manager.CloseDeviceHandle(handle);
            }
        }
    }
}

impl Gpu {
    pub fn new(cap: &Capture, fps: u32) -> Result<Self> {
        let (manager, reset_token) = unsafe {
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = required(manager)?;
            manager.ResetDevice(&cap.dev, token)?;
            (manager, token)
        };
        Self::with_manager(cap, fps, manager, reset_token)
    }

    pub fn with_manager(
        cap: &Capture,
        fps: u32,
        manager: IMFDXGIDeviceManager,
        reset_token: u32,
    ) -> Result<Self> {
        unsafe {
            let (cw, ch) = dimensions(cap.w, cap.h);
            let (w, h) = encoded_size(cw, ch);
            let device: ID3D11VideoDevice = cap.dev.cast()?;
            let ctx: ID3D11VideoContext = cap.ctx.cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            };
            let config =
                device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: cap.canvas_w,
                    InputHeight: cap.canvas_h,
                    OutputFrameRate: rate,
                    OutputWidth: w,
                    OutputHeight: h,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
            let unit = device.CreateVideoProcessor(&config, 0)?;
            let mut input = None;
            device.CreateVideoProcessorInputView(
                &cap.canvas,
                &config,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut input),
            )?;
            ctx.VideoProcessorSetStreamAutoProcessingMode(&unit, 0, false);
            ctx.VideoProcessorSetStreamFrameFormat(&unit, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            if let Ok(ctx1) = ctx.cast::<ID3D11VideoContext1>() {
                ctx1.VideoProcessorSetStreamColorSpace1(
                    &unit,
                    0,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                ctx1.VideoProcessorSetOutputColorSpace1(
                    &unit,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                );
            } else {
                let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1 << 2) | (2 << 4), // BT.709, full range 0..255
                };
                let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                    _bitfield: (1 << 2) | (1 << 4), // BT.709, studio range 16..235
                };
                ctx.VideoProcessorSetStreamColorSpace(&unit, 0, &in_cs);
                ctx.VideoProcessorSetOutputColorSpace(&unit, &out_cs);
            }
            let bg = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    RGBA: D3D11_VIDEO_COLOR_RGBA {
                        R: 0.0,
                        G: 0.0,
                        B: 0.0,
                        A: 1.0,
                    },
                },
            };
            ctx.VideoProcessorSetOutputBackgroundColor(&unit, false, &bg);
            let (src_w, src_h, dst_w, dst_h) = if (cw, ch) == (cap.w, cap.h) {
                let ew = even(cap.w).min(cap.canvas_w).min(w);
                let eh = even(cap.h).min(cap.canvas_h).min(h);
                (ew, eh, ew, eh)
            } else {
                (cap.w, cap.h, cw, ch)
            };
            if (src_w, src_h) != (cap.canvas_w, cap.canvas_h) || (dst_w, dst_h) != (w, h) {
                ctx.VideoProcessorSetStreamSourceRect(
                    &unit,
                    0,
                    true,
                    Some(&RECT {
                        left: 0,
                        top: 0,
                        right: src_w as i32,
                        bottom: src_h as i32,
                    }),
                );
                ctx.VideoProcessorSetStreamDestRect(
                    &unit,
                    0,
                    true,
                    Some(&RECT {
                        left: 0,
                        top: 0,
                        right: dst_w as i32,
                        bottom: dst_h as i32,
                    }),
                );
                ctx.VideoProcessorSetOutputTargetRect(
                    &unit,
                    true,
                    Some(&RECT {
                        left: 0,
                        top: 0,
                        right: w as i32,
                        bottom: h as i32,
                    }),
                );
            }
            let input = required(input)?;
            let device_handle = Cell::new(manager.OpenDeviceHandle()?);
            Ok(Self {
                device,
                ctx,
                unit,
                config,
                input,
                manager,
                device_handle,
                reset_token,
                w,
                h,
                pool: SlotPool::new(NV12_POOL_LIMIT),
                overlay: OverlayState::Pending,
            })
        }
    }

    pub fn manager_with_token(&self) -> (IMFDXGIDeviceManager, u32) {
        (self.manager.clone(), self.reset_token)
    }

    pub fn lock_device(&self) -> Result<DxgiLock<'_>> {
        DxgiLock::acquire(&self.manager, &self.device_handle)
    }

    fn allocate_slot(
        dev: &ID3D11Device,
        video_dev: &ID3D11VideoDevice,
        config: &ID3D11VideoProcessorEnumerator,
        w: u32,
        h: u32,
    ) -> Result<GpuSlot> {
        unsafe {
            let tex = texture(dev, w, h, DXGI_FORMAT_NV12, false)?;
            let mut view = None;
            video_dev.CreateVideoProcessorOutputView(
                &tex,
                config,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut view),
            )?;
            let view = required(view)?;
            let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &tex, 0, false)?;
            let len = buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?;
            buf.SetCurrentLength(len)?;
            Ok(GpuSlot {
                _tex: tex,
                view,
                buf,
                len,
            })
        }
    }

    fn blit(&self, view: &ID3D11VideoProcessorOutputView) -> Result<()> {
        unsafe {
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(self.input.clone())),
                ..Default::default()
            };
            let result =
                self.ctx
                    .VideoProcessorBlt(&self.unit, view, 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result
        }
    }

    pub fn frame(&mut self, cap: &Capture, click: Option<(i32, i32)>) -> Result<FrameOut> {
        let video_dev = &self.device;
        let config = &self.config;
        let (w, h) = (self.w, self.h);
        // Acquire an idle slot BEFORE drawing click overlay or locking DXGI so Busy
        // skips overlay work completely and never holds DxgiLock across pool waits.
        let Some((idx, guard)) = self.pool.acquire(POOL_WAIT_TIMEOUT, || {
            Self::allocate_slot(&cap.dev, video_dev, config, w, h)
        })?
        else {
            return Ok(FrameOut::Busy);
        };
        let view = self.pool.slots[idx].res.view.clone();
        {
            let _dxgi_lock = DxgiLock::acquire(&self.manager, &self.device_handle)?;
            let _restore = self.overlay.apply(cap, click);
            let blit_res = self.blit(&view);
            drop(_restore);
            blit_res?;
            unsafe {
                cap.ctx.Flush();
            }
        }
        unsafe {
            let slot = &self.pool.slots[idx];
            slot.res.buf.SetCurrentLength(slot.res.len)?;
            let sample = MFCreateVideoSampleFromSurface(None)?;
            sample.AddBuffer(&slot.res.buf)?;
            let tracked_sample: IMFTrackedSample = sample.cast()?;
            let cb: IMFAsyncCallback = tracked::SlotReleaseCallback {
                in_use: Arc::clone(&slot.in_use),
                epoch: Arc::clone(&self.pool.epoch),
            }
            .into();
            tracked_sample.SetAllocator(&cb, None)?;
            guard.disarm();
            Ok(FrameOut::Sample(sample))
        }
    }
}

pub(crate) struct Cpu {
    staging: ID3D11Texture2D,
    last_buf: Option<IMFMediaBuffer>,
    overlay: OverlayState,
}

impl Cpu {
    pub fn new(cap: &Capture) -> Result<Self> {
        Ok(Self {
            staging: texture(
                &cap.dev,
                cap.canvas_w,
                cap.canvas_h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                true,
            )?,
            last_buf: None,
            overlay: OverlayState::Pending,
        })
    }

    fn wrap_buffer(buf: &IMFMediaBuffer) -> Result<IMFSample> {
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(buf)?;
            Ok(sample)
        }
    }

    pub fn reuse_last(&self) -> Result<Option<IMFSample>> {
        self.last_buf.as_ref().map(Self::wrap_buffer).transpose()
    }

    pub fn frame(&mut self, cap: &Capture) -> Result<IMFSample> {
        unsafe {
            cap.ctx.CopyResource(&self.staging, &cap.canvas);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            cap.ctx
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let _unmap = MappedGuard {
                ctx: &cap.ctx,
                res: &self.staging,
            };
            let cap_w = cap.w as usize;
            let cap_h = cap.h as usize;
            let pitch = mapped.RowPitch as usize;
            let row_bytes = cap_w
                .checked_mul(4)
                .ok_or_else(|| bad("프레임 너비 초과"))?;
            let total_src = pitch
                .checked_mul(cap_h)
                .ok_or_else(|| bad("프레임 버퍼 크기 초과"))?;
            if mapped.pData.is_null() || pitch < row_bytes || cap_w == 0 || cap_h == 0 {
                return Err(bad("스테이징 버퍼 매핑 오류"));
            }
            let (cw_u, ch_u) = dimensions(cap.w, cap.h);
            let (ew_u, eh_u) = encoded_size(cw_u, ch_u);
            let (cw, ch) = (cw_u as usize, ch_u as usize);
            let (w, h) = (ew_u as usize, eh_u as usize);
            let y_len = w.checked_mul(h).ok_or_else(|| bad("출력 버퍼 크기 초과"))?;
            let nv12_len = y_len
                .checked_mul(3)
                .map(|n| n / 2)
                .ok_or_else(|| bad("출력 버퍼 크기 초과"))?;
            let src = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_src);
            let mut out = vec![128; nv12_len];
            let (luma, chroma) = out.split_at_mut(y_len);
            // BT.709 Studio Range (16..235 luma, 16..240 chroma) matching encode.rs metadata.
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    let (mut rs, mut gs, mut bs) = (0, 0, 0);
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let (px, py) = (x + dx, y + dy);
                            // Replicate last valid right/bottom edge pixel into padding to avoid
                            // 4:2:0 chroma desaturation along odd or minimum-padded borders.
                            let cx = px.min(cw - 1);
                            let cy = py.min(ch - 1);
                            let sx = (cx * cap_w / cw).min(cap_w - 1);
                            let sy = (cy * cap_h / ch).min(cap_h - 1);
                            let i = sy * pitch + sx * 4;
                            let (r, g, b) = (
                                i32::from(src[i + 2]),
                                i32::from(src[i + 1]),
                                i32::from(src[i]),
                            );
                            luma[py * w + px] =
                                (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
                            rs += r;
                            gs += g;
                            bs += b;
                        }
                    }
                    let i = y / 2 * w + x;
                    chroma[i] = (((-26 * rs - 86 * gs + 112 * bs + 512) >> 10) + 128) as u8;
                    chroma[i + 1] = (((112 * rs - 102 * gs - 10 * bs + 512) >> 10) + 128) as u8;
                }
            }
            drop(_unmap);
            let buf = crate::encode::bytes(&out)?;
            self.last_buf = Some(buf.clone());
            Self::wrap_buffer(&buf)
        }
    }
}

pub(crate) enum Converter {
    Gpu(Gpu),
    Cpu(Cpu),
}

impl Converter {
    pub fn manager_with_token(&self) -> Option<(IMFDXGIDeviceManager, u32)> {
        match self {
            Self::Gpu(g) => Some(g.manager_with_token()),
            Self::Cpu(_) => None,
        }
    }

    pub fn lock_device(&self) -> Result<Option<DxgiLock<'_>>> {
        match self {
            Self::Gpu(g) => g.lock_device().map(Some),
            Self::Cpu(_) => Ok(None),
        }
    }

    pub fn frame(
        &mut self,
        cap: &Capture,
        click: Option<(i32, i32)>,
        fresh: bool,
    ) -> Result<FrameOut> {
        match self {
            Self::Gpu(g) => {
                // Always blit into a dedicated tracked slot so every in-flight IMFSample
                // owns its surface and timestamp exclusively across threads.
                g.frame(cap, click)
            }
            Self::Cpu(c) => {
                if !fresh {
                    if let Some(sample) = c.reuse_last()? {
                        return Ok(FrameOut::Sample(sample));
                    }
                }
                let _restore = c.overlay.apply(cap, click);
                Ok(FrameOut::Sample(c.frame(cap)?))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use windows::Win32::Foundation::E_NOTIMPL;

    #[test]
    fn slot_pool_enforces_limit_waits_and_reuses_on_callback_release() {
        assert_eq!(NV12_POOL_LIMIT, 12);
        let mut pool: SlotPool<usize> = SlotPool::new(NV12_POOL_LIMIT);
        let mut allocs = 0usize;

        // Fill all 12 slots; each acquired slot is marked in_use and disarmed (in flight).
        for expected in 0..NV12_POOL_LIMIT {
            let (idx, guard) = pool
                .acquire(Duration::from_millis(5), || {
                    let id = allocs;
                    allocs += 1;
                    Ok::<usize, ()>(id)
                })
                .unwrap()
                .expect("slot available below limit");
            assert_eq!(idx, expected);
            assert_eq!(pool.slots[idx].res, expected);
            assert!(pool.slots[idx].in_use.load(Ordering::Acquire));
            guard.disarm();
        }
        assert_eq!(pool.slots.len(), NV12_POOL_LIMIT);
        assert_eq!(allocs, NV12_POOL_LIMIT);

        // Saturated pool must NEVER allocate a 13th slot; returns None (Busy) after timeout.
        let busy = pool
            .acquire(Duration::from_millis(15), || {
                allocs += 1;
                Ok::<usize, ()>(999)
            })
            .unwrap();
        assert!(busy.is_none());
        assert_eq!(pool.slots.len(), NV12_POOL_LIMIT);
        assert_eq!(allocs, NV12_POOL_LIMIT);

        // Background thread invokes the actual IMFAsyncCallback COM object for slot #5,
        // waking the waiting acquire() without exceeding the 12-slot VRAM ceiling.
        let cb: IMFAsyncCallback = tracked::SlotReleaseCallback {
            in_use: Arc::clone(&pool.slots[5].in_use),
            epoch: Arc::clone(&pool.epoch),
        }
        .into();
        let mut flags = 0u32;
        let mut queue = 0u32;
        let params_err = unsafe { cb.GetParameters(&mut flags, &mut queue) }.unwrap_err();
        assert_eq!(params_err.code(), E_NOTIMPL);

        let release_in_use = Arc::clone(&pool.slots[5].in_use);
        let release_epoch = Arc::clone(&pool.epoch);
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(15));
            let cb_worker: IMFAsyncCallback = tracked::SlotReleaseCallback {
                in_use: release_in_use,
                epoch: release_epoch,
            }
            .into();
            unsafe {
                cb_worker.Invoke(None).unwrap();
            }
        });

        let (reused_idx, guard) = pool
            .acquire(Duration::from_millis(250), || {
                allocs += 1;
                Ok::<usize, ()>(999)
            })
            .unwrap()
            .expect("callback must wake waiting pool acquire");
        releaser.join().unwrap();
        assert_eq!(reused_idx, 5);
        assert_eq!(pool.slots.len(), NV12_POOL_LIMIT);
        assert_eq!(allocs, NV12_POOL_LIMIT);

        // Dropping an armed SlotLeaseGuard (e.g. SetAllocator failure) rolls back in_use immediately.
        drop(guard);
        assert!(!pool.slots[5].in_use.load(Ordering::Acquire));
        let (reclaimed_idx, guard2) = pool
            .acquire(Duration::from_millis(1), || Ok::<usize, ()>(999))
            .unwrap()
            .expect("rolled-back slot must be immediately reusable");
        assert_eq!(reclaimed_idx, 5);
        drop(guard2);
    }

    #[test]
    fn click_overlay_hlsl_compiles_with_d3dcompile() {
        let vs = compile_shader(CLICK_OVERLAY_HLSL, s!("vs_main"), s!("vs_4_0"))
            .expect("CLICK_OVERLAY_HLSL vs_main must compile");
        let ps = compile_shader(CLICK_OVERLAY_HLSL, s!("ps_main"), s!("ps_4_0"))
            .expect("CLICK_OVERLAY_HLSL ps_main must compile");
        assert!(vs.len() >= 4 && &vs[..4] == b"DXBC");
        assert!(ps.len() >= 4 && &ps[..4] == b"DXBC");
    }

    #[test]
    fn click_backup_box_clamps_corners_and_bounds() {
        assert_eq!(click_backup_box(100, 100, 640, 360), Some((76, 76, 49, 49)));
        assert_eq!(click_backup_box(2, 2, 641, 361), Some((0, 0, 27, 27)));
        assert_eq!(
            click_backup_box(640, 360, 641, 361),
            Some((616, 336, 25, 25))
        );
        assert_eq!(click_backup_box(-50, -50, 640, 360), None);
        assert_eq!(click_backup_box(700, 400, 640, 360), None);
        assert_eq!(click_backup_box(10, 10, 0, 0), None);
    }
}
