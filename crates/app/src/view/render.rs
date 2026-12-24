//! Draws the scene with the graphics card into a picture for the interface.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable, cast_slice};
use eframe::egui::{Color32, TextureId};
use eframe::egui_wgpu::RenderState;
use eframe::wgpu::{self, util::DeviceExt as _};
use slicerin_engine::{MachineSettings, Moment, Point3, Preview, Vec3};

use crate::theme;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
/// Samples of each pixel, for smooth edges. Every graphics card has four.
///
/// See [multisample anti-aliasing](https://en.wikipedia.org/wiki/Multisample_anti-aliasing).
const SAMPLES: u32 = 4;
/// Distance between the lines of the bed, in mm.
const GRID: f64 = 10.0;

/// A part, at a place of the bed.
#[derive(Debug, Clone)]
pub struct Shape {
    /// Its triangles.
    pub triangles: Arc<Vec<[Point3; 3]>>,
    /// Where its own origin is.
    pub place: Point3,
    /// Its colour.
    pub color: Color32,
}

/// What is visible.
#[derive(Debug, Clone)]
pub enum Content {
    /// The parts on the bed, if there are any.
    Parts(Vec<Shape>),
    /// Some layers of a plan.
    Beads {
        /// All of them.
        preview: Arc<crate::job::Sliced>,
        /// How it is shown.
        options: BeadOptions,
    },
}

impl Shape {
    /// The place and the colour, for the graphics card.
    fn numbers(&self) -> [f32; 7] {
        let (place, [r, g, b, a]) = (self.place, rgba(self.color));
        [place.x as f32, place.y as f32, place.z as f32, r, g, b, a]
    }
}

/// How a plan is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeadOptions {
    /// The first and the last layer that are visible, counted from zero.
    pub layers: [usize; 2],
    /// Whether colours show the speed, and not the purpose.
    pub by_speed: bool,
    /// The slowest and the fastest speed, in mm/s.
    pub speeds: [f32; 2],
    /// Whether movements without material are visible.
    pub travels: bool,
    /// What is done, if the user follows the path. The last layer ends there, and shows its
    /// movements without material.
    pub moment: Option<Moment>,
}

/// The same as in `scene.wgsl`.
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct Uniforms {
    projection: [[f32; 4]; 4],
    light: [f32; 4],
    kinds: [[f32; 4]; 9],
    speeds: [[f32; 4]; 3],
    options: [f32; 4],
    top: [u32; 4],
    end: [f32; 4],
}

/// Numbers on the graphics card, and what they were made from.
struct Loaded<T> {
    source: Arc<T>,
    buffer: wgpu::Buffer,
}

/// The pictures that are drawn on, all of the same size.
struct Target {
    size: [u32; 2],
    smooth: wgpu::TextureView,
    depth: wgpu::TextureView,
    result: wgpu::TextureView,
}

/// Everything on the graphics card.
pub struct Renderer {
    state: RenderState,
    uniforms: wgpu::Buffer,
    group: wgpu::BindGroup,
    lines: wgpu::RenderPipeline,
    part: wgpu::RenderPipeline,
    beads: wgpu::RenderPipeline,
    target: Option<Target>,
    texture: Option<TextureId>,
    bed: Option<([f64; 3], wgpu::Buffer, u32)>,
    triangles: Vec<Loaded<Vec<[Point3; 3]>>>,
    /// The place and the colour of each part, and the numbers that they were made from.
    places: Option<(Vec<[f32; 7]>, wgpu::Buffer)>,
    preview: Option<Loaded<crate::job::Sliced>>,
    /// What the current picture shows.
    drawn: Option<(Uniforms, [u32; 2])>,
}

impl Renderer {
    /// Prepares the graphics card.
    pub fn new(state: &RenderState) -> Self {
        let device = &state.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("scene.wgsl"));
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scene"),
            size: size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scene"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            }],
        });
        let pipeline = |kind: &Kind| kind.pipeline(device, &shader, &layout);
        Self {
            lines: pipeline(&Kind {
                vertex: "line_vertex",
                fragment: "line_fragment",
                topology: wgpu::PrimitiveTopology::LineList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                shared: &[],
            }),
            part: pipeline(&Kind {
                vertex: "part_vertex",
                fragment: "lit_fragment",
                topology: wgpu::PrimitiveTopology::TriangleList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                shared: &wgpu::vertex_attr_array![2 => Float32x3, 3 => Float32x4],
            }),
            beads: pipeline(&Kind {
                vertex: "bead_vertex",
                fragment: "lit_fragment",
                topology: wgpu::PrimitiveTopology::TriangleList,
                step: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32
                ],
                shared: &[],
            }),
            state: state.clone(),
            uniforms,
            group,
            target: None,
            texture: None,
            bed: None,
            triangles: Vec::new(),
            places: None,
            preview: None,
            drawn: None,
        }
    }

    /// Draws the scene, unless the last picture is still right, and returns the picture.
    pub fn draw(
        &mut self,
        size: [u32; 2],
        projection: [[f32; 4]; 4],
        light: Vec3,
        machine: &MachineSettings,
        content: &Content,
    ) -> TextureId {
        let limit = self.state.device.limits().max_texture_dimension_2d;
        let size = size.map(|length| length.clamp(1, limit));
        let is_new = self.load(machine, content);
        let uniforms = uniforms(projection, light, content);
        let texture = self.prepare_target(size);
        if !is_new && self.drawn == Some((uniforms, size)) {
            return texture;
        }
        self.drawn = Some((uniforms, size));
        let queue = &self.state.queue;
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));
        let mut encoder = self
            .state
            .device
            .create_command_encoder(&Default::default());
        self.encode(&mut encoder, content);
        queue.submit([encoder.finish()]);
        texture
    }

    fn encode(&self, encoder: &mut wgpu::CommandEncoder, content: &Content) {
        let Some(target) = &self.target else {
            return;
        };
        let [r, g, b, a] = rgba(theme::BACKGROUND).map(f64::from);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.smooth,
                depth_slice: None,
                resolve_target: Some(&target.result),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &self.group, &[]);
        if let Some((_, buffer, count)) = &self.bed {
            pass.set_pipeline(&self.lines);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*count, 0..1);
        }
        match (content, &self.preview) {
            (Content::Parts(shapes), _) => {
                pass.set_pipeline(&self.part);
                let Some((_, places)) = &self.places else {
                    return;
                };
                for (index, (shape, loaded)) in shapes.iter().zip(&self.triangles).enumerate() {
                    // The first instance is always zero, because WebGL has no other one.
                    let first = (index * size_of::<[f32; 7]>()) as u64;
                    pass.set_vertex_buffer(0, loaded.buffer.slice(..));
                    pass.set_vertex_buffer(1, places.slice(first..));
                    pass.draw(0..shape.triangles.len() as u32 * 3, 0..1);
                }
            }
            (Content::Beads { preview, options }, Some(loaded)) => {
                let [start, end] = pieces(&preview.preview, options);
                if end > start {
                    // The first instance is always zero, because WebGL has no other one.
                    let first = u64::from(start) * (Preview::STRIDE * size_of::<f32>()) as u64;
                    pass.set_pipeline(&self.beads);
                    pass.set_vertex_buffer(0, loaded.buffer.slice(first..));
                    pass.draw(0..24, 0..end - start);
                }
            }
            _ => {}
        }
    }

    /// Copies what changed to the graphics card. Returns whether there was something.
    fn load(&mut self, machine: &MachineSettings, content: &Content) -> bool {
        let mut is_new = false;
        let size = [
            machine.bed_width_mm,
            machine.bed_depth_mm,
            machine.max_height_mm,
        ];
        if self.bed.as_ref().is_none_or(|(old, ..)| *old != size) {
            let lines = bed(size);
            let count = (lines.len() / 7) as u32;
            self.bed = Some((size, self.buffer("bed", cast_slice(&lines)), count));
            is_new = true;
        }
        match content {
            Content::Parts(shapes) => {
                let mut old = std::mem::take(&mut self.triangles);
                for shape in shapes {
                    let is_same = |old: &Loaded<_>| Arc::ptr_eq(&old.source, &shape.triangles);
                    let loaded = match old.iter().position(is_same) {
                        Some(index) => old.swap_remove(index),
                        None => {
                            let numbers = surface(&shape.triangles);
                            is_new = true;
                            Loaded {
                                source: Arc::clone(&shape.triangles),
                                buffer: self.buffer("part", cast_slice(&numbers)),
                            }
                        }
                    };
                    self.triangles.push(loaded);
                }
                let places: Vec<_> = shapes.iter().map(Shape::numbers).collect();
                if self.places.as_ref().is_none_or(|(old, _)| *old != places) {
                    let buffer = self.buffer("places", cast_slice(&places));
                    self.places = Some((places, buffer));
                    is_new = true;
                }
            }
            Content::Beads { preview, .. } => {
                let loaded = self.preview.as_ref();
                if loaded.is_none_or(|old| !Arc::ptr_eq(&old.source, preview)) {
                    self.preview = Some(Loaded {
                        source: Arc::clone(preview),
                        buffer: self.buffer("beads", cast_slice(&preview.preview.pieces)),
                    });
                    is_new = true;
                }
            }
        }
        is_new
    }

    fn buffer(&self, label: &str, contents: &[u8]) -> wgpu::Buffer {
        let descriptor = wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage: wgpu::BufferUsages::VERTEX,
        };
        self.state.device.create_buffer_init(&descriptor)
    }

    fn prepare_target(&mut self, size: [u32; 2]) -> TextureId {
        if let (Some(target), Some(texture)) = (&self.target, self.texture)
            && target.size == size
        {
            return texture;
        }
        let device = &self.state.device;
        let texture = |label, format, samples, usage| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        let none = wgpu::TextureUsages::empty();
        let target = Target {
            size,
            smooth: texture("smooth", COLOR, SAMPLES, none),
            depth: texture("depth", DEPTH, SAMPLES, none),
            result: texture("picture", COLOR, 1, wgpu::TextureUsages::TEXTURE_BINDING),
        };
        let mut renderer = self.state.renderer.write();
        let (filter, view) = (wgpu::FilterMode::Nearest, &target.result);
        let id = match self.texture {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(device, view, filter, id);
                id
            }
            None => renderer.register_native_texture(device, view, filter),
        };
        drop(renderer);
        self.target = Some(target);
        self.texture = Some(id);
        self.drawn = None;
        id
    }
}

/// What makes a pipeline different from the others.
struct Kind<'a> {
    vertex: &'a str,
    fragment: &'a str,
    topology: wgpu::PrimitiveTopology,
    step: wgpu::VertexStepMode,
    attributes: &'a [wgpu::VertexAttribute],
    /// Of the second buffer, which has the same numbers for all corners.
    shared: &'a [wgpu::VertexAttribute],
}

impl Kind<'_> {
    fn pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        group: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(self.vertex),
            bind_group_layouts: &[Some(group)],
            immediate_size: 0,
        });
        let layout_of = |attributes, step_mode| wgpu::VertexBufferLayout {
            array_stride: stride(attributes),
            step_mode,
            attributes,
        };
        let mut buffers = vec![Some(layout_of(self.attributes, self.step))];
        if !self.shared.is_empty() {
            buffers.push(Some(layout_of(self.shared, wgpu::VertexStepMode::Instance)));
        }
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.vertex),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some(self.vertex),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                topology: self.topology,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: SAMPLES,
                ..Default::default()
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(self.fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    }
}

/// The size of the numbers of one corner or instance, in bytes.
fn stride(attributes: &[wgpu::VertexAttribute]) -> u64 {
    attributes.iter().map(|a| a.format.size()).sum()
}

fn rgba(color: Color32) -> [f32; 4] {
    color.to_array().map(|part| f32::from(part) / 255.0)
}

fn uniforms(projection: [[f32; 4]; 4], light: Vec3, content: &Content) -> Uniforms {
    let mut uniforms = Uniforms {
        projection,
        light: [light.x as f32, light.y as f32, light.z as f32, 0.0],
        kinds: theme::KINDS.map(rgba),
        speeds: theme::SPEEDS.map(rgba),
        options: [0.0; 4],
        top: [0; 4],
        end: [1.0, 0.0, 0.0, 0.0],
    };
    match content {
        Content::Parts(_) => {}
        Content::Beads { preview, options } => {
            let flag = |is_on| if is_on { 1.0 } else { 0.0 };
            let [slow, fast] = options.speeds;
            uniforms.options = [slow, fast, flag(options.by_speed), flag(options.travels)];
            let [start, end] = pieces(&preview.preview, options);
            let top = first_piece(&preview.preview, options.layers[1]).max(start) - start;
            let is_path = options.moment.is_some();
            uniforms.top = [top, end - start, u32::from(is_path), 0];
            // Without a share, the last piece is a complete one.
            let share = options.moment.map(|moment| moment.share);
            uniforms.end[0] = share.filter(|share| *share > 0.0).unwrap_or(1.0);
        }
    }
    uniforms
}

/// The pieces that are visible: the first one, and the one after the last.
fn pieces(preview: &Preview, options: &BeadOptions) -> [u32; 2] {
    let [first, last] = options.layers;
    let start = first_piece(preview, first);
    let end = preview.layers.get(last).copied().unwrap_or(start);
    let end = match options.moment {
        // The last piece may be incomplete.
        Some(moment) if moment.share > 0.0 => end.min(moment.piece + 1),
        Some(moment) => end.min(moment.piece),
        None => end,
    };
    [start, end.max(start)]
}

/// The first piece of a layer.
fn first_piece(preview: &Preview, layer: usize) -> u32 {
    let before = layer.checked_sub(1);
    before.map_or(0, |layer| preview.layers.get(layer).copied().unwrap_or(0))
}

/// The position and the normal of each corner.
fn surface(triangles: &[[Point3; 3]]) -> Vec<f32> {
    let mut numbers = Vec::with_capacity(triangles.len() * 18);
    for corners in triangles {
        let [a, b, c] = *corners;
        let normal = (b - a).cross(c - a).normalized().unwrap_or(Vec3::Z);
        for corner in corners {
            let values = [corner.x, corner.y, corner.z, normal.x, normal.y, normal.z];
            numbers.extend(values.map(|value| value as f32));
        }
    }
    numbers
}

/// The lines of the bed and of the space above it: position and colour of each end.
fn bed([width, depth, height]: [f64; 3]) -> Vec<f32> {
    let mut lines = Vec::new();
    let mut line = |ends: [[f64; 3]; 2], color: Color32, opacity: f32| {
        let [r, g, b, _] = rgba(color);
        for end in ends {
            lines.extend(end.map(|value| value as f32));
            lines.extend([r, g, b, opacity]);
        }
    };
    let (axes, border) = (theme::AXES, theme::BORDER_HOVER);
    // Drawn first, so that they are not behind the grid.
    line([[0.0; 3], [GRID * 2.0, 0.0, 0.0]], axes[0], 1.0);
    line([[0.0; 3], [0.0, GRID * 2.0, 0.0]], axes[1], 1.0);
    line([[0.0; 3], [0.0, 0.0, GRID * 2.0]], axes[2], 1.0);
    for z in [0.0, height] {
        let opacity = if z == 0.0 { 1.0 } else { 0.45 };
        for y in [0.0, depth] {
            line([[0.0, y, z], [width, y, z]], border, opacity);
        }
        for x in [0.0, width] {
            line([[x, 0.0, z], [x, depth, z]], border, opacity);
        }
    }
    for (x, y) in [(0.0, 0.0), (width, 0.0), (width, depth), (0.0, depth)] {
        line([[x, y, 0.0], [x, y, height]], border, 0.45);
    }
    // On an enormous bed, the lines are further apart.
    let gap = GRID * (width.max(depth) / GRID / 100.0).ceil().max(1.0);
    let opacity = |index: usize| if index.is_multiple_of(5) { 0.55 } else { 0.25 };
    let inside = |length: f64| {
        (1..)
            .map(move |i| (i, i as f64 * gap))
            .take_while(move |(_, at)| *at < length)
    };
    for (index, x) in inside(width) {
        line(
            [[x, 0.0, 0.0], [x, depth, 0.0]],
            theme::BORDER_HOVER,
            opacity(index),
        );
    }
    for (index, y) in inside(depth) {
        line(
            [[0.0, y, 0.0], [width, y, 0.0]],
            theme::BORDER_HOVER,
            opacity(index),
        );
    }
    lines
}
