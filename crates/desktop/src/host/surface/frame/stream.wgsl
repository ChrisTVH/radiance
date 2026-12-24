struct Params {
    uv: vec4<f32>,
    opacity: vec4<f32>,
};
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4<f32>(xy * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.),
                  params.uv.xy + xy * params.uv.zw);
}

@fragment
fn fs_main(vertex: Vertex) -> @location(0) vec4<f32> {
    let rgba = textureSample(frame, linear_sampler, vertex.uv);
    return vec4<f32>(rgba.rgb, rgba.a * params.opacity.x);
}
