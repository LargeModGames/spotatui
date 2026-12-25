// The moving background made from a blurred cover. `art` samples as linear light.

struct Scene {
  // The canvas size over its shorter side.
  span: vec2f,
  // Seconds of movement so far.
  phase: f32,
  // 0 at rest, 1 on a strong beat.
  pulse: f32,
}

@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var art: texture_2d<f32>;
// Linear and mirrored, so a sample outside of the cover shows no edge.
@group(0) @binding(2) var soft: sampler;

struct Corner {
  @builtin(position) position: vec4f,
  @location(0) uv: vec2f,
}

@vertex
fn fill(@builtin(vertex_index) index: u32) -> Corner {
  let uv = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
  return Corner(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

// One step toward the next cover: the blend constant is the size of the step.
@fragment
fn settle(corner: Corner) -> @location(0) vec4f {
  return textureSampleLevel(art, soft, corner.uv, 0.0);
}

fn turned(p: vec2f, angle: f32) -> vec2f {
  let c = cos(angle);
  let s = sin(angle);
  return vec2f(c * p.x - s * p.y, s * p.x + c * p.y);
}

// A slow current: sines of unrelated speeds, so it does not visibly repeat.
fn current(p: vec2f, t: f32) -> vec2f {
  return vec2f(
    sin(p.y * 2.3 + t * 0.31) + 0.6 * sin(p.x * 1.7 - p.y * 2.9 + t * 0.23),
    sin(p.x * 2.1 - t * 0.27) + 0.6 * sin(p.y * 1.9 + p.x * 3.1 - t * 0.19),
  );
}

fn cover(p: vec2f) -> vec3f {
  return textureSampleLevel(art, soft, p + 0.5, 0.0).rgb;
}

fn encoded(c: vec3f) -> vec3f {
  return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
}

// Under one 8-bit step of noise, which hides the bands of a slow gradient.
fn grain(at: vec2f) -> f32 {
  return fract(52.9829189 * fract(dot(at, vec2f(0.06711056, 0.00583715)))) - 0.5;
}

@fragment
fn flow(corner: Corner) -> @location(0) vec4f {
  let t = scene.phase;
  let p = (corner.uv - 0.5) * scene.span * (1.0 - 0.08 * scene.pulse);
  let bent = p + (0.16 + 0.04 * scene.pulse) * current(p, t);
  let swirl = bent + 0.09 * current(bent.yx * 1.6 + 4.0, t * 1.3);

  // Three copies of the cover turn at their own speed and size, and flow through each other.
  let wide = cover(turned(swirl, t * 0.05) * 0.62);
  let near = cover(turned(swirl + vec2f(0.31, -0.22), 2.2 - t * 0.037) * 0.42);
  let far = cover(turned(bent - vec2f(0.27, 0.18), 4.1 + t * 0.029) * 0.85);
  let first = smoothstep(-0.7, 0.7, sin(swirl.x * 1.9 + swirl.y * 1.3 + t * 0.17));
  let second = smoothstep(-0.2, 1.1, sin(swirl.y * 2.2 - swirl.x * 1.1 - t * 0.13));
  let light = mix(mix(wide, near, first), far, second);

  // Never above the cover's own light, which is already low enough for the text.
  let colour = encoded(light) * (0.9 + 0.1 * scene.pulse);
  return vec4f(colour + grain(corner.position.xy) / 255.0, 1.0);
}
