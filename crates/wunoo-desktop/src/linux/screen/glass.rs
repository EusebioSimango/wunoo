//! Draws the pictures of a screen right into its window, below what else there is in it.
//!
//! A picture in the window's own scene would first have to be turned into one of another kind,
//! three times as large, and then wait for the next beat of the display and the one after that.
//! The graphics chip turns it while it draws, and here it draws as soon as there is something.
//! On the way it makes a smaller one out of all of its pixels, so that small print stays legible.

use std::ffi::{CStr, c_int, c_ulong, c_void};

use anyhow::{Result, anyhow, bail};
use glow::HasContext;

use super::eyes::{Planes, Shot};
use crate::linux::load::functions;

pub struct Glass {
    gl: glow::Context,
    program: glow::Program,
    corners: glow::Buffer,
    /// One for each plane, and how large they are.
    planes: [(glow::Texture, (i32, i32)); 3],
    names: Names,
    shown: Option<Shown>,
    /// Whether it waits for the display.
    waits: Option<bool>,
    composed: bool,
}

struct Names {
    covers: Option<glow::UniformLocation>,
    apart: Option<glow::UniformLocation>,
    part: Option<glow::UniformLocation>,
    last: Option<glow::UniformLocation>,
    dots: Option<glow::UniformLocation>,
    two: Option<glow::UniformLocation>,
    turn: Option<glow::UniformLocation>,
    zero: Option<glow::UniformLocation>,
}

#[derive(Clone, Copy)]
struct Shown {
    size: (f32, f32),
    /// How large the planes are.
    light: (f32, f32),
    colours: (f32, f32),
    two: bool,
    all: bool,
    old: bool,
}

const CORNERS: &str = "
    attribute vec2 at;
    varying vec2 on;
    uniform vec2 covers;
    void main() {
        on = at * vec2(0.5, -0.5) + 0.5;
        gl_Position = vec4(at * covers, 0.0, 1.0);
    }";
const PIXELS: &str = "
    #ifdef GL_ES
    #ifdef GL_FRAGMENT_PRECISION_HIGH
    precision highp float;
    #else
    precision mediump float;
    #endif
    #endif
    varying vec2 on;
    uniform sampler2D light, blue, red;
    // How much of them is used, and the last place in that: of the light, then of the colours.
    uniform vec4 part;
    uniform vec4 last;
    // How large the light is. Nothing if the picture gets smaller.
    uniform vec2 dots;
    uniform float two;
    uniform vec2 apart;
    uniform mat3 turn;
    uniform vec3 zero;
    vec2 tint(vec2 p) {
        vec2 c = min(p * part.zw, last.zw);
        vec4 b = texture2D(blue, c);
        return vec2(b.r, two > 0.5 ? b.a : texture2D(red, c).r);
    }
    float lit(vec2 t) {
        return texture2D(light, min(t, last.xy)).r;
    }
    vec3 one(vec2 p) {
        return vec3(lit(p * part.xy), tint(p));
    }
    // A curve through sixteen dots rather than lines between four, so that letters stay sharp.
    // Each look takes in up to four of them.
    float sharp(vec2 p) {
        vec2 s = p * part.xy * dots, c = floor(s - 0.5) + 0.5, f = s - c;
        vec2 u = f * (-0.5 + f * (1.0 - 0.5 * f)), v = 1.0 + f * f * (-2.5 + 1.5 * f);
        vec2 w = f * (0.5 + f * (2.0 - 1.5 * f)), z = f * f * (-0.5 + 0.5 * f), m = v + w;
        vec2 a = (c - 1.0) / dots, b = (c + w / m) / dots, d = (c + 2.0) / dots;
        return (lit(a) * u.x + lit(vec2(b.x, a.y)) * m.x + lit(vec2(d.x, a.y)) * z.x) * u.y
            + (lit(vec2(a.x, b.y)) * u.x + lit(b) * m.x + lit(vec2(d.x, b.y)) * z.x) * m.y
            + (lit(vec2(a.x, d.y)) * u.x + lit(vec2(b.x, d.y)) * m.x + lit(d) * z.x) * z.y;
    }
    void main() {
        vec3 c;
        if (dots.x > 0.0) {
            c = vec3(sharp(on), tint(on));
        } else {
            vec2 other = vec2(apart.x, -apart.y);
            c = 0.25 * (one(on + apart) + one(on - apart) + one(on + other) + one(on - other));
        }
        gl_FragColor = vec4(turn * (c - zero), 1.0);
    }";

impl Glass {
    /// In a window with OpenGL, while that is current. `get` finds its functions.
    pub fn new(get: &dyn Fn(&CStr) -> *const c_void) -> Result<Self> {
        // SAFETY: the context is current here, and in all that is called later.
        unsafe {
            let gl = glow::Context::from_loader_function_cstr(get);
            let program = gl.create_program().map_err(|e| anyhow!(e))?;
            for (kind, text) in [(glow::VERTEX_SHADER, CORNERS), (glow::FRAGMENT_SHADER, PIXELS)] {
                let s = gl.create_shader(kind).map_err(|e| anyhow!(e))?;
                gl.shader_source(s, text);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    bail!("a shader is not understood: {}", gl.get_shader_info_log(s));
                }
                gl.attach_shader(program, s);
                gl.delete_shader(s);
            }
            gl.bind_attrib_location(program, 0, "at");
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                bail!("the shaders do not fit: {}", gl.get_program_info_log(program));
            }
            let name = |n| gl.get_uniform_location(program, n);
            let names = Names {
                covers: name("covers"),
                apart: name("apart"),
                part: name("part"),
                last: name("last"),
                dots: name("dots"),
                two: name("two"),
                turn: name("turn"),
                zero: name("zero"),
            };
            let was = Was::new(&gl);
            gl.use_program(Some(program));
            for (i, n) in ["light", "blue", "red"].into_iter().enumerate() {
                gl.uniform_1_i32(name(n).as_ref(), i as i32);
            }
            let corners = gl.create_buffer().map_err(|e| anyhow!(e))?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(corners));
            let at: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, at.map(f32::to_ne_bytes).as_flattened(), glow::STATIC_DRAW);
            let plane = || gl.create_texture().map(|t| (t, (0, 0))).map_err(|e| anyhow!(e));
            let planes = [plane()?, plane()?, plane()?];
            for (t, _) in planes {
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                for (k, v) in [
                    (glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                // Pictures with two planes leave one empty. For that the driver would make up
                // one itself, and wait for the display to finish all it has, which can be long.
                let dot = glow::PixelUnpackData::Slice(Some(&[128; 4]));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::LUMINANCE as i32, 1, 1, 0, glow::LUMINANCE, glow::UNSIGNED_BYTE, dot);
            }
            was.again(&gl);
            Ok(Self { gl, program, corners, planes, names, shown: None, waits: None, composed: composed() })
        }
    }

    /// Before the rest of the window: `new` if there is something new, in a window of this size.
    /// `alone`: it has the whole display.
    pub fn draw(&mut self, new: Option<Shot>, (w, h): (u32, u32), alone: bool) {
        // Others put windows together in their own time, and then nothing is ever half drawn.
        let waits = alone || !self.composed;
        if self.waits.replace(waits) != Some(waits) {
            wait_for_display(waits);
        }
        // SAFETY: see `new`.
        unsafe {
            let was = Was::new(&self.gl);
            if let Some(s) = new {
                self.fill(&s);
            }
            if let Some(s) = self.shown {
                self.paint(s, (w as f32, h as f32));
            }
            was.again(&self.gl);
        }
    }

    unsafe fn fill(&mut self, s: &Shot) {
        // They keep the size of all of it, however much there is to see.
        let (high, half) = (s.height as i32, s.height.div_ceil(2) as i32);
        let (planes, two) = match s.planes() {
            Planes::Two(i) => {
                let dots = i.uv_stride as i32 / 2;
                ([Some((i.y_plane, i.y_stride as i32, high)), Some((i.uv_plane, dots, half)), None], true)
            }
            Planes::Three(i) => {
                let colours = [(i.u_plane, i.u_stride), (i.v_plane, i.v_stride)].map(|(p, w)| Some((p, w as i32, half)));
                ([Some((i.y_plane, i.y_stride as i32, high)), colours[0], colours[1]], false)
            }
        };
        let gl = &self.gl;
        let kinds = [glow::LUMINANCE, if two { glow::LUMINANCE_ALPHA } else { glow::LUMINANCE }, glow::LUMINANCE];
        let other = self.shown.is_none_or(|s| s.two != two);
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            for ((plane, kind), (texture, made)) in planes.into_iter().zip(kinds).zip(&mut self.planes) {
                let Some((data, w, h)) = plane else { continue };
                gl.bind_texture(glow::TEXTURE_2D, Some(*texture));
                if *made != (w, h) || other {
                    gl.tex_image_2d(glow::TEXTURE_2D, 0, kind as i32, w, h, 0, kind, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                    *made = (w, h);
                }
                let rows = data.len() as i32 / (w * if kind == glow::LUMINANCE_ALPHA { 2 } else { 1 });
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, w, rows.min(h), kind, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(data)));
            }
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        }
        let size = |(w, h): (i32, i32)| (w as f32, h as f32);
        let (w, h) = s.seen();
        self.shown = Some(Shown {
            size: (w as f32, h as f32),
            light: size(self.planes[0].1),
            // In all that make such pictures both colours are equally large.
            colours: size(self.planes[1].1),
            two,
            all: s.all,
            old: s.old,
        });
    }

    unsafe fn paint(&self, s: Shown, (w, h): (f32, f32)) {
        let (gl, n) = (&self.gl, &self.names);
        let one = (w / s.size.0).min(h / s.size.1);
        // Half as far apart as there are pixels in the picture for each in the window, less the
        // one that is between them anyway.
        let apart = ((1.0 / one - 1.0) / 2.0).max(0.0);
        let (turn, zero) = colours(s.all, s.old);
        let half = ((s.size.0 / 2.0).ceil(), (s.size.1 / 2.0).ceil());
        let part = [s.size.0 / s.light.0, s.size.1 / s.light.1, half.0 / s.colours.0, half.1 / s.colours.1];
        let dots = if one > 1.0 { s.light } else { (0.0, 0.0) };
        unsafe {
            gl.viewport(0, 0, w as i32, h as i32);
            for c in [glow::BLEND, glow::SCISSOR_TEST, glow::DEPTH_TEST, glow::STENCIL_TEST, glow::CULL_FACE] {
                gl.disable(c);
            }
            gl.color_mask(true, true, true, true);
            gl.use_program(Some(self.program));
            gl.uniform_2_f32(n.covers.as_ref(), s.size.0 * one / w, s.size.1 * one / h);
            gl.uniform_2_f32(n.apart.as_ref(), apart / s.size.0, apart / s.size.1);
            gl.uniform_4_f32(n.part.as_ref(), part[0], part[1], part[2], part[3]);
            gl.uniform_4_f32(
                n.last.as_ref(),
                part[0] - 0.5 / s.light.0, part[1] - 0.5 / s.light.1, part[2] - 0.5 / s.colours.0, part[3] - 0.5 / s.colours.1,
            );
            gl.uniform_2_f32(n.dots.as_ref(), dots.0, dots.1);
            gl.uniform_1_f32(n.two.as_ref(), if s.two { 1.0 } else { 0.0 });
            gl.uniform_matrix_3_f32_slice(n.turn.as_ref(), false, &turn);
            gl.uniform_3_f32(n.zero.as_ref(), zero, 128.0 / 255.0, 128.0 / 255.0);
            for (i, (t, _)) in self.planes.iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, Some(*t));
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.corners));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.disable_vertex_attrib_array(0);
        }
    }
}

impl Drop for Glass {
    /// While the context is still current.
    fn drop(&mut self) {
        // SAFETY: they are its own.
        unsafe {
            self.planes.iter().for_each(|p| self.gl.delete_texture(p.0));
            self.gl.delete_buffer(self.corners);
            self.gl.delete_program(self.program);
        }
    }
}

/// What makes red, green and blue out of light and colours, a column after the other, and where
/// the light begins.
fn colours(all: bool, old: bool) -> ([f32; 9], f32) {
    let (red, blue) = if old { (0.299, 0.114) } else { (0.2126, 0.0722) };
    let green = 1.0 - red - blue;
    let (light, colour, zero) = if all { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0) };
    let (b, r) = (2.0 * (1.0 - blue) * colour, 2.0 * (1.0 - red) * colour);
    ([light, light, light, 0.0, -b * blue / green, b, r, -r * red / green, 0.0], zero)
}

/// What others have left here, as they want to find it.
struct Was {
    program: Option<glow::Program>,
    buffer: Option<glow::Buffer>,
    unit: u32,
    textures: [Option<glow::Texture>; 3],
    view: [i32; 4],
}

impl Was {
    unsafe fn new(gl: &glow::Context) -> Self {
        unsafe {
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
            let mut view = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            Self {
                program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
                buffer: gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING),
                unit,
                textures: [0, 1, 2].map(|i| {
                    gl.active_texture(glow::TEXTURE0 + i);
                    gl.get_parameter_texture(glow::TEXTURE_BINDING_2D)
                }),
                view,
            }
        }
    }

    unsafe fn again(self, gl: &glow::Context) {
        unsafe {
            for (i, t) in self.textures.into_iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, t);
            }
            gl.active_texture(self.unit);
            gl.bind_buffer(glow::ARRAY_BUFFER, self.buffer);
            gl.use_program(self.program);
            gl.viewport(self.view[0], self.view[1], self.view[2], self.view[3]);
        }
    }
}

#[allow(non_snake_case)]
mod egl {
    use super::*;
    functions! {
        "libEGL.so.1" {
            eglGetCurrentDisplay() -> *mut c_void;
            eglSwapInterval(*mut c_void, c_int) -> c_int;
        }
    }
}

#[allow(non_snake_case)]
mod glx {
    use super::*;
    functions! {
        "libGL.so.1" | "libGLX.so.0" {
            glXGetCurrentDisplay() -> *mut c_void;
            glXGetCurrentDrawable() -> c_ulong;
            glXGetProcAddressARB(*const u8) -> Option<unsafe extern "C" fn(*mut c_void, c_ulong, c_int)>;
            glXQueryExtensionsString(*mut c_void, c_int) -> *const std::ffi::c_char;
        }
    }
}

/// Whether what is drawn in the current window is shown in time with the display, or at once.
fn wait_for_display(on: bool) {
    // SAFETY: both only look at what is current. The last function is only used where there is one.
    unsafe {
        if let Ok(l) = egl::Lib::load() {
            let d = (l.eglGetCurrentDisplay)();
            if !d.is_null() {
                (l.eglSwapInterval)(d, on.into());
                return;
            }
        }
        let Ok(l) = glx::Lib::load() else { return };
        let d = (l.glXGetCurrentDisplay)();
        if d.is_null() {
            return;
        }
        let known = (l.glXQueryExtensionsString)(d, 0);
        let known = !known.is_null() && CStr::from_ptr(known).to_string_lossy().contains("GLX_EXT_swap_control");
        if known && let Some(f) = (l.glXGetProcAddressARB)(c"glXSwapIntervalEXT".as_ptr().cast()) {
            f(d, (l.glXGetCurrentDrawable)(), on.into());
        }
    }
}

/// Whether something puts all windows together before the display shows them.
fn composed() -> bool {
    use x11rb::protocol::xproto::ConnectionExt;
    let Ok((c, n)) = x11rb::connect(None) else { return true };
    let owner = || {
        let name = c.intern_atom(false, format!("_NET_WM_CM_S{n}").as_bytes()).ok()?.reply().ok()?.atom;
        Some(c.get_selection_owner(name).ok()?.reply().ok()?.owner != x11rb::NONE)
    };
    std::env::var_os("WAYLAND_DISPLAY").is_some() || owner().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_those_of_the_standards() {
        for (all, old) in [(false, false), (false, true), (true, false), (true, true)] {
            let (m, zero) = colours(all, old);
            let (red, blue) = if old { (0.299, 0.114) } else { (0.2126, 0.0722) };
            for rgb in [[1.0, 1.0, 1.0], [0.0, 0.0, 0.0], [0.17, 0.28, 0.85], [1.0, 0.7, 0.14], [0.72, 0.14, 0.25]] {
                let [r, g, b]: [f32; 3] = rgb;
                let y = red * r + (1.0 - red - blue) * g + blue * b;
                let (u, v) = ((b - y) / (2.0 * (1.0 - blue)), (r - y) / (2.0 * (1.0 - red)));
                let (l, c) = if all { (1.0, 1.0) } else { (219.0 / 255.0, 224.0 / 255.0) };
                let was = [y * l + zero, u * c + 128.0 / 255.0, v * c + 128.0 / 255.0];
                let x = [was[0] - zero, was[1] - 128.0 / 255.0, was[2] - 128.0 / 255.0];
                for i in 0..3 {
                    let is = m[i] * x[0] + m[3 + i] * x[1] + m[6 + i] * x[2];
                    assert!((is - rgb[i]).abs() < 1e-4, "{rgb:?} {all} {old}: {i} is {is}");
                }
            }
        }
    }
}
