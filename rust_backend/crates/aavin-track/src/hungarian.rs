/// Exact rectangular minimum-cost linear sum assignment (Hungarian / Kuhn-Munkres).
/// Returns `(row_ind, col_ind)` pairs sorted by row index, matching
/// `scipy.optimize.linear_sum_assignment` semantics for minimizing total cost.
pub fn linear_sum_assignment(rows: usize, cols: usize, costs: &[f64]) -> Vec<(usize, usize)> {
    assert_eq!(costs.len(), rows * cols);
    if rows == 0 || cols == 0 {
        return Vec::new();
    }

    let transposed = rows > cols;
    let (n, m) = if transposed { (cols, rows) } else { (rows, cols) };

    // 1-indexed Kuhn-Munkres with n <= m
    let mut u = vec![0.0f64; n + 1];
    let mut v = vec![0.0f64; m + 1];
    let mut p = vec![0usize; m + 1];
    let mut way = vec![0usize; m + 1];

    let cost_at = |r1: usize, c1: usize| -> f64 {
        let (rr, cc) = if transposed { (c1 - 1, r1 - 1) } else { (r1 - 1, c1 - 1) };
        costs[rr * cols + cc]
    };

    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f64::INFINITY; m + 1];
        let mut used = vec![false; m + 1];

        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f64::INFINITY;
            let mut j1 = 0usize;

            for j in 1..=m {
                if !used[j] {
                    let cur = cost_at(i0, j) - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }

            for j in 0..=m {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }

            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }

        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }

    let mut pairs = Vec::with_capacity(n);
    for j in 1..=m {
        if p[j] != 0 {
            let (r, c) = if transposed { (j - 1, p[j] - 1) } else { (p[j] - 1, j - 1) };
            pairs.push((r, c));
        }
    }
    pairs.sort_unstable_by_key(|&(r, _)| r);
    pairs
}
