//! Direct3D: video frames, their color adjustments, and the way to Bassed's OpenGL window.
use eframe::{egui, glow::{self, HasContext}};
use std::ffi::c_void;
use std::sync::Arc;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::OpenGL::wglGetProcAddress;
use windows::core::{BOOL, Interface, PCSTR, Result, s};

pub struct Gfx {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    adjuster: Option<Adjuster>,
}

pub struct Texture {
    pub texture: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    target: ID3D11RenderTargetView,
    pub size: [u32; 2],
}

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(C)]
pub struct Adjust {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub hue: f32,
    pub sharpen: f32,
    pixel: [f32; 2],
}

impl Default for Adjust {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 1.0, saturation: 1.0, gamma: 1.0, hue: 0.0, sharpen: 0.0, pixel: [0.0; 2] }
    }
}

struct Adjuster {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    sampler: ID3D11SamplerState,
}

const SHADER: &str = r#"
cbuffer C : register(b0) { float brightness, contrast, saturation, gamma, hue, sharpen; float2 px; };
Texture2D t : register(t0); SamplerState s : register(s0);
struct V { float4 p : SV_POSITION; float2 uv : TEXCOORD; };
V vs(uint i : SV_VertexID) { V o; o.uv = float2((i << 1) & 2, i & 2); o.p = float4(o.uv * float2(2, -2) + float2(-1, 1), 0, 1); return o; }
float4 ps(V v) : SV_TARGET {
    float3 c = t.Sample(s, v.uv).rgb;
    if (sharpen > 0) {
        float3 n = t.Sample(s, v.uv + float2(px.x, 0)).rgb + t.Sample(s, v.uv - float2(px.x, 0)).rgb
                 + t.Sample(s, v.uv + float2(0, px.y)).rgb + t.Sample(s, v.uv - float2(0, px.y)).rgb;
        c += (c - n * 0.25) * sharpen;
    }
    c = (c - 0.5) * contrast + 0.5 + brightness;
    float3 k = float3(0.57735, 0.57735, 0.57735);
    float co = cos(hue), si = sin(hue);
    c = c * co + cross(k, c) * si + k * dot(k, c) * (1 - co);
    float y = dot(c, float3(0.2126, 0.7152, 0.0722));
    c = lerp(y.xxx, c, saturation);
    return float4(pow(saturate(c), 1 / gamma), 1);
}"#;

impl Gfx {
    pub fn new() -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let mut result = Ok(());
            // without a usable graphics card Windows draws in software
            for (kind, flags) in [(D3D_DRIVER_TYPE_HARDWARE, flags), (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)] {
                let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
                result = D3D11CreateDevice(None, kind, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context));
                if result.is_ok() {
                    break;
                }
            }
            result?;
            let (device, context) = (device.unwrap(), context.unwrap());
            // Windows' decoder uses the same device from its own threads
            let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            Ok(Self { device, context, adjuster: None })
        }
    }

    /// The driver restarted or the card is gone: nothing made with it works any more.
    pub fn lost(&self) -> bool {
        unsafe { self.device.GetDeviceRemovedReason().is_err() }
    }

    pub fn texture(&self, size: [u32; 2]) -> Result<Texture> {
        unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size[0],
                Height: size[1],
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                ..Default::default()
            };
            let (mut texture, mut view, mut target) = (None, None, None);
            self.device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.unwrap();
            self.device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            self.device.CreateRenderTargetView(&texture, None, Some(&mut target))?;
            Ok(Texture { texture, view: view.unwrap(), target: target.unwrap(), size })
        }
    }

    /// The picture's pixels, four bytes each (blue, green, red, unused).
    pub fn read(&self, from: &Texture) -> Result<Vec<u8>> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            from.texture.GetDesc(&mut desc);
            (desc.Usage, desc.BindFlags, desc.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            let mut copy = None;
            self.device.CreateTexture2D(&desc, None, Some(&mut copy))?;
            let copy = copy.unwrap();
            self.context.CopyResource(&copy, &from.texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let row = from.size[0] as usize * 4;
            let mut pixels = Vec::with_capacity(row * from.size[1] as usize);
            for y in 0..from.size[1] as usize {
                pixels.extend_from_slice(std::slice::from_raw_parts((map.pData as *const u8).add(y * map.RowPitch as usize), row));
            }
            self.context.Unmap(&copy, 0);
            Ok(pixels)
        }
    }

    pub fn adjust(&mut self, from: &Texture, to: &Texture, mut set: Adjust) -> Result<()> {
        if self.adjuster.is_none() {
            self.adjuster = Some(Adjuster::new(&self.device)?);
        }
        let adjuster = self.adjuster.as_ref().unwrap();
        set.pixel = [1.0 / from.size[0] as f32, 1.0 / from.size[1] as f32];
        unsafe {
            let c = &self.context;
            c.UpdateSubresource(&adjuster.constants, 0, None, &set as *const _ as *const _, 0, 0);
            c.OMSetRenderTargets(Some(&[Some(to.target.clone())]), None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.RSSetState(None);
            c.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: to.size[0] as f32, Height: to.size[1] as f32, MaxDepth: 1.0, ..Default::default() }]));
            c.IASetInputLayout(None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&adjuster.vertex, None);
            c.PSSetShader(&adjuster.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(adjuster.constants.clone())]));
            c.PSSetSamplers(0, Some(&[Some(adjuster.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(from.view.clone())]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

impl Adjuster {
    fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let compile = |entry, kind| -> Result<ID3DBlob> {
                let mut code = None;
                D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, kind, 0, 0, &mut code, None)?;
                Ok(code.unwrap())
            };
            let bytes = |b: &ID3DBlob| std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
            let (vs, ps) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
            let (mut vertex, mut pixel, mut constants, mut sampler) = (None, None, None, None);
            device.CreateVertexShader(bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytes(&ps), None, Some(&mut pixel))?;
            let desc = D3D11_BUFFER_DESC { ByteWidth: size_of::<Adjust>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            device.CreateBuffer(&desc, None, Some(&mut constants))?;
            let clamp = D3D11_TEXTURE_ADDRESS_CLAMP;
            let desc = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: clamp, AddressV: clamp, AddressW: clamp, MaxLOD: f32::MAX, ..Default::default() };
            device.CreateSamplerState(&desc, Some(&mut sampler))?;
            Ok(Self { vertex: vertex.unwrap(), pixel: pixel.unwrap(), constants: constants.unwrap(), sampler: sampler.unwrap() })
        }
    }
}

/// WGL_NV_DX_interop2: OpenGL draws a Direct3D texture where it is, on the graphics card.
struct Share {
    device: HANDLE,
    register: unsafe extern "system" fn(HANDLE, *mut c_void, u32, u32, u32) -> HANDLE,
    unregister: unsafe extern "system" fn(HANDLE, HANDLE) -> BOOL,
    lock: unsafe extern "system" fn(HANDLE, i32, *const HANDLE) -> BOOL,
    unlock: unsafe extern "system" fn(HANDLE, i32, *const HANDLE) -> BOOL,
    close: unsafe extern "system" fn(HANDLE) -> BOOL,
}

impl Share {
    /// None when the driver can't, or draws the window with another graphics card.
    fn new(gfx: &Gfx) -> Option<Self> {
        unsafe {
            let find = |name: PCSTR| wglGetProcAddress(name);
            let open: unsafe extern "system" fn(*mut c_void) -> HANDLE = std::mem::transmute(find(s!("wglDXOpenDeviceNV"))?);
            let share = Self {
                register: std::mem::transmute(find(s!("wglDXRegisterObjectNV"))?),
                unregister: std::mem::transmute(find(s!("wglDXUnregisterObjectNV"))?),
                lock: std::mem::transmute(find(s!("wglDXLockObjectsNV"))?),
                unlock: std::mem::transmute(find(s!("wglDXUnlockObjectsNV"))?),
                close: std::mem::transmute(find(s!("wglDXCloseDeviceNV"))?),
                device: open(gfx.device.as_raw()),
            };
            (!share.device.0.is_null()).then_some(share)
        }
    }
}

struct Shown {
    size: [u32; 2],
    gl: glow::Texture,
    id: egui::TextureId,
    /// The Direct3D side, and its handle in `Share`. OpenGL holds the lock except while it changes.
    shared: Option<(Texture, HANDLE)>,
}

/// The video as a texture that Bassed's window can draw. Needs the window's OpenGL context to be current.
#[derive(Default)]
pub struct Screen {
    /// Outer None: not tried yet.
    share: Option<Option<Share>>,
    shown: Option<Shown>,
}

impl Screen {
    pub fn show(&mut self, gfx: &Gfx, frame: &mut eframe::Frame, picture: &Texture) -> Result<egui::TextureId> {
        let gl = frame.gl().ok_or(E_FAIL)?.clone();
        if self.shown.as_ref().is_some_and(|s| s.size != picture.size) {
            self.clear(&gl);
        }
        let share = self.share.get_or_insert_with(|| {
            let share = Share::new(gfx);
            log::info!("Cone: pictures {}", if share.is_some() { "stay on the graphics card" } else { "travel through main memory" });
            share
        });
        if self.shown.is_none() {
            self.shown = Some(Shown::new(gfx, &gl, frame, share.as_ref(), picture.size)?);
        }
        let shown = self.shown.as_ref().unwrap();
        unsafe {
            if let (Some((texture, handle)), Some(share)) = (&shown.shared, share.as_ref()) {
                let _ = (share.unlock)(share.device, 1, handle);
                gfx.context.CopyResource(&texture.texture, &picture.texture);
                if !(share.lock)(share.device, 1, handle).as_bool() {
                    // the slower way works everywhere
                    log::warn!("Cone: sharing pictures failed");
                    self.clear(&gl);
                    self.share = Some(None);
                    return self.show(gfx, frame, picture);
                }
            } else {
                let pixels = gfx.read(picture)?;
                gl.bind_texture(glow::TEXTURE_2D, Some(shown.gl));
                let [w, h] = picture.size.map(|v| v as i32);
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w, h, glow::BGRA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(&pixels)));
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }
        Ok(shown.id)
    }

    pub fn clear(&mut self, gl: &Arc<glow::Context>) {
        let Some(shown) = self.shown.take() else { return };
        unsafe {
            if let (Some((_, handle)), Some(Some(share))) = (&shown.shared, &self.share) {
                let _ = (share.unlock)(share.device, 1, handle);
                let _ = (share.unregister)(share.device, *handle);
            }
            gl.delete_texture(shown.gl);
        }
    }

    /// Lets go of a graphics device that is about to be replaced.
    pub fn close(&mut self, gl: &Arc<glow::Context>) {
        self.clear(gl);
        if let Some(Some(share)) = self.share.take() {
            unsafe { let _ = (share.close)(share.device); }
        }
    }
}

impl Shown {
    fn new(gfx: &Gfx, gl: &Arc<glow::Context>, frame: &mut eframe::Frame, share: Option<&Share>, size: [u32; 2]) -> Result<Self> {
        unsafe {
            let texture = gl.create_texture().map_err(|_| E_FAIL)?;
            let mut shared = None;
            if let Some(share) = share {
                let ours = gfx.texture(size)?;
                let handle = (share.register)(share.device, ours.texture.as_raw(), texture.0.get(), glow::TEXTURE_2D, 0);
                if !handle.0.is_null() {
                    let _ = (share.lock)(share.device, 1, &handle);
                    shared = Some((ours, handle));
                }
            }
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            if shared.is_none() {
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size[0] as i32, size[1] as i32, 0, glow::BGRA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            }
            for (key, value) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            Ok(Self { size, gl: texture, id: frame.register_native_glow_texture(texture), shared })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_adjustments() {
        let mut gfx = Gfx::new().unwrap();
        let (from, to) = (gfx.texture([4, 2]).unwrap(), gfx.texture([4, 2]).unwrap());
        unsafe { gfx.context.ClearRenderTargetView(&from.target, &[0.8, 0.4, 0.2, 1.0]) };
        let mut pixel = |set: Adjust| {
            gfx.adjust(&from, &to, set).unwrap();
            let p = gfx.read(&to).unwrap();
            assert_eq!(p.len(), 4 * 2 * 4);
            [p[2], p[1], p[0]].map(i32::from)
        };
        let near = |a: [i32; 3], b: [i32; 3]| assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 2), "{a:?} is not {b:?}");
        near(pixel(Adjust::default()), [204, 102, 51]);
        near(pixel(Adjust { saturation: 0.0, ..Default::default() }), [120, 120, 120]);
        near(pixel(Adjust { brightness: 0.1, ..Default::default() }), [230, 128, 77]);
        near(pixel(Adjust { contrast: 0.0, ..Default::default() }), [128, 128, 128]);
        // a third of the circle moves red to green
        near(pixel(Adjust { hue: std::f32::consts::TAU / 3.0, ..Default::default() }), [51, 204, 102]);
        near(pixel(Adjust { sharpen: 1.0, ..Default::default() }), [204, 102, 51]);
    }
}
