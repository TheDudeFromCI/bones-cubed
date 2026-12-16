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

@if(SKINNED)
import bevy_pbr::render::skinning::{skin_model, skin_normals};

@if(SCREEN_SPACE_AMBIENT_OCCLUSION)
import bevy_pbr::{
    render::{mesh_view_bindings::screen_space_ambient_occlusion_texture, pbr_lighting::perceptualRoughnessToRoughness},
    ssao::utils::ssao_multibounce,
};

struct VertexInput {
    @builtin(instance_index) instance_index: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @if(TILESET_VERTEX_LAYER)
    @location(3) layer: u32,
    @if(TILESET_VERTEX_COLOR)
    @location(4) color: vec4<f32>,
    @if(SKINNED)
    @location(5) joint_indices: vec4<u32>,
    @if(SKINNED)
    @location(6) joint_weights: vec4<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) layer: u32,
    @location(3) color: vec4<f32>,
    @location(4) world_position: vec4<f32>,
    @location(5) @interpolate(flat) instance_index: u32,
    @location(6) face_darkness: f32,
}

struct TilesetSurface {
    flags: u32,
    alpha_cutoff: f32,
    face_shading: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var texture: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var texture_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> surface: TilesetSurface;

/// How much each face direction is darkened at face shading strength 1.0:
/// top faces 0.0, ±X faces 0.1, ±Z faces 0.2 and bottom faces 0.3.
const FACE_DARKNESS_TOP: f32 = 0.0;
const FACE_DARKNESS_X: f32 = 0.1;
const FACE_DARKNESS_Z: f32 = 0.2;
const FACE_DARKNESS_BOTTOM: f32 = 0.3;

/// The darkness of a face from its normal. Axis-aligned faces
/// get their value exactly. Other faces blend the values by the squared normal
/// components, which sum to 1.
fn face_darkness(normal: vec3<f32>) -> f32 {
    let n = normalize(normal);
    let vertical = select(FACE_DARKNESS_BOTTOM, FACE_DARKNESS_TOP, n.y > 0.0);
    return dot(n * n, vec3<f32>(FACE_DARKNESS_X, vertical, FACE_DARKNESS_Z));
}

@vertex
fn vertex(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    var world_from_local: mat4x4<f32>;
@if(SKINNED) {
    // Skinned meshes are actors. Their bind pose normal does not follow the
    // animation, so face shading uses the posed world normal instead.
    world_from_local = skin_model(input.joint_indices, input.joint_weights, input.instance_index);
    output.world_normal = skin_normals(world_from_local, input.normal);
    output.face_darkness = face_darkness(output.world_normal);
}
@else {
    world_from_local = get_world_from_local(input.instance_index);
    output.world_normal = mesh_normal_local_to_world(input.normal, input.instance_index);
    output.face_darkness = face_darkness(input.normal);
}
    output.world_position = mesh_position_local_to_world(world_from_local, vec4<f32>(input.position, 1.0));
    output.position = position_world_to_clip(output.world_position.xyz);
    output.uv = input.uv;
@if(TILESET_VERTEX_LAYER)
    output.layer = input.layer;
@else
    output.layer = 0u;
@if(TILESET_VERTEX_COLOR)
    output.color = input.color;
@else
    output.color = vec4<f32>(1.0);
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

    // Screen space ambient occlusion, as Bevy's standard material applies it.
    // It only darkens ambient and other indirect light.
@if(SCREEN_SPACE_AMBIENT_OCCLUSION) {
    let ssao_position = vec2<i32>(input.position.xy - view.viewport.xy);
    let ssao = textureLoad(screen_space_ambient_occlusion_texture, ssao_position, 0i).r;
    pbr_input.diffuse_occlusion = ssao_multibounce(ssao, pbr_input.material.base_color.rgb);
    let NdotV = max(dot(pbr_input.N, pbr_input.V), 0.0001);
    let roughness = perceptualRoughnessToRoughness(pbr_input.material.perceptual_roughness);
    pbr_input.specular_occlusion = saturate(pow(NdotV + ssao, exp2(-16.0 * roughness - 1.0)) - 1.0 + ssao);
}

    // Face shading applies to the lit colour, before fog and other
    // post-lighting effects.
    let face_shade = max(1.0 - surface.face_shading * input.face_darkness, 0.0);
    let lit_color = apply_pbr_lighting(pbr_input);
    let shaded_color = vec4<f32>(lit_color.rgb * face_shade, lit_color.a);
    let color = main_pass_post_lighting_processing(pbr_input, shaded_color);

@if(MATERIAL_OIT_ENABLED) {
    @if(BLEND_PREMULTIPLIED_ALPHA)
    oit_draw(input.position, color);
    @else
    oit_draw(input.position, vec4(color.rgb * color.a, color.a));
    discard;
}

    return color;
}
