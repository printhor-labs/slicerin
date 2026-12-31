// The lines of the bed, the surface of the part, and the beads of a plan.

struct Scene {
    projection: mat4x4<f32>,
    // A direction towards the light.
    light: vec4<f32>,
    // The colours of the kinds of movement; the last one is for travels.
    kinds: array<vec4<f32>, 18>,
    // From the slowest to the fastest.
    speeds: array<vec4<f32>, 3>,
    // The slowest and the fastest speed, whether colours show the speed, and whether travels
    // are visible.
    options: vec4<f32>,
    // The first piece of the layer that is highlighted, the number of pieces, and whether the
    // travels of that layer are visible in any case.
    top: vec4<u32>,
    // How much of the last piece is done, and what one unit of the screen measures at a distance
    // of one. The third number is whether the parts are visible below the layer, and the last one
    // what one point of the screen measures at a distance of one.
    end: vec4<f32>,
    // Where the camera is, and the height at which the parts are cut.
    eye: vec4<f32>,
    // The colour of material that is milled, and then those of its difference from the part: right, a
    // little too high, much too high, out of reach from above, and too deep.
    matter: array<vec4<f32>, 6>,
    // Whether the material around the parts is visible, whether colours show the difference, the largest
    // difference that counts as right, and the one from which the colour does not change.
    matter_options: vec4<f32>,
}

@group(0) @binding(0) var<uniform> scene: Scene;

struct Varying {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal: vec3<f32>,
}

fn lit(color: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    // Half Lambert, so that the dark side is not flat:
    // https://en.wikipedia.org/wiki/Lambertian_reflectance
    let share = 0.5 + 0.5 * dot(normalize(normal), scene.light.xyz);
    return color * (0.3 + 0.75 * share * share);
}

@vertex
fn line_vertex(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> Varying {
    return Varying(scene.projection * vec4(position, 1.0), color, vec3(0.0));
}

@fragment
fn line_fragment(in: Varying) -> @location(0) vec4<f32> {
    return in.color;
}

// Turns a vector by a quaternion, whose real part is the last number:
// https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation
fn turned(v: vec3<f32>, rotation: vec4<f32>) -> vec3<f32> {
    let twice = 2.0 * cross(rotation.xyz, v);
    return v + rotation.w * twice + cross(rotation.xyz, twice);
}

@vertex
fn part_vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // The same for the whole part.
    @location(2) offset: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) rotation: vec4<f32>,
) -> Varying {
    let place = turned(position, rotation) + offset;
    return Varying(scene.projection * vec4(place, 1.0), color, turned(normal, rotation));
}

@fragment
fn lit_fragment(in: Varying) -> @location(0) vec4<f32> {
    return vec4(lit(in.color.rgb, in.normal), in.color.a);
}

// The arrows of the axes are as thick on the screen from near as from far. For a point in front of
// the camera, W is its distance. Their names look at the camera. Those have no normal, but a longer
// vector whose X is how much nearer they are.
@vertex
fn arrow_vertex(
    @location(0) at: vec3<f32>,
    @location(1) from_there: vec3<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) color: vec4<f32>,
) -> Varying {
    let distance = max((scene.projection * vec4(at, 1.0)).w, 0.0);
    if dot(normal, normal) > 2.0 {
        // The first two rows of the matrix are the directions to the right and up.
        let m = scene.projection;
        let right = normalize(vec3(m[0].x, m[1].x, m[2].x));
        let up = normalize(vec3(m[0].y, m[1].y, m[2].y));
        let size = distance * scene.end.w;
        let middle = at + normalize(at) * from_there.z * size;
        let place = middle + (right * from_there.x + up * from_there.y) * size;
        // Only the depth changes, and not the place on the screen.
        let shown = scene.projection * vec4(place, 1.0);
        let nearer = place + normalize(scene.eye.xyz - place) * normal.x * size;
        let depth = scene.projection * vec4(nearer, 1.0);
        let position = vec4(shown.xy, depth.z / depth.w * shown.w, shown.w);
        return Varying(position, color, scene.light.xyz);
    }
    let place = at + from_there * distance * scene.end.y;
    return Varying(scene.projection * vec4(place, 1.0), color, normal);
}

struct CutVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) normal: vec3<f32>,
    // Inside the triangle also at its edge, where the middle of the pixel may be outside.
    @location(2) @interpolate(perspective, centroid) place: vec3<f32>,
}

@vertex
fn cut_vertex(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) offset: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) rotation: vec4<f32>,
) -> CutVarying {
    var place = turned(position, rotation) + offset;
    // The face on the bed is a little above it, or the lines of the bed would shine through.
    place.z = max(place.z, 0.02);
    return CutVarying(scene.projection * vec4(place, 1.0), color, turned(normal, rotation), place);
}

// The surface of a part without what is above the cut. Nothing closes it there, so the inside is
// visible unless a face of the part itself covers it. The edge of the cut is a bright line.
@fragment
fn cut_fragment(in: CutVarying) -> @location(0) vec4<f32> {
    let height = scene.eye.w;
    // How much the height changes from one pixel to the next: nothing on a flat face.
    let step = fwidth(in.place.z);
    let is_inside = dot(in.normal, in.place - scene.eye.xyz) > 0.0;
    // A flat face exactly at the cut belongs to the part if it looks up, and not if it looks down.
    let is_upper = in.normal.z > 0.0;
    if in.place.z > height + select(-0.001, 0.001, is_upper) {
        discard;
    }
    if step > 0.0001 && height - in.place.z < 1.5 * step {
        return vec4(mix(in.color.rgb, vec3(1.0), 0.6), in.color.a);
    }
    if is_inside {
        // The other side of the surface, a little darker.
        return vec4(0.65 * lit(in.color.rgb, -in.normal), in.color.a);
    }
    return vec4(lit(in.color.rgb, in.normal), in.color.a);
}

struct MatterVarying {
    @builtin(position) position: vec4<f32>,
    // Inside the triangle also at its edge, where the middle of the pixel may be outside.
    @location(0) @interpolate(perspective, centroid) place: vec3<f32>,
    // How much is too high and too deep, and the height below which nothing can be reached.
    @location(1) differs: vec3<f32>,
}

// A line of the material. Around it there is one that has always the height zero, which closes the sides.
@vertex
fn matter_vertex(
    @location(0) at: vec2<f32>,
    // The highest and the lowest height that is wanted, the height below which nothing can be reached
    // from above, and whether it is around the parts (1) or closes the sides (2).
    @location(1) wanted: vec4<f32>,
    @location(2) height: f32,
) -> MatterVarying {
    let is_around = wanted.w > 0.5;
    let is_gone = wanted.w > 1.5 || (is_around && scene.matter_options.x < 0.5);
    let z = select(max(height, 0.0), 0.0, is_gone);
    let place = vec3(at, z);
    let differs = select(vec2(z - wanted.x, wanted.y - z), vec2(0.0), is_around);
    let found = vec3(max(differs, vec2(0.0)), wanted.z);
    return MatterVarying(scene.projection * vec4(place, 1.0), place, found);
}

@fragment
fn matter_fragment(in: MatterVarying) -> @location(0) vec4<f32> {
    // Each triangle has one normal: https://en.wikipedia.org/wiki/Shading#Flat_shading
    let across = cross(dpdx(in.place), dpdy(in.place));
    if in.place.z < 0.01 {
        // Nothing is left, or it is hidden.
        discard;
    }
    var normal = across / max(length(across), 1e-20);
    if dot(normal, scene.eye.xyz - in.place) < 0.0 {
        normal = -normal;
    }
    var color = scene.matter[0].rgb;
    if scene.matter_options.y > 0.5 {
        let allowed = scene.matter_options.z;
        let excess = in.differs.x;
        if excess > allowed {
            let share = clamp(excess / scene.matter_options.w, 0.0, 1.0);
            color = mix(scene.matter[2].rgb, scene.matter[3].rgb, share);
        } else if normal.z < 0.5 && in.place.z < in.differs.z - allowed {
            color = scene.matter[4].rgb;
        } else if in.differs.y > allowed {
            color = scene.matter[5].rgb;
        } else {
            color = scene.matter[1].rgb;
        }
    }
    return vec4(lit(color, normal), 1.0);
}

fn speed_color(speed: f32) -> vec3<f32> {
    let range = max(scene.options.y - scene.options.x, 1e-3);
    let t = 2.0 * clamp((speed - scene.options.x) / range, 0.0, 1.0);
    if t < 1.0 {
        return mix(scene.speeds[0].rgb, scene.speeds[1].rgb, t);
    }
    return mix(scene.speeds[1].rgb, scene.speeds[2].rgb, t - 1.0);
}

// A bead is drawn as a prism whose section is a rhombus. Its corners are at the sides, the top
// and the bottom.
@vertex
fn bead_vertex(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) piece: u32,
    @location(0) start: vec3<f32>,
    @location(1) whole_end: vec3<f32>,
    @location(2) size: vec3<f32>,
    @location(3) kind: f32,
) -> Varying {
    let number = u32(kind + 0.5);
    let is_travel = number == 16u;
    let is_followed = scene.top.z == 1u && piece >= scene.top.x;
    if is_travel && scene.options.w < 0.5 && !is_followed {
        // Outside of the picture.
        return Varying(vec4(2.0, 2.0, 2.0, 1.0), vec4(0.0), vec3(1.0));
    }
    var corners = array<vec2<f32>, 4>(
        vec2(1.0, 0.0), vec2(0.0, 1.0), vec2(-1.0, 0.0), vec2(0.0, -1.0));
    // The two triangles of a side: which end, and which of its two edges.
    var ends = array<u32, 6>(0u, 1u, 1u, 0u, 1u, 0u);
    var edges = array<u32, 6>(0u, 0u, 1u, 0u, 1u, 1u);
    let side = vertex / 6u;
    let corner = corners[(side + edges[vertex % 6u]) % 4u];

    var end = whole_end;
    if piece + 1u == scene.top.y {
        end = mix(start, whole_end, scene.end.x);
    }
    let path = end - start;
    let flat_length = length(path.xy);
    var along = vec3(0.0, 0.0, 1.0);
    var across = vec3(1.0, 0.0, 0.0);
    if flat_length > 1e-6 {
        along = path / length(path);
        across = vec3(path.y, -path.x, 0.0) / flat_length;
    }
    let width = select(size.x, 0.12, is_travel);
    let height = select(size.y, 0.12, is_travel);
    // A little longer, to close the gaps at corners.
    let share = f32(ends[vertex % 6u]);
    let longer = along * width * 0.3 * (2.0 * share - 1.0);
    var place = mix(start, end, share) + longer;
    place += across * corner.x * width / 2.0;
    // A cut has its line on the surface that it leaves, and not below.
    let is_cut = number >= 9u && !is_travel;
    place.z += (corner.y - select(1.0, -1.0, is_cut)) * height / 2.0;

    var color = scene.kinds[number].rgb;
    if scene.options.z > 0.5 && !is_travel {
        color = speed_color(size.z);
    }
    if piece < scene.top.x {
        color = mix(color, vec3(0.07, 0.10, 0.15), 0.5);
    }
    let normal = across * corner.x + vec3(0.0, 0.0, corner.y);
    return Varying(scene.projection * vec4(place, 1.0), vec4(color, 1.0), normal);
}
