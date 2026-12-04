//! Shared asset helpers and terrain mesh types for Bones Cubed.

pub mod asset;
#[cfg(feature = "render")]
pub mod mesh;

mod content;
pub use content::{ContentId, ContentIdError, ContentKind};
