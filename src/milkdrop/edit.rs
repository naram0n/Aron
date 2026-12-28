//! Edits the text of a preset the way MilkPanel does, leaving everything else in the file alone.

use crate::milkdrop::preset::{Kv, lines, num, parse_kv, section, versions};
use std::ops::Range;

/// (button, marker, code, at the start of the shader). Texts are MilkDrop 3's own, so that either
/// program recognises effects added by the other.
pub const EFFECTS: [(&str, &str, &str, bool); 9] = [
    ("Solarize", "//MilkDrop3 Solarize Mode:", "ret = ret*(1-ret)*4;", false),
    ("Invert", "//MilkDrop3 Invert Mode:", "ret = 1 - ret;", false),
    ("Burn", "//MilkDrop3 Burn Mode:", "ret = lerp(ret,2,GetPixel(uv).z*1.36);", false),
    ("Blow", "//MilkDrop3 Blow Mode:", "float3 avg_col = GetBlur2(uv);ret = abs(avg_col - ret)*2;", false),
    ("Rainbow", "//MilkDrop3 Rainbow Mode:", "ret *= 1*normalize ((tex2D (sampler_noise_hq,(uv+q4/2)/6)));", false),
    (
        "Shadows",
        "//MilkDrop3 Shadows Mode:",
        "ret += pow(tex2D(sampler_main,float2(uv.x,1-uv.y)).yyy+tex2D(sampler_main,1-uv).yyy,float3(1,2,3));",
        false,
    ),
    ("Zoom", "//MilkDrop3 Zoom Mode:", "uv = 0.25 + 0.5*uv;", true),
    ("Split", "//MilkDrop3 Split Mode:", "uv = float2 (abs(uv.x-0.5), uv.y);", true),
    ("Multi", "//MilkDrop3 Multiplicate Mode:", "uv = 1- abs( frac((uv-.5)*1.5 * 0.5 ) * 2 - 1.0 );", true),
];
const RGB: &str = "//MilkDrop3 RGB Mode:";
const BRIGHTNESS: &str = "//MilkDrop3 Brightness Mode:";

/// A preset file. Each byte is one char, so any encoding survives a round trip.
#[derive(Clone)]
pub struct Doc(String);

impl Doc {
    pub fn new(bytes: &[u8]) -> Self {
        Doc(bytes.iter().map(|&b| b as char).collect())
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.0.chars().map(|c| c as u8).collect()
    }

    /// The file's presets: one, or the two halves of a `.milk2`.
    fn parts(&self) -> Vec<Range<usize>> {
        let part = |name| {
            let s = section(&self.0, name)?;
            let start = s.as_ptr() as usize - self.0.as_ptr() as usize;
            Some(start..start + s.len())
        };
        match (part("PRESET1"), part("PRESET2")) {
            (Some(a), Some(b)) => vec![a, b],
            _ => vec![0..self.0.len()],
        }
    }

    pub fn kvs(&self) -> Vec<Kv> {
        self.parts().into_iter().map(|r| parse_kv(&self.0[r])).collect()
    }

    pub fn get(&self, key: &str) -> Option<f64> {
        let key = key.to_ascii_lowercase();
        let kv = self.kvs().swap_remove(0);
        kv.contains_key(&key).then(|| num(&kv, &key, 0.0))
    }

    fn each_part(&mut self, f: impl Fn(&str) -> String) {
        for r in self.parts().into_iter().rev() {
            let new = f(&self.0[r.clone()]);
            self.0.replace_range(r, &new);
        }
    }

    pub fn set(&mut self, key: &str, value: &str) {
        self.each_part(|part| set_line(part, key, value));
    }

    pub fn has_effect(&self, index: usize) -> bool {
        self.comp().contains(EFFECTS[index].1)
    }

    pub fn toggle_effect(&mut self, index: usize) {
        let (_, marker, code, start) = EFFECTS[index];
        let on = !self.has_effect(index);
        self.edit_comp(|c| put(c, marker, on.then_some(code), start));
    }

    pub fn brightness(&self) -> f64 {
        numbers(&self.comp(), BRIGHTNESS).first().copied().unwrap_or(1.0)
    }

    pub fn set_brightness(&mut self, v: f64) {
        let code = format!("ret *= {v:.3};");
        self.edit_comp(|c| put(c, BRIGHTNESS, Some(&code), false));
    }

    pub fn rgb(&self) -> [f64; 3] {
        // The first number is the 3 of "float3".
        numbers(&self.comp(), RGB).get(1..4).map_or([0.0; 3], |v| [v[0], v[1], v[2]])
    }

    pub fn set_rgb(&mut self, [r, g, b]: [f64; 3]) {
        let code = format!("ret += float3({r:.3},{g:.3},{b:.3});");
        self.edit_comp(|c| put(c, RGB, Some(&code), false));
    }

    pub fn reset_colors(&mut self) {
        self.edit_comp(|c| put(&put(c, BRIGHTNESS, None, false), RGB, None, false));
    }

    /// The first preset's composite shader.
    fn comp(&self) -> String {
        comp_text(&self.kvs()[0])
    }

    fn edit_comp(&mut self, f: impl Fn(&str) -> String) {
        self.each_part(|part| {
            let kv = parse_kv(part);
            let comp = comp_text(&kv);
            let new = f(&comp);
            if new == comp { part.to_string() } else { set_comp(part, &kv, &new) }
        });
    }
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn key_of(line: &str) -> Option<String> {
    Some(line.split_once('=')?.0.trim().to_ascii_lowercase())
}

/// Replaces the first `key=` line, which is the one that counts, or adds one below `[preset00]`.
fn set_line(part: &str, key: &str, value: &str) -> String {
    let nl = newline(part);
    let line = format!("{key}={value}{nl}");
    let lower = key.to_ascii_lowercase();
    let mut at = 0;
    let mut below = part.len() - part.trim_start_matches(['\r', '\n']).len();
    for l in part.split_inclusive('\n') {
        let end = at + l.len();
        if key_of(l).is_some_and(|k| k == lower) {
            return format!("{}{line}{}", &part[..at], &part[end..]);
        }
        if l.trim().eq_ignore_ascii_case("[preset00]") {
            below = end;
        }
        at = end;
    }
    let gap = if below > 0 && !part[..below].ends_with('\n') { nl } else { "" };
    format!("{}{gap}{line}{}", &part[..below], &part[below..])
}

/// The composite shader, or for old presets without one, the equivalent MilkDrop would generate.
fn comp_text(kv: &Kv) -> String {
    let own: String = lines(kv, "comp_").flat_map(|l| [l.trim_end_matches('\r'), "\n"]).collect();
    if versions(kv).1 > 0.0 && !own.trim().is_empty() {
        return own;
    }
    let g = |k: &str, d: f64| num(kv, k, d);
    let mut s = String::from("shader_body\n{\n");
    let alpha = g("fvideoechoalpha", 0.0);
    if alpha > 0.001 {
        let orient = (g("nvideoechoorientation", 0.0) as i32).rem_euclid(4);
        let (x, y) = (if orient % 2 == 1 { -1 } else { 1 }, if orient >= 2 { -1 } else { 1 });
        let zoom = 1.0 / g("fvideoechozoom", 2.0).max(0.001);
        s += &format!("    float2 uv_echo = (uv - 0.5)*{zoom:.3}*float2({x},{y}) + 0.5;\n");
        s += &format!("    ret = lerp(tex2D(sampler_main, uv).xyz, tex2D(sampler_main, uv_echo).xyz, {alpha:.2});\n");
    } else {
        s += "    ret = tex2D(sampler_main, uv).xyz;\n";
    }
    s += &format!("    ret *= {:.2}; //gamma\n", g("fgammaadj", 2.0));
    let hue = g("fshader", 0.0);
    if hue > 0.001 {
        s += &format!("    ret *= {:.2} + {hue:.2}*hue_shader; //old hue shader effect\n", 1.0 - hue);
    }
    for (key, code) in [
        ("bbrighten", "ret = sqrt(ret); //brighten"),
        ("bdarken", "ret *= ret; //darken"),
        ("bsolarize", "ret = ret*(1-ret)*4; //solarize"),
        ("binvert", "ret = 1 - ret; //invert"),
    ] {
        if g(key, 0.0) != 0.0 {
            s += &format!("    {code}\n");
        }
    }
    s + "}\n"
}

fn set_comp(part: &str, kv: &Kv, comp: &str) -> String {
    let nl = newline(part);
    let is_comp = |l: &str| {
        key_of(l).is_some_and(|k| {
            k.strip_prefix("comp_").is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
    };
    let block: String = comp.lines().enumerate().map(|(i, l)| format!("comp_{}=`{l}{nl}", i + 1)).collect();
    let mut out = String::with_capacity(part.len() + block.len());
    let mut block = Some(block);
    for l in part.split_inclusive('\n') {
        if is_comp(l) {
            out += &block.take().unwrap_or_default();
        } else {
            out += l;
        }
    }
    if let Some(block) = block {
        if !out.is_empty() && !out.ends_with('\n') {
            out += nl;
        }
        out += &block;
    }
    let (warp, comp) = versions(kv);
    if comp > 0.0 {
        return out;
    }
    for (key, value) in [
        ("PSVERSION_COMP", "2"),
        ("PSVERSION_WARP", &format!("{warp:.0}")),
        ("PSVERSION", "2"),
        ("MILKDROP_PRESET_VERSION", "201"),
    ] {
        out = set_line(&out, key, value);
    }
    out
}

/// The text with comments blanked out; every position stays the same.
fn without_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let n = if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest[2..].find("*/").map_or(rest.len(), |e| e + 4)
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        };
        out.extend(std::iter::repeat_n(' ', n));
        rest = &rest[n..];
    }
    out
}

/// With `code`: changes the line after the marker, or adds both. The order of the lines matters.
/// Without: removes the marker, the line after it and the blank line that came with them.
fn put(comp: &str, marker: &str, code: Option<&str>, start: bool) -> String {
    if let Some(code) = code
        && let Some(at) = comp.find(marker)
        && let Some(n) = comp[at..].find('\n')
    {
        let rest = &comp[at + n + 1..];
        let after = rest.find('\n').map_or("", |e| &rest[e..]);
        return format!("{}{code}{after}", &comp[..=at + n]);
    }
    let mut kept: Vec<&str> = vec![];
    let mut all = comp.split_inclusive('\n').peekable();
    while let Some(l) = all.next() {
        if !l.contains(marker) {
            kept.push(l);
            continue;
        }
        all.next();
        if kept.last().is_some_and(|l| l.trim().is_empty()) {
            kept.pop();
        } else {
            all.next_if(|l| l.trim().is_empty());
        }
    }
    let mut text = kept.concat();
    let Some(code) = code else { return text };
    let plain = without_comments(&text);
    let at = if start {
        plain.find("shader_body").and_then(|b| {
            let at = b + plain[b..].find('{')? + 1;
            let rest = plain[at..].split('\n').next()?;
            // Stay behind a comment on the same line.
            Some(if rest.trim().is_empty() { at + rest.len() } else { at })
        })
    } else {
        plain.rfind('}')
    };
    if let Some(at) = at {
        text.insert_str(at, &format!("\n{marker}\n{code}\n"));
    }
    text
}

/// Every number in the line after the marker.
fn numbers(comp: &str, marker: &str) -> Vec<f64> {
    let line = comp.lines().skip_while(|l| !l.contains(marker)).nth(1).unwrap_or("");
    line.split(|c: char| !c.is_ascii_digit() && c != '.' && c != '-').filter_map(|n| n.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::milkdrop::shader::{Kind, compile_preset};

    const FILE: &str = "MILKDROP_PRESET_VERSION=201\r\nPSVERSION_WARP=2\r\nPSVERSION_COMP=2\r\n[preset00]\r\n\
        zoom=1.0\r\nper_frame_1=zoom=zoom+0.1; \u{e9}\r\ncomp_1=`shader_body\r\ncomp_2=`{ // {\r\n\
        comp_3=`ret = tex2D(sampler_main, uv).xyz;\r\ncomp_4=`} // }\r\nend=1\r\n";

    #[test]
    fn values_change_in_place() {
        let bytes: Vec<u8> = FILE.chars().map(|c| c as u8).collect();
        let mut d = Doc::new(&bytes);
        assert_eq!(d.bytes(), bytes);
        d.set("zoom", "1.05000");
        d.set("fWaveScale", "2.000");
        assert_eq!((d.get("zoom"), d.get("fwavescale"), d.get("rot")), (Some(1.05), Some(2.0), None));
        let want = FILE.replace("[preset00]\r\nzoom=1.0\r\n", "[preset00]\r\nfWaveScale=2.000\r\nzoom=1.05000\r\n");
        assert_eq!(d.0, want);
    }

    #[test]
    fn effects_can_be_added_and_removed() {
        let mut d = Doc::new(FILE.as_bytes());
        let clean = d.comp();
        for i in 0..EFFECTS.len() {
            d.toggle_effect(i);
            assert!(d.has_effect(i));
        }
        d.set_brightness(1.25);
        d.set_rgb([0.5, -1.0, 0.0]);
        d.set_rgb([0.5, -1.5, 0.0]);
        assert_eq!((d.brightness(), d.rgb()), (1.25, [0.5, -1.5, 0.0]));
        let Ok(include) = std::fs::read_to_string("MilkDrop 3.28/Milkdrop3/data/include.fx") else { return };
        compile_preset(&include, &d.comp(), Kind::Comp).unwrap();
        for i in 0..EFFECTS.len() {
            d.toggle_effect(i);
            assert!(!d.has_effect(i));
        }
        d.reset_colors();
        assert_eq!(d.comp(), clean);
        assert!(d.0.ends_with("end=1\r\n"));
    }

    #[test]
    fn a_changed_value_keeps_its_place() {
        let mut d = Doc::new(FILE.as_bytes());
        d.set_brightness(2.0);
        d.toggle_effect(1);
        let before = d.comp();
        d.set_brightness(1.0);
        d.set_brightness(2.003);
        assert_eq!(d.comp(), before.replace("2.000", "2.003"));
    }

    #[test]
    fn both_halves_of_a_double_preset_change() {
        let mut d = Doc::new(
            b"blending_progress=0.5\n[PRESET1_BEGIN]\nzoom=1\n[PRESET1_END]\n[PRESET2_BEGIN]\nrot=1\n[PRESET2_END]\n",
        );
        d.set("zoom", "2");
        d.toggle_effect(1);
        for kv in d.kvs() {
            assert_eq!(num(&kv, "zoom", 0.0), 2.0);
            assert!(comp_text(&kv).contains("ret = 1 - ret;"));
        }
        assert!(d.0.starts_with("blending_progress=0.5\n[PRESET1_BEGIN]\n"));
    }

    #[test]
    fn old_presets_get_a_shader_that_compiles() {
        let mut d = Doc::new(b"[preset00]\nfGammaAdj=1.5\nfVideoEchoAlpha=0.5\nfShader=0.5\nbInvert=1");
        d.set_brightness(2.0);
        assert_eq!((d.get("psversion_comp"), d.get("psversion_warp")), (Some(2.0), Some(0.0)));
        assert_eq!(d.brightness(), 2.0);
        let Ok(include) = std::fs::read_to_string("MilkDrop 3.28/Milkdrop3/data/include.fx") else { return };
        compile_preset(&include, &d.comp(), Kind::Comp).unwrap();
    }
}
