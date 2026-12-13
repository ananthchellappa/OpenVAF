use mir_reader::parse_function;
use typed_index_collections::TiSlice;

use crate::{Data, Interpreter};

/// The interpreter converts a real as a compiled module and the constant folding do
/// (`mir_llvm`, `mir_opt::const_eval`): to an integer by rounding, half away from zero,
/// with the largest or the smallest integer beyond the range and 0 for a NaN; to a boolean
/// that is true for every real but 0.
#[test]
fn casts_of_a_real() {
    let src = r##"
        function %casts(v10) {
        block0:
            v20 = ficast v10
            v21 = fbcast v10
        }
    "##;
    let (func, _) = parse_function(src).unwrap();
    let reals = [
        (2.75, 3),
        (-2.75, -3),
        (2.5, 3),
        (-2.5, -3),
        (0.4, 0),
        (-0.4, 0),
        (0.0, 0),
        (2147483647.4, i32::MAX),
        (2147483647.5, i32::MAX),
        (3.0e9, i32::MAX),
        (-3.0e9, i32::MIN),
        (4294967299.0, i32::MAX),
        (1.0e30, i32::MAX),
        (-1.0e30, i32::MIN),
        (f64::INFINITY, i32::MAX),
        (f64::NEG_INFINITY, i32::MIN),
        (f64::NAN, 0),
    ];
    for (real, integer) in reals {
        let mut interpret = Interpreter::new(
            &func,
            TiSlice::from_ref(&[]),
            TiSlice::from_ref(Data::from_f64_slice(&[real])),
        );
        interpret.run();
        let found: i32 = interpret.state.read(20u32.into());
        assert_eq!(found, integer, "the integer of {real:?}");
        let found: bool = interpret.state.read(21u32.into());
        assert_eq!(found, real != 0.0, "the boolean of {real:?}");
    }
}
