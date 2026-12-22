//! Draws the desktop with the graphics card, for real PCs. Apps can hand over
//! pictures that never leave the card, and a full-screen game goes straight
//! to the monitor.

use crate::render::{Clip, Elem, PRect};
use crate::state::Sienna;
use sienna_kit::Image;
use smithay::{
    backend::{
        allocator::{
            dmabuf::Dmabuf,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            DrmDevice, DrmDeviceFd,
        },
        egl::{EGLContext, EGLDevice, EGLDisplay},
        renderer::{
            damage::OutputDamageTracker,
            gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType},
            Bind, Color32F, ExportMem, ImportDma, ImportMem, Offscreen as MakesTextures, Renderer, Texture, TextureFilter,
        },
    },
    delegate_dmabuf,
    output::OutputModeSource,
    reexports::drm::control::{connector, crtc, Mode as DrmMode},
    utils::{Buffer, Physical, Rectangle, Size, Transform},
    wayland::dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
};
use std::{cell::{OnceCell, RefCell}, error::Error, rc::Rc, sync::Arc};

pub type Rend = GlesRenderer;
pub type Pen<'f, 'b> = GlesFrame<'f, 'b>;
pub type Fail = GlesError;

/// Draws a picture cut to a rounded rectangle given in screen pixels.
const CLIP_SHADER: &str = r#"#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
varying vec2 v_coords;
uniform vec4 clip;
uniform vec4 radii;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
void main() {
    vec4 c = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    c = vec4(c.rgb, 1.0);
#endif
    vec2 half_size = clip.zw * 0.5;
    vec2 p = gl_FragCoord.xy - (clip.xy + half_size);
    float r = p.y < 0.0 ? (p.x < 0.0 ? radii.x : radii.y) : (p.x < 0.0 ? radii.w : radii.z);
    vec2 q = abs(p) - half_size + r;
    float d = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
    gl_FragColor = c * alpha * clamp(0.5 - d, 0.0, 1.0);
}
"#;

/// Shows a tiny blurred picture smoothly, however much it's enlarged.
const GLASS_SHADER: &str = r#"#version 100
//_DEFINES_
precision highp float;
uniform sampler2D tex;
uniform float alpha;
varying vec2 v_coords;
uniform vec4 clip;
uniform vec4 radii;
uniform vec2 texsize;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
void main() {
    vec2 at = v_coords * texsize - 0.5;
    vec2 f = fract(at);
    vec2 b = (floor(at) + 0.5) / texsize;
    vec2 s = 1.0 / texsize;
    vec4 c = mix(mix(texture2D(tex, b), texture2D(tex, b + vec2(s.x, 0.0)), f.x),
                 mix(texture2D(tex, b + vec2(0.0, s.y)), texture2D(tex, b + s), f.x), f.y);
    vec2 half_size = clip.zw * 0.5;
    vec2 p = gl_FragCoord.xy - (clip.xy + half_size);
    float r = p.y < 0.0 ? (p.x < 0.0 ? radii.x : radii.y) : (p.x < 0.0 ? radii.w : radii.z);
    vec2 q = abs(p) - half_size + r;
    float d = min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
    gl_FragColor = vec4(c.rgb, 1.0) * alpha * clamp(0.5 - d, 0.0, 1.0);
}
"#;

thread_local! {
    /// The two small programs above, once they've been compiled.
    static PROGRAMS: RefCell<Option<(GlesTexProgram, GlesTexProgram)>> = const { RefCell::new(None) };
}

fn setup(r: &mut GlesRenderer) -> Result<(), GlesError> {
    let (c, d) = (UniformName::new("clip", UniformType::_4f), UniformName::new("radii", UniformType::_4f));
    let clip = r.compile_custom_texture_shader(CLIP_SHADER, &[c.clone(), d.clone()])?;
    let glass = r.compile_custom_texture_shader(GLASS_SHADER, &[c, d, UniformName::new("texsize", UniformType::_2f)])?;
    PROGRAMS.with(|p| *p.borrow_mut() = Some((clip, glass)));
    r.upscale_filter(TextureFilter::Linear)?;
    r.downscale_filter(TextureFilter::Linear)
}

fn name(r: &mut GlesRenderer) -> String {
    r.with_context(|gl| unsafe {
        let p = gl.GetString(smithay::backend::renderer::gles::ffi::RENDERER);
        if p.is_null() { "unknown".into() } else { std::ffi::CStr::from_ptr(p as *const _).to_string_lossy().into_owned() }
    })
    .unwrap_or_default()
}

// -------------------------------------------------------------- pictures

/// Something that can be drawn. It's sent to the card once, just before the
/// first time it's needed.
#[derive(Clone)]
pub struct Tex {
    img: Option<Arc<Image>>,
    gl: Rc<OnceCell<GlesTexture>>,
    w: u32,
    h: u32,
}

impl Tex {
    pub fn new(img: Arc<Image>) -> Self {
        Self { w: img.w as u32, h: img.h as u32, img: Some(img), gl: Rc::default() }
    }
    fn on_card(t: GlesTexture) -> Self {
        let (w, h) = (t.width(), t.height());
        Self { img: None, gl: Rc::new(OnceCell::from(t)), w, h }
    }
    /// The pixels in ordinary memory.
    pub fn picture(&self, r: &mut Rend) -> Option<Arc<Image>> {
        match &self.img {
            Some(i) => Some(i.clone()),
            None => read(r, &mut self.gl.get()?.clone()).map(Arc::new),
        }
    }
}
impl std::fmt::Debug for Tex {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Tex({}x{})", self.w, self.h)
    }
}
impl Texture for Tex {
    fn width(&self) -> u32 {
        self.w
    }
    fn height(&self) -> u32 {
        self.h
    }
    fn format(&self) -> Option<Fourcc> {
        Some(Fourcc::Argb8888)
    }
}

/// Sends pictures the card doesn't have yet.
fn send(r: &mut Rend, elems: &[Elem]) {
    for e in elems {
        let t = match e {
            Elem::Tex(t) => &t.tex,
            Elem::Shadow(s) => &s.tex,
            Elem::Genie(g) => &g.tex,
            _ => continue,
        };
        if let (None, Some(i)) = (t.gl.get(), &t.img) {
            if let Ok(g) = r.import_memory(i.bytes(), Fourcc::Argb8888, (i.w as i32, i.h as i32).into(), false) {
                let _ = t.gl.set(g);
            }
        }
    }
}

fn uniforms(c: &Clip) -> Vec<Uniform<'static>> {
    vec![Uniform::new("clip", c.rect), Uniform::new("radii", c.radii)]
}

/// Draws part of a picture. `damage` is measured from the corner of `dst`.
#[allow(clippy::too_many_arguments)]
pub fn put(pen: &mut Pen<'_, '_>, t: &Tex, src: Rectangle<f64, Buffer>, dst: PRect, damage: &[PRect], alpha: f32, glass: bool, round: Option<&Clip>) -> Result<(), Fail> {
    let Some(g) = t.gl.get() else { return Ok(()) };
    if damage.is_empty() {
        return Ok(());
    }
    let progs = PROGRAMS.with(|p| p.borrow().clone());
    let Some((clip, frost)) = progs else { return Ok(()) };
    if glass {
        let whole = Clip { rect: [dst.loc.x as f32, dst.loc.y as f32, dst.size.w as f32, dst.size.h as f32], radii: [0.0; 4], smooth: true };
        let mut u = uniforms(round.unwrap_or(&whole));
        u.push(Uniform::new("texsize", [t.w as f32, t.h as f32]));
        return pen.render_texture_from_to(g, src, dst, damage, &[], Transform::Normal, alpha, Some(&frost), &u);
    }
    match round {
        Some(c) => pen.render_texture_from_to(g, src, dst, damage, &[], Transform::Normal, alpha, Some(&clip), &uniforms(c)),
        None => pen.render_texture_from_to(g, src, dst, damage, &[], Transform::Normal, alpha, None, &[]),
    }
}

/// Cuts everything `f` draws to a rounded rectangle.
pub fn cut<'f, 'b, T>(pen: &mut Pen<'f, 'b>, c: &Clip, f: impl FnOnce(&mut Pen<'f, 'b>) -> T) -> T {
    if let Some((clip, _)) = PROGRAMS.with(|p| p.borrow().clone()) {
        pen.override_default_tex_program(clip, uniforms(c));
    }
    let r = f(pen);
    pen.clear_tex_program_override();
    r
}

fn draw_on_card(r: &mut Rend, size: Size<i32, Physical>, elems: &[Elem]) -> Option<GlesTexture> {
    send(r, elems);
    let mut tex: GlesTexture = r.create_buffer(Fourcc::Argb8888, (size.w.max(1), size.h.max(1)).into()).ok()?;
    {
        let mut fb = r.bind(&mut tex).ok()?;
        OutputDamageTracker::new(size, 1.0, Transform::Normal).render_output(r, &mut fb, 0, elems, Color32F::TRANSPARENT).ok()?;
    }
    Some(tex)
}
fn read(r: &mut Rend, tex: &mut GlesTexture) -> Option<Image> {
    let size = tex.size();
    let fb = r.bind(tex).ok()?;
    let map = r.copy_framebuffer(&fb, Rectangle::from_size(size), Fourcc::Argb8888).ok()?;
    drop(fb);
    let px = r.map_texture(&map).ok()?.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(Image { w: size.w as usize, h: size.h as usize, px })
}

/// Draws elements into a new picture of the given size.
pub fn render_to_image(r: &mut Rend, size: Size<i32, Physical>, elems: &[Elem]) -> Option<Image> {
    let mut t = draw_on_card(r, size, elems)?;
    read(r, &mut t)
}
pub fn render_to_texture(r: &mut Rend, size: Size<i32, Physical>, elems: &[Elem]) -> Option<Tex> {
    draw_on_card(r, size, elems).map(Tex::on_card)
}

// ------------------------------------------------------------ the screen

const CLEAR: [f32; 4] = [0.05, 0.05, 0.06, 1.0];
type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

pub struct Output {
    renderer: GlesRenderer,
    comp: Compositor,
    name: String,
}

/// The desktop works in plain pixels; scaling is done when laying out.
fn source(m: DrmMode) -> OutputModeSource {
    OutputModeSource::Static { size: (m.size().0 as i32, m.size().1 as i32).into(), scale: 1.0.into(), transform: Transform::Normal }
}

impl Output {
    pub fn open(drm: &mut DrmDevice, crtc: crtc::Handle, connector: connector::Handle, mode: DrmMode) -> Result<Self, Box<dyn Error>> {
        let gbm = GbmDevice::new(drm.device_fd().clone())?;
        let ctx = EGLContext::new(&unsafe { EGLDisplay::new(gbm.clone())? })?;
        let formats = ctx.dmabuf_render_formats().clone();
        let mut renderer = unsafe { GlesRenderer::new(ctx)? };
        let name = name(&mut renderer);
        if name.contains("llvmpipe") && std::env::var_os("SIENNA_FORCE_GPU").is_none() {
            return Err("the graphics driver has no 3D support".into());
        }
        setup(&mut renderer)?;
        let surface = drm.create_surface(crtc, mode, &[connector])?;
        let comp = Compositor::new(
            source(mode),
            surface,
            None,
            GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT),
            GbmFramebufferExporter::new(gbm.clone(), None),
            [Fourcc::Xrgb8888, Fourcc::Argb8888, Fourcc::Xbgr8888, Fourcc::Abgr8888],
            formats,
            drm.cursor_size(),
            Some(gbm),
        )?;
        Ok(Self { renderer, comp, name })
    }
    pub fn renderer(&mut self) -> &mut Rend {
        &mut self.renderer
    }
    /// Draws a frame. True if there was something new to show.
    pub fn draw(&mut self, elems: &[Elem]) -> Result<bool, Box<dyn Error>> {
        send(&mut self.renderer, elems);
        let r = self.comp.render_frame(&mut self.renderer, elems, CLEAR, FrameFlags::DEFAULT)?;
        if r.is_empty {
            return Ok(false);
        }
        self.comp.queue_frame(())?;
        Ok(true)
    }
    /// The frame is on the screen now.
    pub fn shown(&mut self) {
        let _ = self.comp.frame_submitted();
    }
    pub fn use_mode(&mut self, m: DrmMode) -> Result<(), Box<dyn Error>> {
        self.comp.use_mode(m)?;
        self.comp.set_output_mode_source(source(m));
        Ok(())
    }
    pub fn redraw_all(&mut self) {
        self.comp.reset_buffers();
    }
    /// Another program had the screen for a while.
    pub fn woke(&mut self) {
        let _ = self.comp.reset_state();
        self.comp.reset_buffers();
    }
    pub fn name(&self) -> String {
        self.name.clone()
    }
}

/// A made-up screen, for tests.
pub struct Offscreen {
    renderer: GlesRenderer,
    tex: GlesTexture,
    tracker: OutputDamageTracker,
    age: usize,
}

impl Offscreen {
    pub fn new(w: i32, h: i32) -> Result<Self, Box<dyn Error>> {
        let mut last: Box<dyn Error> = "no graphics".into();
        let mut devs: Vec<EGLDevice> = EGLDevice::enumerate()?.collect();
        devs.sort_by_key(|d| !d.is_software());
        for d in devs {
            let made = (|| -> Result<Self, Box<dyn Error>> {
                let mut renderer = unsafe { GlesRenderer::new(EGLContext::new(&EGLDisplay::new(d)?)?)? };
                setup(&mut renderer)?;
                let tex = renderer.create_buffer(Fourcc::Argb8888, (w, h).into())?;
                Ok(Self { renderer, tex, tracker: OutputDamageTracker::new((w, h), 1.0, Transform::Normal), age: 0 })
            })();
            match made {
                Ok(o) => return Ok(o),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
    pub fn renderer(&mut self) -> &mut Rend {
        &mut self.renderer
    }
    pub fn size(&self) -> (i32, i32) {
        (self.tex.width() as i32, self.tex.height() as i32)
    }
    pub fn draw(&mut self, elems: &[Elem]) -> Result<(), Box<dyn Error>> {
        send(&mut self.renderer, elems);
        let mut fb = self.renderer.bind(&mut self.tex)?;
        self.tracker.render_output(&mut self.renderer, &mut fb, self.age, elems, CLEAR)?;
        self.age = 1;
        Ok(())
    }
    pub fn redraw_all(&mut self) {
        self.age = 0;
    }
    pub fn name(&mut self) -> String {
        name(&mut self.renderer)
    }
}

// ------------------------------------------- sharing the card with apps

/// Lets apps draw with the card and hand over the result as it is.
#[derive(Default)]
pub struct Sharing(Option<(DmabufState, DmabufGlobal)>);

pub fn share(st: &mut Sienna, card: Option<u64>) {
    let (Some(b), Some(card)) = (&mut st.backend, card) else { return };
    let formats: Vec<_> = b.renderer().dmabuf_formats().iter().copied().collect();
    let Ok(info) = DmabufFeedbackBuilder::new(card, formats).build() else { return };
    let mut s = DmabufState::new();
    let g = s.create_global_with_default_feedback::<Sienna>(&st.dh, &info);
    st.sharing = Sharing(Some((s, g)));
}

impl DmabufHandler for Sienna {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.sharing.0.as_mut().expect("only used once it's set up").0
    }
    fn dmabuf_imported(&mut self, _: &DmabufGlobal, d: Dmabuf, n: ImportNotifier) {
        let ok = self.backend.as_mut().is_some_and(|b| b.renderer().import_dmabuf(&d, None).is_ok());
        if ok {
            let _ = n.successful::<Self>();
        } else {
            n.failed();
        }
    }
}
delegate_dmabuf!(Sienna);
