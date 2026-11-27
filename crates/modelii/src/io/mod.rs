//! Import/export. Everything works on in-memory bytes; the library never
//! touches the filesystem.
//!
//! UV convention: modelii stores UVs in the glTF convention (origin top-left,
//! v grows downwards). The OBJ importer flips v on the way in.

pub mod obj;
