//! Fill new chunks when a world grows.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_common::{ContentId, ContentKind};

use crate::chunk::BChunk;
use crate::pack::ContentRegistry;
use crate::pos::LocalPos;

/// Fills chunks that a world creates because they do not exist yet.
///
/// A generator is saved with its world as the `bones3.generator` setting (its
/// [`kind`](Self::kind)) and one `bones3.generator.<key>` setting per
/// [parameter](Self::parameters). When the world opens again, the factory
/// registered under that kind in [`WorldGenerators`] rebuilds it from those
/// parameters.
pub trait WorldGenerator: Send + Sync + 'static {
    /// The name this generator is registered under in [`WorldGenerators`].
    fn kind(&self) -> &str;

    /// The parameters that rebuild this generator, saved with the world.
    fn parameters(&self) -> BTreeMap<String, String>;

    /// Fills a new chunk. The chunk starts filled with air, and is spawned
    /// after this returns, so blocks can be set with
    /// [`BChunk::set_block_unchecked`].
    fn generate(&self, chunk: &mut BChunk);
}

/// Rebuilds a generator from its saved parameters.
pub type GeneratorFactory = fn(
    &BTreeMap<String, String>,
    &ContentRegistry,
) -> Result<Arc<dyn WorldGenerator>, GeneratorError>;

/// Why a generator could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GeneratorError {
    #[error("no world generator is registered as {0:?}")]
    Unknown(String),
    #[error("missing generator parameter {0:?}")]
    Missing(&'static str),
    #[error("invalid generator parameter {name:?}: {message}")]
    Invalid { name: &'static str, message: String },
}

/// The generator factories a world can be reopened with, by kind. The world
/// plugin registers [`FlatGenerator`] as `flat`.
#[derive(Resource)]
pub struct WorldGenerators {
    factories: HashMap<String, GeneratorFactory>,
}

impl Default for WorldGenerators {
    fn default() -> Self {
        let mut generators = Self {
            factories: HashMap::new(),
        };
        generators.register(FlatGenerator::KIND, FlatGenerator::from_parameters);
        generators
    }
}

impl WorldGenerators {
    /// Registers a factory, replacing any registered under the same kind.
    pub fn register(&mut self, kind: impl Into<String>, factory: GeneratorFactory) {
        self.factories.insert(kind.into(), factory);
    }

    /// Builds the generator registered as `kind` from saved parameters.
    pub fn build(
        &self,
        kind: &str,
        parameters: &BTreeMap<String, String>,
        registry: &ContentRegistry,
    ) -> Result<Arc<dyn WorldGenerator>, GeneratorError> {
        let factory = self
            .factories
            .get(kind)
            .ok_or_else(|| GeneratorError::Unknown(kind.to_owned()))?;
        factory(parameters, registry)
    }
}

/// Fills every block with `0 <= y < height` with one block type and leaves
/// the rest as air.
///
/// Saved as `bones3.generator = flat` with the parameters `block` (a content
/// ID) and `height` (layers of blocks, from `y = 0` up).
pub struct FlatGenerator {
    block: Handle<Block>,
    block_id: ContentId,
    height: u32,
}

impl FlatGenerator {
    pub const KIND: &str = "flat";

    /// Creates a flat generator. The block must come from a loaded pack, so
    /// it can be saved by content ID.
    pub fn new(
        registry: &ContentRegistry,
        block: Handle<Block>,
        height: u32,
    ) -> Result<Self, GeneratorError> {
        let block_id = registry
            .id(&block)
            .ok_or_else(|| GeneratorError::Invalid {
                name: "block",
                message: "the block is not listed in a loaded pack".into(),
            })?
            .clone();
        Ok(Self {
            block,
            block_id,
            height,
        })
    }

    /// The block that fills the floor.
    pub fn block(&self) -> &Handle<Block> {
        &self.block
    }

    /// Layers of blocks, from `y = 0` up.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Rebuilds a flat generator from its `block` and `height` parameters.
    pub fn from_parameters(
        parameters: &BTreeMap<String, String>,
        registry: &ContentRegistry,
    ) -> Result<Arc<dyn WorldGenerator>, GeneratorError> {
        let get = |name: &'static str| {
            parameters
                .get(name)
                .map(String::as_str)
                .ok_or(GeneratorError::Missing(name))
        };
        let invalid = |name, message: String| GeneratorError::Invalid { name, message };
        let block_id: ContentId = get("block")?
            .parse()
            .map_err(|error| invalid("block", format!("{error}")))?;
        if block_id.kind() != ContentKind::Block {
            return Err(invalid("block", format!("{block_id} is not a block")));
        }
        let block = registry
            .handle(&block_id)
            .and_then(|handle| handle.clone().try_typed::<Block>().ok())
            .ok_or_else(|| invalid("block", format!("no loaded pack provides {block_id}")))?;
        let height = get("height")?
            .trim()
            .parse()
            .map_err(|_| invalid("height", "expected a whole number of layers".into()))?;
        Ok(Arc::new(Self {
            block,
            block_id,
            height,
        }))
    }
}

impl WorldGenerator for FlatGenerator {
    fn kind(&self) -> &str {
        Self::KIND
    }

    fn parameters(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("block".to_owned(), self.block_id.to_string()),
            ("height".to_owned(), self.height.to_string()),
        ])
    }

    fn generate(&self, chunk: &mut BChunk) {
        let bottom = i64::from(chunk.pos().y) * 16;
        for y in 0 .. 16 {
            let world_y = bottom + y;
            if world_y < 0 || world_y >= i64::from(self.height) {
                continue;
            }
            for z in 0 .. 16 {
                for x in 0 .. 16 {
                    chunk.set_block_unchecked(LocalPos::new(x, y as i32, z), &self.block);
                }
            }
        }
    }
}
