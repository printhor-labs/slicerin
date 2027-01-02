//! What the user works on, and its history.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{Repairs, Solid, SolidError, Tolerance};

use crate::error::OperationError;
use crate::placement::Placement;
use crate::recipe::{Materials, ModelReference, Recipe};
use crate::settings::Settings;
use crate::sheet::Outlines;

/// Identifies an object of a document. It never changes and is never used again for
/// another one.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct ObjectId(pub u32);

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A part and where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Object {
    /// Its name for the user.
    pub title: String,
    pub origin: Origin,
    pub solid: Solid,
    pub repairs: Repairs,
    pub turned: Turned,
    /// The exact lines, if it is a drawing that was not changed.
    pub outlines: Option<Arc<Outlines>>,
}

/// The latest forms of an object that is scaled or turned, because one operation needs them several
/// times. They follow from the rest, so they do not count when objects are compared, and a copy,
/// which may get another solid, starts without them.
#[derive(Debug, Default)]
pub struct Turned(Mutex<Vec<(Placement, Arc<Solid>)>>);

impl Clone for Turned {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Turned {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The solid of an object as it stands on the bed.
#[derive(Debug)]
pub enum Standing<'a> {
    /// It is neither scaled nor turned.
    Original(&'a Solid),
    Turned(Arc<Solid>),
}

impl Deref for Standing<'_> {
    type Target = Solid;
    fn deref(&self) -> &Solid {
        match self {
            Self::Original(solid) => solid,
            Self::Turned(solid) => solid,
        }
    }
}

/// Where a part came from.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    /// An object of a file, as it is there.
    File(ModelReference),
    /// Made here.
    Recipe {
        recipe: Recipe,
        /// What the recipe uses from files.
        materials: Materials,
    },
}

impl Object {
    /// The place in its file, if it was not changed.
    pub fn model(&self) -> Option<&ModelReference> {
        match &self.origin {
            Origin::File(model) => Some(model),
            Origin::Recipe { .. } => None,
        }
    }
}

/// The form of an object, to find out whether it changed. Moving the object does not change it.
#[derive(Debug, Clone)]
pub struct Form(pub(crate) Arc<Object>);

impl PartialEq for Form {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// An object of a document. The part is shared, so moving it is cheap.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub object: Arc<Object>,
    pub placement: Placement,
    /// A point on each overhang that gets supports, in the coordinates of the recipe. `None` leaves it to the settings.
    /// Points that are on no overhang, because the object was turned or changed, do nothing.
    pub supports: Option<Vec<[f64; 3]>>,
}

impl Placed {
    /// The part, scaled and turned.
    pub fn solid(&self, tolerance: &Tolerance) -> Result<Standing<'_>, SolidError> {
        /// How many forms of an object are kept: the current one and that before it.
        const KEPT: usize = 2;
        let solid = &self.object.solid;
        // Where it stands does not matter.
        let key = Placement {
            offset_mm: [0.0; 2],
            ..self.placement
        };
        let forms = || {
            self.object
                .turned
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let known = forms().iter().find(|(other, _)| *other == key).cloned();
        if let Some((_, known)) = known {
            return Ok(Standing::Turned(known));
        }
        let Some(turned) = self.placement.apply(solid, tolerance)? else {
            return Ok(Standing::Original(solid));
        };
        let turned = Arc::new(turned);
        let mut forms = forms();
        forms.truncate(KEPT - 1);
        forms.insert(0, (key, Arc::clone(&turned)));
        Ok(Standing::Turned(turned))
    }
}

impl From<Object> for Placed {
    fn from(object: Object) -> Self {
        Self {
            object: Arc::new(object),
            placement: Placement::default(),
            supports: None,
        }
    }
}

/// The objects and settings at some moment. It is cheap to copy, because objects are
/// shared.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub objects: BTreeMap<ObjectId, Placed>,
    pub settings: Settings,
    /// The identifier of the next object.
    pub next: ObjectId,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            objects: BTreeMap::new(),
            settings: Settings::default(),
            next: ObjectId(1),
        }
    }
}

/// A change of a document. Applied to the same document, it always gives the same result.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Add {
        objects: Vec<Placed>,
        /// The object that leaves the document at the same time.
        replaces: Option<ObjectId>,
    },
    Remove(ObjectId),
    /// Puts one object in the place of several.
    Combine {
        objects: Vec<ObjectId>,
        result: Placed,
    },
    /// Gives an object another form or name, in the same place.
    Reshape(ObjectId, Arc<Object>),
    Place(Vec<(ObjectId, Placement)>),
    /// Chooses the overhangs that get supports.
    Support(ObjectId, Option<Vec<[f64; 3]>>),
    ChangeSettings(Box<Settings>),
}

impl Document {
    pub fn object(&self, id: ObjectId) -> Result<&Placed, OperationError> {
        let object = self.objects.get(&id);
        object.ok_or_else(|| OperationError::NoSuchObject {
            object: id,
            existing: self.objects.keys().copied().collect(),
        })
    }

    fn after(&self, command: &Command) -> Result<Self, OperationError> {
        let mut document = self.clone();
        match command {
            Command::Add { objects, replaces } => {
                if let Some(id) = replaces {
                    self.object(*id)?;
                    document.objects.remove(id);
                }
                for object in objects {
                    let id = document.next;
                    let next = id.0.checked_add(1);
                    document.next = ObjectId(next.ok_or(OperationError::TooManyObjects)?);
                    document.objects.insert(id, object.clone());
                }
            }
            Command::Remove(id) => {
                self.object(*id)?;
                document.objects.remove(id);
            }
            Command::Combine { objects, result } => {
                for id in objects {
                    self.object(*id)?;
                    document.objects.remove(id);
                }
                let (objects, replaces) = (vec![result.clone()], None);
                return document.after(&Command::Add { objects, replaces });
            }
            Command::Reshape(id, object) => {
                let mut placed = self.object(*id)?.clone();
                placed.object = Arc::clone(object);
                document.objects.insert(*id, placed);
            }
            Command::Place(placements) => {
                for (id, placement) in placements {
                    placement.validate().map_err(OperationError::Settings)?;
                    let mut placed = self.object(*id)?.clone();
                    placed.placement = *placement;
                    document.objects.insert(*id, placed);
                }
            }
            Command::Support(id, chosen) => {
                let mut placed = self.object(*id)?.clone();
                placed.supports.clone_from(chosen);
                document.objects.insert(*id, placed);
            }
            Command::ChangeSettings(settings) => {
                settings.validate().map_err(OperationError::Settings)?;
                document.settings.clone_from(settings);
            }
        }
        Ok(document)
    }
}

/// A document with the commands that made it.
///
/// Undoing goes back to the document before the last command, and redoing applies the
/// command again.
///
/// # References
///
/// - [Command pattern](https://en.wikipedia.org/wiki/Command_pattern)
/// - [Undo](https://en.wikipedia.org/wiki/Undo)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct History {
    current: Document,
    /// Each command with the document before it.
    done: Vec<(Command, Document)>,
    /// The next command to redo is the last one.
    undone: Vec<Command>,
}

impl History {
    /// Starts with a document that cannot be undone.
    pub fn new(document: Document) -> Self {
        Self {
            current: document,
            ..Self::default()
        }
    }

    pub fn current(&self) -> &Document {
        &self.current
    }

    /// Applies a command. If it fails, nothing changes.
    pub fn apply(&mut self, command: Command) -> Result<(), OperationError> {
        self.step(command)?;
        self.undone.clear();
        Ok(())
    }

    pub fn undo(&mut self) -> Result<(), OperationError> {
        let (command, before) = self.done.pop().ok_or(OperationError::NothingToUndo)?;
        self.current = before;
        self.undone.push(command);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), OperationError> {
        let command = self.undone.pop().ok_or(OperationError::NothingToRedo)?;
        self.step(command)
    }

    /// How many changes can be undone and redone.
    pub fn depth(&self) -> (usize, usize) {
        (self.done.len(), self.undone.len())
    }

    fn step(&mut self, command: Command) -> Result<(), OperationError> {
        let after = self.current.after(&command)?;
        let before = std::mem::replace(&mut self.current, after);
        self.done.push((command, before));
        Ok(())
    }
}
