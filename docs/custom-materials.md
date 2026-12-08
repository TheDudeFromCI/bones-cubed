# Custom Tileset Materials

By default every tileset renders with `DefaultTilesetMaterial`, which samples
the tile's layer of the texture array and multiplies it by the vertex colour
before applying Bevy's forward PBR lighting. Terrain responds to ambient,
directional, point and spot lights. It casts and receives shadows from lights
with `shadow_maps_enabled`. Tilesets with `alpha_mode: Mask`
use the same alpha cutoff for visible surfaces and shadow maps.
To use your own shader, write a material and name it in the tileset file.

A complete working version is in `examples/rainbow_shader.rs` and
`assets/rainbow/shaders/rainbow.wesl`.

Custom tileset materials require the default `render` feature.

## 1. Define the material

A tileset material is a normal Bevy `Material` that also implements
`TilesetMaterial`:

```rust
use bones_cubed::tileset::material::{TilesetMaterial, TilesetMaterialSettings};

#[derive(Debug, Default, Clone, Asset, TypePath, AsBindGroup)]
struct RainbowMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    texture: Handle<Image>,

    #[uniform(2)]
    time: f32,
}

impl TilesetMaterial for RainbowMaterial {
    // Called once per tileset that uses this material.
    fn init(settings: TilesetMaterialSettings) -> Self {
        Self { texture: settings.texture, time: 0.0 }
        // settings.alpha_mode carries the tileset's `alpha_mode`.
    }

    // The name `.tiles` files use to select this material. Must be unique.
    fn name() -> &'static str {
        "rainbow"
    }
}
```

## 2. Implement `Material`

Terrain meshes use an extra vertex attribute, `ATTRIBUTE_UV_LAYER`, which holds
the texture array layer. Bevy's default vertex layout leaves it out, so you
**must** override `specialize`. For a material with static vertices and no
alpha cutoff, reuse the built-in prepass shaders:

```rust
use bones_cubed::tileset::material::{ATTRIBUTE_UV_LAYER, DefaultTilesetMaterial};

impl Material for RainbowMaterial {
    fn vertex_shader() -> ShaderRef { "rainbow/shaders/rainbow.wesl".into() }
    fn fragment_shader() -> ShaderRef { "rainbow/shaders/rainbow.wesl".into() }

    fn prepass_vertex_shader() -> ShaderRef {
        DefaultTilesetMaterial::prepass_vertex_shader()
    }
    fn prepass_fragment_shader() -> ShaderRef {
        DefaultTilesetMaterial::prepass_fragment_shader()
    }

    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let vertex_layout = layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_NORMAL.at_shader_location(1),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(2),
            ATTRIBUTE_UV_LAYER.at_shader_location(3),
            Mesh::ATTRIBUTE_COLOR.at_shader_location(4),
        ])?;
        descriptor.vertex.buffers = vec![vertex_layout];
        Ok(())
    }
}
```

## 3. Shader inputs

Your shader receives this vertex layout:

| Location | Type        | Contents |
| -------- | ----------- | -------- |
| 0        | `vec3<f32>` | Position |
| 1        | `vec3<f32>` | Normal |
| 2        | `vec2<f32>` | UV |
| 3        | `u32`       | Texture array layer (tile index) |
| 4        | `vec4<f32>` | Vertex colour |

Bind the tileset texture as `texture_2d_array<f32>` at binding 0 and its
sampler at binding 1 of `MATERIAL_BIND_GROUP`. Sample it with
`textureSample(texture, texture_sampler, uv, layer)`. Pass `layer` to the
fragment stage with `@interpolate(flat)`.

For lighting in a custom fragment shader, pass the world position, world
normal and mesh instance index from your vertex shader. The built-in shader in
`crates/tileset/src/shader.wesl` shows how to use these values with Bevy's
`apply_pbr_lighting` and `main_pass_post_lighting_processing` functions. A
custom material that uses an alpha cutoff should also apply that cutoff in its
prepass fragment shader so its shadow matches the visible surface.

## 4. Register before the plugin

```rust
App::new()
    .add_plugins(DefaultPlugins)
    .register_tileset_material::<RainbowMaterial>() // must come first
    .add_plugins(BonesCubedPlugin)
    .run();
```

`register_tileset_material` (from `RegisterTilesetMaterialExt`) adds the
`MaterialPlugin` and the systems that attach materials. The first registration
embeds the default shaders, so custom materials can reuse the default prepass.
Registering after `TilesetPlugin`, or registering a name twice, panics.

## 5. Use it in a tileset

```ron
Tileset(
    name: "Rainbow",
    size: 16,
    material: "rainbow",
    tiles: [(name: "rainbow", texture: "<texture:rainbow:rainbow/white>")],
)
```

Each tileset gets **its own** material instance, stored as the labelled
sub-asset `material`. To animate uniforms, update every instance, for example
by iterating over `Assets<RainbowMaterial>`.

## Rendering your own meshes with a tileset

`TerrainMesh` (in `bones_cubed::common::mesh`) builds meshes with the terrain
vertex layout. Add quads or triangles, convert the result into a `Mesh`, and
spawn it with `UseTileset(handle)`. The material is attached automatically,
and updated if the handle changes.
