use std::fmt::Display;

use hir::{Node, Parameter, TableDim};
use lasso::Spur;
use mir::{FunctionSignature, Param};

use crate::fmt::{num_values, DisplayKind, FmtArg};
use crate::LimitState;

#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum ParamInfoKind {
    Invalid,
    MinInclusive,
    MaxInclusive,
    MinExclusive,
    MaxExclusive,
}

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub enum RetFlag {
    Abort,
    Finish,
    Stop,
    Limited,
}

impl std::fmt::Display for RetFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let txt = match self {
            Self::Abort => "abort",
            Self::Finish => "finish",
            Self::Stop => "stop",
            Self::Limited => "limited",
        };
        write!(f, "{}", txt)
    }
}

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub enum CallBackKind {
    Print {
        kind: DisplayKind,
        arg_tys: Box<[FmtArg]>,
    },
    /// `$simparam(name)`. `at_setup`: a call that the set-up of the instance makes, with the
    /// simulation parameters that `setup_instance` is given: in the first value of a
    /// variable, and in an analog initial block of a module that is compiled with full
    /// Verilog-A semantics, where the block runs once ("The analog initial block is
    /// executed once for each analysis", Verilog-AMS 2023, 5.2.1). Such a call does not
    /// depend on the operating point. It is another callback than a call of the analog
    /// block with the same arguments, which an evaluation makes with its own simulation
    /// parameters: the two are never made one value.
    SimParam {
        at_setup: bool,
    },
    /// `$simparam(name, default)`
    SimParamOpt {
        at_setup: bool,
    },
    /// `$simparam$str(name)`
    SimParamStr {
        at_setup: bool,
    },
    Derivative(Param),
    NodeDerivative(Node),
    ParamInfo(ParamInfoKind, Parameter),
    CollapseHint(Node, Option<Node>),
    /// `$discontinuity(i)`: -1 inside a `$limit` function sets the limiting flag,
    /// other negative values are ignored, nonnegative values update the
    /// discontinuity slot
    Discontinuity {
        in_limit: bool,
    },
    Analysis,
    BuiltinLimit {
        name: Spur,
        num_args: u32,
    },
    StoreLimit(LimitState),
    TimeDerivative,
    WhiteNoise {
        name: Spur,
        idx: u32,
    },
    FlickerNoise {
        name: Spur,
        idx: u32,
    },
    NoiseTable(Box<NoiseTable>),
    SetRetFlag(RetFlag),
    /// Next state of a random number generator (`<prefix>_next` in stdlib, see
    /// [`RandomGen::prefix`]). Takes the state followed by the generator arguments.
    RandomNext {
        gen: RandomGen,
        ieee1364: bool,
    },
    /// Value generated when advancing from a generator state (`<prefix>_value` in
    /// stdlib), takes the same (old) state and arguments as `RandomNext`
    RandomValue {
        gen: RandomGen,
        ieee1364: bool,
    },
    /// Values of the arrays of the call `site` of `$table_model` (Verilog-AMS 2023, 9.21)
    /// for what the instance keeps of the call ([`hir::TableLayout`]): `count` values,
    /// [`TABLE_STORE_VALS`] at most, from the place `at` on. Takes a token and
    /// [`TABLE_STORE_VALS`] values and returns the token: what the token is taken from
    /// comes first. The values are kept as long as the samples are not captured, see
    /// `table_store` in stdlib.c.
    TableStore {
        site: u32,
        at: u32,
        count: u32,
    },
    /// An input of the look-up, kept at the place `at`: takes a token and the input,
    /// returns the token
    TableInput {
        site: u32,
        at: u32,
    },
    /// The look-up of the call `site` with the inputs and the samples that are kept:
    /// takes a token and returns it (`table_locate` in stdlib.c). With the samples in a
    /// file it takes the name of the file after the token (`table_locate_file`).
    TableLocate {
        site: u32,
        dims: Box<[TableDim]>,
        /// The number of samples of the arrays, 0 for a file
        points: u32,
        /// For a file the columns that the call reads, counted from 0: one for each
        /// input, then that of the values (`hir::TableSource::File`)
        file: Option<Box<[u32]>>,
        /// Where the call is written, `file:line`, for a message of the module
        written: Box<str>,
        /// `Some` for the pairs of `noise_table`, and of `noise_table_log` if it is true
        /// (Verilog-AMS 2023, 4.6.4.3 and 4.6.4.4). The call then captures and checks the
        /// pairs and looks nothing up: the module does that when the simulator asks for
        /// the densities of its noise sources. It returns 1, and 0 with a fatal error for
        /// pairs that are no table (`table_noise_locate` and `table_noise_locate_file` in
        /// stdlib.c).
        noise: Option<bool>,
    },
    /// What the last look-up of the call `site` has at the place `at`: a coefficient, or
    /// an input. Takes the token of the look-up.
    TableCoeff {
        site: u32,
        at: u32,
    },
    /// `$fopen(name)` and, if `typed`, `$fopen(name, type)` (Verilog-AMS 2023, 9.5.1):
    /// takes the name, and the type, and returns the descriptor. The simulator owns the
    /// files: the module asks it through `osdi_fopen`, in the evaluation in which the
    /// statement runs, and has 0 where the simulator has no such entry.
    FileOpen {
        typed: bool,
    },
    /// `$fclose(descriptor)`: tells the simulator through `osdi_fclose`
    FileClose,
    /// A file task that writes (`$fdisplay`, `$fwrite`, `$fstrobe`, `$fmonitor`, `$fdebug`;
    /// 9.5.2): as [`CallBackKind::Print`], with the descriptor behind the format. The text
    /// goes to the simulator through `osdi_fwrite`.
    FileWrite {
        kind: DisplayKind,
        arg_tys: Box<[FmtArg]>,
    },
    /// `$swrite` and `$sformat` (9.5.3): the text that [`CallBackKind::Print`] with the
    /// same format and values prints, as a value. The call returns the string, whose
    /// memory the library owns (`str_intern` in stdlib.c). It tells the simulator nothing
    /// and keeps nothing that a module can see: equal operands give an equal text, so the
    /// call has no side effect and stands where its operands are known.
    StrFormat {
        arg_tys: Box<[FmtArg]>,
    },
    /// `$sscanf(str, format, args)` (9.5.4.2): what the call returns, the number of its
    /// conversions that assign, or -1 where the string ends before the first of them is
    /// done. The arguments are the string and the format; the function is `sscanf_count`
    /// of stdlib.c. Like the three kinds below it reads its arguments and nothing else:
    /// equal operands give an equal result, so the call has no side effect and stands
    /// where its operands are known.
    ScanCount,
    /// What the conversion `k` of `$sscanf(str, format, args)` gives its destination,
    /// counted from 0 among those that assign: a `%d` as an integer. The arguments are the
    /// string, the format and `k`; the call is reached only where the conversion assigns.
    /// The function is `sscanf_int` of stdlib.c.
    ScanInt,
    /// As [`CallBackKind::ScanInt`]: a `%d`, `%f`, `%e`, `%g` or `%r` as a real
    /// (`sscanf_real`)
    ScanReal,
    /// As [`CallBackKind::ScanInt`]: the text of a `%s`, whose memory the library owns as
    /// that of [`CallBackKind::StrFormat`] (`sscanf_str`)
    ScanStr,
}

/// The number of values that a [`CallBackKind::TableStore`] takes
pub const TABLE_STORE_VALS: usize = 8;

/// Random number generator of a `RandomNext`/`RandomValue` callback
#[derive(Debug, Clone, Copy, Hash, Eq, PartialEq)]
pub enum RandomGen {
    /// `$random`, `$arandom`
    Random,
    /// `$dist_uniform(seed, start, end)`
    UniformInt,
    /// `$dist_normal(seed, mean, standard_deviation)`
    NormalInt,
    /// `$dist_exponential(seed, mean)`
    ExponentialInt,
    /// `$dist_poisson(seed, mean)`
    PoissonInt,
    /// `$dist_chi_square(seed, degree_of_freedom)`
    ChiSquareInt,
    /// `$dist_t(seed, degree_of_freedom)`
    TInt,
    /// `$dist_erlang(seed, k_stage, mean)`
    ErlangInt,
    /// `$rdist_uniform(seed, start, end)`
    UniformReal,
    /// `$rdist_normal(seed, mean, standard_deviation)`
    NormalReal,
    /// `$rdist_exponential(seed, mean)`
    ExponentialReal,
    /// `$rdist_poisson(seed, mean)`
    PoissonReal,
    /// `$rdist_chi_square(seed, degree_of_freedom)`
    ChiSquareReal,
    /// `$rdist_t(seed, degree_of_freedom)`
    TReal,
    /// `$rdist_erlang(seed, k_stage, mean)`
    ErlangReal,
}

impl RandomGen {
    /// Prefix of the stdlib functions (`<prefix>_next`, `<prefix>_value`)
    pub fn prefix(self, ieee1364: bool) -> &'static str {
        match (self, ieee1364) {
            (RandomGen::Random, false) => "vams_random",
            (RandomGen::Random, true) => "vams_random_ieee",
            (RandomGen::UniformInt, false) => "vams_uniform_int",
            (RandomGen::UniformInt, true) => "vams_uniform_int_ieee",
            (RandomGen::NormalInt, false) => "vams_normal_int",
            (RandomGen::NormalInt, true) => "vams_normal_int_ieee",
            (RandomGen::ExponentialInt, false) => "vams_exponential_int",
            (RandomGen::ExponentialInt, true) => "vams_exponential_int_ieee",
            (RandomGen::PoissonInt, false) => "vams_poisson_int",
            (RandomGen::PoissonInt, true) => "vams_poisson_int_ieee",
            (RandomGen::ChiSquareInt, false) => "vams_chi_square_int",
            (RandomGen::ChiSquareInt, true) => "vams_chi_square_int_ieee",
            (RandomGen::TInt, false) => "vams_t_int",
            (RandomGen::TInt, true) => "vams_t_int_ieee",
            (RandomGen::ErlangInt, false) => "vams_erlang_int",
            (RandomGen::ErlangInt, true) => "vams_erlang_int_ieee",
            (RandomGen::UniformReal, false) => "vams_uniform_real",
            (RandomGen::UniformReal, true) => "vams_uniform_real_ieee",
            (RandomGen::NormalReal, false) => "vams_normal_real",
            (RandomGen::NormalReal, true) => "vams_normal_real_ieee",
            (RandomGen::ExponentialReal, false) => "vams_exponential_real",
            (RandomGen::ExponentialReal, true) => "vams_exponential_real_ieee",
            (RandomGen::PoissonReal, false) => "vams_poisson_real",
            (RandomGen::PoissonReal, true) => "vams_poisson_real_ieee",
            (RandomGen::ChiSquareReal, false) => "vams_chi_square_real",
            (RandomGen::ChiSquareReal, true) => "vams_chi_square_real_ieee",
            (RandomGen::TReal, false) => "vams_t_real",
            (RandomGen::TReal, true) => "vams_t_real_ieee",
            (RandomGen::ErlangReal, false) => "vams_erlang_real",
            (RandomGen::ErlangReal, true) => "vams_erlang_real_ieee",
        }
    }

    /// Number of arguments after the state
    pub fn num_args(self) -> u16 {
        match self {
            RandomGen::Random => 0,
            RandomGen::ExponentialInt
            | RandomGen::PoissonInt
            | RandomGen::ChiSquareInt
            | RandomGen::TInt
            | RandomGen::ExponentialReal
            | RandomGen::PoissonReal
            | RandomGen::ChiSquareReal
            | RandomGen::TReal => 1,
            RandomGen::UniformInt
            | RandomGen::NormalInt
            | RandomGen::ErlangInt
            | RandomGen::UniformReal
            | RandomGen::NormalReal
            | RandomGen::ErlangReal => 2,
        }
    }

    /// Whether the arguments after the state and the value are real (otherwise
    /// integer). The state is always an integer.
    pub fn is_real(self) -> bool {
        matches!(
            self,
            RandomGen::UniformReal
                | RandomGen::NormalReal
                | RandomGen::ExponentialReal
                | RandomGen::PoissonReal
                | RandomGen::ChiSquareReal
                | RandomGen::TReal
                | RandomGen::ErlangReal
        )
    }
}

impl CallBackKind {
    pub fn signature(&self) -> FunctionSignature {
        match self {
            CallBackKind::SimParam { at_setup } => FunctionSignature {
                name: if *at_setup { "setup_simparam" } else { "simparam" }.to_owned(),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::SimParamOpt { at_setup } => FunctionSignature {
                name: if *at_setup { "setup_simparam_opt" } else { "simparam_opt" }.to_owned(),
                params: 2,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::SimParamStr { at_setup } => FunctionSignature {
                name: if *at_setup { "setup_simparam_str" } else { "simparam_str" }.to_owned(),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::Derivative(param) => FunctionSignature {
                name: format!("ddx_{}", param),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::NodeDerivative(node) => FunctionSignature {
                name: format!("ddx_node_{:?}", node),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::ParamInfo(kind, param) => FunctionSignature {
                name: format!("set_{:?}({:?})", kind, param),
                params: 0,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::CollapseHint(hi, lo) => FunctionSignature {
                name: format!("collapse_{:?}_{:?}", hi, lo),
                params: 0,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::Print { kind, arg_tys: args } => FunctionSignature {
                name: format!("{:?})", kind),
                params: num_values(args) + 1,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::BuiltinLimit { name, num_args } => FunctionSignature {
                name: format!("$limit[{name:?}]"),
                params: *num_args as u16,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::StoreLimit(state) => FunctionSignature {
                name: format!("$store[{state:?}]"),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::Discontinuity { in_limit } => FunctionSignature {
                name: if *in_limit { "$discontinuity[lim]" } else { "$discontinuity" }.to_owned(),
                params: 1,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::Analysis => FunctionSignature {
                name: "analysis".to_owned(),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::TimeDerivative => FunctionSignature {
                name: "ddt".to_string(),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::WhiteNoise { name, .. } => FunctionSignature {
                name: format!("white_noise({name:?})"),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::FlickerNoise { name, .. } => FunctionSignature {
                name: format!("flickr_noise({name:?})"),
                params: 2,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::NoiseTable(table) => FunctionSignature {
                name: format!(
                    "noise_table{}({:?})[{}]",
                    if table.log { "_log" } else { "" },
                    table.name,
                    table.site
                ),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::SetRetFlag(flag) => FunctionSignature {
                name: format!("SetRetFlag[{}]", flag),
                params: 0,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::RandomNext { gen, ieee1364 } => FunctionSignature {
                name: format!("{}_next", gen.prefix(*ieee1364)),
                params: 1 + gen.num_args(),
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::RandomValue { gen, ieee1364 } => FunctionSignature {
                name: format!("{}_value", gen.prefix(*ieee1364)),
                params: 1 + gen.num_args(),
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::TableStore { site, at, count } => FunctionSignature {
                name: format!("table_store[{site}, {at}, {count}]"),
                params: 1 + TABLE_STORE_VALS as u16,
                returns: 1,
                has_sideeffects: true,
            },
            CallBackKind::TableInput { site, at } => FunctionSignature {
                name: format!("table_input[{site}, {at}]"),
                params: 2,
                returns: 1,
                has_sideeffects: true,
            },
            CallBackKind::TableLocate { site, points, file, noise: Some(log), .. } => {
                FunctionSignature {
                    name: format!(
                        "table_noise_locate{}[{site}, {points}, {log}]",
                        if file.is_some() { "_file" } else { "" }
                    ),
                    params: 1 + u16::from(file.is_some()),
                    returns: 1,
                    has_sideeffects: true,
                }
            }
            CallBackKind::TableLocate { site, dims, points, file: None, .. } => FunctionSignature {
                name: format!("table_locate[{site}, {dims:?}, {points}]"),
                params: 1,
                returns: 1,
                has_sideeffects: true,
            },
            CallBackKind::TableLocate { site, dims, file: Some(columns), .. } => {
                FunctionSignature {
                    name: format!("table_locate_file[{site}, {dims:?}, {columns:?}]"),
                    params: 2,
                    returns: 1,
                    has_sideeffects: true,
                }
            }
            CallBackKind::TableCoeff { site, at } => FunctionSignature {
                name: format!("table_coeff[{site}, {at}]"),
                params: 1,
                returns: 1,
                has_sideeffects: false,
            },
            // each execution of a file task is one call of the simulator: no two calls
            // are one, and none is left out because nothing reads its value
            CallBackKind::FileOpen { typed } => FunctionSignature {
                name: if *typed { "$fopen[type]" } else { "$fopen" }.to_owned(),
                params: 1 + u16::from(*typed),
                returns: 1,
                has_sideeffects: true,
            },
            CallBackKind::FileClose => FunctionSignature {
                name: "$fclose".to_owned(),
                params: 1,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::FileWrite { kind, arg_tys: args } => FunctionSignature {
                name: format!("$fwrite[{kind:?}]"),
                params: num_values(args) + 2,
                returns: 0,
                has_sideeffects: true,
            },
            CallBackKind::StrFormat { arg_tys: args } => FunctionSignature {
                name: "swrite".to_owned(),
                params: num_values(args) + 1,
                returns: 1,
                has_sideeffects: false,
            },
            // the names are those of the functions of stdlib.c
            CallBackKind::ScanCount => FunctionSignature {
                name: "sscanf_count".to_owned(),
                params: 2,
                returns: 1,
                has_sideeffects: false,
            },
            CallBackKind::ScanInt | CallBackKind::ScanReal | CallBackKind::ScanStr => {
                let name = match self {
                    CallBackKind::ScanInt => "sscanf_int",
                    CallBackKind::ScanReal => "sscanf_real",
                    _ => "sscanf_str",
                };
                FunctionSignature {
                    name: name.to_owned(),
                    params: 3,
                    returns: 1,
                    has_sideeffects: false,
                }
            }
        }
    }
    pub fn is_noise(&self) -> bool {
        matches!(
            self,
            CallBackKind::WhiteNoise { .. }
                | CallBackKind::FlickerNoise { .. }
                | CallBackKind::NoiseTable(_)
        )
    }

    pub fn op_dependent(&self) -> bool {
        matches!(
            self,
            // what an evaluation asks the simulator: not what the set-up asks it
            CallBackKind::SimParam { at_setup: false }
                | CallBackKind::SimParamOpt { at_setup: false }
                | CallBackKind::StoreLimit(_)
                | CallBackKind::Analysis
                | CallBackKind::SimParamStr { at_setup: false }
                | CallBackKind::Discontinuity { .. }
                | CallBackKind::BuiltinLimit { .. }
                // A file task runs in the evaluation in which its statement runs, whatever
                // its arguments are: the set-up of an instance, which has what does not
                // depend on the operating point, does not run it in its place.
                | CallBackKind::FileOpen { .. }
                | CallBackKind::FileClose
                | CallBackKind::FileWrite { .. }
        )
    }

    /// Whether this is a call of `$simparam` or `$simparam$str` that the set-up of the
    /// instance makes ([`CallBackKind::SimParam`])
    pub fn asked_at_setup(&self) -> bool {
        matches!(
            self,
            CallBackKind::SimParam { at_setup: true }
                | CallBackKind::SimParamOpt { at_setup: true }
                | CallBackKind::SimParamStr { at_setup: true }
        )
    }

    pub fn ignore_if_op_dependent(&self) -> bool {
        matches!(self, CallBackKind::CollapseHint(_, _))
    }

    pub fn tracked(&self) -> bool {
        !matches!(self, CallBackKind::Print { .. })
    }

    /// The number of the task if this is a `$monitor` or an `$fmonitor`
    /// ([`DisplayKind::Monitor`])
    pub fn monitor_site(&self) -> Option<u32> {
        match *self {
            CallBackKind::Print { kind: DisplayKind::Monitor(site), .. }
            | CallBackKind::FileWrite { kind: DisplayKind::Monitor(site), .. } => Some(site),
            _ => None,
        }
    }
}

/// A call of `noise_table`, or of `noise_table_log` if `log` (Verilog-AMS 2023, 4.6.4.3
/// and 4.6.4.4). The callback takes what the capture of the pairs returned
/// ([`CallBackKind::TableLocate`] with `noise`): 1 where the call was reached with pairs
/// that are a table.
#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct NoiseTable {
    /// The name of the noise source
    pub name: Spur,
    pub log: bool,
    /// The call among those that keep samples in the instance
    /// ([`CallBackKind::TableLocate`])
    pub site: u32,
    /// The pairs are those of a file
    pub file: bool,
    /// The call among those of the noise functions: no two calls are one source
    pub idx: u32,
}
