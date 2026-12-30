//! Turns pictures of the screen into what video is made of, on the graphics chip: smaller if they
//! are too large, upright, and with the colours of video. That is much less to fetch from there.

use std::{ffi::c_void, mem, slice};

use anyhow::{Context, Result, bail};
use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob},
        Direct3D11::{
            D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_READ, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
            D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11PixelShader, ID3D11RenderTargetView, ID3D11Texture2D,
        },
        Dxgi::Common::{
            DXGI_FORMAT_R8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
        },
    },
    core::{PCSTR, s},
};

use super::grab::Gpu;
use crate::film::Planes;

/// `turn`: where to look for what belongs to the right and to the bottom. `dot`: half the size of
/// a dot of the picture that is made.
const HOW: &str = r"
cbuffer How : register(b0) { float4 turn; float2 from; float2 dot_; };
Texture2D<float4> picture : register(t0);
SamplerState soft : register(s0);
struct Place { float4 at : SV_Position; float2 on : TEXCOORD0; };

Place corner(uint i : SV_VertexID) {
    Place p;
    p.on = float2((i << 1) & 2, i & 2);
    p.at = float4(p.on * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float3 seen(float2 on) { return picture.SampleLevel(soft, from + on.x * turn.xy + on.y * turn.zw, 0).rgb; }
float bright(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }
float3 four(float2 on) {
    return (seen(on - dot_) + seen(on + dot_) + seen(on + dot_ * float2(1, -1)) + seen(on + dot_ * float2(-1, 1))) / 4;
}

float light(Place p) : SV_Target { return (16 + 219 * bright(seen(p.on))) / 255; }
float blue(Place p) : SV_Target { float3 c = four(p.on); return (128 + 224 * (c.b - bright(c)) / 1.8556) / 255; }
float red(Place p) : SV_Target { float3 c = four(p.on); return (128 + 224 * (c.r - bright(c)) / 1.5748) / 255; }
";

pub struct Turn {
    gpu: Gpu,
    /// How bright it is on top, and below that the two colours side by side.
    to: ID3D11RenderTargetView,
    made: ID3D11Texture2D,
    here: ID3D11Texture2D,
    parts: [ID3D11PixelShader; 3],
    size: (u32, u32),
}

impl Turn {
    pub fn new(gpu: &Gpu, size: (u32, u32), turned: DXGI_MODE_ROTATION) -> Result<Self> {
        let (w, h) = size;
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h * 3 / 2,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        // What stands on its side: from where it begins, and which way is right and down.
        let (turn, from) = match turned {
            DXGI_MODE_ROTATION_ROTATE90 => ([0.0, -1.0, 1.0, 0.0], [0.0, 1.0]),
            DXGI_MODE_ROTATION_ROTATE180 => ([-1.0, 0.0, 0.0, -1.0], [1.0, 1.0]),
            DXGI_MODE_ROTATION_ROTATE270 => ([0.0, 1.0, -1.0, 0.0], [1.0, 0.0]),
            _ => ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0]),
        };
        let how: [f32; 8] = [turn[0], turn[1], turn[2], turn[3], from[0], from[1], 0.5 / w as f32, 0.5 / h as f32];
        // SAFETY: all of it as Direct3D wants it, with places that are there until it returns.
        unsafe {
            let (mut made, mut here, mut to) = (None, None, None);
            gpu.device.CreateTexture2D(&d, None, Some(&mut made))?;
            let made: ID3D11Texture2D = made.context("no picture")?;
            let staging = D3D11_TEXTURE2D_DESC { Usage: D3D11_USAGE_STAGING, BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, ..d };
            gpu.device.CreateTexture2D(&staging, None, Some(&mut here))?;
            gpu.device.CreateRenderTargetView(&made, None, Some(&mut to))?;

            let mut corner = None;
            gpu.device.CreateVertexShader(bytes(&compile(s!("corner"), s!("vs_4_0"))?), None, Some(&mut corner))?;
            let part = |name| {
                let mut p = None;
                gpu.device.CreatePixelShader(bytes(&compile(name, s!("ps_4_0"))?), None, Some(&mut p))?;
                p.context("no part of a picture")
            };
            let parts = [part(s!("light"))?, part(s!("blue"))?, part(s!("red"))?];

            let mut near = None;
            let mix = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            gpu.device.CreateSamplerState(&mix, Some(&mut near))?;
            let mut said = None;
            let b = D3D11_BUFFER_DESC { ByteWidth: mem::size_of_val(&how) as u32, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            gpu.device.CreateBuffer(&b, Some(&D3D11_SUBRESOURCE_DATA { pSysMem: how.as_ptr().cast(), ..Default::default() }), Some(&mut said))?;

            // Nobody else uses this chip here, so all that stays as it is.
            let c = &gpu.context;
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(corner.as_ref(), None);
            c.PSSetSamplers(0, Some(&[near]));
            c.PSSetConstantBuffers(0, Some(&[said]));
            Ok(Self { gpu: gpu.clone(), to: to.context("no picture")?, made, here: here.context("no picture")?, parts, size })
        }
    }

    pub fn make(&self, picture: &ID3D11Texture2D, to: &mut Planes) -> Result<()> {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        if to.size != (w, h) {
            bail!("a picture of another size");
        }
        let c = &self.gpu.context;
        // SAFETY: as above, and only as much is read as there is.
        unsafe {
            let mut from = None;
            self.gpu.device.CreateShaderResourceView(picture, None, Some(&mut from))?;
            c.PSSetShaderResources(0, Some(&[from]));
            c.OMSetRenderTargets(Some(&[Some(self.to.clone())]), None);
            let (fw, fh) = (w as f32, h as f32);
            for (part, (x, y, w, h)) in self.parts.iter().zip([(0.0, 0.0, fw, fh), (0.0, fh, fw / 2.0, fh / 2.0), (fw / 2.0, fh, fw / 2.0, fh / 2.0)]) {
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 }]));
                c.PSSetShader(part, None);
                c.Draw(3, 0);
            }
            c.OMSetRenderTargets(None, None);
            c.PSSetShaderResources(0, Some(&[None]));
            c.CopyResource(&self.here, &self.made);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            c.Map(&self.here, 0, D3D11_MAP_READ, 0, Some(&mut m)).context("the graphics chip does not hand over a picture")?;
            let line = |n: usize| slice::from_raw_parts(m.pData.cast::<u8>().add(n * m.RowPitch as usize), w);
            for (n, to) in to.y.chunks_exact_mut(w).enumerate() {
                to.copy_from_slice(line(n));
            }
            for (n, (u, v)) in to.u.chunks_exact_mut(w / 2).zip(to.v.chunks_exact_mut(w / 2)).enumerate() {
                let (blue, red) = line(h + n).split_at(w / 2);
                u.copy_from_slice(blue);
                v.copy_from_slice(red);
            }
            c.Unmap(&self.here, 0);
        }
        Ok(())
    }
}

fn compile(part: PCSTR, form: PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut why) = (None, None);
    // SAFETY: as long as it says.
    let r = unsafe { D3DCompile(HOW.as_ptr().cast::<c_void>(), HOW.len(), None, None, None, part, form, 0, 0, &mut code, Some(&mut why)) };
    match (r, code) {
        (Ok(()), Some(c)) => Ok(c),
        (r, _) => bail!("the graphics chip cannot be told how: {r:?} {}", why.map(|w| String::from_utf8_lossy(bytes(&w)).into_owned()).unwrap_or_default()),
    }
}

fn bytes(b: &ID3DBlob) -> &[u8] {
    // SAFETY: as long as it says, for as long as it is there.
    unsafe { slice::from_raw_parts(b.GetBufferPointer().cast(), b.GetBufferSize()) }
}
