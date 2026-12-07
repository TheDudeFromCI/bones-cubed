# AGENTS.md

Guidance for coding agents working in this repository. Most of it covers
writing and editing documentation.

## Project at a glance

- Bones³ (`bones-cubed`) is a voxel framework for **Bevy 0.20**, written in
  Rust **edition 2024**.
- It is a Cargo workspace. `src/lib.rs` re-exports the crates in `crates/`
  (`common`, `tileset`, `block`, `world`, `blockbench`, `actor`) and defines
  `BonesCubedPlugin`.
- Sample assets are in `assets/`, runnable examples in `examples/`,
  integration tests in `tests/`.

Commands:

```sh
cargo build --workspace
cargo test --workspace
cargo run --example <name>        # block, chunk, chunk_updates, block_placing, rainbow_shader, actors
cargo +nightly fmt --all          # rustfmt.toml uses unstable options
cargo doc --workspace --no-deps   # check rustdoc links
```

## Where documentation lives

| Location | Purpose |
| -------- | ------- |
| `README.md` | Short pitch, install, feature list, quick start, table of the guides. Keep it short. |
| `docs/getting-started.md` | First-run tutorial: dependency, plugin, first assets, first chunk. |
| `docs/assets.md` | **Reference** for every asset file format (`.tiles`, `.block`, `.actor`, `.bbmodel`). |
| `docs/worlds-and-chunks.md` | Positions, `BWorld`/`BChunk`, editing, remeshing, `BlockList`, picking, gizmos. |
| `docs/actors.md` | `ActorInstance`, `ActorAnimation`, `ActorAppearance`, the standalone Blockbench crate. |
| `docs/custom-materials.md` | How to write a `TilesetMaterial` and its shader. |
| `docs/architecture.md` | Crate graph, plugins, system sets, data flow, **known limitations**. |
| `docs/editor.md` | The world editor: options, panels, tools, shortcuts, schematic documents. |
| `docs/contributing.md` | Build, examples table, tests, formatting, repository layout. |
| `docs/images/` | Images used by the docs (for example `logo.png`). |
| `///` and `//!` comments | API-level docs. Rustdoc is the source of truth for signatures. |

Add a guide to `docs/` only when its topic does not fit an existing one. When
you add one, link it in the README's **Documentation** table.

## Rules for writing docs

1. **Verify every claim against the source before you write it.** Read the
   code, not only its doc comments, because some comments are out of date.
   Check field names, defaults, required vs optional, panics, and the order of
   systems. If you cannot verify something, leave it out. Do not guess.
2. **Use real paths for types.** Write import paths as users would type them,
   through the top-level crate (`bones_cubed::world::param::BChunkWriter`),
   not `bones_cubed_world::...`. Exception: the standalone Blockbench section.
3. **Base examples on `examples/` and `assets/`.** Copy patterns from working
   code. Asset snippets must match the RON layout in `crates/*/src/filelayout.rs`.
4. **Document limits plainly.** Unimplemented features (`todo!`), panics and
   surprising behaviour (for example, a duplicate chunk despawning the old one)
   belong in the relevant guide and in `docs/architecture.md` → *Known
   limitations*.
5. **Do not overclaim.** Do not list a feature (hot reloading, serialisation,
   a platform) unless the code or `Cargo.toml` features confirm it.
6. **Keep the conventions consistent:**
   - Write the name as **Bones³** in prose and `bones-cubed` / `bones_cubed`
     in code.
   - Directions: +Y up/top, +Z north, −Z south, +X east, −X west.
   - A chunk is 16×16×16 blocks. 16 Blockbench units = 1 world unit.
   - Put asset paths in code spans. They are relative to the file that
     contains them, not to `assets/`.
7. **Style.** Use GitHub-flavoured Markdown, sentence-case `##` headings, and
   tables for field/option references. Code blocks need language tags
   (`rust`, `ron`, `toml`, `sh`, `text`). Wrap prose at about 80 columns. Link
   between guides with relative links (`[Actors](actors.md)`). Prefer short
   examples that would compile over pseudo-code. Mark unavoidable elisions
   with `// ...`.

## Keeping docs in sync with code

When you change code, update the matching docs **in the same change**:

| If you change... | Update |
| ---------------- | ------ |
| A `filelayout.rs` struct, an asset loader, or an asset extension | `docs/assets.md`. Also the sample files in `assets/` if they use the changed field. |
| A plugin's `build`, a `SystemSet` enum, or system ordering | `docs/architecture.md` (Plugins, System sets). Also the *System sets* section of the matching guide. |
| Public components, resources or system params in `world` | `docs/worlds-and-chunks.md` |
| Anything public in `actor` or `blockbench` | `docs/actors.md` |
| `TilesetMaterial`, the vertex layout, `ATTRIBUTE_UV_LAYER` or the shaders | `docs/custom-materials.md`, and `examples/rainbow_shader.rs` if it is affected |
| Cargo features | `docs/getting-started.md` (features table), the README if relevant |
| Examples (added, renamed, or controls changed) | `docs/contributing.md` examples table and the README example list |
| Bevy version | README *Version Support* table, `docs/getting-started.md`, `docs/contributing.md` |
| A limitation that was fixed | Remove it from `docs/architecture.md` and any guide that mentions it |

Before you finish a docs change, run this checklist:

- [ ] Every type, method, field and file path you mention exists. Check with
      `grep`/`rg`.
- [ ] Every relative link points to an existing file and heading.
- [ ] Code snippets use the current API, and their imports are correct.
- [ ] The README docs table and the examples lists are still complete.
- [ ] `cargo doc --workspace --no-deps` shows no new warnings if you edited
      rustdoc comments.

## Things not to do

- Do not reformat or rewrite guides you were not asked to touch.
- Do not invent version numbers, crates.io availability, roadmap dates or
  benchmark numbers. Bones³ is **not** on crates.io. It is installed from git.
- Do not document private (`pub(crate)`, `pub(super)`) items as public API.
  Mention them only in `docs/architecture.md` to explain data flow.
- Do not edit generated or vendored content (`target/`, `Cargo.lock`) as part
  of a docs change.
