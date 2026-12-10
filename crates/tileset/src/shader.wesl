import bevy_pbr::render::{
    mesh_bindings::mesh,
    mesh_functions::{get_world_from_local, mesh_normal_local_to_world, mesh_position_local_to_world},
    mesh_view_bindings::view,
    pbr_functions::{alpha_discard, apply_pbr_lighting, calculate_view, main_pass_post_lighting_processing},
    pbr_types::pbr_input_new,
    view_transformations::position_world_to_clip,
};

@if(MATERIAL_OIT_ENABLED)
import bevy_core_pipeline::oit::draw::oit_draw;

struct VertexInput {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) layer: u32,
    @location(4) color: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) layer: u32,
    @location(3) color: vec4<f32>,
    @location(4) world_position: vec4<f32>,
    @location(5) @interpolate(flat) instance_index: u32,
}

struct TilesetSurface {
    flags: u32,
    alpha_cutoff: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> surface: TilesetSurface;

/// A fixed diagonal, `normalize(vec3(0.31, 0.83, 0.47))`, that gives every
/// face direction a slightly different shade so cube faces stay readable.
const FACE_SHADE_AXIS: vec3<f32> = vec3<f32>(0.3091, 0.8276, 0.4686);
/// The shade of a face that points straight down. A face that points up is 1.0.
const FACE_SHADE_BOTTOM: f32 = 0.8;

/// Dims a face by its untransformed normal: 1.0 for the top face, `FACE_SHADE_BOTTOM`
/// for the bottom face and values between for the rest. Never brightens.
fn face_shade(normal: vec3<f32>) -> f32 {
    let scale = (1.0 - FACE_SHADE_BOTTOM) / (2.0 * FACE_SHADE_AXIS.y);
    let shade = 1.0 + (dot(normalize(normal), FACE_SHADE_AXIS) - FACE_SHADE_AXIS.y) * scale;
    return min(shade, 1.0);
}

@vertex
fn vertex(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.world_position = mesh_position_local_to_world(
        get_world_from_local(input.instance_index),
        vec4<f32>(input.position, 1.0),
    );
    output.position = position_world_to_clip(output.world_position.xyz);
    output.world_normal = mesh_normal_local_to_world(input.normal, input.instance_index);
    output.uv = input.uv;
    output.layer = input.layer;
    output.color = vec4<f32>(input.color.rgb * face_shade(input.normal), input.color.a);
    output.instance_index = input.instance_index;
    return output;
}

@fragment
fn fragment(input: VertexOutput) -> @location(0) vec4<f32> {
    var pbr_input = pbr_input_new();
    pbr_input.flags = mesh[input.instance_index].flags;
    pbr_input.frag_coord = input.position;
    pbr_input.world_position = input.world_position;
    pbr_input.world_normal = normalize(input.world_normal);
    pbr_input.N = pbr_input.world_normal;
    pbr_input.is_orthographic = view.clip_from_view[3].w == 1.0;
    pbr_input.V = calculate_view(input.world_position, pbr_input.is_orthographic);

    let base_color = input.color * textureSampleBias(texture, texture_sampler, input.uv, input.layer, view.mip_bias);
    pbr_input.material.flags = surface.flags;
    pbr_input.material.perceptual_roughness = 1.0;
    pbr_input.material.base_color = alpha_discard(surface.flags, surface.alpha_cutoff, base_color);

    let lit_color = apply_pbr_lighting(pbr_input);
    let color = main_pass_post_lighting_processing(pbr_input, lit_color);

@if(MATERIAL_OIT_ENABLED) {
    @if(BLEND_PREMULTIPLIED_ALPHA)
    oit_draw(input.position, color);
    @else
    oit_draw(input.position, vec4(color.rgb * color.a, color.a));
    discard;
}

    return color;
}
