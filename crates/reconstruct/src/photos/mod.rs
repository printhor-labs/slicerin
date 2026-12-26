//! From photos of an object to points on its surface.
//!
//! 1. [`markers`]: the marks of the printed [`sheet`] under the object are found in each photo.
//! 2. [`calibrate`]: they tell where each photo was taken, and how the [`camera`] maps space to its
//!    pixels.
//! 3. [`pair`]: two photos are turned so that the same place is in the same row of both.
//! 4. [`matching`]: the place of each pixel in the other photo gives its distance.
//! 5. [`views`]: the points of all pairs are compared, and those that others confirm are kept.
//! 6. [`clear`]: where a photo shows the sheet, nothing can be in front of it.
//! 7. [`outline`] finds the edge of the object in each photo with a [`cut`], and [`hull`] the space
//!    inside all of them. Where a plain or shiny surface gives too few points, it takes their place.
//! 8. [`object`]: they become a solid that stands on the sheet.
//!
//! [`sight`] tells whether a single photo is good, while they are taken.

pub mod calibrate;
pub mod camera;
pub mod clear;
pub mod cut;
pub mod homography;
pub mod hull;
pub mod markers;
pub mod matching;
pub mod object;
pub mod outline;
pub mod pair;
pub mod photo;
pub mod picture;
pub mod sheet;
pub mod sight;
pub mod views;

#[cfg(test)]
mod scene;
