//! Scenes: meshes plus the skeletons they are skinned to. The unit of I/O.

use crate::anim::Action;
use crate::mesh::{Mesh, ValidationError};
use crate::shape_keys::ShapeKey;
use crate::skin::{Skeleton, SkeletonError};
use std::fmt;

/// A named mesh, optionally bound to one of the scene's skeletons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Object {
    /// Object name (glTF node/mesh name).
    pub name: String,
    /// Geometry, attributes and (if skinned) weights.
    pub mesh: Mesh,
    /// Index into [`Scene::skeletons`] the mesh's bone indices refer to.
    pub skeleton: Option<usize>,
    /// Shape keys (glTF morph targets), in order; their offsets are vertex
    /// layers of `mesh` (see [`crate::shape_keys`]).
    pub shape_keys: Vec<ShapeKey>,
}

/// A collection of objects and skeletons. Several objects (a body and its
/// garment shells) may share one skeleton.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// Objects in order.
    pub objects: Vec<Object>,
    /// Skeletons referenced by objects.
    pub skeletons: Vec<Skeleton>,
    /// Animation clips (glTF animations) over the objects, skeletons and
    /// shape keys above.
    pub actions: Vec<Action>,
}

/// A scene-level consistency problem.
#[derive(Clone, Debug, PartialEq)]
pub enum SceneError {
    /// An object's mesh failed [`Mesh::validate`].
    Mesh {
        /// Object index.
        object: usize,
        /// The mesh errors.
        errors: Vec<ValidationError>,
    },
    /// A skeleton failed [`Skeleton::validate`].
    Skeleton {
        /// Skeleton index.
        skeleton: usize,
        /// The error.
        error: SkeletonError,
    },
    /// An object references a skeleton that does not exist.
    MissingSkeleton {
        /// Object index.
        object: usize,
    },
    /// A skinned mesh has no skeleton, or a weight references a bone the skeleton lacks.
    BoneOutOfRange {
        /// Object index.
        object: usize,
        /// Vertex slot.
        vertex: usize,
        /// Bone index.
        bone: u16,
    },
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for SceneError {}

impl Scene {
    /// Empty scene.
    pub fn new() -> Self {
        Scene::default()
    }

    /// Scene with one unskinned object.
    pub fn from_mesh(name: &str, mesh: Mesh) -> Self {
        Scene {
            objects: vec![Object {
                name: name.to_string(),
                mesh,
                skeleton: None,
                shape_keys: Vec::new(),
            }],
            skeletons: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// Adds a skeleton and returns its index.
    pub fn add_skeleton(&mut self, s: Skeleton) -> usize {
        self.skeletons.push(s);
        self.skeletons.len() - 1
    }

    /// Adds an object and returns its index.
    pub fn add_object(&mut self, name: &str, mesh: Mesh, skeleton: Option<usize>) -> usize {
        self.objects.push(Object {
            name: name.to_string(),
            mesh,
            skeleton,
            shape_keys: Vec::new(),
        });
        self.objects.len() - 1
    }

    /// Validates every mesh and skeleton, and that every bone index used by a
    /// live vertex exists in the object's skeleton.
    pub fn validate(&self) -> Result<(), SceneError> {
        for (i, s) in self.skeletons.iter().enumerate() {
            s.validate()
                .map_err(|error| SceneError::Skeleton { skeleton: i, error })?;
        }
        for (i, o) in self.objects.iter().enumerate() {
            o.mesh
                .validate()
                .map_err(|errors| SceneError::Mesh { object: i, errors })?;
            let nb = match o.skeleton {
                Some(s) => self
                    .skeletons
                    .get(s)
                    .ok_or(SceneError::MissingSkeleton { object: i })?
                    .len(),
                None => 0,
            };
            if let Some(w) = o.mesh.skin_weights() {
                for v in o.mesh.vertices() {
                    if let Some(x) = w.get(v.index()).iter().find(|x| x.bone as usize >= nb) {
                        return Err(SceneError::BoneOutOfRange {
                            object: i,
                            vertex: v.index(),
                            bone: x.bone,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}
