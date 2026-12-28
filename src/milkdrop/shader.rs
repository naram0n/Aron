//! Preset HLSL -> Direct3D 9 bytecode, plus the constant table needed to feed it.

use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY, D3DCompile};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::core::PCSTR;

#[derive(Clone)]
pub struct Const {
    pub name: String,
    pub reg: u32,
    pub count: u32,
    pub default: Option<Vec<f32>>,
}

#[derive(Clone)]
pub struct Compiled {
    pub code: Vec<u32>,
    pub consts: Vec<Const>,
    pub samplers: Vec<(String, u32)>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Warp,
    Comp,
}

pub fn compile(src: &str, entry: &str, target: &str) -> Result<Compiled, String> {
        let (entry, target) = (format!("{entry}\0"), format!("{target}\0"));
    let mut code: Option<ID3DBlob> = None;
    let mut errs: Option<ID3DBlob> = None;
    let bytes = |b: &ID3DBlob| unsafe {
        std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec()
    };
    let res = unsafe {
        D3DCompile(
            src.as_ptr() as _,
            src.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry.as_ptr()),
            PCSTR(target.as_ptr()),
            D3DCOMPILE_ENABLE_BACKWARDS_COMPATIBILITY,
            0,
            &mut code,
            Some(&mut errs),
        )
    };
    let (Ok(()), Some(code)) = (res, code) else {
        let msg = errs.map_or("no compiler output".into(), |e| {
            String::from_utf8_lossy(&bytes(&e)).trim_end_matches('\0').to_string()
        });
        let first = msg.lines().find(|l| l.contains("error")).unwrap_or(&msg);
        return Err(first[first.find(": error").map_or(0, |i| i + 2)..].to_string());
    };
    let code: Vec<u32> =
        bytes(&code).chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
    let (consts, samplers) = const_table(&code).ok_or("shader has no constant table")?;
    Ok(Compiled { code, consts, samplers })
}

/// Reads the D3DXSHADER_CONSTANTTABLE comment embedded in SM1-3 bytecode.
fn const_table(code: &[u32]) -> Option<(Vec<Const>, Vec<(String, u32)>)> {
    let at = code.iter().position(|&t| t == u32::from_le_bytes(*b"CTAB"))?;
    let len = (code[at - 1] >> 16) as usize & 0x7FFF;
    let tab: Vec<u8> = code.get(at + 1..at + len)?.iter().flat_map(|w| w.to_le_bytes()).collect();
    let u32_at = |o: usize| Some(u32::from_le_bytes(tab.get(o..o + 4)?.try_into().ok()?));
    let u16_at = |o: usize| Some(u16::from_le_bytes(tab.get(o..o + 2)?.try_into().ok()?) as u32);
    let (n, info) = (u32_at(12)?, u32_at(16)? as usize);
    let (mut consts, mut samplers) = (vec![], vec![]);
    for i in 0..n as usize {
        let o = info + i * 20;
        let name = tab.get(u32_at(o)? as usize..)?;
        let name = String::from_utf8_lossy(name.split(|&c| c == 0).next()?).into_owned();
        let (set, reg, count) = (u16_at(o + 4)?, u16_at(o + 6)?, u16_at(o + 8)?);
        match set {
            2 => {
                let d = u32_at(o + 16)? as usize;
                let default = (d != 0)
                    .then(|| (0..count as usize * 4).map(|k| u32_at(d + k * 4).map(f32::from_bits)))
                    .and_then(|v| v.collect::<Option<Vec<f32>>>());
                consts.push(Const { name, reg, count, default });
            }
            3 => samplers.push((name, reg)),
            _ => {}
        }
    }
    Some((consts, samplers))
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut s = src;
    while let Some(i) = s.find('/') {
        out.push_str(&s[..i]);
        s = &s[i..];
        if s.starts_with("//") {
            s = s.find('\n').map_or("", |e| &s[e..]);
        } else if s.starts_with("/*") {
            s = s[2..].find("*/").map_or("", |e| &s[e + 4..]);
            out.push(' ');
        } else {
            out.push('/');
            s = &s[1..];
        }
    }
    out + s
}

/// Turns a preset's `shader_body { ... }` into a full pixel shader and compiles it.
pub fn compile_preset(include: &str, text: &str, kind: Kind) -> Result<Compiled, String> {
    let text = strip_comments(text);
    let (head, body) = text.split_once("shader_body").ok_or("missing shader_body")?;
    let (args, body) = body.split_once('{').ok_or("missing { after shader_body")?;
    let body = &body[..body.rfind('}').ok_or("missing closing }")?];
    build(include, head, args, body, kind).or_else(|e| {
        // Some shipped presets divide by a literal zero or initialise a variable from the one it
        // shadows. Today's compiler rejects both.
        let body = relax(body);
        build(include, head, args, &body, kind).map_err(|_| e)
    })
}

/// Rewrites `float x = f(x);` as `float _s0 = f(x); float x = _s0;` and hides constant divisors.
fn relax(body: &str) -> String {
    let mut out = String::new();
    for (n, stmt) in body.split_inclusive(';').enumerate() {
        let start = stmt.rfind(['{', '}']).map_or(0, |i| i + 1);
        let split = || {
            let (decl, expr) = stmt[start..].split_once('=')?;
            let mut words = decl.split_whitespace();
            let (ty, name) = (words.next()?, words.next()?);
            let mut idents = expr.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            let hit = ty.starts_with("float") && words.next().is_none() && idents.any(|w| w == name);
            hit.then(|| format!("{ty} _s{n} = {expr} {ty} {name} = _s{n};"))
        };
        out.push_str(&stmt[..start]);
        out.push_str(&split().unwrap_or_else(|| match stmt[start..].split_once("/=") {
            // _c1 is always zero, but the compiler cannot know that.
            Some((l, r)) => format!("{l} /= _c1.x + {}", r),
            None => stmt[start..].to_string(),
        }));
    }
    out
}

fn build(include: &str, head: &str, args: &str, body: &str, kind: Kind) -> Result<Compiled, String> {
    // rad/ang are computed per pixel; the original interpolates them across its mesh.
    let (uv_orig, polar) = match kind {
        Kind::Warp => (
            "_uv.zw",
            "float2 _p = (_uv.zw*float2(2,-2) + float2(-1,1))*_c0.xy;
             float2 _rad_ang = float2(length(_p), atan2(_p.y, _p.x));",
        ),
        Kind::Comp => (
            "_uv.xy",
            "float2 _p = (_uv.xy*2 - 1)*_c0.xy;
             float2 _rad_ang = float2(length(_p)/length(_c0.xy), atan2(_p.y, _p.x));
             if (_rad_ang.y < 0) _rad_ang.y += 6.2831853;",
        ),
    };
    let src = format!(
        "{include}
#define rad _rad_ang.x
#define ang _rad_ang.y
#define uv _uv.xy
#define uv_orig {uv_orig}
#define hue_shader _vDiffuse.xyz
{head}
void PS(float4 _vDiffuse : COLOR, float4 _uv : TEXCOORD0, out float4 _return_value : COLOR0) {args}
{{
{polar}
float3 ret = 0;
{body}
_return_value = float4(ret.xyz, _vDiffuse.w);
}}
"
    );
    compile(&src, "PS", "ps_3_0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_and_reads_constants() {
        let src = "float4 _c0; float4 tint = float4(1,2,3,4); sampler sampler_main;
            /* } */ shader_body { ret = tex2D(sampler_main, uv).xyz * tint.w * rad; } // }";
        let c = compile_preset("", src, Kind::Warp).unwrap();
        assert_eq!(c.samplers, [("sampler_main".to_string(), 0)]);
        let tint = c.consts.iter().find(|c| c.name == "tint").unwrap();
        assert_eq!(tint.default.as_ref().unwrap()[3], 4.0);
        assert!(c.consts.iter().any(|c| c.name == "_c0"));
        assert!(compile_preset("", "shader_body { ret = nope; }", Kind::Comp).is_err());
        let quirks = "float4 _c0, _c1; shader_body { float a = 2; { float a = a*uv.x; ret = a; } ret /= float3(0.0,1,2); }";
        assert!(compile_preset("", quirks, Kind::Comp).is_ok());
    }
}
