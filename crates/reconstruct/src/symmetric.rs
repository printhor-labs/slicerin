//! Eigenvectors of small symmetric matrices.

/// The eigenvalues of a symmetric matrix, the smallest first, each with its eigenvector of length
/// one.
///
/// Jacobi's method was chosen over a closed formula for three rows, because it stays accurate when
/// two eigenvalues are almost equal, as in a flat neighbourhood.
///
/// # References
///
/// - [Jacobi eigenvalue algorithm](https://en.wikipedia.org/wiki/Jacobi_eigenvalue_algorithm)
pub fn eigen<const N: usize>(mut matrix: [[f64; N]; N]) -> [(f64, [f64; N]); N] {
    /// It converges quadratically, so few are needed.
    const SWEEPS: usize = 12;
    // The rows become the eigenvectors.
    let mut vectors = [[0.0; N]; N];
    for (i, row) in vectors.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..SWEEPS {
        let mut is_diagonal = true;
        for p in 0..N {
            for q in p + 1..N {
                let off = matrix[p][q];
                let size = matrix[p][p].abs() + matrix[q][q].abs();
                if off == 0.0 || off.abs() <= f64::EPSILON * 0.01 * size {
                    continue;
                }
                is_diagonal = false;
                // The tangent of the rotation that makes this entry zero.
                let theta = (matrix[q][q] - matrix[p][p]) / (2.0 * off);
                let tangent = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let cos = 1.0 / (tangent * tangent + 1.0).sqrt();
                let sin = tangent * cos;
                for row in &mut matrix {
                    (row[p], row[q]) = (cos * row[p] - sin * row[q], sin * row[p] + cos * row[q]);
                }
                rotate_rows(&mut matrix, p, q, cos, sin);
                rotate_rows(&mut vectors, p, q, cos, sin);
            }
        }
        if is_diagonal {
            break;
        }
    }
    let mut result: [(f64, [f64; N]); N] = std::array::from_fn(|i| (matrix[i][i], vectors[i]));
    result.sort_by(|a, b| a.0.total_cmp(&b.0));
    result
}

fn rotate_rows<const N: usize>(rows: &mut [[f64; N]; N], p: usize, q: usize, cos: f64, sin: f64) {
    for column in 0..N {
        let (a, b) = (rows[p][column], rows[q][column]);
        rows[p][column] = cos * a - sin * b;
        rows[q][column] = sin * a + cos * b;
    }
}

/// Solves a system whose matrix is symmetric and positive definite. Only its lower half is used.
///
/// # References
///
/// - [Cholesky decomposition](https://en.wikipedia.org/wiki/Cholesky_decomposition)
pub fn solve<const N: usize>(mut matrix: [[f64; N]; N], mut right: [f64; N]) -> Option<[f64; N]> {
    for i in 0..N {
        for j in 0..=i {
            let known: f64 = (0..j).map(|k| matrix[i][k] * matrix[j][k]).sum();
            let rest = matrix[i][j] - known;
            if i == j {
                if rest.is_nan() || rest <= 0.0 {
                    return None;
                }
                matrix[i][i] = rest.sqrt();
            } else {
                matrix[i][j] = rest / matrix[j][j];
            }
        }
    }
    for i in 0..N {
        let known: f64 = (0..i).map(|k| matrix[i][k] * right[k]).sum();
        right[i] = (right[i] - known) / matrix[i][i];
    }
    for i in (0..N).rev() {
        let known: f64 = (i + 1..N).map(|k| matrix[k][i] * right[k]).sum();
        right[i] = (right[i] - known) / matrix[i][i];
    }
    Some(right)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    proptest! {
        #[test]
        fn eigenvectors_and_solutions_fulfil_their_equations(
            entries in prop::array::uniform16(-10.0..10.0),
            right in prop::array::uniform4(-10.0..10.0),
        ) {
            let matrix: [[f64; 4]; 4] =
                std::array::from_fn(|i| std::array::from_fn(|j| entries[i.min(j) * 4 + i.max(j)]));
            let times = |matrix: &[[f64; 4]; 4], vector: [f64; 4]| -> [f64; 4] {
                std::array::from_fn(|i| (0..4).map(|j| matrix[i][j] * vector[j]).sum())
            };
            for (value, vector) in eigen(matrix) {
                let product = times(&matrix, vector);
                for i in 0..4 {
                    prop_assert!((product[i] - value * vector[i]).abs() < 1e-9);
                }
            }
            // The product of a matrix with itself, and a little more, is positive definite.
            let mut square: [[f64; 4]; 4] =
                std::array::from_fn(|i| times(&matrix, matrix[i]));
            (0..4).for_each(|i| square[i][i] += 1.0);
            let solution = solve(square, right).unwrap();
            let product = times(&square, solution);
            for i in 0..4 {
                prop_assert!((product[i] - right[i]).abs() < 1e-6);
            }
        }
    }
}
