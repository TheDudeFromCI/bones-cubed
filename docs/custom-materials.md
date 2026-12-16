# Custom Tileset Materials

By default every tileset renders with `DefaultTilesetMaterial`, which samples
the tile's layer of the texture array and multiplies it by the vertex colour
before applying Bevy's forward PBR lighting. After lighting, it dims each
face by the direction of its untransformed normal, so neighbouring cube faces
stay distinct. Actors render with the same material, so they are lit and
shaded like terrain. Their meshes are skinned, so face shading uses the posed
world normal instead. At the default strength of 1.0, top faces keep their colour,
±X faces are multiplied by 0.9, ±Z faces by 0.8 and bottom faces by 0.7.
Sloped faces blend these values. Set the strength with the tileset's
`face_shading` field (see [Tilesets](assets.md#tilesets-tiles)) or
`DefaultTilesetMaterial::with_face_shading`. Pack shaders do not get face
shading or SSAO unless they apply them themselves. Terrain responds to ambient,
directional, point and spot lights. It casts and receives shadows from lights
with `shadow_maps_enabled`. On a camera with Bevy's
`ScreenSpaceAmbientOcclusion` (which needs `Msaa::Off`), it applies the
occlusion to ambient and other indirect light, as Bevy's `StandardMaterial`
does. Tilesets with `alpha_mode: Mask`
use the same alpha cutoff for visible surfaces and shadow maps.
Custom tileset materials require the default `render` feature.

## Pack shaders

Put a WESL shader in the pack's `shaders/` folder and name its content ID
in a `.tiles` file. `BonesCubedPlugin` registers the material automatically
in games and in the editor. The rainbow pack's tileset uses this setup.

```ron
Tileset(
    name: "Rainbow",
    size: 16,
    material: "<shader:rainbow:rainbow>",
    tiles: [(name: "rainbow", texture: "<texture:rainbow:rainbow/white>")],
)
```

The shader supplies `@vertex fn vertex` and `@fragment fn fragment` for
the forward pass. Use the [terrain vertex layout](#3-shader-inputs) below
and `constants::MATERIAL_BIND_GROUP` as the group for these bindings:

| Binding | Type | Contents |
| ------- | ---- | -------- |
| 0 | `texture_2d_array<f32>` | Tile textures |
| 1 | `sampler` | Tile texture sampler |
| 2 | `var<uniform>` `f32` | Elapsed seconds, updated each frame |

The material uses the tileset's `alpha_mode` for pipeline selection and
blending. Implement any alpha cutoff in `fragment`. The shared prepass
and shadow shaders use the original mesh geometry and treat masked pack
shader faces as solid. Use a Rust material for custom bindings or prepasses.

See `assets/rainbow/shaders/rainbow.wesl` for the shader and run
`cargo run --example rainbow_shader` to see it on a block. The same block
is available in the editor with `--packs assets`.

The editor's placement ghost uses a blended copy of the default textured
material. A pack shader's ghost uses its textured fallback material.

## Rust materials

Use a Rust material when a shader needs application-defined uniforms,
textures, or a custom prepass.

### 1. Define the material

A tileset material is a normal Bevy `Material` that also implements
`TilesetMaterial`:

```rust
use bones_cubed::tileset::material::{TilesetMaterial, TilesetMaterialSettings};

#[derive(Debug, Default, Clone, Asset, TypePath, AsBindGroup)]
struct CustomMaterial {
    #[texture(0, dimension = "2d_array")]
    #[sampler(1)]
    texture: Handle<Image>,

    #[uniform(2)]
    time: f32,
}

impl TilesetMaterial for CustomMaterial {
    // Called once per tileset that uses this material.
    fn init(settings: TilesetMaterialSettings) -> Self {
        Self { texture: settings.texture, time: 0.0 }
        // settings.alpha_mode carries the tileset's `alpha_mode`.
    }

    // The name `.tiles` files use to select this material. Must be unique.
    fn name() -> &'static str {
        "custom"
    }
}
```

### 2. Implement `Material`

Terrain meshes use an extra vertex attribute, `ATTRIBUTE_UV_LAYER`, which holds
the texture array layer. Bevy's default vertex layout leaves it out, so you
**must** override `specialize`. For a material with static vertices and no
alpha cutoff, reuse the built-in prepass shaders:

```rust
use bones_cubed::tileset::material::{ATTRIBUTE_UV_LAYER, DefaultTilesetMaterial};

impl Material for CustomMaterial {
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

### 3. Shader inputs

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

### 4. Register before the plugin

```rust
use bones_cubed::tileset::RegisterTilesetMaterialExt;

App::new()
    .add_plugins(DefaultPlugins)
    .register_tileset_material::<CustomMaterial>() // must come first
    .add_plugins(BonesCubedPlugin)
    .run();
```

`register_tileset_material` (from `RegisterTilesetMaterialExt`) adds the
`MaterialPlugin` and the systems that attach materials. The first registration
embeds the default shaders, so custom materials can reuse the default prepass.
Registering after `TilesetPlugin`, or registering a name twice, panics.

### 5. Use it in a tileset

```ron
Tileset(
    name: "Custom",
    size: 16,
    material: "custom",
    tiles: [(name: "rainbow", texture: "<texture:rainbow:rainbow/white>")],
)
```

Each tileset gets **its own** material instance, stored as the labelled
sub-asset `material`. To animate uniforms, update every instance, for example
by iterating over `Assets<CustomMaterial>`.

## Rendering your own meshes with a tileset

`TerrainMesh` (in `bones_cubed::common::mesh`) builds meshes with the terrain
vertex layout. Add quads or triangles, convert the result into a `Mesh`, and
spawn it with `UseTileset(handle)`. The material is attached automatically,
and updated if the handle changes.
