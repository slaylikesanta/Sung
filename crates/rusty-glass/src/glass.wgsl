// One group of surfaces, painted back to front. Every piece is an instance: a box larger than the
// piece by the room its shadow needs. Positions are device pixels of the window.
// `rune::render::CLIP_WGSL` stands in front of this file, and `cpu.rs` paints the same.

struct Shape {
    rect: vec4<f32>,   // centre, half size
    radii: vec4<f32>,  // top left, top right, bottom right, bottom left
    tone: vec4<f32>,   // encoded, presence
    ink: vec4<f32>,    // encoded, hover: opacity of the state layer
    ripple: vec4<f32>, // centre, radius, opacity
    lift: vec4<f32>,   // how strong the shadow is, how high the piece lies
}

struct Group {
    origin: vec2<f32>,       // of the target in the window
    extent: vec2<f32>,       // of the target
    scale: f32,
    encoded: f32,            // 1 when the target takes encoded colour
    border: f32,             // width of the outline in ink, 0 for none
    bleed: f32,
    stops: vec2<f32>,
    pad: vec2<f32>,
    clip: vec4<f32>,
    fade: vec4<u32>,
    shapes: array<Shape, 16>,
}

@group(0) @binding(0) var<uniform> g: Group;

struct Vertex {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) piece: u32,
}

@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) piece: u32) -> Vertex {
    let s = g.shapes[piece];
    let corner = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.0;
    let at = (s.rect.xy + corner * (s.rect.zw + g.bleed) - g.origin) / g.extent * 2.0 - 1.0;
    return Vertex(vec4(at.x, -at.y, 0.0, 1.0), piece);
}

fn decode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3(0.0));
    return select(pow((v + 0.055) / 1.055, vec3(2.4)), v / 12.92, v <= vec3(0.04045));
}

fn distance_to(p: vec2<f32>, rect: vec4<f32>, radii: vec4<f32>) -> f32 {
    let from = p - rect.xy;
    let top = select(radii.x, radii.y, from.x > 0.0);
    let bottom = select(radii.w, radii.z, from.x > 0.0);
    let r = min(select(top, bottom, from.y > 0.0), min(rect.z, rect.w));
    let q = abs(from) - rect.zw + r;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// A box blurred by a Gaussian is close to a logistic step across its distance.
fn fall(d: f32, width: f32) -> f32 {
    return 1.0 / (1.0 + exp(clamp(d / width, -40.0, 40.0)));
}

@fragment fn fs(in: Vertex) -> @location(0) vec4<f32> {
    let k = g.scale;
    let p = in.pos.xy + g.origin;
    let s = g.shapes[in.piece];
    let d = distance_to(p, s.rect, s.radii);
    if (d > g.bleed) { discard; }
    let clip = clip_alpha_stops(p, g.clip, g.fade, g.stops);
    if (clip <= 0.0) { discard; }
    let presence = s.tone.a;
    let cover = clamp(0.5 - d, 0.0, 1.0);

    // Elevation: a key light from above and the light around, as Material draws both.
    var shade = 0.0;
    if (cover < 1.0 && s.lift.x > 0.0) {
        let high = s.lift.y;
        let below = distance_to(p - vec2(0.0, mix(2.0, 4.0, high) * k), s.rect, s.radii);
        shade = mix(0.20, 0.24, high) * fall(below, mix(2.4, 4.0, high) * k) + 0.14 * fall(d, 1.0 * k);
        shade *= s.lift.x * presence * smoothstep(g.bleed, g.bleed * 0.6, d);
    }

    // The tone, a state layer of ink, and the ripple of a press.
    var e = mix(s.tone.rgb, s.ink.rgb, s.ink.a);
    if (s.ripple.w > 0.0) {
        let soft = max(s.ripple.z * 0.25, 1.0);
        let wave = 1.0 - smoothstep(s.ripple.z - soft, s.ripple.z, distance(p, s.ripple.xy));
        e = mix(e, s.ink.rgb, s.ripple.w * wave);
    }
    if (g.border > 0.0) {
        e = mix(e, s.ink.rgb, clamp(g.border + d + 0.5, 0.0, 1.0));
    }
    let paint = select(decode(e), e, g.encoded > 0.5);
    let alpha = cover * presence;
    return vec4(paint * alpha, alpha + (1.0 - alpha) * shade) * clip;
}
