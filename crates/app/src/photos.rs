//! The photos of an object, while they are collected.
//!
//! Each photo is looked at in the background, one after another, and compared with those that are
//! there. While the camera is on, its picture is looked at too, and a photo is taken when it would
//! be a good one.

use std::sync::Arc;

use slicerin_engine::{
    CheckedPhoto, JobFile, PhotoCheck, PhotoHint, PhotoLook, PhotoPlace, SmallPicture,
};

use crate::host::{Frame, OpenedFile};
use crate::job::{Job, JobEvent, Looked, RunId, Task};

/// The runs for photos have numbers from here on, so that they are never those of the studio.
const FIRST_RUN: RunId = 1 << 31;

/// How far the camera may turn around the object between two looks if it is held still, in degrees.
const STILL: f64 = 2.5;

/// The photos of an object that is not calculated yet.
#[derive(Debug)]
pub struct Photos {
    shots: Vec<Shot>,
    /// The photos that were looked at, which are the first ones of the list.
    check: PhotoCheck,
    /// What is being looked at.
    busy: Option<Busy>,
    runs: RunId,
    /// Changes when a photo is taken away, because an answer may be about the old list.
    version: u32,
    film: Option<Film>,
}

/// A photo.
#[derive(Debug, Clone)]
pub struct Shot {
    /// Tells it from the others, also if they change their places.
    pub id: u32,
    /// Its file.
    pub file: OpenedFile,
    /// A small picture of it, when it was looked at.
    pub small: Option<Arc<SmallPicture>>,
    look: Option<PhotoLook>,
    /// It comes from the camera of the page, so nobody has seen it yet.
    is_filmed: bool,
}

#[derive(Debug, Clone, Copy)]
struct Busy {
    run: RunId,
    version: u32,
    is_frame: bool,
}

/// The camera of the page.
#[derive(Debug, Clone, Default)]
struct Film {
    /// Whether good photos are taken without pressing anything.
    is_automatic: bool,
    /// What it showed at the last look.
    now: Option<CheckedPhoto>,
    hint: Option<PhotoHint>,
    is_wanted: bool,
    /// The host is taking a photo.
    is_shooting: bool,
}

impl Default for Photos {
    fn default() -> Self {
        Self {
            shots: Vec::new(),
            check: PhotoCheck::default(),
            busy: None,
            runs: FIRST_RUN,
            version: 0,
            film: None,
        }
    }
}

impl Photos {
    /// All of them, in the order in which they were added.
    pub fn shots(&self) -> &[Shot] {
        &self.shots
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.shots.is_empty()
    }

    /// Their number.
    pub fn len(&self) -> usize {
        self.shots.len()
    }

    /// Their files.
    pub fn files(&self) -> Vec<OpenedFile> {
        self.shots.iter().map(|shot| shot.file.clone()).collect()
    }

    /// What is known about them. The last ones may be missing.
    pub fn check(&self) -> &PhotoCheck {
        &self.check
    }

    /// What is known about one of them.
    pub fn checked(&self, index: usize) -> Option<&CheckedPhoto> {
        self.check.photos.get(index)
    }

    /// How many cannot be used.
    pub fn bad(&self) -> usize {
        self.check.photos.len() - self.check.good
    }

    /// Adds a photo, unless it is there already.
    pub fn add(&mut self, mut file: OpenedFile, is_filmed: bool) {
        if let Some(film) = self.film.as_mut().filter(|_| is_filmed) {
            film.is_shooting = false;
        }
        let mut others = self.shots.iter().map(|shot| &shot.file);
        if others.any(|other| other.content == file.content) {
            return;
        }
        // Phones call each new photo the same, but a job needs different names.
        let is_taken = |name: &str| self.shots.iter().any(|other| other.file.name == name);
        if is_taken(&file.name) {
            let (base, end) = file.name.rsplit_once('.').unwrap_or((&file.name, "jpg"));
            let mut names = (2..).map(|number| format!("{base}-{number}.{end}"));
            if let Some(name) = names.find(|name| !is_taken(name)) {
                file.name = name;
            }
        }
        self.runs += 1;
        self.shots.push(Shot {
            id: self.runs,
            file,
            small: None,
            look: None,
            is_filmed,
        });
    }

    /// Takes a photo away.
    pub fn discard(&mut self, id: u32) {
        let Some(index) = self.shots.iter().position(|shot| shot.id == id) else {
            return;
        };
        self.shots.remove(index);
        self.check = self.check.without(index);
        self.version += 1;
    }

    /// Takes away all that cannot be used.
    pub fn discard_bad(&mut self) {
        let photos = self.shots.iter().zip(&self.check.photos);
        let bad = photos.filter(|(_, checked)| !checked.verdict.is_usable());
        let bad: Vec<u32> = bad.map(|(shot, _)| shot.id).collect();
        for id in bad {
            self.discard(id);
        }
    }

    /// Takes all of them away.
    pub fn clear(&mut self) {
        self.shots.clear();
        self.check = PhotoCheck::default();
        self.version += 1;
    }

    /// Whether the camera is on.
    pub fn is_filming(&self) -> bool {
        self.film.is_some()
    }

    /// The camera goes on or off.
    pub fn film(&mut self, is_on: bool) {
        self.film = is_on.then(|| Film {
            is_automatic: true,
            ..Film::default()
        });
    }

    /// Whether good photos are taken without pressing anything.
    pub fn is_automatic(&self) -> bool {
        self.film.as_ref().is_some_and(|film| film.is_automatic)
    }

    /// Changes [`is_automatic`](Self::is_automatic).
    pub fn set_automatic(&mut self, is_automatic: bool) {
        if let Some(film) = &mut self.film {
            film.is_automatic = is_automatic;
        }
    }

    /// What to do with the camera now.
    pub fn hint(&self) -> Option<PhotoHint> {
        self.film.as_ref()?.hint
    }

    /// Where the camera is, or the last photo.
    pub fn here(&self) -> Option<PhotoPlace> {
        let film = self.film.as_ref().and_then(|film| film.now.as_ref());
        let photos = film.into_iter().chain(self.check.photos.iter().rev());
        photos.filter_map(|photo| photo.place).next()
    }

    /// Someone presses the button of the camera.
    pub fn shoot(&mut self) {
        if let Some(film) = &mut self.film {
            film.is_wanted = true;
        }
    }

    /// Whether the host should take a photo now. It is told only once.
    pub fn take_wish(&mut self) -> bool {
        let Some(film) = &mut self.film else {
            return false;
        };
        let is_wanted = std::mem::take(&mut film.is_wanted) && !film.is_shooting;
        film.is_shooting |= is_wanted;
        is_wanted
    }

    /// Whether something is still to be looked at.
    pub fn is_looking(&self) -> bool {
        self.check.photos.len() < self.shots.len()
    }

    /// The next photo to look at, for the background.
    pub fn next_job(&mut self) -> Option<Job> {
        if self.busy.is_some() {
            return None;
        }
        let shot = self.shots.get(self.check.photos.len())?;
        let content = Arc::clone(&shot.file.content);
        let looks = self.shots.iter().take(self.check.photos.len());
        let known = looks
            .filter_map(|shot| Some((shot.file.name.clone(), shot.look.clone()?)))
            .collect();
        let name = shot.file.name.clone();
        Some(self.begin(Task::Look { name, known }, content, false))
    }

    /// Whether the background has time to look at the picture of the camera.
    pub fn wants_frame(&self) -> bool {
        let is_shooting = self.film.as_ref().is_none_or(|film| film.is_shooting);
        !is_shooting && self.busy.is_none() && !self.is_looking()
    }

    /// Looks at the picture of the camera.
    pub fn look_at(&mut self, frame: &Frame) -> Job {
        // The usual weights, as whole numbers: https://en.wikipedia.org/wiki/Luma_(video)
        let (pixels, _) = frame.rgba.as_chunks::<4>();
        let brightness = pixels.iter().map(|[red, green, blue, _]| {
            let sum = 77 * u32::from(*red) + 150 * u32::from(*green) + 29 * u32::from(*blue);
            (sum >> 8) as u8
        });
        let task = Task::Glance {
            width: frame.width,
            height: frame.height,
        };
        self.begin(task, brightness.collect(), true)
    }

    fn begin(&mut self, task: Task, content: Arc<[u8]>, is_frame: bool) -> Job {
        self.runs += 1;
        self.busy = Some(Busy {
            run: self.runs,
            version: self.version,
            is_frame,
        });
        Job {
            run: self.runs,
            file: JobFile {
                version: JobFile::VERSION,
                objects: Vec::new(),
                settings: Default::default(),
            },
            models: vec![content],
            surfaces: Vec::new(),
            task,
        }
    }

    /// Whether a run is one of those for photos.
    pub fn is_run(&self, run: RunId) -> bool {
        run > FIRST_RUN
    }

    /// Takes what a run for a photo says. Returns something that the user should know.
    pub fn hear(&mut self, run: RunId, event: JobEvent) -> Option<String> {
        let busy = self.busy.filter(|busy| busy.run == run)?;
        let looked = match event {
            JobEvent::Progress(_) => return None,
            JobEvent::Answered(answer) => serde_json::from_value::<Looked>(answer).ok(),
            _ => None,
        };
        self.busy = None;
        if busy.is_frame {
            self.see(looked?.check.photos.pop());
            return None;
        }
        if busy.version != self.version {
            return None; // It is looked at again, together with those that are there now.
        }
        let index = self.check.photos.len();
        let shot = self.shots.get_mut(index)?;
        let Some(looked) = looked else {
            // Without an answer, such as when the memory is not enough, it is not looked at again.
            self.version += 1;
            let name = shot.file.name.clone();
            self.shots.remove(index);
            return Some(format!("{name}: it cannot be read"));
        };
        shot.look = Some(looked.look);
        shot.small = looked.small.map(Arc::new);
        self.check = looked.check;
        let (id, is_filmed) = (shot.id, shot.is_filmed);
        let checked = self.checked(index)?;
        if is_filmed && !checked.verdict.is_usable() {
            let news = format!("The photo was not kept. {}", checked.message);
            self.discard(id);
            return Some(news);
        }
        None
    }

    /// The camera showed this. A photo is taken if it is a good one and the camera is still.
    fn see(&mut self, now: Option<CheckedPhoto>) {
        let hint = now.as_ref().map(|now| self.check.hint(now));
        let Some(film) = &mut self.film else {
            return;
        };
        let place = |photo: &Option<CheckedPhoto>| photo.as_ref()?.place;
        let step = place(&film.now).zip(place(&now));
        let is_still = step.is_some_and(|(before, now)| before.angle_to(now) < STILL);
        let was_good = film.hint == Some(PhotoHint::Take);
        film.is_wanted |=
            film.is_automatic && is_still && was_good && hint == Some(PhotoHint::Take);
        (film.now, film.hint) = (now, hint);
    }
}
