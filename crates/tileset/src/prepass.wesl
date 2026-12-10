import bevy_pbr::{
    prepass::io::FragmentOutput,
    render::{
        mesh_functions::{get_world_from_local, mesh_normal_local_to_world, mesh_position_local_to_world},
        view_transformations::position_world_to_clip,
    },
};

@if(MOTION_VECTOR_PREPASS)
import bevy_pbr::render::{
    mesh_functions::get_previous_world_from_local,
    pbr_prepass_functions::calculate_motion_vector,
};

@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
import bevy_pbr::render::{mesh_view_bindings::view, pbr_prepass_functions::prepass_alpha_discard};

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
    @if(NORMAL_PREPASS)
    @location(0) world_normal: vec3<f32>,
    @if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
    @location(1) uv: vec2<f32>,
    @if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
    @location(2) @interpolate(flat) layer: u32,
    @if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
    @location(3) color: vec4<f32>,
    @if(MOTION_VECTOR_PREPASS)
    @location(4) world_position: vec4<f32>,
    @if(MOTION_VECTOR_PREPASS)
    @location(5) previous_world_position: vec4<f32>,
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    @location(6) unclipped_depth: f32,
}

struct TilesetSurface {
    flags: u32,
    alpha_cutoff: f32,
    face_shading: f32,
}

@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
@group(constants::MATERIAL_BIND_GROUP) @binding(0) var texture: texture_2d_array<f32>;
@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var texture_sampler: sampler;
@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD)
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> surface: TilesetSurface;

@vertex
fn vertex(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    let local_position = vec4(input.position, 1.0);
    let world_from_local = get_world_from_local(input.instance_index);
    let world_position = mesh_position_local_to_world(world_from_local, local_position);
    output.position = position_world_to_clip(world_position.xyz);
@if(NORMAL_PREPASS)
    output.world_normal = mesh_normal_local_to_world(input.normal, input.instance_index);
@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD) {
    output.uv = input.uv;
    output.layer = input.layer;
    output.color = input.color;
}
@if(MOTION_VECTOR_PREPASS) {
    output.world_position = world_position;
    output.previous_world_position = mesh_position_local_to_world(
        get_previous_world_from_local(input.instance_index), local_position,
    );
}
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION) {
    output.unclipped_depth = output.position.z;
    output.position.z = min(output.position.z, 1.0);
}
    return output;
}

fn discard_transparent_texel(input: VertexOutput) {
@if(DEFAULT_TILESET_MATERIAL && MAY_DISCARD) {
    let base_color = input.color * textureSampleBias(texture, texture_sampler, input.uv, input.layer, view.mip_bias);
    prepass_alpha_discard(surface.flags, surface.alpha_cutoff, base_color);
}
}

@if(PREPASS_FRAGMENT)
@fragment
fn fragment(input: VertexOutput) -> FragmentOutput {
    discard_transparent_texel(input);
    var output: FragmentOutput;
@if(NORMAL_PREPASS)
    output.normal = vec4(normalize(input.world_normal) * 0.5 + vec3(0.5), 1.0);
@if(MOTION_VECTOR_PREPASS)
    output.motion_vector = calculate_motion_vector(input.world_position, input.previous_world_position);
@if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    output.frag_depth = input.unclipped_depth;
    return output;
}
@else
@fragment
fn fragment(input: VertexOutput) {
    discard_transparent_texel(input);
}
