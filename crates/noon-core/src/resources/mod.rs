//! Immutable audio, geometry, font, image and text resources and their versioned storage.
//!
//! Semantic authoring and compiled snapshots share these resource contracts.
//! Lookup and atomic replacement operate on resource handles; they do not own
//! scene identity, reactive evaluation, execution state or GPU residency.

mod audio;
pub use audio::*;

mod font;
pub use font::*;

mod geometry;
pub use geometry::*;

mod image;
pub use image::*;

mod mesh;
mod mesh_morph;
pub use mesh::*;
pub use mesh_morph::*;

mod lookup;
pub use lookup::*;

mod matching_shape;
pub use matching_shape::*;

mod matching_shape_correspondence;
pub use matching_shape_correspondence::*;

mod mutation;
pub use mutation::*;

mod numeric_text;
pub use numeric_text::*;

mod text;
pub use text::*;

mod text_parts;
pub use text_parts::*;

mod transaction;
pub use transaction::*;

mod shader;
pub use shader::*;
