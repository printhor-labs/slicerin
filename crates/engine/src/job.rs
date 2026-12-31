//! Jobs that can be repeated.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::document::{ObjectId, Origin, Placed};
use crate::placement::Placement;
use crate::recipe::{FileReference, ModelReference, Recipe};
use crate::settings::Settings;

/// Everything needed to repeat a job, except for the files of models, which are only referred to.
///
/// The same job with the same models gives the same G-code on every platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobFile {
    /// Version of the format.
    pub version: u32,
    /// The objects, in order.
    pub objects: Vec<JobObject>,
    /// The settings.
    #[serde(default)]
    pub settings: Settings,
}

/// An object of a job: either one of a file, or one with a recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobObject {
    /// Its identifier.
    pub id: ObjectId,
    /// Name of its file, without folders. If it has a recipe, its own name.
    pub name: String,
    /// Its own name, if it is not that of its file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Position of the object in its file, counted from zero.
    #[serde(default, skip_serializing_if = "is_default")]
    pub item: u32,
    /// Size of the file, in bytes.
    #[serde(default, skip_serializing_if = "is_default")]
    pub size: u64,
    /// FNV-1a hash of the file, with 16 hexadecimal digits. It finds mistakes, but gives no
    /// protection against someone who changes the file on purpose.
    #[serde(default, skip_serializing_if = "is_default")]
    pub checksum: String,
    /// How it is made. Then there is no file, except for those that the recipe names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Recipe>,
    /// Where it stands. By default in the middle of the bed, as in its file.
    #[serde(default, skip_serializing_if = "is_default")]
    pub placement: Placement,
    /// A point on each overhang that gets supports, in the coordinates of its recipe or file, in mm. Without it, the setting
    /// `supports` decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports: Option<Vec<[f64; 3]>>,
}

impl JobFile {
    /// The version that this program reads and writes.
    pub const VERSION: u32 = 1;

    /// Each different file that the job needs, in order. [`OpenJob`](crate::OpenJob) needs their
    /// content, so a file with several objects is only given once.
    pub fn files(&self) -> Vec<FileReference> {
        let mut files: Vec<FileReference> = Vec::new();
        let mut add = |file: FileReference| {
            if !files.contains(&file) {
                files.push(file);
            }
        };
        for object in &self.objects {
            match &object.recipe {
                None => add(object.model().file),
                Some(recipe) => {
                    recipe.for_each_model(&mut |model| add(model.file.clone()));
                    recipe.for_each_cloud(&mut |file| add(file.clone()));
                }
            }
        }
        files
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

impl JobObject {
    /// The object in its file.
    pub(crate) fn model(&self) -> ModelReference {
        ModelReference {
            file: FileReference {
                name: self.name.clone(),
                size: self.size,
                checksum: self.checksum.clone(),
            },
            item: self.item,
        }
    }

    pub(crate) fn new(id: ObjectId, placed: &Placed) -> Self {
        let (model, recipe) = match &placed.object.origin {
            Origin::File(model) => (model.clone(), None),
            Origin::Recipe { recipe, .. } => {
                let file = FileReference {
                    name: placed.object.title.clone(),
                    size: 0,
                    checksum: String::new(),
                };
                (ModelReference { file, item: 0 }, Some(recipe.clone()))
            }
        };
        Self {
            id,
            title: Some(&placed.object.title)
                .filter(|title| **title != model.file.name)
                .cloned(),
            name: model.file.name,
            item: model.item,
            size: model.file.size,
            checksum: model.file.checksum,
            recipe,
            placement: placed.placement,
            supports: placed.supports.clone(),
        }
    }
}

/// A number that is almost certainly different for different files.
///
/// It only has to detect that a file changed by accident, so a cryptographic hash is not
/// needed. This one takes four lines and gives the same result everywhere.
///
/// # References
///
/// - [Fowler–Noll–Vo hash function](https://en.wikipedia.org/wiki/Fowler%E2%80%93Noll%E2%80%93Vo_hash_function#FNV-1a_hash)
pub fn checksum(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let step = |hash: u64, byte: &u8| (hash ^ u64::from(*byte)).wrapping_mul(PRIME);
    bytes.iter().fold(OFFSET, step)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn known_checksums() {
        assert_eq!(checksum(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(checksum(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(checksum(b"foobar"), 0x8594_4171_f739_67e8);
    }
}
