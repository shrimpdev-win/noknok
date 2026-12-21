use nk_types::{Rect, Target};
use std::{
    mem::ManuallyDrop,
    time::{Duration, Instant},
};
use windows::{
    core::{factory, s, Error, IInspectable, Interface, Result, BOOL, HRESULT, PCSTR},
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Devices::Display::{
            DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
            DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
            DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
        },
        Foundation::*,
        Graphics::{
            Direct3D::{
                Fxc::{D3DCompile, D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3},
                *,
            },
            Direct3D11::*,
            Dwm::*,
            Dxgi::{
                Common::*, CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice,
                IDXGIFactory1, IDXGIOutput, IDXGIOutput6, DXGI_ERROR_DEVICE_REMOVED,
                DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
            },
            Gdi::*,
        },
        Media::MediaFoundation::{MF_E_DXGI_NEW_VIDEO_DEVICE, MF_E_NEW_VIDEO_DEVICE},
        System::{
            Threading::GetCurrentProcessId,
            WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
        },
        UI::WindowsAndMessaging::{
            GetAncestor, GetWindowThreadProcessId, IsChild, IsIconic, WindowFromPoint, GA_ROOTOWNER,
        },
    },
};

use crate::{bad, capture_changed, required};

pub(crate) const BGRA: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
pub(crate) const RGBA16F: DirectXPixelFormat = DirectXPixelFormat::R16G16B16A16Float;

const DEFAULT_HDR_SDR_WHITE_SCALE: f32 = 3.0; // 240 nits / 80 nits
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(60);
const RESIZE_MAX_WAIT: Duration = Duration::from_millis(250);
const SCALER_FAILURE_COOLDOWN: Duration = Duration::from_secs(1);

const HDR_TONEMAP_HLSL: &str = r#"
cbuffer ToneParams : register(b0) {
    float4 uv_rect;
    float4 uv_clamp;
    float sdr_white_scale;
    float3 _pad;
};

struct VSOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID) {
    float2 t = float2((float)((id << 1) & 2), (float)(id & 2));
    VSOut o;
    o.pos = float4(t.x * 2.0 - 1.0, 1.0 - t.y * 2.0, 0.0, 1.0);
    o.uv = uv_rect.xy + t * uv_rect.zw;
    return o;
}

Texture2D<float4> src_tex : register(t0);
SamplerState linear_samp : register(s0);

float sdr_preserving_tonemap_ch(float x) {
    x = max(x, 0.0);
    if (x <= 0.9) {
        return x;
    }
    float d = x - 0.9;
    return saturate(0.9 + 0.1 * (d / (d + 0.1)));
}

float3 sdr_preserving_tonemap(float3 x) {
    return float3(
        sdr_preserving_tonemap_ch(x.r),
        sdr_preserving_tonemap_ch(x.g),
        sdr_preserving_tonemap_ch(x.b)
    );
}

float linear_to_srgb_ch(float v) {
    v = saturate(v);
    if (v <= 0.0031308) {
        return v * 12.92;
    }
    return 1.055 * pow(max(v, 0.0031308), 1.0 / 2.4) - 0.055;
}

float4 ps_main(VSOut inp) : SV_Target {
    float2 uv = clamp(inp.uv, uv_clamp.xy, uv_clamp.zw);
    float3 rgb = max(src_tex.Sample(linear_samp, uv).rgb, float3(0.0, 0.0, 0.0));
    float3 norm = rgb / max(sdr_white_scale, 0.001);
    float3 mapped = sdr_preserving_tonemap(norm);
    return float4(
        linear_to_srgb_ch(mapped.r),
        linear_to_srgb_ch(mapped.g),
        linear_to_srgb_ch(mapped.b),
        1.0
    );
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct ToneParams {
    uv_rect: [f32; 4],
    uv_clamp: [f32; 4],
    sdr_white_scale: f32,
    _pad: [f32; 3],
}

pub(crate) fn compile_shader(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut errs: Option<ID3DBlob> = None;
        let res = D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::null(),
            None,
            None,
            entry,
            target,
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut blob,
            Some(&mut errs),
        );
        if let Err(e) = res {
            if let Some(err_blob) = errs {
                let ptr = err_blob.GetBufferPointer().cast::<u8>();
                let len = err_blob.GetBufferSize();
                if !ptr.is_null() && len > 0 {
                    let msg = String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len));
                    log::warn!("HLSL 셰이더 컴파일 실패: {}", msg.trim());
                }
            }
            return Err(e);
        }
        let blob = required(blob)?;
        let ptr = blob.GetBufferPointer().cast::<u8>();
        let len = blob.GetBufferSize();
        if ptr.is_null() || len == 0 {
            return Err(bad("그래픽 장치 초기화 실패"));
        }
        Ok(std::slice::from_raw_parts(ptr, len).to_vec())
    }
}

pub(crate) fn is_new_video_device_code(code: HRESULT) -> bool {
    matches!(code, MF_E_DXGI_NEW_VIDEO_DEVICE | MF_E_NEW_VIDEO_DEVICE)
}

pub(crate) fn is_device_removed_code(code: HRESULT) -> bool {
    matches!(
        code,
        DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    ) || is_new_video_device_code(code)
}

pub(crate) fn is_device_removed(err: &Error, dev: &ID3D11Device) -> bool {
    if is_device_removed_code(err.code()) {
        return true;
    }
    unsafe { dev.GetDeviceRemovedReason().is_err() }
}

pub(crate) fn sdr_white_level_to_scale(sdr_white_level: u32) -> f32 {
    if sdr_white_level == 0 {
        DEFAULT_HDR_SDR_WHITE_SCALE
    } else {
        (sdr_white_level as f32 / 1000.0).clamp(1.0, 10.0)
    }
}

fn compute_hdr_uv_params(
    (tex_w, tex_h): (u32, u32),
    (sx, sy, sw, sh): (u32, u32, u32, u32),
    (dw, dh): (u32, u32),
    (vp_w, vp_h): (u32, u32),
) -> ([f32; 4], [f32; 4]) {
    let inv_w = 1.0 / (tex_w.max(1) as f32);
    let inv_h = 1.0 / (tex_h.max(1) as f32);
    let scale_x = (vp_w as f32) / (dw.max(1) as f32);
    let scale_y = (vp_h as f32) / (dh.max(1) as f32);
    let uv_rect = [
        sx as f32 * inv_w,
        sy as f32 * inv_h,
        sw as f32 * inv_w * scale_x,
        sh as f32 * inv_h * scale_y,
    ];
    let uv_min_x = (sx as f32 + 0.5) * inv_w;
    let uv_min_y = (sy as f32 + 0.5) * inv_h;
    let uv_max_x = ((sx + sw) as f32 - 0.5).max(sx as f32 + 0.5) * inv_w;
    let uv_max_y = ((sy + sh) as f32 - 0.5).max(sy as f32 + 0.5) * inv_h;
    (uv_rect, [uv_min_x, uv_min_y, uv_max_x, uv_max_y])
}

#[cfg(test)]
fn sdr_preserving_tonemap_channel(x: f32) -> f32 {
    let x = x.max(0.0);
    if x <= 0.9 {
        x
    } else {
        let d = x - 0.9;
        (0.9 + 0.1 * (d / (d + 0.1))).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
fn linear_to_srgb_channel(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
pub(crate) fn tonemap_scrgb_to_srgb(rgb: [f32; 3], sdr_white_scale: f32) -> [f32; 3] {
    let denom = sdr_white_scale.max(0.001);
    [
        linear_to_srgb_channel(sdr_preserving_tonemap_channel(rgb[0].max(0.0) / denom)),
        linear_to_srgb_channel(sdr_preserving_tonemap_channel(rgb[1].max(0.0) / denom)),
        linear_to_srgb_channel(sdr_preserving_tonemap_channel(rgb[2].max(0.0) / denom)),
    ]
}

fn utf16_cstr(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

fn monitor_matches(query_id: &str, device_name: &str) -> bool {
    // Enumeration order can change between selection and capture (including TDR).
    !device_name.is_empty() && device_name.eq_ignore_ascii_case(query_id)
}

struct MonitorLookup<'a> {
    name: &'a str,
    found: Option<(HMONITOR, RECT, String)>,
}

unsafe extern "system" fn match_monitor(mon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let query = &mut *(data.0 as *mut MonitorLookup);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(mon, &mut info.monitorInfo).as_bool() {
        let device_name = utf16_cstr(&info.szDevice);
        if monitor_matches(query.name, &device_name) {
            query.found = Some((mon, info.monitorInfo.rcMonitor, device_name));
            return false.into();
        }
    }
    true.into()
}

unsafe fn find_adapter_for_monitor(hmon: HMONITOR) -> Option<(IDXGIAdapter1, IDXGIOutput)> {
    if hmon.is_invalid() {
        return None;
    }
    let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
    let mut ai = 0u32;
    while let Ok(adapter) = factory.EnumAdapters1(ai) {
        let mut oi = 0u32;
        while let Ok(output) = adapter.EnumOutputs(oi) {
            if let Ok(desc) = output.GetDesc() {
                if desc.Monitor == hmon {
                    return Some((adapter, output));
                }
            }
            oi += 1;
        }
        ai += 1;
    }
    None
}

unsafe fn query_sdr_white_scale(hmon: HMONITOR) -> f32 {
    if hmon.is_invalid() {
        return DEFAULT_HDR_SDR_WHITE_SCALE;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmon, &mut info.monitorInfo).as_bool() {
        return DEFAULT_HDR_SDR_WHITE_SCALE;
    }
    let target_name = utf16_cstr(&info.szDevice);
    if target_name.is_empty() {
        return DEFAULT_HDR_SDR_WHITE_SCALE;
    }
    for _ in 0..2 {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            != ERROR_SUCCESS
            || path_count == 0
        {
            return DEFAULT_HDR_SDR_WHITE_SCALE;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let err = QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        );
        if err == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if err != ERROR_SUCCESS {
            return DEFAULT_HDR_SDR_WHITE_SCALE;
        }
        for path in &paths[..path_count as usize] {
            let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src_name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            src_name.header.adapterId = path.sourceInfo.adapterId;
            src_name.header.id = path.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src_name.header) != 0 {
                continue;
            }
            if !utf16_cstr(&src_name.viewGdiDeviceName).eq_ignore_ascii_case(&target_name) {
                continue;
            }
            let mut sdr = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            sdr.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            sdr.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            sdr.header.adapterId = path.targetInfo.adapterId;
            sdr.header.id = path.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut sdr.header) == 0 && sdr.SDRWhiteLevel > 0 {
                return sdr_white_level_to_scale(sdr.SDRWhiteLevel);
            }
        }
        break;
    }
    DEFAULT_HDR_SDR_WHITE_SCALE
}

pub(crate) fn region_offset(rect: Rect, mon: RECT) -> Result<(u32, u32)> {
    let x = i64::from(rect.x) - i64::from(mon.left);
    let y = i64::from(rect.y) - i64::from(mon.top);
    if x < 0
        || y < 0
        || rect.w == 0
        || rect.h == 0
        || i64::from(rect.x) + i64::from(rect.w) > i64::from(mon.right)
        || i64::from(rect.y) + i64::from(rect.h) > i64::from(mon.bottom)
    {
        return Err(bad("선택 영역이 모니터 밖에 있음"));
    }
    Ok((x as u32, y as u32))
}

fn monitor_geometry(rect: Rect, bounds: RECT, whole: bool) -> Result<(SizeInt32, (u32, u32))> {
    let width = bounds.right.checked_sub(bounds.left);
    let height = bounds.bottom.checked_sub(bounds.top);
    let size = match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => SizeInt32 {
            Width: w,
            Height: h,
        },
        _ => return Err(bad("화면 구성이 바뀌어 다시 선택해 주세요")),
    };
    if whole
        && (rect.x, rect.y, rect.w, rect.h)
            != (
                bounds.left,
                bounds.top,
                size.Width as u32,
                size.Height as u32,
            )
    {
        return Err(bad("화면 구성이 바뀌어 다시 선택해 주세요"));
    }
    Ok((size, region_offset(rect, bounds)?))
}

// A monitor handle can change during TDR. Pin the device and both coordinate
// spaces instead. Window capture keeps its original output size but may move.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum StreamGeometry {
    Window((u32, u32)),
    Monitor {
        device_name: String,
        monitor_rect: RECT,
        crop_origin: (u32, u32),
        size: (u32, u32),
    },
}

impl StreamGeometry {
    fn monitor(
        device_name: String,
        bounds: RECT,
        rect: Rect,
        whole: bool,
        original: Option<&Self>,
    ) -> Result<Self> {
        let (_, crop_origin) = monitor_geometry(rect, bounds, whole).map_err(|e| {
            if original.is_some() {
                capture_changed()
            } else {
                e
            }
        })?;
        let current = Self::Monitor {
            device_name: device_name.to_ascii_uppercase(),
            monitor_rect: bounds,
            crop_origin,
            size: (rect.w, rect.h),
        };
        if original.is_some_and(|expected| expected != &current) {
            return Err(capture_changed());
        }
        Ok(current)
    }
}

pub(crate) fn texture(
    dev: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    staging: bool,
) -> Result<ID3D11Texture2D> {
    let bind_flags = if staging {
        0
    } else if format == DXGI_FORMAT_B8G8R8A8_UNORM {
        (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32
    } else {
        D3D11_BIND_RENDER_TARGET.0 as u32
    };
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: bind_flags,
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        ..Default::default()
    };
    let mut tex = None;
    unsafe {
        dev.CreateTexture2D(&desc, None, Some(&mut tex))?;
    }
    required(tex)
}

pub(crate) fn box2d(x: u32, y: u32, w: u32, h: u32) -> D3D11_BOX {
    D3D11_BOX {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
        front: 0,
        back: 1,
    }
}

/// Computes an aspect-ratio-preserving Fit/Contain rectangle `(dx, dy, dw, dh)`
/// inside `(dst_w, dst_h)` for a source frame of size `(src_w, src_h)`.
pub(crate) fn fit_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (0, 0, 0, 0);
    }
    let sw = u64::from(src_w);
    let sh = u64::from(src_h);
    let dw_max = u64::from(dst_w);
    let dh_max = u64::from(dst_h);
    let (dw, dh) = if sw * dh_max >= sh * dw_max {
        let h = ((sh * dw_max + sw / 2) / sw).clamp(1, dh_max) as u32;
        (dst_w, h)
    } else {
        let w = ((sw * dh_max + sh / 2) / sh).clamp(1, dw_max) as u32;
        (w, dst_h)
    };
    let dx = (dst_w - dw) / 2;
    let dy = (dst_h - dh) / 2;
    (dx, dy, dw, dh)
}

/// Safely clamps a monitor/region copy `(offset, target)` within source frame `(src_w, src_h)`.
/// Returns `((sx, sy, cw, ch), clamped)`.
pub(crate) fn clamp_region_blit(
    offset: (u32, u32),
    target: (u32, u32),
    src: (u32, u32),
) -> ((u32, u32, u32, u32), bool) {
    let sx = offset.0.min(src.0);
    let sy = offset.1.min(src.1);
    let avail_w = src.0.saturating_sub(sx);
    let avail_h = src.1.saturating_sub(sy);
    let cw = target.0.min(avail_w);
    let ch = target.1.min(avail_h);
    let clamped = offset.0 > src.0 || offset.1 > src.1 || cw < target.0 || ch < target.1;
    ((sx, sy, cw, ch), clamped)
}

// Monitor coordinates stay fixed for the lifetime of a stream. Window captures
// have a separate resize path and may legitimately change their content size.
struct MonitorFrames {
    expected: SizeInt32,
    received: bool,
    retry_since: Option<Instant>,
}

impl MonitorFrames {
    fn new(
        expected: SizeInt32,
        item: SizeInt32,
        offset: (u32, u32),
        target: (u32, u32),
    ) -> Result<Self> {
        if item != expected
            || item.Width <= 0
            || item.Height <= 0
            || target.0 == 0
            || target.1 == 0
            || clamp_region_blit(offset, target, (item.Width as u32, item.Height as u32)).1
        {
            return Err(capture_changed());
        }
        Ok(Self {
            expected,
            received: false,
            retry_since: None,
        })
    }

    fn check(&mut self, content: SizeInt32, texture: (u32, u32), now: Instant) -> Result<bool> {
        if content == self.expected
            && texture.0 >= self.expected.Width as u32
            && texture.1 >= self.expected.Height as u32
        {
            self.retry_since = None;
            return Ok(true);
        }
        if !self.received || self.retry_since.is_some() {
            return Err(capture_changed());
        }
        self.retry_since = Some(now);
        Ok(false)
    }

    fn check_timeout(&self, now: Instant) -> Result<()> {
        if self
            .retry_since
            .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(1))
        {
            return Err(capture_changed());
        }
        Ok(())
    }
}

struct CachedSrvCopy {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    w: u32,
    h: u32,
    fmt: DXGI_FORMAT,
}

struct HdrToneMapper {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    raster: ID3D11RasterizerState,
    cbuf: ID3D11Buffer,
    sdr_white_scale: f32,
    srv_copy: Option<CachedSrvCopy>,
}

impl HdrToneMapper {
    fn new(dev: &ID3D11Device, sdr_white_scale: f32) -> Result<Self> {
        let vs_code = compile_shader(HDR_TONEMAP_HLSL, s!("vs_main"), s!("vs_4_0"))?;
        let ps_code = compile_shader(HDR_TONEMAP_HLSL, s!("ps_main"), s!("ps_4_0"))?;
        unsafe {
            let mut vs = None;
            dev.CreateVertexShader(&vs_code, None, Some(&mut vs))?;
            let vs = required(vs)?;

            let mut ps = None;
            dev.CreatePixelShader(&ps_code, None, Some(&mut ps))?;
            let ps = required(ps)?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            let mut sampler = None;
            dev.CreateSamplerState(&samp_desc, Some(&mut sampler))?;
            let sampler = required(sampler)?;

            let rs_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            };
            let mut raster = None;
            dev.CreateRasterizerState(&rs_desc, Some(&mut raster))?;
            let raster = required(raster)?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: size_of::<ToneParams>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            dev.CreateBuffer(&cb_desc, None, Some(&mut cbuf))?;
            let cbuf = required(cbuf)?;

            Ok(Self {
                vs,
                ps,
                sampler,
                raster,
                cbuf,
                sdr_white_scale,
                srv_copy: None,
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn render(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        src: &ID3D11Texture2D,
        src_desc: &D3D11_TEXTURE2D_DESC,
        (sx, sy, sw, sh): (u32, u32, u32, u32),
        (dx, dy, dw, dh): (u32, u32, u32, u32),
        (vp_w, vp_h): (u32, u32),
    ) -> Result<()> {
        if sw == 0
            || sh == 0
            || dw == 0
            || dh == 0
            || vp_w == 0
            || vp_h == 0
            || src_desc.Width == 0
            || src_desc.Height == 0
        {
            return Ok(());
        }
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: src_desc.Format,
            ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                },
            },
        };
        let srv: ID3D11ShaderResourceView =
            if src_desc.BindFlags & (D3D11_BIND_SHADER_RESOURCE.0 as u32) != 0 {
                let mut srv = None;
                dev.CreateShaderResourceView(src, Some(&srv_desc), Some(&mut srv))?;
                required(srv)?
            } else {
                let need_new = !matches!(
                    self.srv_copy,
                    Some(ref cached)
                        if cached.w == src_desc.Width
                            && cached.h == src_desc.Height
                            && cached.fmt == src_desc.Format
                );
                if need_new {
                    let copy_desc = D3D11_TEXTURE2D_DESC {
                        Width: src_desc.Width,
                        Height: src_desc.Height,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: src_desc.Format,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    };
                    let mut copy = None;
                    dev.CreateTexture2D(&copy_desc, None, Some(&mut copy))?;
                    let tex = required(copy)?;
                    let mut cached_srv = None;
                    dev.CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut cached_srv))?;
                    self.srv_copy = Some(CachedSrvCopy {
                        tex,
                        srv: required(cached_srv)?,
                        w: src_desc.Width,
                        h: src_desc.Height,
                        fmt: src_desc.Format,
                    });
                }
                let Some(ref cached) = self.srv_copy else {
                    return Err(bad("그래픽 장치 초기화 실패"));
                };
                ctx.CopyResource(&cached.tex, src);
                cached.srv.clone()
            };

        let (uv_rect, uv_clamp) = compute_hdr_uv_params(
            (src_desc.Width, src_desc.Height),
            (sx, sy, sw, sh),
            (dw, dh),
            (vp_w, vp_h),
        );
        let params = ToneParams {
            uv_rect,
            uv_clamp,
            sdr_white_scale: self.sdr_white_scale,
            _pad: [0.0; 3],
        };
        ctx.UpdateSubresource(
            &self.cbuf,
            0,
            None,
            (&params as *const ToneParams).cast(),
            0,
            0,
        );

        let vp = D3D11_VIEWPORT {
            TopLeftX: dx as f32,
            TopLeftY: dy as f32,
            Width: vp_w as f32,
            Height: vp_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        ctx.RSSetState(&self.raster);
        ctx.RSSetScissorRects(None);
        ctx.RSSetViewports(Some(&[vp]));
        ctx.IASetInputLayout(None);
        ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.VSSetShader(&self.vs, None);
        ctx.PSSetShader(&self.ps, None);
        ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
        ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
        ctx.PSSetShaderResources(0, Some(&[Some(srv)]));
        ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
        ctx.Draw(3, 0);

        // Unbind SRV/samplers/cbufs/RTV/scissor/viewports so VideoProcessorBlt & HW MFT see clean D3D11 state.
        ctx.PSSetShaderResources(0, Some(&[None]));
        ctx.PSSetSamplers(0, Some(&[None]));
        ctx.VSSetConstantBuffers(0, Some(&[None]));
        ctx.PSSetConstantBuffers(0, Some(&[None]));
        ctx.OMSetRenderTargets(None, None);
        ctx.OMSetBlendState(None, None, 0xFFFF_FFFF);
        ctx.VSSetShader(None, None);
        ctx.PSSetShader(None, None);
        ctx.RSSetScissorRects(None);
        ctx.RSSetViewports(None);
        ctx.RSSetState(None);
        Ok(())
    }
}

struct ScalerPipeline {
    config: ID3D11VideoProcessorEnumerator,
    unit: ID3D11VideoProcessor,
    output: ID3D11VideoProcessorOutputView,
}

struct VideoScaler {
    device: ID3D11VideoDevice,
    ctx: ID3D11VideoContext,
    pipeline: Option<ScalerPipeline>,
    in_dim: (u32, u32),
    out_dim: (u32, u32),
}

impl VideoScaler {
    unsafe fn build_pipeline(
        device: &ID3D11VideoDevice,
        ctx: &ID3D11VideoContext,
        canvas: &ID3D11Texture2D,
        in_dim: (u32, u32),
        out_dim: (u32, u32),
    ) -> Result<ScalerPipeline> {
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let config =
            device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: in_dim.0.max(1),
                InputHeight: in_dim.1.max(1),
                OutputFrameRate: rate,
                OutputWidth: out_dim.0.max(1),
                OutputHeight: out_dim.1.max(1),
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
        let unit = device.CreateVideoProcessor(&config, 0)?;
        let mut output = None;
        device.CreateVideoProcessorOutputView(
            canvas,
            &config,
            &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            },
            Some(&mut output),
        )?;
        let output = required(output)?;
        ctx.VideoProcessorSetStreamAutoProcessingMode(&unit, 0, false);
        ctx.VideoProcessorSetStreamFrameFormat(&unit, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        if let Ok(ctx1) = ctx.cast::<ID3D11VideoContext1>() {
            ctx1.VideoProcessorSetStreamColorSpace1(
                &unit,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            ctx1.VideoProcessorSetOutputColorSpace1(&unit, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        } else {
            let cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: (1 << 2) | (2 << 4), // BT.709, full range 0..255
            };
            ctx.VideoProcessorSetStreamColorSpace(&unit, 0, &cs);
            ctx.VideoProcessorSetOutputColorSpace(&unit, &cs);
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
        ctx.VideoProcessorSetOutputTargetRect(
            &unit,
            true,
            Some(&RECT {
                left: 0,
                top: 0,
                right: out_dim.0 as i32,
                bottom: out_dim.1 as i32,
            }),
        );
        Ok(ScalerPipeline {
            config,
            unit,
            output,
        })
    }

    unsafe fn new(
        dev: &ID3D11Device,
        dev_ctx: &ID3D11DeviceContext,
        out_dim: (u32, u32),
    ) -> Result<Self> {
        let device: ID3D11VideoDevice = dev.cast()?;
        let ctx: ID3D11VideoContext = dev_ctx.cast()?;
        // Probe enumerator support once upfront so unsupported drivers/VMs become
        // permanently Unavailable on first check instead of spamming logs.
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let _probe =
            device.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: out_dim.0.max(1),
                InputHeight: out_dim.1.max(1),
                OutputFrameRate: rate,
                OutputWidth: out_dim.0.max(1),
                OutputHeight: out_dim.1.max(1),
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
        Ok(Self {
            device,
            ctx,
            pipeline: None,
            in_dim: (0, 0),
            out_dim,
        })
    }

    unsafe fn blit(
        &mut self,
        canvas: &ID3D11Texture2D,
        src: &ID3D11Texture2D,
        in_dim: (u32, u32),
        (sw, sh): (u32, u32),
        (dx, dy, dw, dh): (u32, u32, u32, u32),
    ) -> Result<()> {
        if self.pipeline.is_none() || self.in_dim != in_dim {
            let built =
                Self::build_pipeline(&self.device, &self.ctx, canvas, in_dim, self.out_dim)?;
            self.pipeline = Some(built);
            self.in_dim = in_dim;
        }
        let pipeline = required(self.pipeline.as_ref())?;
        let mut input = None;
        self.device.CreateVideoProcessorInputView(
            src,
            &pipeline.config,
            &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            },
            Some(&mut input),
        )?;
        let input = required(input)?;
        self.ctx.VideoProcessorSetStreamSourceRect(
            &pipeline.unit,
            0,
            true,
            Some(&RECT {
                left: 0,
                top: 0,
                right: sw as i32,
                bottom: sh as i32,
            }),
        );
        self.ctx.VideoProcessorSetStreamDestRect(
            &pipeline.unit,
            0,
            true,
            Some(&RECT {
                left: dx as i32,
                top: dy as i32,
                right: (dx + dw) as i32,
                bottom: (dy + dh) as i32,
            }),
        );
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(input)),
            ..Default::default()
        };
        let result = self.ctx.VideoProcessorBlt(
            &pipeline.unit,
            &pipeline.output,
            0,
            std::slice::from_ref(&stream),
        );
        ManuallyDrop::drop(&mut stream.pInputSurface);
        result
    }
}

type ScalerFailureKey = ((u32, u32), (u32, u32));

enum ScalerState<S = Box<VideoScaler>> {
    Pending,
    Ready {
        scaler: S,
        last_failed: Option<(ScalerFailureKey, Instant)>,
    },
    Unavailable,
}

impl<S> ScalerState<S> {
    fn clear_failure(&mut self) {
        if let Self::Ready { last_failed, .. } = self {
            *last_failed = None;
        }
    }

    fn attempt<E>(
        &mut self,
        key: ((u32, u32), (u32, u32)),
        init_fn: impl FnOnce() -> std::result::Result<S, E>,
        blit_fn: impl FnOnce(&mut S) -> std::result::Result<(), E>,
        on_init_err: impl FnOnce(&E),
        on_blit_err: impl FnOnce(&E),
    ) -> bool {
        self.attempt_at(
            key,
            Instant::now(),
            init_fn,
            blit_fn,
            on_init_err,
            on_blit_err,
        )
    }

    fn attempt_at<E>(
        &mut self,
        key: ((u32, u32), (u32, u32)),
        now_at: Instant,
        init_fn: impl FnOnce() -> std::result::Result<S, E>,
        blit_fn: impl FnOnce(&mut S) -> std::result::Result<(), E>,
        on_init_err: impl FnOnce(&E),
        on_blit_err: impl FnOnce(&E),
    ) -> bool {
        if matches!(self, Self::Pending) {
            match init_fn() {
                Ok(scaler) => {
                    *self = Self::Ready {
                        scaler,
                        last_failed: None,
                    };
                }
                Err(e) => {
                    on_init_err(&e);
                    *self = Self::Unavailable;
                    return false;
                }
            }
        }
        let Self::Ready {
            scaler,
            last_failed,
        } = self
        else {
            return false;
        };
        if let Some((failed_key, failed_at)) = *last_failed {
            if failed_key == key && now_at.duration_since(failed_at) < SCALER_FAILURE_COOLDOWN {
                return false;
            }
        }
        match blit_fn(scaler) {
            Ok(()) => {
                *last_failed = None;
                true
            }
            Err(e) => {
                on_blit_err(&e);
                *last_failed = Some((key, now_at));
                false
            }
        }
    }
}

#[derive(Default)]
struct ResizeDebouncer {
    pending: Option<(SizeInt32, Instant, Instant)>,
}

impl ResizeDebouncer {
    fn clear(&mut self) {
        self.pending = None;
    }

    fn observe(
        &mut self,
        pool_size: SizeInt32,
        size: SizeInt32,
        now_at: Instant,
    ) -> Option<SizeInt32> {
        if size == pool_size {
            self.pending = None;
            return None;
        }
        match self.pending {
            Some((prev, first_at, last_at)) if prev == size => {
                if now_at.duration_since(last_at) >= RESIZE_DEBOUNCE
                    || now_at.duration_since(first_at) >= RESIZE_MAX_WAIT
                {
                    self.pending = None;
                    Some(size)
                } else {
                    None
                }
            }
            Some((_, first_at, _)) => {
                if now_at.duration_since(first_at) >= RESIZE_MAX_WAIT {
                    self.pending = None;
                    Some(size)
                } else {
                    self.pending = Some((size, first_at, now_at));
                    None
                }
            }
            None => {
                self.pending = Some((size, now_at, now_at));
                None
            }
        }
    }

    fn poll_due(&mut self, pool_size: SizeInt32, now_at: Instant) -> Option<SizeInt32> {
        let (size, first_at, last_at) = self.pending?;
        if size == pool_size {
            self.pending = None;
            return None;
        }
        if now_at.duration_since(last_at) >= RESIZE_DEBOUNCE
            || now_at.duration_since(first_at) >= RESIZE_MAX_WAIT
        {
            self.pending = None;
            Some(size)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy)]
enum WindowBlit {
    Fit { dx: u32, dy: u32, dw: u32, dh: u32 },
    Crop { sx: u32, sy: u32, dx: u32, dy: u32 },
}

pub(crate) struct Capture {
    pub(crate) stream: StreamGeometry,
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub canvas: ID3D11Texture2D,
    pub view: ID3D11RenderTargetView,
    pub w: u32,
    pub h: u32,
    pub canvas_w: u32,
    pub canvas_h: u32,
    rt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    pool_format: DirectXPixelFormat,
    session: GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    closed_token: Option<i64>,
    pool_size: SizeInt32,
    resize: ResizeDebouncer,
    offset: (u32, u32),
    origin: (i32, i32),
    hwnd: Option<HWND>,
    scaler: ScalerState,
    tone_mapper: Option<HdrToneMapper>,
    last_win_blit: Option<WindowBlit>,
    monitor_frames: Option<MonitorFrames>,
}

fn create_device_for_monitor(
    hmon_raw: Option<isize>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, bool, f32)> {
    let _apt = crate::Apartment::enter()?;
    unsafe {
        let hmon = hmon_raw.map(|raw| HMONITOR(raw as *mut _));
        let matched = hmon.and_then(|m| find_adapter_for_monitor(m));
        let is_hdr = matched
            .as_ref()
            .and_then(|(_, output)| output.cast::<IDXGIOutput6>().ok())
            .and_then(|o6| o6.GetDesc1().ok())
            .is_some_and(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        let sdr_white_scale = if is_hdr {
            hmon.map(|m| query_sdr_white_scale(m))
                .unwrap_or(DEFAULT_HDR_SDR_WHITE_SCALE)
        } else {
            1.0
        };
        let base_adapter: Option<IDXGIAdapter> = matched.as_ref().and_then(|(a, _)| a.cast().ok());

        let mut dev = None;
        let mut ctx = None;
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let make = |adapter: Option<&IDXGIAdapter>,
                    driver,
                    flags,
                    dev: &mut Option<ID3D11Device>,
                    ctx: &mut Option<ID3D11DeviceContext>| {
            *dev = None;
            *ctx = None;
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(dev),
                None,
                Some(ctx),
            )
        };
        let adapter_attempt = if let Some(ref adapter) = base_adapter {
            make(
                Some(adapter),
                D3D_DRIVER_TYPE_UNKNOWN,
                flags | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                &mut dev,
                &mut ctx,
            )
            .or_else(|_| {
                make(
                    Some(adapter),
                    D3D_DRIVER_TYPE_UNKNOWN,
                    flags,
                    &mut dev,
                    &mut ctx,
                )
            })
        } else {
            Err(Error::from_hresult(E_FAIL))
        };
        adapter_attempt
            .or_else(|_| {
                make(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    flags | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                    &mut dev,
                    &mut ctx,
                )
            })
            .or_else(|_| make(None, D3D_DRIVER_TYPE_HARDWARE, flags, &mut dev, &mut ctx))
            .or_else(|_| make(None, D3D_DRIVER_TYPE_WARP, flags, &mut dev, &mut ctx))?;
        let (dev, ctx) = (required(dev)?, required(ctx)?);
        // Enable D3D11/ID3D10Multithread protection (identical COM IID 9b7e4e00-...)
        // immediately after device creation for cross-thread DXGI/MF safety.
        if let Ok(mt) = dev
            .cast::<ID3D11Multithread>()
            .or_else(|_| ctx.cast::<ID3D11Multithread>())
        {
            let _ = mt.SetMultithreadProtected(true);
        }
        Ok((dev, ctx, is_hdr, sdr_white_scale))
    }
}

impl Capture {
    pub(crate) fn open(
        target: &Target,
        cursor: bool,
        on_closed: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        Self::open_for_stream(target, cursor, None, on_closed)
    }

    pub(crate) fn open_for_stream(
        target: &Target,
        cursor: bool,
        original: Option<&StreamGeometry>,
        on_closed: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        if let Target::Window { hwnd: id, .. } = target {
            let window = HWND(*id as usize as _);
            if unsafe { IsIconic(window).as_bool() } {
                return Err(bad("최소화된 창은 녹화할 수 없음"));
            }
        }
        let begin = Instant::now();
        std::thread::scope(|scope| unsafe {
            use windows::Win32::UI::HiDpi::{
                SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            };
            // This dedicated thread also reads physical cursor and window coordinates.
            let previous_dpi =
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if previous_dpi.0.is_null() {
                return Err(bad("화면 구성이 바뀌어 다시 선택해 주세요"));
            }

            // Resolve HMONITOR before spawning device creation so multi-GPU adapter matching
            // and HDR detection bind to the exact GPU driving the target display.
            let mut hwnd = None;
            let origin;
            let mut resolved_monitor = None;
            let hmon_for_device: Option<isize> = match target {
                Target::Window { hwnd: id, rect, .. } => {
                    let window = HWND(*id as usize as _);
                    hwnd = Some(window);
                    origin = (rect.x, rect.y);
                    let mon = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
                    (!mon.is_invalid()).then_some(mon.0 as isize)
                }
                Target::Monitor { monitor_id, rect } | Target::Region { monitor_id, rect } => {
                    let mut lookup = MonitorLookup {
                        name: monitor_id,
                        found: None,
                    };
                    let _ = EnumDisplayMonitors(
                        None,
                        None,
                        Some(match_monitor),
                        LPARAM(&mut lookup as *mut _ as isize),
                    );
                    let (monitor, bounds, device_name) = lookup.found.ok_or_else(|| {
                        if original.is_some() {
                            capture_changed()
                        } else {
                            bad("화면 구성이 바뀌어 다시 선택해 주세요")
                        }
                    })?;
                    let whole = matches!(target, Target::Monitor { .. });
                    let stream =
                        StreamGeometry::monitor(device_name, bounds, *rect, whole, original)?;
                    origin = (rect.x, rect.y);
                    resolved_monitor = Some((monitor, stream));
                    (!monitor.is_invalid()).then_some(monitor.0 as isize)
                }
            };

            let device = std::thread::Builder::new()
                .name("nk-capture-device".into())
                .spawn_scoped(scope, move || create_device_for_monitor(hmon_for_device))
                .map_err(|_| bad("그래픽 장치 준비 스레드를 시작할 수 없음"))?;
            let factory: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()?;
            log::debug!("WGC factory ready at {} ms", begin.elapsed().as_millis());
            let item: GraphicsCaptureItem = if let Some(window) = hwnd {
                factory.CreateForWindow(window)?
            } else {
                let (monitor, _) = resolved_monitor
                    .as_ref()
                    .ok_or_else(|| bad("모니터를 찾을 수 없음"))?;
                factory.CreateForMonitor(*monitor)?
            };
            log::debug!("WGC target created at {} ms", begin.elapsed().as_millis());
            let pool_size = item.Size()?;
            log::debug!("WGC item resolved at {} ms", begin.elapsed().as_millis());
            let stream = match resolved_monitor {
                Some((_, stream)) => stream,
                None => match original {
                    Some(StreamGeometry::Monitor { .. }) => return Err(capture_changed()),
                    Some(window) => window.clone(),
                    None => StreamGeometry::Window((
                        pool_size.Width.max(0) as u32,
                        pool_size.Height.max(0) as u32,
                    )),
                },
            };
            let ((w, h), offset, monitor_frames) = match &stream {
                StreamGeometry::Window(dim) => (*dim, (0, 0), None),
                StreamGeometry::Monitor {
                    monitor_rect: bounds,
                    crop_origin,
                    size,
                    ..
                } => {
                    let expected = SizeInt32 {
                        Width: bounds.right - bounds.left,
                        Height: bounds.bottom - bounds.top,
                    };
                    let frames = MonitorFrames::new(expected, pool_size, *crop_origin, *size)?;
                    (*size, *crop_origin, Some(frames))
                }
            };
            if w == 0 || h == 0 {
                return Err(bad("빈 녹화 영역"));
            }
            let (dev, ctx, is_hdr, sdr_white_scale) = device
                .join()
                .map_err(|_| bad("그래픽 장치 초기화 실패"))??;
            let rt: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;

            let (pool, pool_format, tone_mapper) = if is_hdr {
                match HdrToneMapper::new(&dev, sdr_white_scale) {
                    Ok(tm) => match Direct3D11CaptureFramePool::CreateFreeThreaded(
                        &rt, RGBA16F, 2, pool_size,
                    ) {
                        Ok(p) => {
                            log::info!(
                                "HDR 캡처 활성화 (R16G16B16A16Float -> SDR 보존 톤매핑, SDR white={:.2}x)",
                                sdr_white_scale
                            );
                            (p, RGBA16F, Some(tm))
                        }
                        Err(e) => {
                            log::warn!("WGC HDR R16G16B16A16Float 풀 생성 실패, BGRA 폴백: {e}");
                            (
                                Direct3D11CaptureFramePool::CreateFreeThreaded(
                                    &rt, BGRA, 2, pool_size,
                                )?,
                                BGRA,
                                None,
                            )
                        }
                    },
                    Err(e) => {
                        log::warn!("HDR 톤매핑 셰이더 초기화 실패, BGRA 폴백: {e}");
                        (
                            Direct3D11CaptureFramePool::CreateFreeThreaded(
                                &rt, BGRA, 2, pool_size,
                            )?,
                            BGRA,
                            None,
                        )
                    }
                }
            } else {
                (
                    Direct3D11CaptureFramePool::CreateFreeThreaded(&rt, BGRA, 2, pool_size)?,
                    BGRA,
                    None,
                )
            };
            log::debug!("WGC pool ready at {} ms", begin.elapsed().as_millis());
            struct ClosedGuard<'a> {
                item: &'a GraphicsCaptureItem,
                token: Option<i64>,
            }
            impl Drop for ClosedGuard<'_> {
                fn drop(&mut self) {
                    if let Some(token) = self.token.take() {
                        let _ = self.item.RemoveClosed(token);
                    }
                }
            }
            let handler =
                TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                    on_closed();
                    Ok(())
                });
            let closed_token = match item.Closed(&handler) {
                Ok(token) => Some(token),
                Err(e) => {
                    log::warn!("WGC Closed 이벤트 구독 실패: {e}");
                    None
                }
            };
            let mut closed_guard = ClosedGuard {
                item: &item,
                token: closed_token,
            };
            let session = pool.CreateCaptureSession(&item)?;
            if let Err(e) = session.SetIsCursorCaptureEnabled(cursor) {
                if cursor {
                    log::warn!("WGC SetIsCursorCaptureEnabled(true) 미지원(무시): {e}");
                } else {
                    return Err(e);
                }
            }
            let _ = session.SetIsBorderRequired(false);
            log::info!(
                "WGC StartCapture request at {} ms",
                begin.elapsed().as_millis()
            );
            session.StartCapture()?;
            let (canvas_w, canvas_h) = crate::convert::encoded_size(w, h);
            let canvas = texture(&dev, canvas_w, canvas_h, DXGI_FORMAT_B8G8R8A8_UNORM, false)?;
            let mut view = None;
            dev.CreateRenderTargetView(&canvas, None, Some(&mut view))?;
            let view = required(view)?;
            ctx.ClearRenderTargetView(&view, &[0., 0., 0., 1.]);
            let closed_token = closed_guard.token.take();
            drop(closed_guard);
            Ok(Self {
                stream,
                dev,
                ctx,
                canvas,
                view,
                w,
                h,
                canvas_w,
                canvas_h,
                rt,
                pool,
                pool_format,
                session,
                item,
                closed_token,
                pool_size,
                resize: ResizeDebouncer::default(),
                offset,
                origin,
                hwnd,
                scaler: ScalerState::Pending,
                tone_mapper,
                last_win_blit: None,
                monitor_frames,
            })
        })
    }

    // The ABI returns S_OK/null when the pool is empty. Preserve actual device errors.
    fn next(&self) -> Result<Option<Direct3D11CaptureFrame>> {
        unsafe {
            let mut ptr = std::ptr::null_mut();
            (self.pool.vtable().TryGetNextFrame)(self.pool.as_raw(), &mut ptr).ok()?;
            Ok((!ptr.is_null()).then(|| Direct3D11CaptureFrame::from_raw(ptr)))
        }
    }

    fn drain(&self) -> Result<()> {
        while self.next()?.is_some() {}
        Ok(())
    }

    pub(crate) fn is_minimized(&self) -> bool {
        self.hwnd
            .is_some_and(|hwnd| unsafe { IsIconic(hwnd).as_bool() })
    }

    unsafe fn copy_subresource(
        &self,
        tex: &ID3D11Texture2D,
        (sx, sy): (u32, u32),
        (dx, dy): (u32, u32),
        (cw, ch): (u32, u32),
    ) {
        self.ctx.CopySubresourceRegion(
            &self.canvas,
            0,
            dx,
            dy,
            0,
            tex,
            0,
            Some(&box2d(sx, sy, cw, ch)),
        );
        // Replicate 1px edge on odd dimensions from `tex` (a distinct D3D11 resource)
        // so GPU 4:2:0 subsampling does not bleed black padding into the last visible pixel.
        if dx == 0 && dy == 0 && cw == self.w && ch == self.h {
            let odd_w = self.w & 1 == 1 && self.w < self.canvas_w;
            let odd_h = self.h & 1 == 1 && self.h < self.canvas_h;
            if odd_w {
                self.ctx.CopySubresourceRegion(
                    &self.canvas,
                    0,
                    self.w,
                    0,
                    0,
                    tex,
                    0,
                    Some(&box2d(sx + cw - 1, sy, 1, ch)),
                );
            }
            if odd_h {
                self.ctx.CopySubresourceRegion(
                    &self.canvas,
                    0,
                    0,
                    self.h,
                    0,
                    tex,
                    0,
                    Some(&box2d(sx, sy + ch - 1, cw, 1)),
                );
            }
            if odd_w && odd_h {
                self.ctx.CopySubresourceRegion(
                    &self.canvas,
                    0,
                    self.w,
                    self.h,
                    0,
                    tex,
                    0,
                    Some(&box2d(sx + cw - 1, sy + ch - 1, 1, 1)),
                );
            }
        }
    }

    unsafe fn try_scale_blit(
        &mut self,
        tex: &ID3D11Texture2D,
        tex_dim: (u32, u32),
        src_size: (u32, u32),
        dst_rect: (u32, u32, u32, u32),
    ) -> bool {
        let dev = &self.dev;
        let ctx = &self.ctx;
        let canvas = &self.canvas;
        let out_dim = (self.canvas_w, self.canvas_h);
        self.scaler.attempt(
            (tex_dim, src_size),
            || unsafe { VideoScaler::new(dev, ctx, out_dim).map(Box::new) },
            |scaler| unsafe { scaler.blit(canvas, tex, tex_dim, src_size, dst_rect) },
            |e| log::warn!("WGC 창 스케일 VideoProcessor 초기화 실패(폴백 사용): {e}"),
            |e| log::warn!("WGC 창 스케일 블릿 실패(일시 폴백): {e}"),
        )
    }

    unsafe fn blit_hdr(
        &mut self,
        tex: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        (sw, sh): (u32, u32),
    ) -> Result<()> {
        let Some(tm) = self.tone_mapper.as_mut() else {
            return Ok(());
        };
        if self.hwnd.is_some() {
            if sw == self.w && sh == self.h {
                let vp_w = crate::convert::even(self.w).min(self.canvas_w);
                let vp_h = crate::convert::even(self.h).min(self.canvas_h);
                tm.render(
                    &self.dev,
                    &self.ctx,
                    &self.view,
                    tex,
                    desc,
                    (0, 0, sw, sh),
                    (0, 0, self.w, self.h),
                    (vp_w, vp_h),
                )?;
                self.last_win_blit = None;
                return Ok(());
            }
            let dst @ (dx, dy, dw, dh) = fit_rect(sw, sh, self.w, self.h);
            if dw != self.w || dh != self.h {
                self.ctx
                    .ClearRenderTargetView(&self.view, &[0., 0., 0., 1.]);
            }
            if dw > 0 && dh > 0 {
                let vp_w = if dx == 0 && dw == self.w {
                    crate::convert::even(dw).min(self.canvas_w)
                } else {
                    dw
                };
                let vp_h = if dy == 0 && dh == self.h {
                    crate::convert::even(dh).min(self.canvas_h)
                } else {
                    dh
                };
                tm.render(
                    &self.dev,
                    &self.ctx,
                    &self.view,
                    tex,
                    desc,
                    (0, 0, sw, sh),
                    dst,
                    (vp_w, vp_h),
                )?;
            }
            self.last_win_blit = Some(WindowBlit::Fit { dx, dy, dw, dh });
            return Ok(());
        }
        // MonitorFrames has checked both the full content and the texture.
        let (sx, sy) = self.offset;
        tm.render(
            &self.dev,
            &self.ctx,
            &self.view,
            tex,
            desc,
            (sx, sy, self.w, self.h),
            (0, 0, self.w, self.h),
            (
                crate::convert::even(self.w).min(self.canvas_w),
                crate::convert::even(self.h).min(self.canvas_h),
            ),
        )
    }

    unsafe fn blit_window(
        &mut self,
        tex: &ID3D11Texture2D,
        tex_dim: (u32, u32),
        (sw, sh): (u32, u32),
    ) {
        if sw == self.w && sh == self.h {
            // Fast 1:1 path: direct copy with zero VideoProcessor overhead.
            self.copy_subresource(tex, (0, 0), (0, 0), (self.w, self.h));
            self.last_win_blit = None;
            self.scaler.clear_failure();
            return;
        }
        let dst @ (dx, dy, dw, dh) = fit_rect(sw, sh, self.w, self.h);
        if dw > 0 && dh > 0 && self.try_scale_blit(tex, tex_dim, (sw, sh), dst) {
            self.last_win_blit = Some(WindowBlit::Fit { dx, dy, dw, dh });
            return;
        }
        // Fallback when hardware VideoProcessor is unavailable (e.g. WARP device).
        let sx = sw.saturating_sub(self.w) / 2;
        let sy = sh.saturating_sub(self.h) / 2;
        let dx = self.w.saturating_sub(sw) / 2;
        let dy = self.h.saturating_sub(sh) / 2;
        let cw = self.w.min(sw.saturating_sub(sx));
        let ch = self.h.min(sh.saturating_sub(sy));
        if cw != self.w || ch != self.h {
            self.ctx
                .ClearRenderTargetView(&self.view, &[0., 0., 0., 1.]);
        }
        if cw > 0 && ch > 0 {
            self.copy_subresource(tex, (sx, sy), (dx, dy), (cw, ch));
        }
        self.last_win_blit = Some(WindowBlit::Crop { sx, sy, dx, dy });
    }

    unsafe fn blit_region(&mut self, tex: &ID3D11Texture2D) {
        // Only complete monitor frames reach this path. Never clear or copy a partial crop.
        self.copy_subresource(tex, self.offset, (0, 0), (self.w, self.h));
    }

    pub(crate) fn refresh(&mut self) -> Result<bool> {
        self.refresh_locked(|| Ok(None::<()>))
    }

    pub(crate) fn refresh_locked<G>(
        &mut self,
        lock: impl FnOnce() -> Result<Option<G>>,
    ) -> Result<bool> {
        unsafe {
            if self.is_minimized() {
                // Keep the last valid frame while minimized; clear any pending resize so
                // restoring never applies stale pre-minimize dimensions.
                self.resize.clear();
                self.drain()?;
                return Ok(false);
            }
            let now_at = Instant::now();
            let Some(mut frame) = self.next()? else {
                if let Some(monitor) = &self.monitor_frames {
                    monitor.check_timeout(now_at)?;
                    return Ok(false);
                }
                if let Some(target_size) = self.resize.poll_due(self.pool_size, now_at) {
                    self.pool
                        .Recreate(&self.rt, self.pool_format, 2, target_size)?;
                    self.pool_size = target_size;
                }
                return Ok(false);
            };
            while let Some(newer) = self.next()? {
                frame = newer;
            }
            let size = frame.ContentSize()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            let tex = if size.Width > 0 && size.Height > 0 {
                let tex: ID3D11Texture2D = frame
                    .Surface()?
                    .cast::<IDirect3DDxgiInterfaceAccess>()?
                    .GetInterface()?;
                tex.GetDesc(&mut desc);
                Some(tex)
            } else {
                None
            };
            if let Some(monitor) = &mut self.monitor_frames {
                if !monitor.check(size, (desc.Width, desc.Height), now_at)? {
                    // Release both references before rebuilding. Keep the last good canvas.
                    drop(tex);
                    drop(frame);
                    self.pool
                        .Recreate(&self.rt, self.pool_format, 2, monitor.expected)
                        .map_err(|e| {
                            log::warn!("WGC frame pool resize failed: {e}");
                            capture_changed()
                        })?;
                    return Ok(false);
                }
            }
            let Some(tex) = tex else {
                return Ok(false);
            };
            let (sw, sh) = (
                desc.Width.min(size.Width as u32),
                desc.Height.min(size.Height as u32),
            );
            let mut updated = false;
            let mut hdr_fallback_needed = false;
            if sw > 0 && sh > 0 {
                let _dxgi_lock = lock()?;
                if desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                    if self.tone_mapper.is_some() {
                        match self.blit_hdr(&tex, &desc, (sw, sh)) {
                            Ok(()) => updated = true,
                            Err(e) if is_device_removed(&e, &self.dev) => return Err(e),
                            Err(e) => {
                                log::warn!("HDR 톤매핑 런타임 오류, BGRA 풀로 안전 폴백: {e}");
                                hdr_fallback_needed = true;
                            }
                        }
                    }
                } else if self.hwnd.is_some() {
                    self.blit_window(&tex, (desc.Width, desc.Height), (sw, sh));
                    updated = true;
                } else {
                    self.blit_region(&tex);
                    updated = true;
                }
            }
            drop(tex);
            drop(frame);
            if hdr_fallback_needed {
                self.tone_mapper = None;
                self.pool_format = BGRA;
                self.resize.clear();
                self.pool.Recreate(&self.rt, BGRA, 2, size)?;
                self.pool_size = size;
                return Ok(false);
            }
            if let Some(monitor) = &mut self.monitor_frames {
                monitor.received |= updated;
            } else if let Some(target_size) = self.resize.observe(self.pool_size, size, now_at) {
                self.pool
                    .Recreate(&self.rt, self.pool_format, 2, target_size)?;
                self.pool_size = target_size;
            }
            Ok(updated)
        }
    }

    pub(crate) fn click_position(&self, pt: POINT) -> Option<(i32, i32)> {
        let hit = unsafe { WindowFromPoint(pt) };
        if !hit.is_invalid() {
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(hit, Some(&mut pid));
                if pid == GetCurrentProcessId() {
                    return None;
                }
            }
        }
        if let Some(hwnd) = self.hwnd {
            let mut bounds = RECT::default();
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    return None;
                }
                if hit != hwnd
                    && !IsChild(hwnd, hit).as_bool()
                    && GetAncestor(hit, GA_ROOTOWNER) != hwnd
                {
                    return None;
                }
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut bounds as *mut RECT).cast(),
                    size_of::<RECT>() as u32,
                )
                .ok()?;
            }
            if pt.x < bounds.left
                || pt.y < bounds.top
                || pt.x >= bounds.right
                || pt.y >= bounds.bottom
            {
                return None;
            }
            let rx = pt.x - bounds.left;
            let ry = pt.y - bounds.top;
            let (x, y) = match self.last_win_blit {
                Some(WindowBlit::Fit { dx, dy, dw, dh }) => {
                    let bw = i64::from((bounds.right - bounds.left).max(1));
                    let bh = i64::from((bounds.bottom - bounds.top).max(1));
                    (
                        dx as i32 + (i64::from(rx) * i64::from(dw) / bw) as i32,
                        dy as i32 + (i64::from(ry) * i64::from(dh) / bh) as i32,
                    )
                }
                Some(WindowBlit::Crop { sx, sy, dx, dy }) => {
                    (rx - sx as i32 + dx as i32, ry - sy as i32 + dy as i32)
                }
                None => (rx, ry),
            };
            return (x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32).then_some((x, y));
        }
        let (ox, oy) = self.origin;
        let (x, y) = (pt.x - ox, pt.y - oy);
        (x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32).then_some((x, y))
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        if let Some(token) = self.closed_token.take() {
            let _ = self.item.RemoveClosed(token);
        }
        self.tone_mapper = None;
        self.scaler = ScalerState::Unavailable;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaler_state_recovers_after_transient_blit_failure() {
        let mut state: ScalerState<u32> = ScalerState::Pending;
        let mut init_calls = 0usize;
        let mut blit_calls = 0usize;
        let t0 = Instant::now();

        // First resize hits a transient extreme frame (1x1): falls back without permanent downgrade.
        let ok = state.attempt_at(
            ((1, 1), (1, 1)),
            t0,
            || {
                init_calls += 1;
                Ok::<u32, &'static str>(1)
            },
            |_| {
                blit_calls += 1;
                Err("extreme-size")
            },
            |_| {},
            |_| {},
        );
        assert!(!ok);
        assert_eq!(init_calls, 1);
        assert_eq!(blit_calls, 1);
        assert!(matches!(state, ScalerState::Ready { .. }));

        // Repeating the exact same failing dimension within 1s skips redundant driver calls.
        let ok = state.attempt_at(
            ((1, 1), (1, 1)),
            t0 + Duration::from_millis(500),
            || {
                init_calls += 1;
                Ok::<u32, &'static str>(2)
            },
            |_| {
                blit_calls += 1;
                Ok(())
            },
            |_| {},
            |_| {},
        );
        assert!(!ok);
        assert_eq!(init_calls, 1);
        assert_eq!(blit_calls, 1);

        // After 1s cooldown expires, even the same dimension retries and recovers automatically.
        let ok = state.attempt_at(
            ((1, 1), (1, 1)),
            t0 + SCALER_FAILURE_COOLDOWN,
            || {
                init_calls += 1;
                Ok::<u32, &'static str>(2)
            },
            |_| {
                blit_calls += 1;
                Ok(())
            },
            |_| {},
            |_| {},
        );
        assert!(ok);
        assert_eq!(init_calls, 1);
        assert_eq!(blit_calls, 2);

        // Once the input dimension changes to a valid size, VideoScaler automatically recovers.
        let ok = state.attempt_at(
            ((1280, 720), (1280, 720)),
            t0 + SCALER_FAILURE_COOLDOWN + Duration::from_millis(10),
            || {
                init_calls += 1;
                Ok::<u32, &'static str>(2)
            },
            |_| {
                blit_calls += 1;
                Ok(())
            },
            |_| {},
            |_| {},
        );
        assert!(ok);
        assert_eq!(init_calls, 1);
        assert_eq!(blit_calls, 3);

        // Returning to 1:1 clears any cached failure so a previously transient size can retry.
        let t1 = t0 + Duration::from_secs(2);
        let ok = state.attempt_at(
            ((640, 360), (640, 360)),
            t1,
            || Ok::<u32, &'static str>(2),
            |_| {
                blit_calls += 1;
                Err("transient")
            },
            |_| {},
            |_| {},
        );
        assert!(!ok);
        assert_eq!(blit_calls, 4);
        state.clear_failure();
        let ok = state.attempt_at(
            ((640, 360), (640, 360)),
            t1 + Duration::from_millis(10),
            || Ok::<u32, &'static str>(2),
            |_| {
                blit_calls += 1;
                Ok(())
            },
            |_| {},
            |_| {},
        );
        assert!(ok);
        assert_eq!(blit_calls, 5);

        // Permanent device incapability (init failure) transitions to Unavailable and never retries.
        let mut unavailable: ScalerState<u32> = ScalerState::Pending;
        let mut init_fails = 0usize;
        let ok = unavailable.attempt(
            ((1280, 720), (1280, 720)),
            || {
                init_fails += 1;
                Err::<u32, &'static str>("no-video-device")
            },
            |_| Ok(()),
            |_| {},
            |_| {},
        );
        assert!(!ok);
        assert!(matches!(unavailable, ScalerState::Unavailable));
        let ok = unavailable.attempt(
            ((1920, 1080), (1920, 1080)),
            || {
                init_fails += 1;
                Ok::<u32, &'static str>(1)
            },
            |_| Ok(()),
            |_| {},
            |_| {},
        );
        assert!(!ok);
        assert_eq!(init_fails, 1);
    }

    #[test]
    fn monitor_matching_never_uses_enumeration_order() {
        let reordered = [r"\\.\DISPLAY2", r"\\.\DISPLAY1", ""];
        assert_eq!(
            reordered
                .iter()
                .position(|name| monitor_matches(r"\\.\display1", name)),
            Some(1)
        );
        for name in reordered {
            assert!(!monitor_matches("monitor-0", name));
            assert!(!monitor_matches("monitor-2", name));
        }
        assert!(!monitor_matches("", ""));
    }

    #[test]
    fn full_display_requires_exact_origin_and_extent() {
        let bounds = RECT {
            left: -1920,
            top: -120,
            right: 0,
            bottom: 960,
        };
        let mut rect = Rect {
            x: -1920,
            y: -120,
            w: 1920,
            h: 1080,
        };
        assert_eq!(monitor_geometry(rect, bounds, true).unwrap().1, (0, 0));
        rect.w -= 1;
        assert!(monitor_geometry(rect, bounds, true).is_err());
        rect.x += 1;
        assert!(monitor_geometry(rect, bounds, true).is_err());
        assert_eq!(monitor_geometry(rect, bounds, false).unwrap().1, (1, 0));
        rect.x += 1;
        assert!(monitor_geometry(rect, bounds, false).is_err());
    }

    #[test]
    fn tdr_reopen_pins_the_original_monitor_and_crop() {
        let bounds = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let rect = Rect {
            x: 2020,
            y: 100,
            w: 640,
            h: 360,
        };
        let original =
            StreamGeometry::monitor("DISPLAY2".into(), bounds, rect, false, None).unwrap();
        let reopen = |device: &str, bounds, rect| {
            StreamGeometry::monitor(device.into(), bounds, rect, false, Some(&original))
        };
        assert_eq!(reopen("display2", bounds, rect).unwrap(), original);
        let moved = RECT {
            top: -200,
            bottom: 880,
            ..bounds
        };
        assert_eq!(region_offset(rect, bounds).unwrap(), (100, 100));
        assert_eq!(region_offset(rect, moved).unwrap(), (100, 300));
        for result in [
            reopen("DISPLAY2", moved, rect),
            reopen("DISPLAY2", moved, Rect { y: -100, ..rect }),
            reopen("DISPLAY1", bounds, rect),
            reopen("DISPLAY2", bounds, Rect { x: 2021, ..rect }),
            reopen("DISPLAY2", bounds, Rect { w: 639, ..rect }),
            reopen("DISPLAY2", bounds, Rect { y: -1, ..rect }),
        ] {
            assert_eq!(result.unwrap_err().code(), crate::E_CAPTURE_CHANGED);
        }
    }

    #[test]
    fn monitor_start_rejects_wrong_item_and_partial_or_empty_crop() {
        let full = SizeInt32 {
            Width: 1920,
            Height: 1080,
        };
        let small = SizeInt32 {
            Width: 1600,
            Height: 900,
        };
        let crop = (641, 361);
        assert!(MonitorFrames::new(full, small, (0, 0), crop).is_err());
        assert!(MonitorFrames::new(full, full, (1280, 719), crop).is_err());
        assert!(MonitorFrames::new(full, full, (1279, 720), crop).is_err());
        assert!(MonitorFrames::new(full, full, (1920, 1080), crop).is_err());
        assert!(MonitorFrames::new(full, full, (0, 0), (0, 0)).is_err());
        let mut frames = MonitorFrames::new(full, full, (1279, 719), crop).unwrap();
        let error = frames
            .check(small, (1920, 1080), Instant::now())
            .unwrap_err();
        assert_eq!(crate::user_error(error), crate::CAPTURE_CHANGED);
    }

    #[test]
    fn monitor_content_must_match_even_when_the_crop_would_fit() {
        let full = SizeInt32 {
            Width: 1920,
            Height: 1080,
        };
        let now = Instant::now();
        let mut frames = MonitorFrames::new(full, full, (0, 0), (80, 80)).unwrap();
        assert!(frames.check(full, (1920, 1088), now).unwrap());
        frames.received = true;
        let mut changed = full;
        changed.Width -= 1;
        assert!(!frames.check(changed, (1920, 1080), now).unwrap());
        changed.Width += 2;
        let error = frames.check(changed, (1920, 1080), now).unwrap_err();
        assert_eq!(error.code(), crate::E_CAPTURE_CHANGED);
    }

    #[test]
    fn monitor_frame_retries_once_without_accepting_clipped_pixels() {
        let full = SizeInt32 {
            Width: 1920,
            Height: 1080,
        };
        let small = SizeInt32 {
            Width: 1280,
            Height: 720,
        };
        let now = Instant::now();
        let mut frames = MonitorFrames::new(full, full, (1500, 800), (300, 200)).unwrap();
        assert!(frames.check(full, (1920, 1080), now).unwrap());
        frames.received = true;
        // A smaller content rect leaves a 0x0 crop even in a full-sized texture.
        assert!(!frames.check(small, (1920, 1080), now).unwrap());
        let error = frames
            .check_timeout(now + Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(error.code(), crate::E_CAPTURE_CHANGED);
        assert!(frames.check(full, (1920, 1080), now).unwrap());
        assert!(frames.check_timeout(now + Duration::from_secs(1)).is_ok());
        // Texture truncation and zero-sized content share the same retry budget.
        assert!(!frames.check(full, (1600, 900), now).unwrap());
        assert!(frames.check(SizeInt32::default(), (0, 0), now).is_err());
    }

    #[test]
    fn resize_debouncer_defers_rapid_drag_and_forces_at_max_wait() {
        let mut deb = ResizeDebouncer::default();
        let pool = SizeInt32 {
            Width: 1280,
            Height: 720,
        };
        let t0 = Instant::now();

        // Rapid drag sequence defers Recreate while user is actively dragging.
        let s1 = SizeInt32 {
            Width: 1300,
            Height: 720,
        };
        let s2 = SizeInt32 {
            Width: 1400,
            Height: 760,
        };
        assert_eq!(deb.observe(pool, s1, t0), None);
        assert_eq!(deb.observe(pool, s2, t0 + Duration::from_millis(20)), None);
        assert_eq!(
            deb.poll_due(pool, t0 + Duration::from_millis(79)),
            None,
            "must wait full 60ms after last change"
        );
        // After 60ms of stability, poll_due triggers Recreate even without a new frame.
        assert_eq!(deb.poll_due(pool, t0 + Duration::from_millis(80)), Some(s2));
        assert_eq!(deb.poll_due(pool, t0 + Duration::from_millis(120)), None);

        // Continuous dragging for >= 250ms forces a Recreate at RESIZE_MAX_WAIT.
        let t1 = t0 + Duration::from_secs(1);
        for step in 0..15 {
            let s = SizeInt32 {
                Width: 1000 + step * 10,
                Height: 700,
            };
            assert_eq!(
                deb.observe(pool, s, t1 + Duration::from_millis((step as u64) * 16)),
                None
            );
        }
        let s_final = SizeInt32 {
            Width: 1600,
            Height: 900,
        };
        assert_eq!(
            deb.observe(pool, s_final, t1 + RESIZE_MAX_WAIT),
            Some(s_final)
        );

        // Returning to pool_size cancels any pending resize.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(deb.observe(pool, s1, t2), None);
        assert_eq!(
            deb.observe(pool, pool, t2 + Duration::from_millis(10)),
            None
        );
        assert_eq!(deb.poll_due(pool, t2 + Duration::from_millis(200)), None);

        // Explicit clear() (e.g. window minimized via IsIconic) drops stale pending resize.
        let t3 = t2 + Duration::from_secs(1);
        assert_eq!(deb.observe(pool, s2, t3), None);
        deb.clear();
        assert_eq!(deb.poll_due(pool, t3 + Duration::from_secs(1)), None);
    }

    #[test]
    fn hdr_tonemap_normalizes_sdr_white_and_rolls_off_highlights() {
        assert_eq!(sdr_white_level_to_scale(0), DEFAULT_HDR_SDR_WHITE_SCALE);
        assert!((sdr_white_level_to_scale(1000) - 1.0).abs() <= 1e-6);
        assert!((sdr_white_level_to_scale(3000) - 3.0).abs() <= 1e-6);
        assert!((sdr_white_level_to_scale(500) - 1.0).abs() <= 1e-6);
        assert!((sdr_white_level_to_scale(50_000) - 10.0).abs() <= 1e-6);

        // Black & negative scRGB values clamp cleanly to 0.0 (no NaN).
        let black = tonemap_scrgb_to_srgb([-0.5, 0.0, -0.01], 3.0);
        assert_eq!(black, [0.0, 0.0, 0.0]);

        // Linear SDR range [0..0.9] is preserved 1:1 (0.18 mid-gray exact, no dark/grey crush).
        assert_eq!(sdr_preserving_tonemap_channel(0.0), 0.0);
        assert!((sdr_preserving_tonemap_channel(0.18) - 0.18).abs() <= 1e-7);
        assert!((sdr_preserving_tonemap_channel(0.8) - 0.8).abs() <= 1e-7);

        // SDR white (1.0 normalized = 3.0 scRGB at 240 nits) stays >= 0.95 linear (~0.98 sRGB),
        // and HDR highlights (4.0 normalized = 12.0 scRGB) roll off smoothly strictly below 1.0.
        let lin_white = sdr_preserving_tonemap_channel(1.0);
        let lin_hdr = sdr_preserving_tonemap_channel(4.0);
        assert!(lin_white >= 0.95, "SDR white linear={lin_white}");
        assert!(
            lin_hdr > lin_white && lin_hdr < 1.0,
            "HDR 4.0 linear={lin_hdr}"
        );

        let mid = tonemap_scrgb_to_srgb([0.54, 0.54, 0.54], 3.0); // 0.18 normalized
        let sdr_white = tonemap_scrgb_to_srgb([3.0, 3.0, 3.0], 3.0);
        let hdr_peak = tonemap_scrgb_to_srgb([12.0, 12.0, 12.0], 3.0);
        assert!((mid[0] - linear_to_srgb_channel(0.18)).abs() <= 1e-6);
        assert!(sdr_white[0] >= 0.97 && sdr_white[0] < 0.99);
        assert!(hdr_peak[0] > sdr_white[0] && hdr_peak[0] <= 1.0);
        assert!(hdr_peak.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn hdr_uv_params_clamps_half_texel_and_replicates_odd_edges() {
        // Odd 641x361 region inside a 1920x1080 HDR monitor rendered into 642x362 viewport.
        let (uv_rect, uv_clamp) =
            compute_hdr_uv_params((1920, 1080), (100, 50, 641, 361), (641, 361), (642, 362));
        let sample_u = |px: u32| -> f32 {
            let t = (px as f32 + 0.5) / 642.0;
            (uv_rect[0] + t * uv_rect[2]).clamp(uv_clamp[0], uv_clamp[2])
        };
        let sample_v = |py: u32| -> f32 {
            let t = (py as f32 + 0.5) / 362.0;
            (uv_rect[1] + t * uv_rect[3]).clamp(uv_clamp[1], uv_clamp[3])
        };
        // First and last visible pixels hit exact 1:1 texel centers.
        assert!((sample_u(0) - 100.5 / 1920.0).abs() <= 1e-6);
        assert!((sample_u(640) - 740.5 / 1920.0).abs() <= 1e-6);
        assert!((sample_v(0) - 50.5 / 1080.0).abs() <= 1e-6);
        assert!((sample_v(360) - 410.5 / 1080.0).abs() <= 1e-6);
        // Odd 1px padding column/row automatically clamps to last visible texel center (no self-copy).
        assert!((sample_u(641) - sample_u(640)).abs() <= 1e-6);
        assert!((sample_v(361) - sample_v(360)).abs() <= 1e-6);

        // Resize debounce: ContentSize 800x500 inside larger 1280x720 pool texture upscaled to 1200x750
        // never samples outside [0.5, 799.5] / 1280.0 (zero bilinear garbage bleed).
        let (r_deb, c_deb) =
            compute_hdr_uv_params((1280, 720), (0, 0, 800, 500), (1200, 750), (1200, 750));
        let edge_raw_u = r_deb[0] + (1199.5 / 1200.0) * r_deb[2];
        assert!(
            edge_raw_u > c_deb[2],
            "raw bilinear UV at right edge would exceed 799.5/1280"
        );
        assert!((edge_raw_u.clamp(c_deb[0], c_deb[2]) - 799.5 / 1280.0).abs() <= 1e-6);
    }

    #[test]
    fn hdr_tonemap_hlsl_compiles_with_d3dcompile() {
        let vs = compile_shader(HDR_TONEMAP_HLSL, s!("vs_main"), s!("vs_4_0"))
            .expect("HDR_TONEMAP_HLSL vs_main must compile");
        let ps = compile_shader(HDR_TONEMAP_HLSL, s!("ps_main"), s!("ps_4_0"))
            .expect("HDR_TONEMAP_HLSL ps_main must compile");
        assert!(vs.len() >= 4 && &vs[..4] == b"DXBC");
        assert!(ps.len() >= 4 && &ps[..4] == b"DXBC");
    }

    #[test]
    fn device_removed_code_detection() {
        assert!(is_device_removed_code(DXGI_ERROR_DEVICE_REMOVED));
        assert!(is_device_removed_code(DXGI_ERROR_DEVICE_RESET));
        assert!(is_device_removed_code(DXGI_ERROR_DRIVER_INTERNAL_ERROR));
        assert!(is_device_removed_code(MF_E_DXGI_NEW_VIDEO_DEVICE));
        assert!(is_device_removed_code(MF_E_NEW_VIDEO_DEVICE));
        assert!(is_new_video_device_code(MF_E_DXGI_NEW_VIDEO_DEVICE));
        assert!(is_new_video_device_code(MF_E_NEW_VIDEO_DEVICE));
        assert!(!is_new_video_device_code(DXGI_ERROR_DEVICE_REMOVED));
        assert!(!is_device_removed_code(E_FAIL));
        assert!(!is_device_removed_code(E_ACCESSDENIED));
    }
}
