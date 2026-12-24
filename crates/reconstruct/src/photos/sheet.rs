//! The sheet of paper with marks that lies under the object.
//!
//! Each mark is a black square with 5 x 5 black or white cells inside, which tell which one it is.
//! Their places on the paper are known in mm, so photos of the sheet tell where the camera was, how
//! it maps space to pixels, and how large the object is.

use std::sync::OnceLock;

use slicerin_kernel::{Point2, Vec2};

/// Side of a cell, in mm.
const CELL: f64 = 2.5;
/// Cells inside a mark, and with its black border.
pub const INNER: usize = 5;
pub const CELLS: usize = INNER + 2;
/// Side of a mark, and distance between their middles, in mm.
const SIDE: f64 = CELL * CELLS as f64;
const PITCH: f64 = SIDE + 2.0 * CELL;
const COLUMNS: usize = 8;
const ROWS: usize = 11;
pub const MARKS: usize = COLUMNS * ROWS;

/// Half the width and height of the area with marks, in mm.
pub const HALF: Vec2 = Vec2::new(
    (COLUMNS as f64 * PITCH - 2.0 * CELL) / 2.0,
    (ROWS as f64 * PITCH - 2.0 * CELL) / 2.0,
);

/// The corners of a mark in mm: top left, top right, bottom right and bottom left. The origin is
/// the middle of the sheet, X goes to the right and Y up.
pub fn corners(mark: usize) -> [Point2; 4] {
    let (column, row) = ((mark % COLUMNS) as f64, (mark / COLUMNS) as f64);
    let (left, top) = (column * PITCH - HALF.x, HALF.y - row * PITCH);
    [
        Point2::new(left, top),
        Point2::new(left + SIDE, top),
        Point2::new(left + SIDE, top - SIDE),
        Point2::new(left, top - SIDE),
    ]
}

/// A code after a quarter turn of its cells.
fn turned(code: u32) -> u32 {
    let mut result = 0;
    for row in 0..INNER {
        for column in 0..INNER {
            let from = (INNER - 1 - column) * INNER + row;
            result |= (code >> from & 1) << (row * INNER + column);
        }
    }
    result
}

/// The cells of each mark, row by row from the top left, a bit for each. A one is white.
///
/// Any two marks differ in at least six cells however they are turned, and so does each one from
/// itself. So one that is read with a mistake is still not taken for another one, and its turn is
/// known.
///
/// # References
///
/// - S. Garrido-Jurado et al. (2014), *Automatic generation and detection of highly reliable
///   fiducial markers under occlusion*,
///   [doi:10.1016/j.patcog.2014.01.005](https://doi.org/10.1016/j.patcog.2014.01.005)
/// - [Hamming distance](https://en.wikipedia.org/wiki/Hamming_distance)
pub fn codes() -> &'static [u32] {
    static CODES: OnceLock<Vec<u32>> = OnceLock::new();
    CODES.get_or_init(|| {
        const APART: u32 = 6;
        let mut codes: Vec<u32> = Vec::with_capacity(MARKS);
        let mut state = 1_u32;
        while codes.len() < MARKS {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let code = state >> 7;
            let turns = turns(code);
            let differs = |a: u32, b: u32| (a ^ b).count_ones() >= APART;
            // Marks that are almost of one colour look like other things.
            let is_mixed = (8..=17).contains(&code.count_ones());
            if is_mixed
                && turns[1..].iter().all(|turn| differs(code, *turn))
                && codes
                    .iter()
                    .all(|other| turns.iter().all(|turn| differs(*other, *turn)))
            {
                codes.push(code);
            }
        }
        codes
    })
}

fn turns(code: u32) -> [u32; 4] {
    let one = turned(code);
    let two = turned(one);
    [code, one, two, turned(two)]
}

/// Which mark has these cells, and how many quarter turns bring them to its own. One wrong cell is
/// accepted.
pub fn read(cells: u32) -> Option<(usize, usize)> {
    let turns = turns(cells);
    codes().iter().enumerate().find_map(|(mark, code)| {
        let turn = turns
            .iter()
            .position(|turn| (turn ^ code).count_ones() <= 1)?;
        Some((mark, turn))
    })
}

/// The sheet as a PDF file of size A4, which prints in its real size. It also fits on US Letter.
///
/// # References
///
/// - [PDF](https://en.wikipedia.org/wiki/PDF)
pub fn pdf() -> String {
    use std::fmt::Write as _;
    /// A point is 1/72 of an inch.
    const POINT: f64 = 72.0 / 25.4;
    const PAGE: [f64; 2] = [210.0, 297.0];
    // A little higher than the middle, so that the text below has room.
    let middle = Vec2::new(PAGE[0] / 2.0, PAGE[1] / 2.0 + 8.0);
    let mut drawing = String::new();
    let mut rectangle = |left: f64, bottom: f64, width: f64, height: f64| {
        let [x, y] = [left + middle.x, bottom + middle.y].map(|value| value * POINT);
        let [width, height] = [width, height].map(|value| value * POINT);
        // Writing to a string cannot fail.
        let _ = writeln!(drawing, "{x:.4} {y:.4} {width:.4} {height:.4} re");
    };
    for (mark, code) in codes().iter().enumerate() {
        let corner = corners(mark)[0];
        for row in 0..CELLS {
            for column in 0..CELLS {
                let inside = |index: usize| (1..=INNER).contains(&index);
                let is_white = inside(row)
                    && inside(column)
                    && code >> ((row - 1) * INNER + column - 1) & 1 == 1;
                if !is_white {
                    let (left, top) = (column as f64 * CELL, row as f64 * CELL);
                    rectangle(corner.x + left, corner.y - top - CELL, CELL, CELL);
                }
            }
        }
    }
    // A line of 100 mm to check the size.
    let below = -HALF.y - 7.0;
    rectangle(-50.0, below, 100.0, 0.3);
    rectangle(-50.0, below - 1.5, 0.3, 3.3);
    rectangle(49.7, below - 1.5, 0.3, 3.3);
    drawing.push_str("f\n");
    let lines = [
        "Print in actual size (100 %), without fitting it to the page. This line must be 100 mm long.",
        "Put the object in the middle. Take 20 to 40 photos around it from two heights, without zoom.",
    ];
    for (number, line) in lines.iter().enumerate() {
        let x = (middle.x - 78.0) * POINT;
        let y = (middle.y + below - 6.0 - 4.0 * number as f64) * POINT;
        let _ = writeln!(
            drawing,
            "BT /F1 9 Tf {x:.2} {y:.2} Td ({}) Tj ET",
            line.replace('(', "\\(").replace(')', "\\)")
        );
    }

    let [width, height] = PAGE.map(|side| side * POINT);
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /ViewerPreferences << /PrintScaling /None >> >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width:.2} {height:.2}] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
        ),
        format!(
            "<< /Length {} >>\nstream\n{drawing}endstream",
            drawing.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut file = "%PDF-1.4\n".to_owned();
    let mut places = Vec::new();
    for (number, object) in (1..).zip(&objects) {
        places.push(file.len());
        let _ = writeln!(file, "{number} 0 obj\n{object}\nendobj");
    }
    let table = file.len();
    let count = objects.len() + 1;
    let _ = write!(file, "xref\n0 {count}\n0000000000 65535 f \n");
    for place in places {
        let _ = writeln!(file, "{place:010} 00000 n ");
    }
    let _ = write!(
        file,
        "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n"
    );
    file
}

/// Whether the printed sheet is black at a place.
pub fn is_black(place: Point2) -> bool {
    let column = (place.x + HALF.x) / PITCH;
    let row = (HALF.y - place.y) / PITCH;
    if column < 0.0 || row < 0.0 || column >= COLUMNS as f64 || row >= ROWS as f64 {
        return false;
    }
    let cell = |value: f64| ((value - value.floor()) * PITCH / CELL) as usize;
    let (x, y) = (cell(column), cell(row));
    if x >= CELLS || y >= CELLS {
        return false;
    }
    let mark = row as usize * COLUMNS + column as usize;
    let is_border = x == 0 || y == 0 || x == CELLS - 1 || y == CELLS - 1;
    is_border || codes()[mark] >> ((y - 1) * INNER + x - 1) & 1 == 0
}

/// The brightness of the printed sheet at a place, for calculated photos.
#[cfg(test)]
pub fn brightness(place: Point2) -> f64 {
    if is_black(place) { 35.0 } else { 215.0 }
}
