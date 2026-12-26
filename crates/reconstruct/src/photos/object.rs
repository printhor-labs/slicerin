//! From photos of an object on the sheet to its solid.

use std::collections::BTreeMap;

use slicerin_kernel::{Bounds3, Plane, Point3, PointCloud, Tolerance, Vec3};
use thiserror::Error;

use super::calibrate::{Camera, FEWEST_MARKS};
use super::clear::solid_points;
use super::hull;
use super::pair::View;
use super::photo::Photo;
use super::sheet::HALF;
use super::sight::{self, Sight, level};
use super::views::{Measured, measure};
use crate::samples::Groups;
use crate::{Options, ReconstructError, Reconstruction, Stopped, reconstruct};

/// Fewer photos do not show all sides.
const FEWEST_PHOTOS: usize = 6;
/// Largest error of the marks of a photo, as a part of its longest side. A photo that is moved or
/// out of focus has more.
const MOST_ERROR: f64 = 0.0015;

/// How photos become a solid.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PhotoOptions {
    /// Size of the smallest details, in mm. By default it follows from the error of the points.
    pub detail: Option<f64>,
    /// The box around the object, in mm. The middle of the sheet is the origin, Z goes up, and Y to
    /// its upper edge. By default the object is found.
    pub within: Option<Bounds3>,
}

/// What became of the photos.
#[derive(Debug, Clone, PartialEq)]
pub struct PhotoReport {
    /// For each photo, how it was used.
    pub photos: Vec<PhotoUse>,
    /// Pairs of photos that were compared.
    pub pairs: usize,
    /// Typical distance of a measured point from the real surface, in mm. It follows from how far
    /// the pairs that see it disagree.
    pub error: f64,
    /// The part of the points that were not measured, but follow from the outlines of the object, from
    /// 0 to 1.
    pub outlines: f64,
}

/// What a photo was good for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PhotoUse {
    /// It was used. The marks are this many pixels from where they should be.
    Used(f64),
    /// It shows too few marks of the sheet. The number of them.
    TooFewMarks(usize),
    /// Its marks do not fit to those of the other photos by this many pixels.
    Unclear(f64),
}

/// Why photos do not become a solid.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PhotoError {
    /// Too few photos show the sheet.
    #[error(
        "only {used} of {photos} photos show enough of the printed sheet, but at least \
         {FEWEST_PHOTOS} are needed. In each photo, at least {FEWEST_MARKS} of its marks must be sharp and \
         completely visible"
    )]
    TooFewPhotos {
        /// How many can be used.
        used: usize,
        /// How many there are.
        photos: usize,
    },
    /// Nothing stands on the sheet, or it looks like the sheet.
    #[error(
        "no object was found on the sheet. It must stand in the middle of the sheet, with marks all \
         around it in each photo, and look different from the white and black of the sheet: spots of \
         a pen, tape or powder help. Neighbouring photos should be 10° to 20° apart"
    )]
    NoObject,
    /// The points do not make a surface.
    #[error(transparent)]
    Surface(#[from] ReconstructError),
}

impl From<Stopped> for PhotoError {
    fn from(_: Stopped) -> Self {
        Self::Surface(ReconstructError::Cancelled)
    }
}

/// Reconstructs an object that stands on the printed sheet from photos of it, in mm.
///
/// The marks of the sheet tell where each photo was taken, so nothing else has to be known about
/// the camera. The origin is the middle of the sheet, and the object stands at Z = 0 with a flat
/// base.
///
/// `report` receives the part that is done, from 0 to 1, and returns [`Stopped`] to cancel.
pub fn reconstruct_photos(
    photos: Vec<Photo>,
    options: &PhotoOptions,
    tolerance: &Tolerance,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<(Reconstruction, PhotoReport), PhotoError> {
    let (views, uses) = located(photos, &mut |part| report(0.15 * part))?;
    if views.len() < FEWEST_PHOTOS {
        return Err(PhotoError::TooFewPhotos {
            used: views.len(),
            photos: uses.len(),
        });
    }
    let rough = hull::rough(&views).map(|(points, step)| {
        let is_wanted = |point: &Point3| options.within.is_none_or(|box_| box_.contains(*point));
        let points: Vec<Point3> = points.into_iter().filter(is_wanted).collect();
        (points, step)
    });
    let hull = match rough {
        Some((rough, step)) => {
            hull::hull(&views, &rough, step, &mut |part| report(0.15 + 0.25 * part))?
        }
        None => None,
    };
    let outlined = hull.as_ref().and_then(|hull| hull.cloud.bounds());
    let object = match options.within.or(outlined) {
        Some(object) => object,
        None => found(&views, &mut |part| report(0.3 + 0.1 * part))?.ok_or(PhotoError::NoObject)?,
    };
    /// Pixels along the longer side of the object.
    const PIXELS: usize = 600;
    let Measured {
        mut cloud,
        error,
        spacing,
        pairs,
    } = measure(&views, object, PIXELS, &mut |part| report(0.4 + 0.3 * part))?;
    let mut outlines = 0.0;
    let mut finest = 0.0;
    if let Some(hull) = &hull {
        (cloud, outlines) = hull.complete(&cloud, spacing);
        // Between the places where the outlines were calculated, nothing is known.
        finest = 1.5 * hull.step * outlines;
    }
    drop(hull);
    let cloud = mirrored(&views, &cloud, table(error));
    drop(views);
    if cloud.points.is_empty() {
        return Err(PhotoError::NoObject);
    }
    let size = cloud
        .bounds()
        .map_or(0.0, |bounds| bounds.size().max_norm());
    let options = Options {
        // The points are close together, and their error is what limits the details.
        detail: options
            .detail
            .or(Some((3.5 * error).max(size / 200.0).max(finest))),
        // No camera sees the inside.
        without_cavities: true,
        ..Options::default()
    };
    let mut made = reconstruct(&[cloud], &options, tolerance, &mut |part| {
        report(0.7 + 0.29 * part)
    })?;
    let base = Plane::from_normal(Point3::ORIGIN, -Vec3::Z).ok_or(ReconstructError::NoSize)?;
    made.solid = made
        .solid
        .behind(base, tolerance)
        .map_err(ReconstructError::from)?;
    made.report.points /= 2;
    made.report.gaps.retain_mut(|gap| {
        let above = gap.bounds.max().z > 0.0;
        let low = gap.bounds.min();
        let ends = [Point3::new(low.x, low.y, low.z.max(0.0)), gap.bounds.max()];
        if let Some(bounds) = Bounds3::from_points(ends)
            && above
        {
            gap.bounds = bounds;
        }
        above
    });
    Ok((
        made,
        PhotoReport {
            photos: uses,
            pairs,
            error,
            outlines,
        },
    ))
}

/// The photos whose camera is known, and what became of each one.
fn located(
    mut photos: Vec<Photo>,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<(Vec<View>, Vec<PhotoUse>), Stopped> {
    photos.iter_mut().for_each(level);
    let mut sights = Vec::with_capacity(photos.len());
    for (number, photo) in photos.iter().enumerate() {
        report(number as f64 / photos.len() as f64)?;
        sights.push(Sight::in_photo(photo));
    }
    let known = sight::located(&sights);
    let mut views = Vec::with_capacity(photos.len());
    let mut uses = Vec::with_capacity(photos.len());
    for ((photo, camera), sight) in photos.into_iter().zip(known).zip(sights) {
        let usable = judged(camera.as_ref(), &sight);
        uses.push(usable);
        if let (PhotoUse::Used(_), Some(Camera { lens, pose, .. })) = (usable, camera) {
            views.push(View { photo, lens, pose });
        }
    }
    Ok((views, uses))
}

/// What a photo with this camera is good for.
pub(super) fn judged(camera: Option<&Camera>, sight: &Sight) -> PhotoUse {
    match camera {
        None => PhotoUse::TooFewMarks(sight.marks.len()),
        Some(camera) if camera.error > (MOST_ERROR * sight.size[0] as f64).max(0.5) => {
            PhotoUse::Unclear(camera.error)
        }
        Some(camera) => PhotoUse::Used(camera.error),
    }
}

/// Up to which height points belong to the sheet, in mm.
fn table(error: f64) -> f64 {
    (7.0 * error).clamp(0.6, 5.0)
}

/// The box around what stands on the sheet, from few pixels.
fn found(
    views: &[View],
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<Option<Bounds3>, Stopped> {
    const PIXELS: usize = 220;
    const HIGHEST: f64 = 300.0;
    /// Side of the cells in which points are neighbours, in mm.
    const CELL: f64 = 4.0;
    let lowest = views.iter().map(|view| view.pose.position.z);
    let height = (0.9 * lowest.fold(f64::INFINITY, f64::min)).min(HIGHEST);
    let ends = [
        Point3::new(-HALF.x, -HALF.y, 0.0),
        Point3::new(HALF.x, HALF.y, height.max(10.0)),
    ];
    let Some(space) = Bounds3::from_points(ends) else {
        return Ok(None);
    };
    let measured = measure(views, space, PIXELS, report)?;
    let table = table(measured.error);
    let mut cells: BTreeMap<[i64; 3], Vec<Point3>> = BTreeMap::new();
    let points = &measured.cloud.points;
    for (point, is_solid) in points.iter().zip(solid_points(views, points)) {
        if is_solid && point.z > table {
            let key = [point.x, point.y, point.z].map(|value| (value / CELL).floor() as i64);
            cells.entry(key).or_default().push(*point);
        }
    }
    // Cells with hardly any points are errors.
    cells.retain(|_, points| points.len() >= 2);
    let numbers: BTreeMap<[i64; 3], usize> = cells.keys().copied().zip(0..).collect();
    let mut groups = Groups::new(cells.len());
    for (key, number) in &numbers {
        for step in 0..27_i64 {
            let near = [
                key[0] + step % 3 - 1,
                key[1] + step / 3 % 3 - 1,
                key[2] + step / 9 - 1,
            ];
            if let Some(other) = numbers.get(&near) {
                groups.join(*number, *other);
            }
        }
    }
    let mut parts: BTreeMap<usize, Vec<Point3>> = BTreeMap::new();
    for (number, points) in cells.into_values().enumerate() {
        parts.entry(groups.find(number)).or_default().extend(points);
    }
    // Parts of the object may seem apart, because something between them was not measured.
    let largest = parts.values().map(Vec::len).max().unwrap_or(0);
    let points = parts
        .into_values()
        .filter(|points| 10 * points.len() >= largest)
        .flatten();
    let Some(bounds) = Bounds3::from_points(points) else {
        return Ok(None);
    };
    let (low, high) = (bounds.min(), bounds.max());
    let margin = Vec3::new(1.0, 1.0, 1.0) * CELL;
    Ok(Bounds3::from_points([
        Point3::new(low.x, low.y, 0.0) - margin,
        high + margin,
    ]))
}

/// The points of the object above the sheet and the same ones below it, as in a mirror. So the
/// sides go on through the sheet, and a cut there gives a flat base with the right outline.
fn mirrored(views: &[View], cloud: &PointCloud, table: f64) -> PointCloud {
    let is_solid = solid_points(views, &cloud.points);
    let mut result = PointCloud::default();
    for ((point, normal), is_solid) in cloud.points.iter().zip(&cloud.normals).zip(is_solid) {
        if is_solid && point.z > table {
            result
                .points
                .extend([*point, Point3::new(point.x, point.y, -point.z)]);
            result
                .normals
                .extend([*normal, Vec3::new(normal.x, normal.y, -normal.z)]);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::photos::scene;
    use crate::photos::sheet;

    /// The photos of `fixtures`, which `write_photos` made, smaller.
    fn photos() -> Vec<Photo> {
        const FILES: [&[u8]; 20] = [
            include_bytes!("../../../../fixtures/photos/00.jpg"),
            include_bytes!("../../../../fixtures/photos/01.jpg"),
            include_bytes!("../../../../fixtures/photos/02.jpg"),
            include_bytes!("../../../../fixtures/photos/03.jpg"),
            include_bytes!("../../../../fixtures/photos/04.jpg"),
            include_bytes!("../../../../fixtures/photos/05.jpg"),
            include_bytes!("../../../../fixtures/photos/06.jpg"),
            include_bytes!("../../../../fixtures/photos/07.jpg"),
            include_bytes!("../../../../fixtures/photos/08.jpg"),
            include_bytes!("../../../../fixtures/photos/09.jpg"),
            include_bytes!("../../../../fixtures/photos/10.jpg"),
            include_bytes!("../../../../fixtures/photos/11.jpg"),
            include_bytes!("../../../../fixtures/photos/12.jpg"),
            include_bytes!("../../../../fixtures/photos/13.jpg"),
            include_bytes!("../../../../fixtures/photos/14.jpg"),
            include_bytes!("../../../../fixtures/photos/15.jpg"),
            include_bytes!("../../../../fixtures/photos/16.jpg"),
            include_bytes!("../../../../fixtures/photos/17.jpg"),
            include_bytes!("../../../../fixtures/photos/18.jpg"),
            include_bytes!("../../../../fixtures/photos/19.jpg"),
        ];
        let photos = FILES.iter().map(|file| {
            let picture = image::load_from_memory(file).unwrap().to_luma8();
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            Photo::new(width, height, picture.into_raw(), 0).unwrap()
        });
        photos.collect()
    }

    #[test]
    fn an_object_on_the_sheet_becomes_a_solid() {
        let mut photos = photos();
        // One upright, and one that shows nothing.
        for _ in 0..3 {
            photos[3].turn();
        }
        photos.push(Photo::new(672, 504, vec![128; 672 * 504], 0).unwrap());
        let options = PhotoOptions {
            detail: Some(1.0),
            ..PhotoOptions::default()
        };
        let (made, report) =
            reconstruct_photos(photos, &options, &Tolerance::default(), &mut |_| Ok(())).unwrap();
        assert_eq!(report.photos[20], PhotoUse::TooFewMarks(0));
        let used = report.photos.iter();
        assert_eq!(
            used.filter(|photo| matches!(photo, PhotoUse::Used(_)))
                .count(),
            20
        );
        assert!(report.error < 0.1);
        assert!(made.solid.is_closed() && made.solid.shells() == 1);
        let bounds = made.solid.bounds();
        assert!((bounds.size() - scene::bounds().size()).max_norm() < 1.0);
        assert!(bounds.min().z.abs() < 1e-9);
        let corners = made.solid.mesh().vertices().iter();
        let mut errors: Vec<f64> = corners.map(|p| scene::distance(*p).abs()).collect();
        errors.sort_by(f64::total_cmp);
        assert!(errors[errors.len() / 2] < 0.15);
        assert!(errors[errors.len() * 9 / 10] < 0.5);
    }

    #[test]
    fn a_plain_object_is_made_of_its_outlines() {
        // With exact outlines, these cameras would give 45.0 x 30.0 x 41.4 mm, and half of the surface
        // less than 1 mm off: outlines do not show the corner between the block and the ball.
        let places = (0..12)
            .map(|i| (f64::from(i) * 30.0, 32.0))
            .chain((0..6).map(|i| (f64::from(i) * 60.0 + 10.0, 60.0)));
        let photos = places.map(|(around, up)| {
            let pose = scene::pose(around, up, 210.0);
            scene::plain_photo(scene::lens(), pose, &sheet::brightness).photo
        });
        let (made, report) = reconstruct_photos(
            photos.collect(),
            &PhotoOptions::default(),
            &Tolerance::default(),
            &mut |_| Ok(()),
        )
        .unwrap();
        assert!(report.outlines > 0.5, "{}", report.outlines);
        assert!(made.solid.is_closed() && made.solid.shells() == 1);
        let size = made.solid.bounds().size();
        let mut errors: Vec<f64> = made
            .solid
            .mesh()
            .vertices()
            .iter()
            .map(|p| scene::distance(*p).abs())
            .collect();
        errors.sort_by(f64::total_cmp);
        let [half, most] = [errors[errors.len() / 2], errors[errors.len() * 9 / 10]];
        assert!(
            (size - scene::bounds().size()).max_norm() < 2.6 && half < 0.6 && most < 3.5,
            "{size:?} {half} {most}"
        );
    }

    /// Writes photos as a phone would take them, to try all hosts. `PHOTOS` is the folder.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "only writes files"]
    fn write_photos() {
        let folder = std::path::PathBuf::from(std::env::var("PHOTOS").unwrap());
        let places: Vec<(f64, f64)> = (0..20)
            .map(|i| (f64::from(i) * 18.0, 32.0))
            .chain((0..10).map(|i| (f64::from(i) * 36.0, 60.0)))
            .collect();
        std::thread::scope(|scope| {
            for part in 0..5 {
                let (places, folder) = (&places, &folder);
                scope.spawn(move || {
                    for (i, (around, up)) in
                        places.iter().enumerate().filter(|(i, _)| i % 5 == part)
                    {
                        let wobble = 6.0 * libm::sin(i as f64 * 2.4);
                        let pose =
                            scene::pose(around + wobble / 3.0, up + wobble, 240.0 + 2.0 * wobble);
                        let photo = scene::photo_of_size(
                            [2016, 1512],
                            scene::lens().scaled(3.15),
                            pose,
                            &sheet::brightness,
                        )
                        .photo;
                        let picture = photo.picture();
                        let pixels = (0..picture.height())
                            .flat_map(|y| picture.row(y).iter().map(|v| *v as u8));
                        let gray =
                            image::GrayImage::from_raw(2016, 1512, pixels.collect()).unwrap();
                        gray.save(folder.join(format!("IMG_{i:04}.jpg"))).unwrap();
                    }
                });
            }
        });
    }

    /// Measures the points and the solid from the files of `write_photos` in the folder `PHOTOS`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "needs the files of `write_photos`"]
    #[allow(clippy::print_stdout)]
    fn measure_photos() {
        let folder = std::env::var("PHOTOS").unwrap();
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|file| file.unwrap().path())
            .collect();
        files.sort();
        let photos = files.iter().map(|file| {
            let picture = image::open(file).unwrap().to_luma8();
            Photo::new(
                picture.width() as usize,
                picture.height() as usize,
                picture.into_raw(),
                0,
            )
            .unwrap()
        });
        let photos: Vec<Photo> = photos.collect();
        let start = std::time::Instant::now();
        let (views, _) = located(photos, &mut |_| Ok(())).unwrap();
        println!("located {:.1} s", start.elapsed().as_secs_f64());
        let object = found(&views, &mut |_| Ok(())).unwrap().unwrap();
        println!("found {:.1} s, {object:?}", start.elapsed().as_secs_f64());
        let measured = measure(&views, object, 600, &mut |_| Ok(())).unwrap();
        let cloud = mirrored(&views, &measured.cloud, table(measured.error));
        println!(
            "measured {:.1} s, error {:.3}",
            start.elapsed().as_secs_f64(),
            measured.error
        );
        for (low, high) in [(0.0, 2.0), (2.0, 19.0), (19.0, 22.0), (22.0, 50.0)] {
            let points = cloud.points.iter().filter(|p| p.z > low && p.z <= high);
            let mut errors: Vec<f64> = points.map(|p| scene::distance(*p)).collect();
            errors.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
            let at = |part: usize| errors[(errors.len() - 1) * part / 1000];
            println!(
                "z to {high}: {} points, 50 % {:.3}, 90 % {:.3}, 99 % {:.3}, 99.9 % {:.3}, all {:.3}",
                errors.len(),
                at(500),
                at(900),
                at(990),
                at(999),
                at(1000)
            );
        }
        let options = Options {
            detail: Some((3.5 * measured.error).max(0.2)),
            ..Options::default()
        };
        let made = reconstruct(&[cloud], &options, &Tolerance::default(), &mut |_| Ok(())).unwrap();
        println!(
            "made {:.1} s, {:?}",
            start.elapsed().as_secs_f64(),
            made.solid.bounds()
        );
    }

    /// Writes the outlines of the photos in the folder `PHOTOS` into the folder `OUTLINES`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "needs photos"]
    #[allow(clippy::print_stdout)]
    fn measure_outlines() {
        let folder = std::env::var("PHOTOS").unwrap();
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|file| file.unwrap().path())
            .filter(|file| file.extension().is_some_and(|end| end == "jpg"))
            .collect();
        files.sort();
        let photos = files.iter().map(|file| {
            let picture = image::open(file).unwrap();
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            let rgb = picture.to_rgb8();
            let colour = (0..height.div_ceil(2)).flat_map(|y| {
                let rgb = &rgb;
                (0..width.div_ceil(2)).map(move |x| {
                    let [r, g, b] = rgb.get_pixel(2 * x as u32, 2 * y as u32).0.map(f64::from);
                    [
                        128.0 - 0.169 * r - 0.331 * g + 0.5 * b,
                        128.0 + 0.5 * r - 0.419 * g - 0.081 * b,
                    ]
                    .map(|value| value as u8)
                })
            });
            let colour = colour.collect();
            let photo = Photo::new(width, height, picture.to_luma8().into_raw(), 0).unwrap();
            photo.with_colour(width, height, colour).unwrap()
        });
        let photos: Vec<Photo> = photos.collect();
        let start = std::time::Instant::now();
        let (views, _) = located(photos, &mut |_| Ok(())).unwrap();
        println!("located {:.1} s", start.elapsed().as_secs_f64());
        let (rough, step) = hull::rough(&views).unwrap();
        println!(
            "rough {:.1} s, {} places in {:?}",
            start.elapsed().as_secs_f64(),
            rough.len(),
            Bounds3::from_points(rough.iter().copied())
        );
        let hull = hull::hull(&views, &rough, step, &mut |_| Ok(())).unwrap();
        let hull = hull.unwrap();
        println!(
            "hull {:.1} s, {:?}",
            start.elapsed().as_secs_f64(),
            hull.cloud.bounds()
        );
        let measured = measure(&views, hull.cloud.bounds().unwrap(), 600, &mut |_| Ok(())).unwrap();
        let (_, outlines) = hull.complete(&measured.cloud, measured.spacing);
        println!(
            "measured {:.1} s, error {:.3}, outlines {outlines:.2}",
            start.elapsed().as_secs_f64(),
            measured.error
        );
    }

    #[test]
    fn the_sheet_is_needed() {
        let photos = vec![Photo::new(64, 48, vec![128; 64 * 48], 0).unwrap(); 7];
        let result = reconstruct_photos(
            photos,
            &PhotoOptions::default(),
            &Tolerance::default(),
            &mut |_| Ok(()),
        );
        assert_eq!(
            result.unwrap_err(),
            PhotoError::TooFewPhotos { used: 0, photos: 7 }
        );
    }
}
