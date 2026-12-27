//! Draws the scene with the graphics card into a picture for the interface.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable, cast_slice};
use eframe::egui::{Color32, TextureId};
use eframe::egui_wgpu::RenderState;
use eframe::wgpu::{self, util::DeviceExt as _};
use slicerin_engine::{Moment, Point3, Preview, Rotation3, Vec3, WorkSpace};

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
    /// How it is turned about its own origin.
    pub rotation: Rotation3,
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
        /// The parts that were sliced, cut where the last visible layer begins.
        models: Vec<Shape>,
    },
}

/// From where the scene is seen.
#[derive(Debug, Clone, Copy)]
pub struct Seen {
    /// The matrix from the scene to the picture.
    pub projection: [[f32; 4]; 4],
    /// Where the camera is.
    pub eye: Point3,
    /// The direction towards the light.
    pub light: Vec3,
    /// What a line one unit wide on the screen measures at a distance of one, in mm.
    pub unit: f64,
    /// The same for a line of one point.
    pub point: f64,
}

/// The place, the colour and the rotation of a part, for the graphics card.
type Instance = [f32; 11];

impl Shape {
    fn numbers(&self) -> Instance {
        let (place, [r, g, b, a]) = (self.place, rgba(self.color));
        let [x, y, z] = [place.x, place.y, place.z].map(|value| value as f32);
        let [scalar, i, j, k] = self.rotation.quaternion().map(|value| value as f32);
        [x, y, z, r, g, b, a, i, j, k, scalar]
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
    /// Whether the parts are there in the place of the layers below the last one. After milling, it is
    /// what remains of the material, with all layers.
    pub shows_model: bool,
    /// What is done, if the user follows the path. The last layer ends there, and shows its
    /// movements without material.
    pub moment: Option<Moment>,
    /// Where the nozzle is, if it is visible but not all that it has not printed yet is hidden.
    pub nozzle: Option<Moment>,
}

/// The same as in `scene.wgsl`.
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
struct Uniforms {
    projection: [[f32; 4]; 4],
    light: [f32; 4],
    kinds: [[f32; 4]; 17],
    speeds: [[f32; 4]; 3],
    options: [f32; 4],
    top: [u32; 4],
    end: [f32; 4],
    eye: [f32; 4],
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
    cut: wgpu::RenderPipeline,
    arrows: wgpu::RenderPipeline,
    beads: wgpu::RenderPipeline,
    target: Option<Target>,
    texture: Option<TextureId>,
    bed: Option<([f64; 3], wgpu::Buffer, u32)>,
    /// The arrows of all axes, and how many corners they have.
    axes: Option<(wgpu::Buffer, u32)>,
    triangles: Vec<Loaded<Vec<[Point3; 3]>>>,
    /// The place, the colour and the rotation of each part, and the numbers that they were made from.
    places: Option<(Vec<Instance>, wgpu::Buffer)>,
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
                nearer: 0.0,
                vertex: "line_vertex",
                fragment: "line_fragment",
                topology: wgpu::PrimitiveTopology::LineList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
                shared: &[],
            }),
            part: pipeline(&Kind {
                nearer: 0.0,
                vertex: "part_vertex",
                fragment: "lit_fragment",
                topology: wgpu::PrimitiveTopology::TriangleList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                shared: &wgpu::vertex_attr_array![
                    2 => Float32x3, 3 => Float32x4, 4 => Float32x4
                ],
            }),
            arrows: pipeline(&Kind {
                nearer: 0.0,
                vertex: "arrow_vertex",
                fragment: "lit_fragment",
                topology: wgpu::PrimitiveTopology::TriangleList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x4
                ],
                shared: &[],
            }),
            cut: pipeline(&Kind {
                nearer: 2.0,
                vertex: "cut_vertex",
                fragment: "cut_fragment",
                topology: wgpu::PrimitiveTopology::TriangleList,
                step: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                shared: &wgpu::vertex_attr_array![
                    2 => Float32x3, 3 => Float32x4, 4 => Float32x4
                ],
            }),
            beads: pipeline(&Kind {
                nearer: 0.0,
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
            axes: None,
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
        seen: &Seen,
        machine: &WorkSpace,
        content: &Content,
    ) -> TextureId {
        let limit = self.state.device.limits().max_texture_dimension_2d;
        let size = size.map(|length| length.clamp(1, limit));
        let is_new = self.load(machine, content);
        let uniforms = uniforms(seen, content);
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
        if let Some((arrows, count)) = &self.axes {
            pass.set_pipeline(&self.arrows);
            pass.set_vertex_buffer(0, arrows.slice(..));
            pass.draw(0..*count, 0..1);
        }
        match (content, &self.preview) {
            (Content::Parts(shapes), _) => {
                pass.set_pipeline(&self.part);
                self.encode_shapes(&mut pass, shapes);
            }
            (
                Content::Beads {
                    preview,
                    options,
                    models,
                },
                Some(loaded),
            ) => {
                // What remains of the material is whole, and the path lies on it.
                let is_whole = !preview.preview.remains.is_empty();
                pass.set_pipeline(if is_whole { &self.part } else { &self.cut });
                self.encode_shapes(&mut pass, models);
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

    fn encode_shapes(&self, pass: &mut wgpu::RenderPass, shapes: &[Shape]) {
        let Some((_, places)) = &self.places else {
            return;
        };
        for (index, (shape, loaded)) in shapes.iter().zip(&self.triangles).enumerate() {
            // The first instance is always zero, because WebGL has no other one.
            let first = (index * size_of::<Instance>()) as u64;
            pass.set_vertex_buffer(0, loaded.buffer.slice(..));
            pass.set_vertex_buffer(1, places.slice(first..));
            pass.draw(0..shape.triangles.len() as u32 * 3, 0..1);
        }
    }

    /// Copies what changed to the graphics card. Returns whether there was something.
    fn load(&mut self, machine: &WorkSpace, content: &Content) -> bool {
        let mut is_new = false;
        let size = [machine.width, machine.depth, machine.height];
        if self.bed.as_ref().is_none_or(|(old, ..)| *old != size) {
            let lines = bed(size);
            let count = (lines.len() / 7) as u32;
            self.bed = Some((size, self.buffer("bed", cast_slice(&lines)), count));
            let length = axis_length(machine);
            let arrows = AXES.into_iter().zip(theme::AXES);
            let arrows: Vec<f32> = arrows
                .zip(LETTERS)
                .flat_map(|((axis, color), letter)| {
                    [
                        arrow(axis, length, color),
                        name(axis, length, color, letter),
                    ]
                    .concat()
                })
                .collect();
            let count = (arrows.len() / ARROW_NUMBERS) as u32;
            self.axes = Some((self.buffer("axes", cast_slice(&arrows)), count));
            is_new = true;
        }
        match content {
            Content::Parts(shapes) => is_new |= self.load_shapes(shapes),
            Content::Beads {
                preview, models, ..
            } => {
                if !models.is_empty() {
                    is_new |= self.load_shapes(models);
                }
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

    /// Copies the parts that are not on the graphics card. Returns whether something changed.
    fn load_shapes(&mut self, shapes: &[Shape]) -> bool {
        let mut is_new = false;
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
    /// How much nearer it counts, in changes of the depth from one pixel to the next. A line has
    /// one depth in all its width, so it would shine through a face that lies on it.
    nearer: f32,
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
                bias: wgpu::DepthBiasState {
                    slope_scale: -self.nearer,
                    ..Default::default()
                },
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

fn uniforms(seen: &Seen, content: &Content) -> Uniforms {
    let (light, eye) = (seen.light, seen.eye);
    let mut uniforms = Uniforms {
        projection: seen.projection,
        light: [light.x as f32, light.y as f32, light.z as f32, 0.0],
        kinds: theme::KINDS.map(rgba),
        speeds: theme::SPEEDS.map(rgba),
        options: [0.0; 4],
        top: [0; 4],
        end: [1.0, seen.unit as f32, 0.0, seen.point as f32],
        eye: [eye.x as f32, eye.y as f32, eye.z as f32, 0.0],
    };
    match content {
        Content::Parts(_) => {}
        Content::Beads {
            preview, options, ..
        } => {
            uniforms.eye[3] = preview.preview.floor(options.layers[1]) as f32;
            let flag = |is_on| if is_on { 1.0 } else { 0.0 };
            // The shader does not need it, but it tells that the last picture is not right.
            uniforms.end[2] = flag(has_model(&preview.preview, options));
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

/// Whether the parts are visible below the last layer. Below the first one there is nothing.
pub fn has_model(preview: &Preview, options: &BeadOptions) -> bool {
    if !preview.remains.is_empty() {
        return options.shows_model;
    }
    options.shows_model && options.layers[1] > 0 && preview.floor(options.layers[1]) > 0.0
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

/// The directions of the arrows at the origin, in the order of [`theme::AXES`].
pub const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// The length of the arrows at the origin, in mm. It grows with the bed, so that they are as
/// visible on a large machine as on a small one.
pub fn axis_length(machine: &WorkSpace) -> f64 {
    0.14 * machine.width.max(machine.depth)
}

/// How many numbers describe a corner of an [`arrow`].
const ARROW_NUMBERS: usize = 13;

/// An arrow from the origin: a surface of revolution around `axis`, with a cone at its end.
///
/// It is as thick on the screen from near as from far, so each corner has a point on the axis in
/// mm, its distance from there in units of the screen ([`Seen::unit`]), its normal and its colour.
///
/// # References
///
/// - [Surface of revolution](https://en.wikipedia.org/wiki/Surface_of_revolution)
fn arrow(axis: Vec3, length: f64, color: Color32) -> Vec<f32> {
    const SIDES: u32 = 24;
    /// Half the width of the shaft, which is four times as wide as a line of the grid.
    const SHAFT: f64 = 2.0;
    /// Half the width of the head and its length.
    const HEAD: [f64; 2] = [6.0, 18.0];
    // From the origin to the tip: a point of the axis in mm, and in units of the screen how far
    // from it along the axis and to the side.
    let profile = [
        (0.0, 0.0, 0.0),
        (0.0, 0.0, SHAFT),
        (length, -HEAD[1], SHAFT),
        (length, -HEAD[1], HEAD[0]),
        (length, 0.0, 0.0),
    ];
    // The next axis is perpendicular to this one.
    let across = Vec3::new(axis.z, axis.x, axis.y);
    let color = rgba(color);
    let mut numbers = Vec::new();
    for ends in profile.windows(2) {
        // The normal is that of the line of the profile. Along the shaft, there is no slope.
        let slope = if ends[0].0 == ends[1].0 {
            ends[1].1 - ends[0].1
        } else {
            1.0
        };
        let wider = ends[1].2 - ends[0].2;
        for side in 0..SIDES {
            let corner = |end: usize, side: u32| {
                let angle = std::f64::consts::TAU * f64::from(side % SIDES) / f64::from(SIDES);
                let turn = Rotation3::from_axis_angle(axis, angle).unwrap_or(Rotation3::IDENTITY);
                let out = turn * across;
                let (at, along, radius) = ends[end];
                let normal = (out * slope - axis * wider).normalized().unwrap_or(out);
                let vectors = [axis * at, axis * along + out * radius, normal];
                let vectors = vectors.map(|v| [v.x as f32, v.y as f32, v.z as f32]);
                vectors.into_iter().flatten().chain(color)
            };
            for (end, next) in [(0, 0), (0, 1), (1, 0), (0, 1), (1, 1), (1, 0)] {
                numbers.extend(corner(end, side + next));
            }
        }
    }
    numbers
}

/// The names of the axes, as strokes from one point to another: to the right and up from the middle, in
/// points of the screen.
const LETTERS: [&[[[f64; 2]; 2]]; 3] = [
    &[[[-4.0, -5.5], [4.0, 5.5]], [[-4.0, 5.5], [4.0, -5.5]]],
    &[
        [[-4.0, 5.5], [0.0, 0.0]],
        [[4.0, 5.5], [0.0, 0.0]],
        [[0.0, 0.8], [0.0, -5.5]],
    ],
    &[
        [[-4.0, 4.5], [4.0, 4.5]],
        [[3.3, 4.5], [-3.3, -4.5]],
        [[-4.0, -4.5], [4.0, -4.5]],
    ],
];

/// The name of an axis after the tip of its arrow, on something dark. It is a part of the scene, so what
/// is in front of it hides it, but it always looks at the camera.
///
/// Its corners have the form of those of an [`arrow`]. In the place of a direction there are how far each
/// one is to the right, up and along the axis, in points of the screen, and in the place of the normal
/// how much nearer to the camera it is.
///
/// # References
///
/// - [Billboarding](https://en.wikipedia.org/wiki/2.5D#Billboarding)
fn name(axis: Vec3, length: f64, color: Color32, strokes: &[[[f64; 2]; 2]]) -> Vec<f32> {
    const SIDES: u32 = 24;
    const RADIUS: f64 = 10.0;
    /// From the tip to the middle of the name.
    const AFTER: f64 = 14.0;
    /// Half the width of a stroke.
    const HALF: f64 = 1.0;
    /// Before the lines of the bed, and the letter before what is dark.
    const NEARER: [f64; 2] = [RADIUS, RADIUS + 0.5];
    let mut numbers = Vec::new();
    let mut corner = |[right, up]: [f64; 2], nearer: f64, color: Color32| {
        let at = axis * length;
        let values = [at.x, at.y, at.z, right, up, AFTER, nearer, 0.0, 0.0];
        numbers.extend(values.map(|value| value as f32));
        numbers.extend(rgba(color));
    };
    let edge = |side: u32| {
        let angle = std::f64::consts::TAU * f64::from(side % SIDES) / f64::from(SIDES);
        let turn = Rotation3::from_axis_angle(Vec3::Z, angle).unwrap_or(Rotation3::IDENTITY);
        let out = turn * Vec3::X * RADIUS;
        [out.x, out.y]
    };
    for side in 0..SIDES {
        for place in [[0.0, 0.0], edge(side), edge(side + 1)] {
            corner(place, NEARER[0], theme::BACKGROUND);
        }
    }
    for [from, to] in strokes {
        let along = Vec3::new(to[0] - from[0], to[1] - from[1], 0.0).normalized();
        let side = Vec3::Z.cross(along.unwrap_or(Vec3::X)) * HALF;
        let beside = |[x, y]: [f64; 2], sign: f64| [x + sign * side.x, y + sign * side.y];
        let [a, b] = [beside(*from, 1.0), beside(*from, -1.0)];
        let [c, d] = [beside(*to, 1.0), beside(*to, -1.0)];
        for place in [a, b, c, c, b, d] {
            corner(place, NEARER[1], color);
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
    let border = theme::BORDER_HOVER;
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

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn the_picture_changes_with_the_model_below() {
        let sliced = crate::job::slice(&crate::job::tests::job(), &()).unwrap();
        let preview = Arc::new(sliced);
        let seen = Seen {
            projection: [[0.0; 4]; 4],
            eye: Point3::ORIGIN,
            light: Vec3::Z,
            unit: 1.0,
            point: 1.0,
        };
        let look = |layer: usize, shows_model: bool| {
            let options = BeadOptions {
                layers: [layer, layer],
                by_speed: false,
                speeds: [0.0, 1.0],
                travels: false,
                shows_model,
                moment: None,
                nozzle: None,
            };
            let content = Content::Beads {
                preview: Arc::clone(&preview),
                options,
                models: Vec::new(),
            };
            let has_model = has_model(&preview.preview, &options);
            (has_model, uniforms(&seen, &content))
        };
        // The same layer with and without the model is not the same picture.
        let ((with, one), (without, other)) = (look(5, true), look(5, false));
        assert!(with && !without && one != other);
        // Nothing lies below the first layer, also before it begins.
        assert!(!look(0, true).0);
        assert!(look(0, true).1 == look(0, false).1);
    }

    #[test]
    fn a_name_stays_on_its_dark_ground() {
        for (axis, letter) in AXES.into_iter().zip(LETTERS) {
            let numbers = name(axis, 100.0, Color32::WHITE, letter);
            assert_eq!(numbers.len() % (3 * ARROW_NUMBERS), 0);
            for corner in numbers.chunks(ARROW_NUMBERS) {
                let (right, up) = (corner[3], corner[4]);
                assert!((right * right + up * up).sqrt() < 10.001);
                // The shader tells it from an arrow by the normal, which is not one here.
                assert!(corner[6] > 2.0);
            }
        }
    }

    #[test]
    fn an_arrow_is_closed_and_points_along_its_axis() {
        for axis in AXES {
            let numbers = arrow(axis, 100.0, Color32::WHITE);
            // One unit of the screen is one mm.
            let corners = numbers.chunks(ARROW_NUMBERS).map(|corner| {
                let vector = |i: usize| {
                    let [x, y, z] = [0, 1, 2].map(|axis| f64::from(corner[i + axis]));
                    Vec3::new(x, y, z)
                };
                (vector(0) + vector(3), vector(6))
            });
            let corners: Vec<_> = corners.collect();
            // The divergence theorem: it is only the volume if all triangles face outwards.
            let volumes = corners.chunks(3).map(|triangle| {
                let [a, b, c] = [triangle[0], triangle[1], triangle[2]];
                let across = (b.0 - a.0).cross(c.0 - a.0);
                assert!(across.norm() < 1e-6 || across.dot(a.1) > 0.0);
                a.0.dot(b.0.cross(c.0)) / 6.0
            });
            let volume: f64 = volumes.sum();
            let expected = std::f64::consts::PI * (4.0 * 82.0 + 36.0 * 18.0 / 3.0);
            assert!(
                (volume / expected - 1.0).abs() < 0.02,
                "{volume} {expected}"
            );
            let along = corners.iter().map(|corner| corner.0.dot(axis));
            assert_eq!(along.fold(0.0, f64::max), 100.0);
        }
    }
}
