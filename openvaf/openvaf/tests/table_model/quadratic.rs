//! `2`, the quadratic spline of `$table_model()` (Verilog-AMS 2023, 9.21.4).
//!
//! "Quadratic splines are similar to cubic splines, offering more efficient evaluation
//! with generally less favorable interpolation results. Again one should attempt to avoid
//! end point discontinuities, though it is not always possible in this case." The
//! standard has no formula for it. The spline here is a parabola between two samples, and
//! where two parabolas meet they have the same slope. That leaves one slope free:
//! - an end with `C` has no slope, as it is for the cubic spline;
//! - of two ends with `C` both cannot have none: the squares of the two slopes sum to the
//!   least that they can;
//! - without an end with `C` the spline is the one that bends least.
//!
//! What a module has is compared with the look-up of the tests, which has the slopes from
//! the whole system of their equations (`slopes` in the module above), and with values
//! that are worked out by hand here.

use super::*;

/// The values and the slopes of `y = $table_model(V(a), xs, fs, ctrl)` at the potentials
/// `at` of a: `(a, y, slope)`
fn by_hand(test: &str, rows: &[Vec<f64>], ctrl: &str, at: &[(f64, f64, f64)]) -> Result<()> {
    for compact in [true, false] {
        let stmts = format!("y = {};", call(&[IN_A], rows, Some(ctrl)));
        let desc = compile(test, 0, compact, &src("", &stmts)).expect("the module compiles");
        for &(a, y, slope) in at {
            let got = evaluate(desc, [a, 0.0, 0.0])?;
            assert!(
                !got.fatal
                    && close(got.y, y, 1e-14, 1.0)
                    && close(got.jacobian[0][A], slope, 1e-14, 1.0),
                "compact={compact}, {ctrl:?} at {a}: {} with the slope {}, expected {y} and \
                 {slope}; said {:?}",
                got.y,
                got.jacobian[0][A],
                got.said
            );
        }
    }
    Ok(())
}

/// One input: every way to go on beyond the ends, against the second look-up and against
/// values that are worked out by hand
pub fn one_input() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let mut cases = Vec::new();
    for ctrl in ["2", "2L", "2LL", "2C", "2CC", "2CL", "2LC", "2;1"] {
        cases.push(case(&[IN_A], &rows, Some(ctrl)));
    }
    // an input that is made of two potentials, and one that is a product
    cases.push(case(&[IN_BC], &rows, Some("2")));
    cases.push(case(&[IN_AC], &rows, Some("2CL")));
    check("quadratic_one_input", &cases, &along_a(&ONE_INPUT_AT))?;

    // Through (0, 0), (1, 1) and (2, 0) the spline that bends least is one parabola,
    // 2 x - x^2, and beyond the samples a straight line with the slope at the end
    let hat = [vec![0.0, 0.0], vec![1.0, 1.0], vec![2.0, 0.0]];
    by_hand(
        "quadratic_hat",
        &hat,
        "2",
        &[
            (0.5, 0.75, 1.0),
            (0.0, 0.0, 2.0),
            (-2.0, -4.0, 2.0),
            (1.0, 1.0, 0.0),
            (1.5, 0.75, -1.0),
            (2.0, 0.0, -2.0),
            (3.0, -2.0, -2.0),
        ],
    )?;
    // No slope at the low end: the slopes at the samples are 0, 2 and -4. Beyond the low
    // end the value of the end, beyond the high one the straight line.
    by_hand(
        "quadratic_hat_cl",
        &hat,
        "2CL",
        &[
            (0.5, 0.25, 1.0),
            (0.0, 0.0, 0.0),
            (-2.0, 0.0, 0.0),
            (1.0, 1.0, 2.0),
            (1.5, 1.25, -1.0),
            (3.0, -4.0, -4.0),
        ],
    )?;
    // No slope at the high end: the mirror image, with the slopes 4, -2 and 0
    by_hand(
        "quadratic_hat_lc",
        &hat,
        "2LC",
        &[
            (0.5, 1.25, 1.0),
            (-1.0, -4.0, 4.0),
            (1.0, 1.0, -2.0),
            (1.5, 0.25, -1.0),
            (2.0, 0.0, 0.0),
            (3.0, 0.0, 0.0),
        ],
    )?;
    // Two ends with C. Through (0, 0) and (1, 1) the slopes are 1 and 1: their squares
    // sum to the least for slopes whose mean is 1.
    let two = [vec![0.0, 0.0], vec![1.0, 1.0]];
    by_hand("quadratic_two_c", &two, "2C", &[(0.5, 0.5, 1.0), (-1.0, 0.0, 0.0), (2.0, 1.0, 0.0)])?;
    // Through (0, 0), (1, 1) and (2, 3): the slopes z, 2 - z and 2 + z, and z = -1 has the
    // least of z^2 + (2 + z)^2
    let three = [vec![0.0, 0.0], vec![1.0, 1.0], vec![2.0, 3.0]];
    by_hand(
        "quadratic_three_c",
        &three,
        "2C",
        &[(0.5, 0.0, 1.0), (1.5, 2.25, 2.0), (0.0, 0.0, -1.0), (1.0, 1.0, 3.0), (2.5, 3.0, 0.0)],
    )?;
    // Samples that are not as far from one another: (0, 0), (1, 1) and (3, 1). The slopes
    // are z, 2 - z and z - 2, and the spline bends by (2 - 2 z)^2 / 1 + (2 z - 4)^2 / 2,
    // which is least for z = 4/3.
    let uneven = [vec![0.0, 0.0], vec![1.0, 1.0], vec![3.0, 1.0]];
    by_hand(
        "quadratic_uneven",
        &uneven,
        "2",
        &[
            (0.5, 7.0 / 12.0, 1.0),
            (0.0, 0.0, 4.0 / 3.0),
            (1.0, 1.0, 2.0 / 3.0),
            (2.0, 4.0 / 3.0, 0.0),
            (3.0, 1.0, -2.0 / 3.0),
            (4.5, 0.0, -2.0 / 3.0),
            (-1.5, -2.0, 4.0 / 3.0),
        ],
    )?;
    // two samples: a straight line
    by_hand("quadratic_two", &two, "2", &[(0.25, 0.25, 1.0), (-3.0, -3.0, 1.0), (5.0, 5.0, 1.0)])
}

/// An end with `E`, and inputs that are no numbers
pub fn ends_and_no_numbers() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let cases: Vec<Case> = ["2E", "2EL", "2LE", "2CE", "2EC"]
        .into_iter()
        .map(|ctrl| case(&[IN_A], &rows, Some(ctrl)))
        .collect();
    check("quadratic_error_ends", &cases, &along_a(&ONE_INPUT_AT))?;

    // The potential of c is 0: the root of -1 is no number, and 1.0 / V(c) is infinite.
    // The samples go from (-2, 3) to (4, 6).
    let columns = format!("{}, {}", pattern(&rows, 0), pattern(&rows, 1));
    let inf = f64::INFINITY;
    let cases: [(&str, &str, Option<f64>); 6] = [
        ("sqrt(V(c) - 1.0)", "2", Some(f64::NAN)),
        ("sqrt(V(c) - 1.0)", "2E", Some(f64::NAN)),
        ("1.0 / V(c)", "2C", Some(6.0)),
        ("-1.0 / V(c)", "2C", Some(3.0)),
        ("1.0 / V(c)", "2E", None),
        // the straight line beyond the high end rises or falls: its value is infinite
        ("1.0 / V(c)", "2", Some(inf)),
    ];
    for compact in [true, false] {
        for (k, &(input, ctrl, value)) in cases.iter().enumerate() {
            let stmts = format!("y = $table_model({input}, {columns}, {ctrl:?});");
            let desc = compile("quadratic_no_numbers", k, compact, &src("", &stmts))
                .expect("the module compiles");
            let at = evaluate(desc, [2.0, 0.5, 0.0])?;
            let what = format!("compact={compact} {stmts}: y is {}, said {:?}", at.y, at.said);
            match value {
                None => assert!(at.fatal && at.said.len() == 1, "{what}; expected an error"),
                Some(value) if value.is_nan() => assert!(at.y.is_nan() && !at.fatal, "{what}"),
                Some(value) if value.is_infinite() => {
                    assert!(at.y.is_infinite() && !at.fatal, "{what}")
                }
                Some(value) => assert!(at.y == value && !at.fatal, "{what}; expected {value}"),
            }
        }
    }
    Ok(())
}

/// Two and three inputs: a quadratic spline through isolines, splines of isolines, and the
/// other ways to interpolate with them
pub fn several_inputs() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // "f(x,y)=0.5x + y": a plane is what the spline that bends least gives back, also
    // beyond the samples
    let plane = isolines_of_the_standard(|x, y| 0.5 * x + y);
    let cases = [
        case(&[IN_B, IN_A], &plane, Some("2,2")),
        case(&[IN_B, IN_A], &plane, Some("2,1")),
        case(&[IN_B, IN_A], &plane, Some("3,2")),
    ];
    check("quadratic_plane", &cases, &two_input_points())?;
    for (k, case) in cases.iter().enumerate() {
        let desc = compile("quadratic_plane", k, true, &src("", &case.stmts)).unwrap();
        for v in two_input_points() {
            let at = evaluate(desc, v)?;
            let plane = 0.5 * v[A] + v[B];
            assert!(
                close(at.y, plane, 1e-13, 1.0)
                    && close(at.jacobian[0][A], 0.5, 1e-13, 1.0)
                    && close(at.jacobian[0][B], 1.0, 1e-13, 1.0),
                "{} at {v:?}: {} with the slopes {:?}, expected {plane}, 0.5 and 1",
                case.stmts,
                at.y,
                at.jacobian[0]
            );
        }
    }

    let rows = isolines_of_the_standard(hill);
    let cases: Vec<Case> = [
        "2,2", "2,3", "3,2", "1,2", "2,1", "D,2", "2,D", "2C,2", "2,2C", "2CL,2LC", "2E,2", "2,2E",
        "2C,3C", "2LC,1E",
    ]
    .into_iter()
    .map(|ctrl| case(&[IN_B, IN_A], &rows, Some(ctrl)))
    .collect();
    check("quadratic_two_inputs", &cases, &two_input_points())?;

    // three inputs, with isolines that do not have the same samples
    let f = |z: f64, y: f64, x: f64| (0.4 * x).cos() * (1.0 + 0.5 * y) + z * z * x - 0.3 * z * y;
    let mut rows = Vec::new();
    for (z, ys) in [
        (-1.0, vec![0.0, 1.0, 2.0]),
        (0.5, vec![-0.5, 1.5]),
        (1.25, vec![0.0, 0.5, 2.0]),
        (2.0, vec![0.0, 0.75, 1.0]),
    ] {
        for (k, y) in ys.into_iter().enumerate() {
            let xs: &[f64] = if k % 2 == 0 { &[-1.0, 0.5, 2.0, 3.0] } else { &[-0.5, 1.0, 2.5] };
            for &x in xs {
                rows.push(vec![z, y, x, f(z, y, x)]);
            }
        }
    }
    let cases: Vec<Case> =
        ["2,2,2", "2,3,1", "3,2,D", "1,2C,2", "D,2,3", "2CL,1,2LC", "2,D,2E", ",2,"]
            .into_iter()
            .map(|ctrl| case(&[IN_C, IN_B, IN_A], &rows, Some(ctrl)))
            .collect();
    let mut points = Vec::new();
    for a in [-2.0, -1.0, 0.25, 1.0, 2.75, 4.0] {
        for b in [-1.0, 0.0, 0.375, 1.0, 1.25, 2.5] {
            for c in [-1.5, -1.0, -0.25, 0.5, 0.875, 1.25, 2.0, 3.0] {
                points.push([a, b, c]);
            }
        }
    }
    check("quadratic_three_inputs", &cases, &points)
}

/// The derivatives: `ddx()` of a quadratic spline, and the derivative of that. Between
/// two samples the first derivative is a straight line, the second one is a constant and
/// there is no third one. On a sample the second derivative is that of the piece above,
/// on the last one that of the piece below.
pub fn derivatives() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let two = isolines_of_the_standard(hill);
    let mut differences = Vec::new();

    // (statements, the function that is differentiated, the potential of the derivative)
    let cases: Vec<(String, Value, usize)> = vec![
        (
            format!("y = ddx({}, V(a));", call(&[IN_A], &rows, Some("2"))),
            expected(&[IN_A], &rows, Some("2")),
            A,
        ),
        (
            format!("y = ddx({}, V(a));", call(&[IN_A], &rows, Some("2C"))),
            expected(&[IN_A], &rows, Some("2C")),
            A,
        ),
        (
            format!("y = ddx({}, V(c));", call(&[IN_AC], &rows, Some("2"))),
            expected(&[IN_AC], &rows, Some("2")),
            C,
        ),
        (
            format!("y = ddx({}, V(b));", call(&[IN_B, IN_A], &two, Some("2,2"))),
            expected(&[IN_B, IN_A], &two, Some("2,2")),
            B,
        ),
        (
            format!("y = ddx({}, V(a));", call(&[IN_B, IN_A], &two, Some("3,2"))),
            expected(&[IN_B, IN_A], &two, Some("3,2")),
            A,
        ),
        (
            format!("y = ddx({}, V(b));", call(&[IN_B, IN_A], &two, Some("2,1"))),
            expected(&[IN_B, IN_A], &two, Some("2,1")),
            B,
        ),
    ];
    // away from the samples, where a second derivative has a jump
    let mut points = Vec::new();
    for a in [-3.3, -1.7, -0.6, 0.3, 1.4, 2.2, 3.1, 4.6, 5.2, 7.9] {
        for b in [-0.4, 0.15, 0.35, 0.6, 0.9, 1.3] {
            points.push([a, b, 0.8]);
        }
    }
    for compact in [true, false] {
        for (k, (stmts, value, by)) in cases.iter().enumerate() {
            let Some(desc) = compile("quadratic_ddx", k, compact, &src("", stmts)) else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            let d = |v: [f64; 3]| {
                value(D::var(v[A], A), D::var(v[B], B), D::var(v[C], C)).unwrap().d[*by]
            };
            for &v in &points {
                let what = format!("compact={compact} {stmts} at {v:?}");
                let at = evaluate(desc, v)?;
                if at.fatal || !close(at.y, d(v), 1e-10, 1e-2) {
                    differences.push(format!("{what}: y is {}, expected {}", at.y, d(v)));
                    continue;
                }
                // the derivative of y by each potential: the difference quotient of what
                // the look-up of the tests has for the derivative
                for (col, name) in ["a", "b", "c"].into_iter().enumerate() {
                    let h = 1e-6;
                    let (mut up, mut down) = (v, v);
                    up[col] += h;
                    down[col] -= h;
                    let slope = (d(up) - d(down)) / (2.0 * h);
                    let got = at.jacobian[0][col];
                    if !close(got, slope, 1e-6, 1e-2) {
                        differences.push(format!(
                            "{what}: the derivative of the flow by {name} is {got}, the slope of \
                             the derivative is {slope}"
                        ));
                    }
                }
            }
        }

        // the second derivative, on samples too, and the third one, which is none
        for (k, ctrl) in ["2", "2C", "2CL", "2LC"].into_iter().enumerate() {
            let stmts = format!("y = ddx(ddx({}, V(a)), V(a));", call(&[IN_A], &rows, Some(ctrl)));
            let value = expected(&[IN_A], &rows, Some(ctrl));
            let Some(desc) = compile("quadratic_second", k, compact, &src("", &stmts)) else {
                differences.push(format!("compact={compact} {stmts}: does not compile"));
                continue;
            };
            let d = |a: f64| value(D::var(a, A), D::var(0.0, B), D::var(0.0, C)).unwrap().d[A];
            for a in [-3.3, -2.0, -1.7, -1.0, -0.6, 0.0, 0.3, 1.0, 1.4, 2.5, 3.1, 4.0, 4.6] {
                // two values of the first derivative in the piece that counts on a sample
                let h = if a == 4.0 { -1e-3 } else { 1e-3 };
                let second = (d(a + h) - d(a)) / h;
                let at = evaluate(desc, [a, 0.0, 0.0])?;
                let what = format!("compact={compact} {stmts} at {a}");
                if at.fatal || !close(at.y, second, 1e-9, 1e-2) {
                    differences.push(format!("{what}: y is {}, expected {second}", at.y));
                } else if at.jacobian[0][A] != 0.0 {
                    differences.push(format!(
                        "{what}: the derivative of the flow by a is {}, and a parabola has no \
                         third derivative",
                        at.jacobian[0][A]
                    ));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

/// The spline of the samples in a mirror is the spline in a mirror: neither end comes
/// first. That holds for the spline that bends least and for two ends with `C`; an end
/// with `C` and one with `L` change places.
pub fn in_a_mirror() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    let rows = one_input_rows();
    let mirrored: Vec<Vec<f64>> = rows.iter().rev().map(|row| vec![-row[0], row[1]]).collect();
    for compact in [true, false] {
        for (k, (ctrl, other)) in
            [("2", "2"), ("2C", "2C"), ("2CL", "2LC"), ("2LC", "2CL")].into_iter().enumerate()
        {
            let stmts = format!(
                "y = {} + 1000.0 * {};",
                call(&[IN_A], &rows, Some(ctrl)),
                call(&[IN_B], &mirrored, Some(other))
            );
            let desc =
                compile("quadratic_mirror", k, compact, &src("", &stmts)).expect("it compiles");
            for a in ONE_INPUT_AT {
                // the potential of b is the one of a in the mirror; on a sample the second
                // derivative is that of another piece, the value and the slope are not
                let at = evaluate(desc, [a, -a, 0.0])?;
                let (here, there) = (at.jacobian[0][A], at.jacobian[0][B] / 1000.0);
                let value = at.y / 1001.0;
                assert!(
                    !at.fatal && close(here, -there, 1e-11, 1.0),
                    "compact={compact} {ctrl} at {a}: the slope is {here}, and {there} in the \
                     mirror (the value of both is {value})"
                );
            }
        }
    }
    Ok(())
}

/// Many samples, large and small ones, and samples that are close to one another
pub fn sizes() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    // 2000 samples of a smooth function: the spline that bends least is close to it,
    // within the samples and away from the ends by the square of what is between two
    let n = 2000;
    let f = |x: f64| (0.9 * x).sin() + 0.2 * x;
    let rows: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let x = -5.0 + 10.0 * i as f64 / (n - 1) as f64;
            vec![x, f(x)]
        })
        .collect();
    let cases = [case(&[IN_A], &rows, Some("2")), case(&[IN_A], &rows, Some("2CL"))];
    let at = [-6.0, -5.0, -4.99, -1.2345, 0.0, 0.0025, 3.3333, 4.999, 5.0, 7.5];
    check("quadratic_many", &cases, &along_a(&at))?;
    let desc = compile("quadratic_many", 0, true, &src("", &cases[0].stmts)).unwrap();
    for a in [-4.0, -1.2345, 0.0025, 3.3333] {
        let got = evaluate(desc, [a, 0.0, 0.0])?;
        let slope = 0.9 * (0.9 * a).cos() + 0.2;
        assert!(
            (got.y - f(a)).abs() < 1e-6 && (got.jacobian[0][A] - slope).abs() < 1e-4,
            "2000 samples at {a}: {} with the slope {}, the function has {} and {slope}",
            got.y,
            got.jacobian[0][A],
            f(a)
        );
    }

    // samples of 1e-9 and of 1e9, and samples that are 1e-9 apart
    let small: Vec<Vec<f64>> = one_input_rows().iter().map(|r| vec![r[0], r[1] * 1e-9]).collect();
    let large: Vec<Vec<f64>> = one_input_rows().iter().map(|r| vec![r[0], r[1] * 1e9]).collect();
    let near: Vec<Vec<f64>> = one_input_rows().iter().map(|r| vec![r[0] * 1e-9, r[1]]).collect();
    const IN_NEAR: Input = ("(1e-9 * V(a))", |a, _, _| a * 1e-9);
    let cases = [
        case(&[IN_A], &small, Some("2")),
        case(&[IN_A], &large, Some("2C")),
        case(&[IN_NEAR], &near, Some("2")),
        case(&[IN_NEAR], &near, Some("2LC")),
    ];
    check("quadratic_sizes", &cases, &along_a(&ONE_INPUT_AT))
}
