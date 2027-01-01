//! GPU acceleration for the 2D map preview.
//!
//! When eframe runs on a real (discrete) GPU with OpenGL 4.3 or newer, the top-down map preview
//! is shaded by a compute shader into an OpenGL texture that is registered with egui via
//! `eframe::Frame::register_native_glow_texture`; nothing is read back to the CPU. Integrated
//! GPUs, older drivers, software rasterisers and any shader failure fall back to the CPU path in
//! `editor::sync_preview` (state [`Gpu::Off`]).
//!
//! The shader is a line-for-line copy of `world::render_preview_region` (materials, biome tint,
//! water depth, tree colour, hillshade) so CPU and GPU previews look the same.

use crate::world::WorldMap;
use eframe::egui;
use eframe::glow;
use eframe::glow::HasContext;
use std::sync::Arc;

/// Largest side of the preview texture (matches `editor::PREVIEW_MAX_SIDE`).
pub const TEX_MAX: u32 = 2048;
/// Work group edge of the compute shader (`local_size_x`/`local_size_y`).
const WG: u32 = 8;

/// State of the GPU preview accelerator, kept in the editor.
pub enum Gpu {
    /// Not probed yet; the first frame with a GL context decides.
    Pending,
    /// CPU fallback; the string says why.
    Off(String),
    /// Compute-shader preview active.
    On(GpuPreview),
}

impl Default for Gpu {
    fn default() -> Self {
        Gpu::Pending
    }
}

impl Gpu {
    /// Short one-line status shown at the bottom of the editor side panel.
    pub fn label(&self) -> String {
        match self {
            Gpu::Pending => "2D preview: CPU (GPU not checked yet)".into(),
            Gpu::Off(why) => {
                let one_line = why.split_whitespace().collect::<Vec<_>>().join(" ");
                let short: String = one_line.chars().take(120).collect();
                format!("2D preview: CPU ({short})")
            }
            Gpu::On(g) => format!("2D preview: GPU ({})", g.renderer()),
        }
    }
}

/// The GPU-rendered preview currently on screen: egui texture id, preview texel size and the
/// full texture size (the preview lives in its top-left corner).
#[derive(Clone, Copy, Debug)]
pub struct PreviewTex {
    pub id: egui::TextureId,
    pub pw: usize,
    pub ph: usize,
    pub tw: u32,
    pub th: u32,
}

impl PreviewTex {
    /// Upper-right UV corner sampling exactly the `pw` x `ph` preview texels.
    pub fn uv_max(&self) -> egui::Pos2 {
        egui::pos2(
            self.pw as f32 / self.tw.max(1) as f32,
            self.ph as f32 / self.th.max(1) as f32,
        )
    }
}

/// True when `(vendor, renderer)` names a discrete (non-integrated) GPU worth using.
///
/// Integrated GPUs (Intel HD/UHD/Iris, AMD "Radeon(TM) Graphics" / Vega / 680M-class APUs,
/// Apple silicon, Qualcomm), software rasterisers and unknown renderers return `false`, so the
/// CPU path is kept on machines without a real GPU.
pub fn is_discrete_gpu(vendor: &str, renderer: &str) -> bool {
    let v = vendor.to_ascii_lowercase();
    let r = renderer.to_ascii_lowercase();
    const SOFTWARE: [&str; 7] = [
        "llvmpipe",
        "softpipe",
        "swiftshader",
        "microsoft basic",
        "gdi generic",
        "mesa offscreen",
        "lavapipe",
    ];
    if SOFTWARE.iter().any(|s| r.contains(s)) {
        return false;
    }
    // NVIDIA makes no integrated OpenGL GPUs (GeForce, Quadro, RTX, Tesla are all discrete).
    if v.contains("nvidia") || r.contains("nvidia") {
        return true;
    }
    // AMD: only the Radeon RX / Pro / VII / HD / R9 / R7 families, FirePro and Instinct are
    // discrete; "AMD Radeon(TM) Graphics", "Radeon Vega 8", "Radeon 680M" etc. are APU graphics.
    if v.contains("amd") || r.contains("amd") || r.contains("radeon") || v.contains("ati") {
        const DISCRETE: [&str; 15] = [
            "radeon rx",
            "radeon(tm) rx",
            "radeon pro",
            "radeon(tm) pro",
            "firepro",
            "instinct",
            "radeon vii",
            "radeon hd",
            "radeon r9",
            "radeon r7",
            "radeon r5",
            "radeon 500",
            "radeon 600",
            "radeon 700",
            "radeon 800",
        ];
        return DISCRETE.iter().any(|s| r.contains(s));
    }
    // Intel: discrete Arc A/B series and Arc Pro; "Intel(R) Arc(TM) Graphics" is the Meteor Lake
    // iGPU, and HD/UHD/Iris are integrated as well.
    if v.contains("intel") || r.contains("intel") {
        const DISCRETE: [&str; 6] = [
            "arc(tm) a",
            "arc a",
            "arc(tm) b",
            "arc b",
            "arc pro",
            "arc(tm) pro",
        ];
        return DISCRETE.iter().any(|s| r.contains(s));
    }
    false
}

/// Compute shader: same maths as `world::render_preview_region`.
const SHADER: &str = r#"#version 430
layout(local_size_x = 8, local_size_y = 8, local_size_z = 1) in;

layout(std430, binding = 0) readonly buffer HeightsBuf { float heights[]; } b_heights;
layout(std430, binding = 1) readonly buffer WaterBuf { float water[]; } b_water;
layout(std430, binding = 2) readonly buffer MatBuf { uint words[]; } b_mat;
layout(std430, binding = 3) readonly buffer BiomeBuf { uint words[]; } b_biome;
layout(std430, binding = 4) readonly buffer TreeBuf { uint words[]; } b_tree;
layout(std430, binding = 5) readonly buffer TintBuf { vec4 tints[]; } b_tints;
layout(std430, binding = 6) readonly buffer ParamsBuf {
    int p_width;
    int p_height;
    int p_x0;
    int p_z0;
    int p_x1;
    int p_z1;
    int p_stride;
    int p_pw;
    int p_ph;
    int p_tints;
} params;

layout(rgba8, binding = 0) uniform writeonly image2D out_img;

uint mat_at(int i) {
    uint w = b_mat.words[i >> 2];
    return (w >> (uint(i & 3) * 8u)) & 255u;
}

uint biome_at(int i) {
    uint w = b_biome.words[i >> 2];
    return (w >> (uint(i & 3) * 8u)) & 255u;
}

uint tree_at(int i) {
    uint w = b_tree.words[i >> 2];
    return (w >> (uint(i & 3) * 8u)) & 255u;
}

vec3 material_color(uint mat, int y) {
    if (mat == 0u) { return vec3(0.42, 0.63, 0.27); }
    if (mat == 1u) { return vec3(0.46, 0.33, 0.19); }
    if (mat == 2u) { return vec3(0.50, 0.50, 0.50); }
    if (mat == 3u) { return vec3(0.82, 0.78, 0.62); }
    if (mat == 4u) { return vec3(0.93, 0.96, 1.00); }
    if (mat == 5u) { return vec3(0.53, 0.49, 0.49); }
    if (mat == 6u) { return vec3(0.24, 0.20, 0.18); }
    if (mat == 7u) { return vec3(0.82, 0.75, 0.52); }
    if (mat == 8u) {
        int band = int(mod(floor(float(y) / 4.0), 6.0));
        if (band == 0) { return vec3(0.74, 0.40, 0.13); }
        if (band == 1) { return vec3(0.60, 0.37, 0.26); }
        if (band == 2) { return vec3(0.82, 0.70, 0.63); }
        if (band == 3) { return vec3(0.73, 0.52, 0.14); }
        if (band == 4) { return vec3(0.63, 0.33, 0.15); }
        return vec3(0.30, 0.20, 0.14);
    }
    if (mat == 9u) { return vec3(0.74, 0.40, 0.13); }
    return vec3(0.50, 0.50, 0.50);
}

void main() {
    int px = int(gl_GlobalInvocationID.x);
    int pz = int(gl_GlobalInvocationID.y);
    if (px >= params.p_pw || pz >= params.p_ph) {
        return;
    }
    int W = params.p_width;
    int H = params.p_height;
    int stride = max(params.p_stride, 1);
    int x = min(params.p_x0 + px * stride + stride / 2, min(params.p_x1 - 1, W - 1));
    int z = min(params.p_z0 + pz * stride + stride / 2, min(params.p_z1 - 1, H - 1));
    int xl = max(x - stride, 0);
    int xr = min(x + stride, W - 1);
    int zl = max(z - stride, 0);
    int zr = min(z + stride, H - 1);
    int i = z * W + x;
    float h = b_heights.heights[i];
    float wl = b_water.water[i];
    vec3 rgb;
    if (wl > h) {
        float depth = clamp((wl - h) / 24.0, 0.0, 1.0);
        rgb = mix(vec3(0.36, 0.60, 0.92), vec3(0.05, 0.13, 0.34), depth);
    } else {
        // Rust `f32::round` rounds half away from zero.
        float hr = sign(h) * floor(abs(h) + 0.5);
        vec3 base = material_color(mat_at(i), int(hr));
        vec3 tint = vec3(0.50, 0.60, 0.40);
        if (params.p_tints > 0) {
            int ti = min(int(biome_at(i)), params.p_tints - 1);
            tint = b_tints.tints[ti].xyz;
        }
        rgb = base * 0.62 + tint * 0.38;
    }
    if (tree_at(i) != 0u) {
        rgb = vec3(0.20, 0.46, 0.18);
    }
    float sx = float(stride);
    float hx = (b_heights.heights[z * W + xr] - b_heights.heights[z * W + xl]) / (2.0 * sx);
    float hz = (b_heights.heights[zr * W + x] - b_heights.heights[zl * W + x]) / (2.0 * sx);
    float shade = clamp(0.96 - hx * 0.55 - hz * 0.55, 0.45, 1.30);
    vec3 q = floor(clamp(rgb * shade * 255.0, 0.0, 255.0));
    imageStore(out_img, ivec2(px, pz), vec4(q / 255.0, 1.0));
}
"#;

fn pack_bytes(v: &[u8]) -> Vec<u32> {
    let mut out = vec![0u32; v.len().div_ceil(4)];
    for (i, &b) in v.iter().enumerate() {
        out[i / 4] |= (b as u32) << ((i % 4) * 8);
    }
    out
}

/// Compute-shader preview renderer bound to one OpenGL context.
pub struct GpuPreview {
    gl: Arc<glow::Context>,
    renderer: String,
    program: glow::Program,
    bufs: [glow::Buffer; 7],
    uploaded: Option<(u32, u32)>,
    max_block: usize,
    tint_count: i32,
    /// Owned by egui once registered; the value is kept for image binding (`Copy`).
    tex: glow::Texture,
    tex_id: egui::TextureId,
}

impl GpuPreview {
    /// Probe the current OpenGL context and set up the compute preview. `register` hands the new
    /// texture to egui and returns the id [egui::Painter::image] can draw.
    pub fn new(
        gl: Arc<glow::Context>,
        register: &mut dyn FnMut(glow::Texture) -> egui::TextureId,
    ) -> Result<GpuPreview, String> {
        let mode = std::env::var("MERNA_PREVIEW")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if mode == "cpu" || mode == "off" || mode == "0" {
            return Err("disabled by MERNA_PREVIEW=cpu".into());
        }
        let force = mode == "gpu" || mode == "force" || mode == "1";
        unsafe {
            let vendor = gl.get_parameter_string(glow::VENDOR);
            let renderer_raw = gl.get_parameter_string(glow::RENDERER);
            let version = gl.get_parameter_string(glow::VERSION);
            if version.to_ascii_lowercase().contains("opengl es") {
                return Err("OpenGL ES context".into());
            }
            let major = gl.get_parameter_i32(glow::MAJOR_VERSION);
            let minor = gl.get_parameter_i32(glow::MINOR_VERSION);
            if major < 4 || (major == 4 && minor < 3) {
                return Err(format!(
                    "OpenGL {major}.{minor} lacks compute shaders (4.3+ needed)"
                ));
            }
            let renderer = renderer_raw
                .split('/')
                .next()
                .unwrap_or(&renderer_raw)
                .trim()
                .to_string();
            if !force && !is_discrete_gpu(&vendor, &renderer_raw) {
                return Err(format!("{renderer} is not a discrete GPU"));
            }
            let max_block = gl
                .get_parameter_i32(glow::MAX_SHADER_STORAGE_BLOCK_SIZE)
                .max(0) as usize;
            if max_block == 0 {
                return Err("no shader storage blocks".into());
            }
            // egui_glow decodes sampled textures from sRGB when the context supports it
            // (`SRGB_TEXTURES`), so the preview texture uses sRGB storage too. `imageStore`
            // writes the bytes unchanged; sampling decodes them and egui's shader re-encodes,
            // which reproduces the CPU colours exactly.
            let srgb = gl
                .supported_extensions()
                .iter()
                .any(|extension| extension.contains("sRGB"));
            let tex_format = if srgb {
                glow::SRGB8_ALPHA8
            } else {
                glow::RGBA8
            };

            let program = compile_compute(&gl)?;
            let mut vbufs: Vec<glow::Buffer> = Vec::with_capacity(7);
            for _ in 0..7 {
                match gl.create_buffer() {
                    Ok(b) => vbufs.push(b),
                    Err(e) => {
                        for b in &vbufs {
                            gl.delete_buffer(*b);
                        }
                        gl.delete_program(program);
                        return Err(format!("cannot create GPU buffer: {e}"));
                    }
                }
            }
            let Ok(bufs) = <[glow::Buffer; 7]>::try_from(vbufs) else {
                gl.delete_program(program);
                return Err("GPU buffer setup failed".into());
            };

            let tex = match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    for b in bufs {
                        gl.delete_buffer(b);
                    }
                    gl.delete_program(program);
                    return Err(format!("cannot create GPU texture: {e}"));
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_storage_2d(
                glow::TEXTURE_2D,
                1,
                tex_format,
                TEX_MAX as i32,
                TEX_MAX as i32,
            );
            // Same sampling as the CPU preview's `PIXELATED` egui options: nearest magnification,
            // linear minification, clamped edges.
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            // Drain stale errors so the first dispatch check below sees only its own.
            while gl.get_error() != glow::NO_ERROR {}

            let tex_id = register(tex);
            Ok(GpuPreview {
                gl,
                renderer,
                program,
                bufs,
                uploaded: None,
                max_block,
                tint_count: 0,
                tex,
                tex_id,
            })
        }
    }

    /// Renderer name for the status label (e.g. "NVIDIA GeForce RTX 3050 Laptop GPU").
    pub fn renderer(&self) -> &str {
        &self.renderer
    }

    /// Render the block region `[x0, x1) x [z0, z1)` of `world` at `stride` blocks per texel into
    /// the GPU texture and return the texture id + size to draw. `content_changed` re-uploads the
    /// map rasters to the GPU (pan/zoom refreshes skip the upload).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        world: &WorldMap,
        x0: u32,
        z0: u32,
        x1: u32,
        z1: u32,
        stride: u32,
        content_changed: bool,
    ) -> Result<PreviewTex, String> {
        let width = world.width.max(1);
        let height = world.height.max(1);
        let stride = stride.max(1);
        let x0 = x0.min(width);
        let z0 = z0.min(height);
        let x1 = x1.clamp(x0, width);
        let z1 = z1.clamp(z0, height);
        if x1 <= x0 || z1 <= z0 {
            return Err("empty preview region".into());
        }
        let pw = (x1 - x0).div_ceil(stride) as usize;
        let ph = (z1 - z0).div_ceil(stride) as usize;
        if pw == 0 || ph == 0 {
            return Err("empty preview region".into());
        }
        if pw as u32 > TEX_MAX || ph as u32 > TEX_MAX {
            return Err("preview larger than the GPU texture".into());
        }
        if content_changed || self.uploaded != Some((width, height)) {
            self.upload(world, width, height)?;
            self.uploaded = Some((width, height));
        }
        let params: [u32; 10] = [
            width,
            height,
            x0,
            z0,
            x1,
            z1,
            stride,
            pw as u32,
            ph as u32,
            self.tint_count.max(0) as u32,
        ];
        let gx = (pw as u32).div_ceil(WG);
        let gy = (ph as u32).div_ceil(WG);
        unsafe {
            let gl = &self.gl;
            upload_words(gl, self.bufs[6], &params);
            gl.use_program(Some(self.program));
            for (i, b) in self.bufs.iter().enumerate() {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, i as u32, Some(*b));
            }
            gl.bind_image_texture(
                0,
                Some(self.tex),
                0,
                false,
                0,
                glow::WRITE_ONLY,
                glow::RGBA8,
            );
            gl.dispatch_compute(gx, gy, 1);
            gl.memory_barrier(glow::ALL_BARRIER_BITS);
            gl.bind_image_texture(0, None, 0, false, 0, glow::READ_ONLY, glow::RGBA8);
            for i in 0..self.bufs.len() as u32 {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, i, None);
            }
            gl.use_program(None);
            let err = gl.get_error();
            if err != glow::NO_ERROR {
                return Err(format!("OpenGL error 0x{err:x} in the preview shader"));
            }
        }
        Ok(PreviewTex {
            id: self.tex_id,
            pw,
            ph,
            tw: TEX_MAX,
            th: TEX_MAX,
        })
    }

    /// Upload the map rasters (heights, water, material, biome, tree, biome tints) as shader
    /// storage buffers. Done only when the map content changes, not on pan/zoom.
    fn upload(&mut self, world: &WorldMap, width: u32, height: u32) -> Result<(), String> {
        let n = width as usize * height as usize;
        if world.heights.len() < n
            || world.water.len() < n
            || world.mat.len() < n
            || world.biome.len() < n
            || world.tree.len() < n
        {
            return Err("map rasters are incomplete".into());
        }
        let block_bytes = n * 4;
        if block_bytes > self.max_block {
            return Err(format!(
                "map too large for the GPU buffers ({} MB > {} MB)",
                block_bytes / (1024 * 1024),
                self.max_block / (1024 * 1024)
            ));
        }
        let mats = pack_bytes(&world.mat[..n]);
        let biomes = pack_bytes(&world.biome[..n]);
        let trees = pack_bytes(&world.tree[..n]);
        let mut tints = Vec::with_capacity(world.biomes.len() * 4);
        for b in &world.biomes {
            let c = b.grass_rgb();
            tints.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
        }
        self.tint_count = world.biomes.len() as i32;
        unsafe {
            let gl = &self.gl;
            upload_f32(gl, self.bufs[0], &world.heights[..n]);
            upload_f32(gl, self.bufs[1], &world.water[..n]);
            upload_words(gl, self.bufs[2], &mats);
            upload_words(gl, self.bufs[3], &biomes);
            upload_words(gl, self.bufs[4], &trees);
            upload_f32(gl, self.bufs[5], &tints);
        }
        Ok(())
    }
}

impl Drop for GpuPreview {
    /// Free the compute program and storage buffers. The output texture was handed to egui on
    /// registration and egui_glow's painter deletes it, so it is not deleted here.
    fn drop(&mut self) {
        unsafe {
            for b in self.bufs {
                self.gl.delete_buffer(b);
            }
            self.gl.delete_program(self.program);
        }
    }
}

unsafe fn compile_compute(gl: &glow::Context) -> Result<glow::Program, String> {
    let shader = gl
        .create_shader(glow::COMPUTE_SHADER)
        .map_err(|e| format!("cannot create compute shader: {e}"))?;
    gl.shader_source(shader, SHADER);
    gl.compile_shader(shader);
    if !gl.get_shader_compile_status(shader) {
        let log = gl.get_shader_info_log(shader);
        gl.delete_shader(shader);
        return Err(format!("preview shader compile failed: {}", log.trim()));
    }
    let program = match gl.create_program() {
        Ok(p) => p,
        Err(e) => {
            gl.delete_shader(shader);
            return Err(format!("cannot create GPU program: {e}"));
        }
    };
    gl.attach_shader(program, shader);
    gl.link_program(program);
    let linked = gl.get_program_link_status(program);
    let log = gl.get_program_info_log(program);
    gl.detach_shader(program, shader);
    gl.delete_shader(shader);
    if !linked {
        gl.delete_program(program);
        return Err(format!("preview shader link failed: {}", log.trim()));
    }
    Ok(program)
}

unsafe fn upload_f32(gl: &glow::Context, buf: glow::Buffer, data: &[f32]) {
    let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 4);
    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(buf));
    gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, bytes, glow::DYNAMIC_DRAW);
    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
}

unsafe fn upload_words(gl: &glow::Context, buf: glow::Buffer, words: &[u32]) {
    let bytes = std::slice::from_raw_parts(words.as_ptr() as *const u8, words.len() * 4);
    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(buf));
    gl.buffer_data_u8_slice(glow::SHADER_STORAGE_BUFFER, bytes, glow::DYNAMIC_DRAW);
    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discrete_gpu_classification() {
        // Discrete GPUs are accepted.
        assert!(is_discrete_gpu(
            "NVIDIA Corporation",
            "NVIDIA GeForce RTX 3050 Laptop GPU/PCIe/SSE2"
        ));
        assert!(is_discrete_gpu(
            "NVIDIA Corporation",
            "NVIDIA Quadro P2000/PCIe/SSE2"
        ));
        assert!(is_discrete_gpu(
            "ATI Technologies Inc.",
            "AMD Radeon RX 6800 XT"
        ));
        assert!(is_discrete_gpu("AMD", "AMD Radeon(TM) RX 7600"));
        assert!(is_discrete_gpu("Intel", "Intel(R) Arc(TM) A770 Graphics"));
        // Integrated GPUs and software renderers are refused.
        assert!(!is_discrete_gpu(
            "ATI Technologies Inc.",
            "AMD Radeon(TM) Graphics"
        ));
        assert!(!is_discrete_gpu("AMD", "AMD Radeon 780M Graphics"));
        assert!(!is_discrete_gpu(
            "ATI Technologies Inc.",
            "AMD Radeon(TM) Vega 8 Graphics"
        ));
        assert!(!is_discrete_gpu("Intel", "Intel(R) UHD Graphics 620"));
        assert!(!is_discrete_gpu("Intel", "Intel(R) Iris(R) Xe Graphics"));
        assert!(!is_discrete_gpu("Intel", "Intel(R) Arc(TM) Graphics"));
        assert!(!is_discrete_gpu("Apple", "Apple M2"));
        assert!(!is_discrete_gpu("", "llvmpipe (LLVM 15.0.7, 256 bits)"));
        assert!(!is_discrete_gpu(
            "Microsoft",
            "Microsoft Basic Render Driver"
        ));
        assert!(!is_discrete_gpu("", ""));
    }

    #[test]
    fn preview_uv_covers_only_the_rendered_texels() {
        let t = PreviewTex {
            id: egui::TextureId::User(1),
            pw: 512,
            ph: 256,
            tw: TEX_MAX,
            th: TEX_MAX,
        };
        let uv = t.uv_max();
        assert!((uv.x - 0.25).abs() < 1e-6);
        assert!((uv.y - 0.125).abs() < 1e-6);
    }

    #[test]
    fn byte_packing_matches_the_shader_byte_order() {
        let words = pack_bytes(&[1, 2, 3, 4, 5]);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0], 0x0403_0201);
        assert_eq!(words[1], 5);
        // Shader: (word >> ((i & 3) * 8)) & 0xff
        let src = [1u32, 2, 3, 4, 5];
        for i in 0..5usize {
            let got = (words[i >> 2] >> ((i & 3) * 8)) & 0xff;
            assert_eq!(got as u32, src[i]);
        }
    }
}
