# 0014: objects from photos

Status: accepted and implemented. Photos taken with a phone are the goal, because the project owner has no stereo camera. **Not yet
tried with a real phone and this sheet**; see "What is missing".

## Decision

1. **A printed sheet with marks lies under the object.** The app makes it as a PDF file of size A4. Its 88 marks are at known places, so each
   photo tells by itself where it was taken, how the lens maps space to pixels, and how large everything is. Nothing has to be known about
   the camera.
2. **Photos are a shape of a recipe**, `Shape::Photos`, and take the same way as a scan ([0013](0013-point-clouds.md)): a worker calculates
   the surface, the job file repeats it from the original photos, and every other step works on the result.
3. **The camera** is found for each group of photos with the same size and lens: a plane-to-photo map gives the first values (Zhang 2000), and
   least squares over all photos improves them, with little weight for corners that are far off. Each photo has its own small change
   of the focal length, because phones focus again each time.
4. **Distances** come from semi-global matching (Hirschmüller 2008) of pairs of photos that are about 15° apart, with a census of the
   surroundings of each pixel, which does not depend on the light. A point stays if another pair confirms it. It is the mean of all pairs that
   see it, and its error follows from how far they disagree.
5. **The sheet also shows where nothing is.** Where a photo shows the sheet undisturbed, no point can lie in front of it.
6. **The base is flat.** The points are mirrored at the sheet before the surface is calculated, and the result is cut there. So the sides go
   straight to the ground, where cameras see little.
7. **JPEG and PNG are read**, in pure Rust. HEIC has no decoder in pure Rust, so the error says how to get JPEG. The EXIF data only tell whether
   two photos had the same lens.
8. **The page shows the camera itself** (`getUserMedia`, `web/camera.js`) and takes a photo when it would be a good one and the camera is still, so
   nobody has to press anything or leave the page. A video has fewer pixels than a photo, but up to 2560 are asked for, and not more than
   2600 are used anyway. Browsers only allow this with HTTPS or on the same computer. Elsewhere, a file field with `capture` opens the camera
   app. Another button opens the gallery. On a phone these steps fill the screen, one below the other, and the screen stays on.
9. **Each photo is judged at once** (`reconstruct/src/photos/sight.rs`, the operation `check_photos`), with the same marks, cameras and limits
   as the reconstruction: enough marks, marks that fit to those of the other photos, sharp edges of the marks
   ([Marziliano et al. 2002](https://doi.org/10.1109/ICIP.2002.1038902)), and an angle of 4° to 34° to another photo, because only such pairs are
   compared. The page shows the verdict with a button to discard the photo, and a circle with the sides that are missing. Photos that the
   page took itself and that cannot be used go away without asking. What is found in a photo takes a few kB, so a new one is compared
   with all others without reading them again. A second worker does this, so it never waits for a part.

## Alternatives

| Alternative | Why not |
|---|---|
| Finding the cameras from the object itself (structure from motion, as in COLMAP) | It needs many recognisable points on the object, gives no size, and is much slower. It would allow photos without a sheet, so it may come later |
| Other photos for each pixel, as in COLMAP: J. L. Schönberger et al. (2016), *Pixelwise View Selection for Unstructured Multi-View Stereo*, [doi:10.1007/978-3-319-46487-9_31](https://doi.org/10.1007/978-3-319-46487-9_31) | It finds more in photos without a plan, but needs far more time without a graphics card |
| Neural networks for pairs, such as *FoundationStereo* (2025), [doi:10.48550/arXiv.2501.09898](https://doi.org/10.48550/arXiv.2501.09898) | They lead the benchmarks, but need large trained models and a graphics card. We found no measurements of them in a browser |
| Neural networks for all photos at once (DUSt3R, VGGT) | They do well with fewer than ten photos, but their cameras get worse with more of them, so they do not replace classic methods. This was measured with photos from the air: *An Evaluation of DUSt3R/MASt3R/VGGT 3D Reconstruction on Photogrammetric Aerial Blocks* (2025), [doi:10.48550/arXiv.2507.14798](https://doi.org/10.48550/arXiv.2507.14798) |
| Moving a small patch until it fits best (Furukawa and Ponce) | We tried it: twice the time for little gain |

We found no comparison of all of these on small objects. Matching is a separate step, so another method can replace it.

## Results

**Public benchmark for pairs**: [Middlebury, version 3](https://vision.middlebury.edu/stereo/submit3/), the 15 training pairs at a quarter of the size.
The test `middlebury` of `crates/reconstruct/src/photos/matching.rs` measures it with the downloaded files. Its results are not recorded here yet.

**Public photos of objects** with known cameras ([Middlebury multi-view](https://vision.middlebury.edu/mview/data/), `templeRing` and
`dinoRing`, 47 and 48 photos of 640 x 480 pixels): both give closed, recognisable objects. Their exact shape is not public, so there
is no error to report.

**Calculated photos** of a block of 44 x 30 x 20 mm with a ball on it, on our sheet, with a bent lens, noise and changing focus:

| Photos | Size of the result (real: 44 x 30 x 40 mm) | Points closer than, 90 % | 99 % |
|---|---|---|---|
| 30 of 2016 x 1512 pixels | 44.3 x 30.2 x 40.0 mm | 0.09 mm | 0.28 mm |
| 20 of 672 x 504 pixels | 44.3 x 30.5 x 40.0 mm | 0.16 mm | 0.35 mm |
| 20 of 512 x 384 pixels | up to 2 mm too wide at the base | 0.27 mm | 1.3 mm |

These are friendly photos: the surface has texture everywhere, and nothing shines, moves or is out of focus. Real ones will be worse.

**Time**: It was not measured on a phone yet. The case `photos` of `tests/performance.rs` (20 small photos) must stay below 120 s and 1024 MiB in wasm with one
worker; it took 32 s and 430 MiB.

## Limits

- Plain, shiny and transparent surfaces give no points. The advice is to add spots or powder.
- The underside is always flat, and deep holes are guessed.
- Sharp edges become round by about the size of a detail.
- A sheet that was printed in another size gives an object of another size. The line of 100 mm on it is there to check that.

## What is missing

The check of a photo knows where the camera was, but not whether the object was moved on the sheet between two photos.

A reference object of known size must be photographed with a phone, reconstructed and printed, and its measurements recorded here.
