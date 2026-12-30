# 0014: objects from photos

Status: accepted and implemented. Photos taken with a phone are the goal, because the project owner has no stereo camera. Tried several
times with real photos and this sheet; **their exactness has not been measured**, see "What is missing".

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
10. **Outlines complete what matching cannot see.** A plain or shiny surface has nothing that two photos could recognise, and its
    reflections move with the camera. Its edge in front of the sheet is visible all the same:
    - Places that hide the sheet in nearly all photos give the rough position of the object (`hull::rough`, after Kutulakos and Seitz 2000).
    - Each photo is divided into object and background by a minimal cut (`outline.rs`, `cut.rs`), after GrabCut (Rother et al. 2004) with
      the algorithm of Boykov and Kolmogorov (2004). The colours of the paper and the ink are learned from the same photo, also those in
      the shadow, so uneven light and cast shadows do not matter. The edges of the printed marks are known and do not attract the cut.
    - The space inside all outlines is the visual hull (Laurentini 1994). It takes the place of measured points where they are too few or
      not smooth. Measured points stay where they are dense, because only they show hollows.

    The summary says how much comes from outlines (`outlines`), and the hosts show it.

## Alternatives

| Alternative | Why not |
|---|---|
| Finding the cameras from the object itself (structure from motion, as in COLMAP) | It needs many recognisable points on the object, gives no size, and is much slower. It would allow photos without a sheet, so it may come later |
| Other photos for each pixel, as in COLMAP: J. L. Schönberger et al. (2016), *Pixelwise View Selection for Unstructured Multi-View Stereo*, [doi:10.1007/978-3-319-46487-9_31](https://doi.org/10.1007/978-3-319-46487-9_31) | It finds more in photos without a plan, but needs far more time without a graphics card |
| Neural networks for pairs, such as *FoundationStereo* (2025), [doi:10.48550/arXiv.2501.09898](https://doi.org/10.48550/arXiv.2501.09898) | They lead the benchmarks, but need large trained models and a graphics card. We found no measurements of them in a browser |
| Neural networks for all photos at once (DUSt3R, VGGT) | They do well with fewer than ten photos, but their cameras get worse with more of them, so they do not replace classic methods. This was measured with photos from the air: *An Evaluation of DUSt3R/MASt3R/VGGT 3D Reconstruction on Photogrammetric Aerial Blocks* (2025), [doi:10.48550/arXiv.2507.14798](https://doi.org/10.48550/arXiv.2507.14798) |
| A neural network that separates the object from the background | It needs a large trained model. The background is our own sheet, so its colours and marks are known |
| Only outlines, for all objects | They never show hollows |
| Moving a small patch until it fits best (Furukawa and Ponce) | We tried it: twice the time for little gain |

We found no comparison of all of these on small objects. Matching is a separate step, so another method can replace it.

## Results

**Public benchmark for pairs**: [Middlebury, version 3](https://vision.middlebury.edu/stereo/submit3/), the 15 training pairs at a quarter of the size.
The test `middlebury` of `crates/reconstruct/src/photos/matching.rs` measures it with the downloaded files. On 2026-12-27 it took 0.28 s for each pair on average, natively on an Apple M1:

| Pair | With a result | Wrong by more than 0.5 px | 1 px | 2 px |
|---|---|---|---|---|
| Adirondack | 65.7 % | 18.7 % | 5.2 % | 1.7 % |
| ArtL | 80.3 % | 18.5 % | 7.1 % | 4.4 % |
| Jadeplant | 62.0 % | 18.7 % | 7.2 % | 4.0 % |
| Motorcycle | 85.4 % | 19.5 % | 5.9 % | 2.5 % |
| MotorcycleE | 85.9 % | 17.2 % | 5.2 % | 2.3 % |
| Piano | 71.1 % | 16.5 % | 6.5 % | 3.7 % |
| PianoL | 57.2 % | 25.1 % | 11.0 % | 5.6 % |
| Pipes | 83.6 % | 16.0 % | 6.1 % | 3.7 % |
| Playroom | 62.8 % | 24.4 % | 9.9 % | 5.1 % |
| Playtable | 58.5 % | 29.2 % | 12.8 % | 7.3 % |
| PlaytableP | 73.4 % | 14.5 % | 5.7 % | 3.1 % |
| Recycle | 71.8 % | 21.8 % | 8.5 % | 3.2 % |
| Shelves | 56.4 % | 34.3 % | 18.1 % | 7.5 % |
| Teddy | 84.5 % | 14.6 % | 4.1 % | 1.8 % |
| Vintage | 51.1 % | 27.0 % | 10.2 % | 3.0 % |
| **Mean** | 70.0 % | 21.1 % | 8.2 % | 3.9 % |

Only pixels that both pictures show count. The errors are parts of the pixels with a result, in pixels of the small pictures, and the
rest is left empty on purpose, because a hole is better than a wrong point. The table of the benchmark counts errors in pixels of the full size,
so its numbers cannot be compared directly with these. The worst pairs have other light in the second picture (PianoL) or surfaces without
texture (Shelves, Vintage, Playtable).

**Public photos of objects** with known cameras ([Middlebury multi-view](https://vision.middlebury.edu/mview/data/), `templeRing` and
`dinoRing`, 47 and 48 photos of 640 x 480 pixels): both give closed, recognisable objects. Their exact shape is not public, so there
is no error to report.

**Real photos** of a phone: 17 of 1920 x 2560 pixels, one ring at about 35° to 40°, of a plain, shiny orange toy cow in the light of a window,
with long shadows. Matching alone found 444 points, which became a splinter of 8.6 x 6.3 x 22.4 mm. With outlines the result is one closed
part of 27.2 x 69.8 x 51.8 mm with legs, ears and tail, in 31 s natively with one thread. Its real size is not known. Its back has a ridge like a
roof, because no photo was taken from higher up. The photos belong to the project owner and are not in the repository.

**Calculated photos of a plain, shiny object** (as in the test `a_plain_object_is_made_of_its_outlines`, which has 14 photos), with a cast shadow and uneven light: 18 photos of
640 x 480 pixels give 46.5 x 30.9 x 41.1 mm instead of 44 x 30 x 40 mm. Exact outlines from the same cameras would give 45.0 x 30.0 x 41.4 mm.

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

- Plain and shiny surfaces get their shape from outlines only: hollows do not appear, and a top that no photo shows from above gets a
  ridge. The advice is to take a second ring from about 60°, or to add spots or powder.
- An object that is white or black like the sheet, or transparent, can still fail.
- The underside is always flat, and deep holes are guessed.
- Sharp edges become round by about the size of a detail.
- A sheet that was printed in another size gives an object of another size. The line of 100 mm on it is there to check that.

## What is missing

The check of a photo knows where the camera was, but not whether the object was moved on the sheet between two photos.

A reference object of known size must be photographed with a phone, reconstructed and printed, and its measurements recorded here.
