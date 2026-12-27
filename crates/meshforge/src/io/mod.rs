//! Import/export. Everything works on in-memory bytes; the library never
//! touches the filesystem.
//!
//! UV convention: meshforge stores UVs in the glTF convention (origin top-left,
//! v grows downwards). The OBJ importer flips v on the way in. STL carries no
//! UVs.

#[cfg(feature = "gltf")]
pub(crate) mod base64;
#[cfg(feature = "gltf")]
pub mod gltf;
pub mod image;
#[cfg(feature = "gltf")]
mod meshopt;
pub mod obj;
mod obj_write;
pub mod part;
pub mod ply;
#[cfg(feature = "png")]
pub mod png;
pub mod png_encode;
pub mod stl;
pub mod threemf;
