/// Exact rectangular minimum-cost linear sum assignment (Hungarian / Kuhn-Munkres).
/// Returns `(row_ind, col_ind)` pairs sorted by row index, matching
/// `scipy.optimize.linear_sum_assignment` semantics for minimizing total cost.
///
/// Validates shape bounds (`rows * cols == costs.len()`), finiteness of all costs, and
/// finite progress in the augmenting path search. Returns `Err` cleanly instead of panicking
/// or hanging on invalid/non-finite matrices.
pub fn try_linear_sum_assignment(
    rows: usize,
    cols: usize,
    costs: &[f64],
) -> Result<Vec<(usize, usize)>, &'static str> {
    let mut ws = HungarianWorkspace::default();
    let mut pairs = Vec::new();
    try_linear_sum_assignment_with_scratch(rows, cols, costs, &mut ws, &mut pairs)?;
    Ok(pairs)
}

/// Rectangular linear sum assignment (`scipy.optimize.linear_sum_assignment` parity)
/// reusing `ws` and `pairs` to avoid per-frame scratch allocations.
pub fn try_linear_sum_assignment_with_scratch(
    rows: usize,
    cols: usize,
    costs: &[f64],
    ws: &mut HungarianWorkspace,
    pairs: &mut Vec<(usize, usize)>,
) -> Result<(), &'static str> {
    pairs.clear();
    let expected = rows
        .checked_mul(cols)
        .ok_or("assignment matrix dimensions overflow")?;
    if costs.len() != expected {
        return Err("assignment cost matrix length mismatch");
    }
    if rows == 0 || cols == 0 {
        return Ok(());
    }
    if costs.iter().any(|c| !c.is_finite()) {
        return Err("assignment cost matrix contains non-finite cost");
    }

    let transposed = rows > cols;
    let (n, m) = if transposed {
        (cols, rows)
    } else {
        (rows, cols)
    };

    // 1-indexed Kuhn-Munkres with n <= m reusing workspace buffers.
    ws.u.clear();
    ws.u.resize(n + 1, 0.0);
    ws.v.clear();
    ws.v.resize(m + 1, 0.0);
    ws.p.clear();
    ws.p.resize(m + 1, 0);
    ws.way.clear();
    ws.way.resize(m + 1, 0);
    ws.minv.clear();
    ws.minv.resize(m + 1, f64::INFINITY);
    ws.used.clear();
    ws.used.resize(m + 1, false);

    let u = &mut ws.u;
    let v = &mut ws.v;
    let p = &mut ws.p;
    let way = &mut ws.way;
    let minv = &mut ws.minv;
    let used = &mut ws.used;

    let cost_at = |r1: usize, c1: usize| -> f64 {
        let (rr, cc) = if transposed {
            (c1 - 1, r1 - 1)
        } else {
            (r1 - 1, c1 - 1)
        };
        costs[rr * cols + cc]
    };

    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        minv.fill(f64::INFINITY);
        used.fill(false);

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

            if j1 == 0 || !delta.is_finite() {
                return Err("hungarian solver failed to make finite progress");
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

    for (j, &row_1based) in p.iter().enumerate().take(m + 1).skip(1) {
        if row_1based != 0 {
            let (r, c) = if transposed {
                (j - 1, row_1based - 1)
            } else {
                (row_1based - 1, j - 1)
            };
            pairs.push((r, c));
        }
    }
    pairs.sort_unstable_by_key(|&(r, _)| r);
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct HungarianWorkspace {
    u: Vec<f64>,
    v: Vec<f64>,
    p: Vec<usize>,
    way: Vec<usize>,
    minv: Vec<f64>,
    used: Vec<bool>,
}

/// Safe wrapper returning `(row_ind, col_ind)` pairs sorted by row index, or empty `Vec`
/// if dimensions are zero/mismatched or costs contain non-finite values.
pub fn linear_sum_assignment(rows: usize, cols: usize, costs: &[f64]) -> Vec<(usize, usize)> {
    try_linear_sum_assignment(rows, cols, costs).unwrap_or_default()
}
