//! The GPU side: one instanced draw for each group, straight into the window. What lies behind a
//! surface is never read.

use std::io::Write as _;

use rune::compose::DeviceKey;
use rune::render::{EffectPhase, EffectSite};
use rune::wgpu;

/// Most pieces in one group. The uniform block has room for as many.
pub const MAX_PIECES: usize = 16;
/// Points around the pieces that shadows need.
pub(crate) const BLEED: f32 = 28.0;

/// The largest alignment wgpu asks of a dynamic uniform offset.
const ALIGN: u64 = 256;
const HEAD_FLOATS: usize = 20;
const SHAPE_FLOATS: usize = 24;
const GROUP_BYTES: u64 = ((HEAD_FLOATS + SHAPE_FLOATS * MAX_PIECES) * 4) as u64;
/// Room for one group.
const STRIDE: u64 = GROUP_BYTES.next_multiple_of(ALIGN);

/// One piece, in device pixels of the window. See `Shape` in the shader.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Shape {
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub tone: [f32; 4],
    pub ink: [f32; 4],
    pub ripple: [f32; 4],
    pub lift: [f32; 4],
}

/// A group ready to draw. `slot` is its place in the frame's instances.
#[derive(Clone, Debug)]
pub(crate) struct Draw {
    pub slot: u32,
    pub shapes: Vec<Shape>,
    /// Width of the outline in ink, in points.
    pub border: f32,
}

struct Pipelines {
    format: wgpu::TextureFormat,
    surface: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The driver took a shader for wrong. Nothing here may be used then.
    refused: bool,
}

/// Makes the pipeline once, for the format windows have, so that the driver has it when the first
/// frame asks for it.
pub(crate) fn warm(device: &wgpu::Device) {
    drop(Pipelines::new(device, wgpu::TextureFormat::Bgra8Unorm));
}

/// The shader, with what Rune gives a shader to stay inside a clip.
fn source() -> String {
    [rune::render::CLIP_WGSL, include_str!("glass.wgsl")].concat()
}

/// GPU resources, made on first use and kept while the device lives: uniforms of [`STRIDE`] bytes
/// for each group of the fullest frame, up to a power of two.
#[derive(Default)]
pub(crate) struct Painter {
    device: Option<DeviceKey>,
    pipelines: Option<Pipelines>,
    /// Whether [`Self::refused`] said that they were refused.
    known: bool,
    uniforms: Option<(wgpu::Buffer, usize)>,
}

impl Painter {
    /// Call first in a frame. What was made on another device is dropped.
    pub(crate) fn meet(&mut self, key: DeviceKey) {
        if self.device != Some(key) {
            self.release();
            self.device = Some(key);
        }
    }

    /// Whether the driver of this card draws no surfaces, for the one who asks at the start of a
    /// frame.
    pub(crate) fn refused(&mut self) -> bool {
        self.known = self.pipelines.as_ref().is_some_and(|made| made.refused);
        self.known
    }

    /// Whether another frame has to follow, because the card refused the shader in this one and
    /// nobody was told.
    pub(crate) fn waits(&self) -> bool {
        !self.known && self.pipelines.as_ref().is_some_and(|made| made.refused)
    }

    /// Call at the start of a frame, after [`Self::meet`], with the number of groups in it.
    pub(crate) fn begin(&mut self, device: &wgpu::Device, groups: usize) {
        if groups > 0
            && self
                .uniforms
                .as_ref()
                .is_none_or(|(_, room)| *room < groups)
        {
            let room = groups.next_power_of_two();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("surface uniforms"),
                size: STRIDE * room as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.uniforms = Some((buffer, room));
        }
    }

    pub(crate) fn release(&mut self) {
        *self = Self::default();
    }

    /// Draws the group at `site`. `index` is its place among the groups of this frame.
    pub(crate) fn paint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        phase: EffectPhase<'_, '_>,
        site: &EffectSite<'_>,
        (index, draw): (usize, &Draw),
    ) {
        let EffectPhase::Draw(pass) = phase else {
            return;
        };
        if self
            .pipelines
            .as_ref()
            .is_none_or(|p| p.format != site.format)
        {
            self.pipelines = Some(Pipelines::new(device, site.format));
        }
        let (Some(pipelines), Some((uniforms, _))) = (&self.pipelines, &self.uniforms) else {
            return;
        };
        if pipelines.refused {
            return;
        }
        let at = STRIDE * index as u64;
        queue.write_buffer(uniforms, at, &bytes(&pack(site, draw)));
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("surface"),
            layout: &pipelines.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniforms,
                    offset: 0,
                    size: wgpu::BufferSize::new(GROUP_BYTES),
                }),
            }],
        });
        pass.set_pipeline(&pipelines.surface);
        pass.set_bind_group(0, &group, &[u32::try_from(at).unwrap_or(0)]);
        let count = draw.shapes.len().min(MAX_PIECES);
        pass.draw(0..4, 0..u32::try_from(count).unwrap_or(0));
    }
}

/// The uniforms of a group.
fn pack(site: &EffectSite<'_>, draw: &Draw) -> Vec<f32> {
    let mut out = Vec::with_capacity(HEAD_FLOATS + SHAPE_FLOATS * MAX_PIECES);
    out.extend(site.origin);
    out.extend(site.size.map(float));
    out.extend([
        site.scale,
        if site.srgb_blend { 1.0 } else { 0.0 },
        draw.border * site.scale,
        BLEED * site.scale,
    ]);
    out.extend(site.fade_stops);
    out.extend([0.0, 0.0]);
    out.extend(site.instance.clip);
    out.extend(site.instance.fade.map(f32::from_bits));
    for shape in draw.shapes.iter().take(MAX_PIECES) {
        for part in [
            shape.rect,
            shape.radii,
            shape.tone,
            shape.ink,
            shape.ripple,
            shape.lift,
        ] {
            out.extend(part);
        }
    }
    out.resize(HEAD_FLOATS + SHAPE_FLOATS * MAX_PIECES, 0.0);
    out
}

#[expect(
    clippy::cast_precision_loss,
    reason = "pixels of a window, exact up to 16 million"
)]
fn float(pixels: u32) -> f32 {
    pixels as f32
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

impl Pipelines {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self::from_source(device, format, source())
    }

    /// Makes them, and finds out whether the driver takes them. What it says goes to the terminal,
    /// or nobody would learn why there are only plain surfaces.
    fn from_source(device: &wgpu::Device, format: wgpu::TextureFormat, text: String) -> Self {
        let build = || Self::built(device, format, text);
        let (made, errors) = wgpu::health::with_error_scopes(device, build);
        let found = errors.validation.or(errors.internal).or(errors.memory);
        if let Some(why) = &found {
            let _ = writeln!(
                std::io::stderr(),
                "plain surfaces on this graphics card: {why}"
            );
        }
        Self {
            refused: found.is_some(),
            ..made
        }
    }

    fn built(device: &wgpu::Device, format: wgpu::TextureFormat, text: String) -> Self {
        rune::gpu::register_wgsl_compiler();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surface"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(GROUP_BYTES),
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("surface"),
            source: wgpu::ShaderSource::Wgsl(text.into()),
        });
        let whole = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("surface"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let surface = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("surface"),
            layout: Some(&whole),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            refused: false,
            format,
            surface,
            layout,
        }
    }
}

#[cfg(test)]
impl Painter {
    /// As a driver that takes the shader for wrong.
    pub(crate) fn refuse(&mut self, device: &wgpu::Device) {
        let broken = source().replace("@fragment", "@fragment nonsense");
        self.pipelines = Some(Pipelines::from_source(
            device,
            wgpu::TextureFormat::Bgra8Unorm,
            broken,
        ));
    }
}
