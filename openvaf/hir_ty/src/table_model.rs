//! The arguments of `$table_model` (Verilog-AMS 2023, 9.21): the control string, and what
//! a call needs of the instance.

use hir_def::{ExprId, Type};

/// "Table 9-30—Interpolation control character", without `I`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableInterp {
    /// `D`: "Closest point (discrete) lookup"
    Closest,
    /// `1`: "Linear interpolation (default)"
    Linear,
    /// `2`: "Quadratic spline interpolation"
    Quadratic,
    /// `3`: "Cubic spline interpolation"
    Cubic,
}

impl TableInterp {
    /// The degree of the polynomial that the interpolant is between two samples
    pub fn degree(self) -> u32 {
        match self {
            TableInterp::Closest => 0,
            TableInterp::Linear => 1,
            TableInterp::Quadratic => 2,
            TableInterp::Cubic => 3,
        }
    }

    /// The numbers that a spline has for each of its samples besides the sample: the
    /// second derivative and one for its computation (cubic), or the slope (quadratic).
    /// None for what is no spline (`tm_spline_numbers` in stdlib.c).
    pub fn spline_numbers(self) -> u64 {
        match self {
            TableInterp::Closest | TableInterp::Linear => 0,
            TableInterp::Quadratic => 1,
            TableInterp::Cubic => 2,
        }
    }
}

/// "Table 9-31—Extrapolation control character"
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableExtrap {
    /// `C`: "Constant extrapolation"
    Constant,
    /// `L`: "Linear extrapolation (default)"
    Linear,
    /// `E`: "Error on an extrapolation request"
    Error,
}

/// How one input is looked up: "For each dimension, users may use up to 2 extrapolation
/// method characters to specify the extrapolation method used for each end."
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableDim {
    pub interp: TableInterp,
    /// "the end with the lower coordinate value"
    pub low: TableExtrap,
    pub high: TableExtrap,
}

impl Default for TableDim {
    fn default() -> TableDim {
        TableDim {
            interp: TableInterp::Linear,
            low: TableExtrap::Linear,
            high: TableExtrap::Linear,
        }
    }
}

impl TableDim {
    /// The frequency of `noise_table` and `noise_table_log` (Verilog-AMS 2023, 4.6.4.3):
    /// "For frequencies lower than the lowest frequency in the value set, noise_table()
    /// returns the power specified for the lowest frequency, and for frequencies higher
    /// than the highest frequency, noise_table() returns the power specified for the
    /// highest frequency." What an instance keeps of the pairs is what it keeps of the
    /// samples of a `$table_model` call with this one input ([`TableLayout`]).
    pub const NOISE: TableDim = TableDim {
        interp: TableInterp::Linear,
        low: TableExtrap::Constant,
        high: TableExtrap::Constant,
    };

    /// The input as the look-up of the module (`table_locate` in stdlib.c) reads it
    pub fn encode(self) -> u32 {
        let end = |end| match end {
            TableExtrap::Constant => 0,
            TableExtrap::Linear => 1,
            TableExtrap::Error => 2,
        };
        self.interp.degree() | end(self.low) << 4 | end(self.high) << 8
    }
}

/// A sub-string of the control string, which stands for a column of the data source
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableColumn {
    /// `I`: "Ignore this input column"
    Ignore,
    Input(TableDim),
}

/// "The string consists of a set of comma separated sub-strings followed by a semicolon
/// and the dependent selector."
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableControl {
    pub columns: Vec<TableColumn>,
    /// "The dependent variable selector is a column number allowing us to specify which
    /// dependent variable in the data source we wish to interpolate. This number runs 1
    /// though M with M being the total number of dependent variables specified in the
    /// data source."
    pub dependent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableControlError {
    /// A character that a sub-string cannot have where it stands, in the sub-string `sub`
    /// (counted from 1)
    Char { sub: usize, ch: char },
    /// More than two characters for the ends
    Ends { sub: usize },
    /// The dependent selector is no integer from 1 on
    Selector,
}

impl TableControl {
    /// "Each sub-string associated with interpolation control has at most 3 characters.
    /// The first character controls interpolation", "The remaining character(s) in the
    /// sub-string specify the extrapolation behavior." A sub-string may be empty: "“C,,3”
    /// Data is 3D, equivalent to “1CC, 1LL, 3LL”." Blanks around a sub-string, as in that
    /// description, are no part of it.
    pub fn parse(ctrl: &str) -> Result<TableControl, TableControlError> {
        let (subs, dependent) = match ctrl.split_once(';') {
            Some((subs, selector)) => {
                let selector: u32 =
                    selector.trim().parse().map_err(|_| TableControlError::Selector)?;
                if selector == 0 {
                    return Err(TableControlError::Selector);
                }
                (subs, Some(selector))
            }
            None => (ctrl, None),
        };
        let mut columns = Vec::new();
        if subs.trim().is_empty() {
            return Ok(TableControl { columns, dependent });
        }
        for (sub, text) in subs.split(',').enumerate() {
            let sub = sub + 1;
            let mut chars = text.trim().chars().peekable();
            let interp = match chars.peek() {
                Some('I') => {
                    chars.next();
                    if let Some(ch) = chars.next() {
                        return Err(TableControlError::Char { sub, ch });
                    }
                    columns.push(TableColumn::Ignore);
                    continue;
                }
                Some('D') => Some(TableInterp::Closest),
                Some('1') => Some(TableInterp::Linear),
                Some('2') => Some(TableInterp::Quadratic),
                Some('3') => Some(TableInterp::Cubic),
                _ => None,
            };
            if interp.is_some() {
                chars.next();
            }
            let mut ends = Vec::new();
            for ch in chars {
                ends.push(match ch {
                    'C' => TableExtrap::Constant,
                    'L' => TableExtrap::Linear,
                    'E' => TableExtrap::Error,
                    ch => return Err(TableControlError::Char { sub, ch }),
                });
            }
            // "When no extrapolation method character is given, the linear extrapolation
            // method will be used for both ends as default.", "When one extrapolation
            // method character is given, the specified extrapolation method will be used
            // for both ends. When two extrapolation method characters are given, the first
            // character specifies the extrapolation method used for the end with the lower
            // coordinate value, and the second character is used for the end with the
            // higher coordinate value."
            let (low, high) = match ends[..] {
                [] => (TableExtrap::Linear, TableExtrap::Linear),
                [both] => (both, both),
                [low, high] => (low, high),
                _ => return Err(TableControlError::Ends { sub }),
            };
            columns.push(TableColumn::Input(TableDim {
                interp: interp.unwrap_or(TableInterp::Linear),
                low,
                high,
            }));
        }
        Ok(TableControl { columns, dependent })
    }

    /// The columns of a file that a call with `inputs` inputs reads, counted from 0: one
    /// for each input, from the outermost one, then that of the values; and how each
    /// input is looked up.
    ///
    /// "A table of M dependent variables of dimension N are laid out in N+M columns in the
    /// file, with the independent variables appearing in the first N columns followed by
    /// the dependent variables in the remaining M columns." A sub-string stands for a
    /// column, and one with `I` for a column that is none of the N: "Ignore column 1,
    /// linear interpolation and constant extrapolation in all dimensions, interpolation
    /// applies to dependent variable 3. There are at least 6 column in the data file." An
    /// input without a sub-string has the default one, and the column after those before
    /// it: "Null string, default linear interpolation and extrapolation. Dimensionality of
    /// the data is assumed to be N. Column N+1 is taken as the dependent."
    pub fn file_columns(
        &self,
        inputs: usize,
    ) -> Result<(Vec<TableDim>, Vec<u32>), TableModelError> {
        let mut dims = Vec::new();
        let mut columns = Vec::new();
        for (column, sub) in self.columns.iter().enumerate() {
            if let TableColumn::Input(dim) = *sub {
                dims.push(dim);
                columns.push(column as u32);
            }
        }
        if dims.len() > inputs {
            return Err(TableModelError::FileInputs { inputs, subs: dims.len() });
        }
        let mut next = self.columns.len() as u32;
        while dims.len() < inputs {
            dims.push(TableDim::default());
            columns.push(next);
            next = next.checked_add(1).ok_or(TableModelError::TooLarge)?;
        }
        // "This is the default behavior when there are multiple dependent variables in the
        // file and there is no dependent variable selector specified in the control string"
        let selector = self.dependent.unwrap_or(1);
        columns.push(next.checked_add(selector - 1).ok_or(TableModelError::TooLarge)?);
        Ok((dims, columns))
    }
}

/// The most inputs of a call (`TM_MAX_DIM` in stdlib.c)
pub const TABLE_MAX_INPUTS: usize = 16;
/// The most coefficients of a look-up
pub const TABLE_MAX_COEFFS: u64 = 4096;
/// The most doubles that an instance keeps for a call
pub const TABLE_MAX_SIZE: u64 = 1 << 27;

/// What a call keeps in the instance, in doubles (`tm_layout` in stdlib.c computes the
/// same): two for the state, the coefficients of the last look-up, its inputs, the
/// samples, and what the look-up needs besides.
///
/// The samples of a file are not in the instance (`points` is 0 for them): the instances
/// of a library share what the module reads from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TableLayout {
    /// The number of coefficients of a look-up: the product of (degree + 1) of the inputs
    pub coeffs: u32,
    /// Where the coefficients are
    pub coeffs_at: u32,
    /// Where the inputs of the look-up are
    pub inputs_at: u32,
    /// Where the samples are: for each one the inputs from the outermost one and the value
    pub rows_at: u32,
    pub size: u32,
}

impl TableLayout {
    /// `None` if the call is beyond the limits ([`TABLE_MAX_INPUTS`], [`TABLE_MAX_COEFFS`],
    /// [`TABLE_MAX_SIZE`])
    pub fn new(dims: &[TableDim], points: u32) -> Option<TableLayout> {
        let n = points as u64;
        let ndim = dims.len();
        if ndim == 0 || ndim > TABLE_MAX_INPUTS {
            return None;
        }
        // stride[k]: the number of coefficients of the inputs from k on
        let mut stride = vec![1u64; ndim + 1];
        for k in (0..ndim).rev() {
            stride[k] = stride[k + 1] * (dims[k].interp.degree() as u64 + 1);
            if stride[k] > TABLE_MAX_COEFFS {
                return None;
            }
        }
        let coeffs_at = 2u64;
        let inputs_at = coeffs_at + stride[0];
        let rows_at = inputs_at + ndim as u64;
        let mut size = rows_at + n * (ndim as u64 + 1);
        size += n * dims[ndim - 1].interp.spline_numbers();
        for k in 0..ndim {
            let spline = dims[k].interp.spline_numbers();
            size += if spline == 0 {
                2 * stride[k + 1]
            } else if k + 1 == ndim {
                0
            } else {
                n * (stride[k + 1] + 1 + spline)
            };
            if size > TABLE_MAX_SIZE {
                return None;
            }
        }
        Some(TableLayout {
            coeffs: stride[0] as u32,
            coeffs_at: coeffs_at as u32,
            inputs_at: inputs_at as u32,
            rows_at: rows_at as u32,
            size: size as u32,
        })
    }
}

/// A call of `$table_model`, as the inference has it
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableModel {
    /// The table_inputs, from the outermost one
    pub inputs: Vec<ExprId>,
    /// How each input is looked up
    pub dims: Vec<TableDim>,
    pub source: TableSource,
}

/// "table_data_source ::= file_name | table_model_array"
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableSource {
    Arrays {
        /// The arrays of the inputs in the order of the inputs, without those that are
        /// ignored, and the array of the values
        columns: Vec<ExprId>,
        /// The number of samples: of elements of each array
        points: u32,
    },
    /// "file_name ::= string_literal | string_parameter"
    File {
        name: ExprId,
        /// The columns that the call reads ([`TableControl::file_columns`])
        columns: Vec<u32>,
    },
}

impl TableModel {
    /// The number of samples that the instance keeps: those of arrays
    pub fn points(&self) -> u32 {
        match self.source {
            TableSource::Arrays { points, .. } => points,
            TableSource::File { .. } => 0,
        }
    }
}

/// What is wrong with a call of `noise_table` or `noise_table_log` (Verilog-AMS 2023,
/// 4.6.4.3 and 4.6.4.4)
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoiseTableError {
    /// The vector has `len` values. "When the input is a vector it contains pairs of real
    /// numbers: the first number in each pair is the frequency in Hertz and the second is
    /// the power."
    Pairs { len: u32 },
    /// The vector is an array variable. "The vector can either be specified as an array
    /// parameter or an array assignment pattern."
    Variable,
    /// The first argument is neither a vector nor the name of a file
    Input,
    /// "The file name argument shall be constant and will be either a string literal or a
    /// string parameter."
    FileName,
    /// The name of the noise source is no string literal
    Name,
}

/// What is wrong with a call of `$table_model`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableModelError {
    /// The first argument is the data source
    NoInput,
    /// There is nothing but inputs
    NoSource,
    /// The name of the file is neither a string literal nor a string parameter
    FileName,
    /// More arguments after the name of the file than the control string: `args` of them
    AfterFile {
        args: usize,
    },
    /// More sub-strings of inputs than inputs, for a file
    FileInputs {
        inputs: usize,
        subs: usize,
    },
    /// The control string is no string literal
    ControlNotLiteral,
    Control(TableControlError),
    /// An array of values that are no numbers
    ElemTy {
        found: Type,
    },
    /// A single array: the values without an input
    Arrays,
    /// More sub-strings than arrays of inputs
    Columns {
        subs: usize,
        arrays: usize,
    },
    /// The number of inputs is not the number of arrays that are not ignored
    Inputs {
        inputs: usize,
        arrays: usize,
    },
    /// The arrays have one dependent variable
    Dependent {
        selector: u32,
    },
    /// An array has another number of elements than the first one
    Len {
        expected: u32,
        found: u32,
    },
    /// Fewer samples than two for each input
    Points {
        points: u32,
        inputs: usize,
    },
    /// Beyond [`TABLE_MAX_INPUTS`], [`TABLE_MAX_COEFFS`] or [`TABLE_MAX_SIZE`]
    TooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dim(interp: TableInterp, low: TableExtrap, high: TableExtrap) -> TableColumn {
        TableColumn::Input(TableDim { interp, low, high })
    }

    /// "Table 9-32—Example control strings"
    #[test]
    fn the_control_strings_of_the_standard() {
        use TableExtrap::{Constant as C, Linear as L};
        use TableInterp::{Closest, Cubic, Linear};
        let parse = |ctrl| TableControl::parse(ctrl).unwrap();
        // "Null string, default linear interpolation and extrapolation."
        assert_eq!(parse(""), TableControl { columns: vec![], dependent: None });
        // "Data is 2-D, linear interpolation and extrapolation in both dimensions."
        let linear = dim(Linear, L, L);
        assert_eq!(parse("1L,1L").columns, vec![linear, linear]);
        // "Same as above, extrapolation method specified for both ends in each dimension."
        assert_eq!(parse("1LL,1LL"), parse("1L,1L"));
        // "Same as above, dependent variable 1 is specified."
        let with = parse("1LL,1LL;1");
        assert_eq!((with.columns, with.dependent), (vec![linear, linear], Some(1)));
        // "Closest point lookup in the outer dimension, linear interpolation on dimension
        // two and cubic spline interpolation on the inner dimension."
        assert_eq!(parse("D,1,3").columns, vec![dim(Closest, L, L), linear, dim(Cubic, L, L)]);
        // "Ignore column 1, linear interpolation and constant extrapolation in all
        // dimensions, interpolation applies to dependent variable 3."
        let constant = dim(Linear, C, C);
        let ignore = parse("I,1CC,1CC;3");
        assert_eq!(ignore.columns, vec![TableColumn::Ignore, constant, constant]);
        assert_eq!(ignore.dependent, Some(3));
        // "Cubic spline interpolation in dimension 3, (column 1), closest lookup in
        // dimension 2 (column 2), ignore column 3, and use linear interpolation on the
        // innermost dimension (dimension 1, column 4). Interpolate dependent variable 3"
        let four = parse("3,D,I,1;3");
        assert_eq!(
            four.columns,
            vec![dim(Cubic, L, L), dim(Closest, L, L), TableColumn::Ignore, linear]
        );
        // "Data is 3D, equivalent to “1CC, 1LL, 3LL”."
        assert_eq!(parse("C,,3"), parse("1CC, 1LL, 3LL"));
        assert_eq!(parse("C,,3").columns, vec![constant, linear, dim(Cubic, L, L)]);
    }

    #[test]
    fn the_ends_and_the_errors_of_a_control_string() {
        use TableExtrap::{Constant as C, Error as E, Linear as L};
        use TableInterp::{Closest, Cubic, Linear, Quadratic};
        let parse = |ctrl| TableControl::parse(ctrl).map(|ctrl| ctrl.columns);
        assert_eq!(parse("3CE"), Ok(vec![dim(Cubic, C, E)]));
        assert_eq!(parse("EL"), Ok(vec![dim(Linear, E, L)]));
        assert_eq!(parse("DE"), Ok(vec![dim(Closest, E, E)]));
        assert_eq!(parse("2"), Ok(vec![dim(Quadratic, L, L)]));
        assert_eq!(parse(" 1C , 3 "), Ok(vec![dim(Linear, C, C), dim(Cubic, L, L)]));
        // a sub-string that is not there is one, a string of blanks is none
        assert_eq!(parse(","), Ok(vec![dim(Linear, L, L); 2]));
        assert_eq!(parse("  "), Ok(vec![]));
        assert_eq!(TableControl::parse(";2").map(|ctrl| ctrl.dependent), Ok(Some(2)));

        assert_eq!(parse("4"), Err(TableControlError::Char { sub: 1, ch: '4' }));
        assert_eq!(parse("1,1X"), Err(TableControlError::Char { sub: 2, ch: 'X' }));
        assert_eq!(parse("L1"), Err(TableControlError::Char { sub: 1, ch: '1' }));
        assert_eq!(parse("1l"), Err(TableControlError::Char { sub: 1, ch: 'l' }));
        assert_eq!(parse("d"), Err(TableControlError::Char { sub: 1, ch: 'd' }));
        assert_eq!(parse("IC"), Err(TableControlError::Char { sub: 1, ch: 'C' }));
        assert_eq!(parse("1 L"), Err(TableControlError::Char { sub: 1, ch: ' ' }));
        assert_eq!(parse("1,,3CLE"), Err(TableControlError::Ends { sub: 3 }));
        assert_eq!(parse("1;"), Err(TableControlError::Selector));
        assert_eq!(parse("1;0"), Err(TableControlError::Selector));
        assert_eq!(parse("1;x"), Err(TableControlError::Selector));
        assert_eq!(parse("1;1;1"), Err(TableControlError::Selector));
        assert_eq!(parse("1;-1"), Err(TableControlError::Selector));
    }

    /// The columns of a file for "Table 9-32—Example control strings"
    #[test]
    fn the_columns_of_a_file() {
        use TableExtrap::{Constant as C, Linear as L};
        use TableInterp::{Closest, Cubic, Linear};
        let d = |interp, low, high| TableDim { interp, low, high };
        let columns = |ctrl, inputs| TableControl::parse(ctrl).unwrap().file_columns(inputs);
        let linear = d(Linear, L, L);
        // "Null string, default linear interpolation and extrapolation. Dimensionality of
        // the data is assumed to be N. Column N+1 is taken as the dependent."
        assert_eq!(columns("", 2), Ok((vec![linear; 2], vec![0, 1, 2])));
        assert_eq!(columns("", 1), Ok((vec![linear], vec![0, 1])));
        assert_eq!(columns("1L,1L", 2), columns("", 2));
        // "Same as above, dependent variable 1 is specified. This is the default behavior
        // when there are multiple dependent variables in the file and there is no
        // dependent variable selector specified in the control string"
        assert_eq!(columns("1LL,1LL;1", 2), columns("", 2));
        assert_eq!(columns(";2", 2), Ok((vec![linear; 2], vec![0, 1, 3])));
        // "Ignore column 1, linear interpolation and constant extrapolation in all
        // dimensions, interpolation applies to dependent variable 3. There are at least 6
        // column in the data file."
        let constant = d(Linear, C, C);
        assert_eq!(columns("I,1CC,1CC;3", 2), Ok((vec![constant; 2], vec![1, 2, 5])));
        // "Cubic spline interpolation in dimension 3, (column 1), closest lookup in
        // dimension 2 (column 2), ignore column 3, and use linear interpolation on the
        // innermost dimension (dimension 1, column 4). Interpolate dependent variable 3
        // (column 7). This file has at least 7 columns."
        assert_eq!(
            columns("3,D,I,1;3", 3),
            Ok((vec![d(Cubic, L, L), d(Closest, L, L), linear], vec![0, 1, 3, 6]))
        );
        // "Data is 3D, equivalent to “1CC, 1LL, 3LL”."
        assert_eq!(
            columns("C,,3", 3),
            Ok((vec![constant, linear, d(Cubic, L, L)], vec![0, 1, 2, 3]))
        );

        // an input without a sub-string reads the column after those of the sub-strings
        assert_eq!(columns("D", 2), Ok((vec![d(Closest, L, L), linear], vec![0, 1, 2])));
        assert_eq!(columns("I", 1), Ok((vec![linear], vec![1, 2])));
        assert_eq!(columns("I,I", 2), Ok((vec![linear; 2], vec![2, 3, 4])));
        assert_eq!(columns("1,I", 1), Ok((vec![linear], vec![0, 2])));
        assert_eq!(columns("1,I;2", 1), Ok((vec![linear], vec![0, 3])));
        // more sub-strings of inputs than inputs
        assert_eq!(columns("1,1", 1), Err(TableModelError::FileInputs { inputs: 1, subs: 2 }));
        assert_eq!(columns("1,I,3,D", 2), Err(TableModelError::FileInputs { inputs: 2, subs: 3 }));
        // a column that no number counts
        assert_eq!(columns(";4294967295", 2), Err(TableModelError::TooLarge));
        assert_eq!(columns(";4294967294", 1), Ok((vec![linear], vec![0, 4294967294])));
    }

    /// The sizes that `tm_layout` of stdlib.c has for the same calls
    #[test]
    fn the_layout() {
        let d = |interp| TableDim { interp, ..TableDim::default() };
        let (closest, linear, cubic) =
            (d(TableInterp::Closest), d(TableInterp::Linear), d(TableInterp::Cubic));
        let layout = |dims: &[TableDim], n| TableLayout::new(dims, n).unwrap();
        // one input, linear: 2, 2 coefficients, 1 input, n rows of 2, and 2 for the two
        // samples around the input
        let one = layout(&[linear], 6);
        assert_eq!(
            (one.coeffs, one.coeffs_at, one.inputs_at, one.rows_at, one.size),
            (2, 2, 4, 5, 5 + 12 + 2)
        );
        // one input, cubic: 4 coefficients, and 2 n for the spline
        let one = layout(&[cubic], 6);
        assert_eq!((one.coeffs, one.rows_at, one.size), (4, 7, 7 + 12 + 12));
        // closest point: one coefficient
        assert_eq!(layout(&[closest], 3).size, 2 + 1 + 1 + 6 + 2);
        // two inputs: cubic outside, linear inside: 8 coefficients; n (2 + 3) for the
        // spline through the isolines, 2 for the samples of an isoline
        let two = layout(&[cubic, linear], 12);
        assert_eq!((two.coeffs, two.rows_at, two.size), (8, 12, 12 + 36 + 12 * 5 + 2));
        // linear outside, cubic inside: 2 * 4 for two isolines, 2 n for their splines
        let two = layout(&[linear, cubic], 12);
        assert_eq!((two.coeffs, two.rows_at, two.size), (8, 12, 12 + 36 + 24 + 8));

        // a file: the samples are not in the instance, nor is what a spline through
        // isolines needs of them
        let file = layout(&[linear, cubic], 0);
        assert_eq!((file.coeffs, file.rows_at, file.size), (8, 12, 12 + 8));
        assert_eq!(layout(&[cubic, linear], 0).size, 12 + 2);
        assert_eq!(layout(&[closest], 0).size, 2 + 1 + 1 + 2);

        // The quadratic spline: three coefficients; n for the slopes of the spline of an
        // isoline of samples, and n (the coefficients inside + 2) for one through isolines
        let quadratic = d(TableInterp::Quadratic);
        let one = layout(&[quadratic], 6);
        assert_eq!((one.coeffs, one.rows_at, one.size), (3, 6, 6 + 12 + 6));
        let two = layout(&[quadratic, linear], 12);
        assert_eq!((two.coeffs, two.rows_at, two.size), (6, 10, 10 + 36 + 12 * 4 + 2));
        let two = layout(&[linear, quadratic], 12);
        assert_eq!((two.coeffs, two.rows_at, two.size), (6, 10, 10 + 36 + 12 + 6));
        let two = layout(&[quadratic, cubic], 12);
        assert_eq!((two.coeffs, two.rows_at, two.size), (12, 16, 16 + 36 + 24 + 12 * 6));
        assert_eq!(layout(&[linear, quadratic], 0).size, 10 + 6);
        assert_eq!(layout(&[quadratic, linear], 0).size, 10 + 2);
        // 3^7 coefficients are within the limit, 3^8 are not
        assert!(TableLayout::new(&[quadratic; 7], 200).is_some());
        assert_eq!(TableLayout::new(&[quadratic; 8], 200), None);

        assert_eq!(TableLayout::new(&[], 4), None);
        assert_eq!(TableLayout::new(&[cubic; 7], 200), None);
        assert_eq!(TableLayout::new(&[linear; 17], 1 << 17), None);
        assert!(TableLayout::new(&[linear; 12], 1 << 12).is_some());
        assert_eq!(TableLayout::new(&[linear], 1 << 27), None);
    }
}
