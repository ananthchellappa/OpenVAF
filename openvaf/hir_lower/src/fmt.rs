use hir::{BuiltIn, Expr, ExprId, Literal, ResolvedFun, Type};
use mir::{Value, GRAVESTONE};

use crate::body::BodyLoweringCtx;
use crate::callbacks::CallBackKind;

#[derive(Debug, Clone, Hash, Eq, PartialEq, Copy)]
pub enum DisplayKind {
    Debug,
    Display,
    Info,
    Warn,
    Error,
    Fatal,
    /// `$monitor` and `$fmonitor`: the text of `$strobe`, which the simulator shows where a
    /// value of the argument list changed (Verilog-AMS 2023, 9.4.1). The number is that of
    /// the task among the monitors of the module, in the order in which they are lowered:
    /// the site that the simulator is told (`osdi_monitor` in the header). Each lowering
    /// of a statement is a task of its own.
    Monitor(u32),
}

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub enum FmtArgKind {
    /// `%b`: the text has at least `min_digits` binary digits, filled with zeros in front
    Binary {
        min_digits: u32,
    },
    EngineerReal,
    /// `%m`: the name of the instance. The task passes no value for it: the library reads
    /// the name where the task runs (see `instance_name` in stdlib.c), so the text depends
    /// on nothing that the module computes.
    InstanceName,
    Other,
}

/// The flag `-` and the field width of an integer or string conversion as C takes them.
/// `spec` is what stands between `%` and the conversion, validated by `hir_ty`: `-`s and a
/// decimal number. Returns the C text and the field width if it is to be filled with
/// zeros (a number that starts with 0, and no `-`, which goes before it as in C).
///
/// `%0d` is the minimum width (Verilog-AMS 2023, 3.4.8), which is `%d` in C.
fn int_fmt_spec(spec: &str) -> (String, Option<u32>) {
    let left = spec.contains('-');
    let digits = spec.trim_start_matches('-');
    let zeros = digits.starts_with('0') && !left;
    let width = digits.trim_start_matches('0');
    let mut res = String::new();
    if left {
        res.push('-');
    }
    res.push_str(width);
    (res, zeros.then(|| width.parse().unwrap_or(0)))
}

impl From<Type> for FmtArg {
    fn from(ty: Type) -> FmtArg {
        FmtArg { ty, kind: FmtArgKind::Other, time: false }
    }
}

#[derive(Debug, Clone, Hash, Eq, PartialEq)]
pub struct FmtArg {
    pub ty: Type,
    pub kind: FmtArgKind,
    /// In the list of a monitor ([`DisplayKind::Monitor`]): the argument is the call
    /// `$abstime` itself. The task does not print because of it ("with the exception of
    /// the $abstime or $realtime system functions", 9.4.1), so it is in the text and not
    /// in what the simulator compares. Only the lowering knows it: behind it the time is a
    /// value like any other.
    pub time: bool,
}

/// The number of values that a task passes for `args`: one for each but the name of the
/// instance ([`FmtArgKind::InstanceName`])
pub fn num_values(args: &[FmtArg]) -> u16 {
    args.iter().filter(|arg| arg.kind != FmtArgKind::InstanceName).count() as u16
}

impl BodyLoweringCtx<'_, '_, '_> {
    pub fn ins_display(&mut self, kind: DisplayKind, newline: bool, args: &[ExprId]) {
        self.ins_display_to(kind, newline, args, false)
    }

    /// A file task that writes: `args` are the descriptor and then what the display task
    /// of the same name without `f` takes (Verilog-AMS 2023, 9.5.2). The text is that of
    /// the display task; the descriptor goes with it as the module has it.
    pub fn ins_file_display(&mut self, kind: DisplayKind, newline: bool, args: &[ExprId]) {
        self.ins_display_to(kind, newline, args, true)
    }

    /// Whether `expr` is the call `$abstime` in the list of a monitor, see [`FmtArg::time`]
    fn is_monitored_time(&self, kind: DisplayKind, expr: ExprId) -> bool {
        let abstime = ResolvedFun::BuiltIn(BuiltIn::abstime);
        matches!(kind, DisplayKind::Monitor(_))
            && matches!(self.body.get_expr(expr), Expr::Call { fun, .. } if fun == abstime)
    }

    fn ins_display_to(&mut self, kind: DisplayKind, newline: bool, args: &[ExprId], file: bool) {
        let mut call_args = vec![GRAVESTONE];
        let mut first = 0;
        if file {
            // the descriptor stands behind the format, in front of its values
            call_args.push(self.lower_expr(args[0]));
            first = 1;
        }
        let arg_tys = self.fmt_values(kind, newline, args, first, &mut call_args);
        let kind = if file {
            CallBackKind::FileWrite { kind, arg_tys }
        } else {
            CallBackKind::Print { kind, arg_tys }
        };
        self.ctx.system_task(kind, &call_args);
    }

    /// `$swrite(string, list)` and `$sformat(string, format, list)`: the text that
    /// `$write(list)` prints, and `$write(format, list)`, as a value ("The $swrite family
    /// of tasks is based on the $fwrite family of tasks and accepts the same type of
    /// arguments as the tasks upon which it is based", Verilog-AMS 2023, 9.5.3). `hir_ty`
    /// has made sure that the format of `$sformat` is a string literal whose conversions
    /// take every value: a string literal among them is a value.
    pub fn str_format(&mut self, args: &[ExprId]) -> Value {
        let mut call_args = vec![GRAVESTONE];
        let arg_tys = self.fmt_values(DisplayKind::Display, false, args, 1, &mut call_args);
        self.ctx.call1(CallBackKind::StrFormat { arg_tys }, &call_args)
    }

    /// The format of C for the arguments of a display task, `args` from `first` on, and
    /// their values: the format becomes the first of `call_args`, the values are put behind
    /// what is there. Returns what each conversion of the format takes.
    fn fmt_values(
        &mut self,
        kind: DisplayKind,
        newline: bool,
        args: &[ExprId],
        first: usize,
        call_args: &mut Vec<Value>,
    ) -> Box<[FmtArg]> {
        let mut fmt_lit = String::new();
        let mut arg_tys = Vec::new();

        // what `%m` prints behind the name of the instance, once the task has one
        let mut levels: Option<String> = None;

        let mut i = first;
        while let Some(&expr) = args.get(i) {
            i += 1;
            // For $fatal skip the first argument
            if i == 1 && kind == DisplayKind::Fatal {
                continue;
            }
            if let Some(Literal::String(ref lit)) = self.body.as_literal(expr) {
                fmt_lit.reserve(lit.len());
                let mut chars = lit.chars();
                while let Some(mut c) = chars.next() {
                    if c == '%' {
                        c = chars.next().unwrap();
                        match c {
                            '%' => {
                                fmt_lit.push_str("%%");
                                continue;
                            }
                            // the name is a value of the text and no part of the
                            // format: a `%` in it stays as it is. The levels below the
                            // instance are known here and are text of the format, where
                            // a `%` of a name is written twice.
                            'm' | 'M' => {
                                fmt_lit.push_str("%s");
                                let (body, db) = (self.body, self.ctx.db);
                                fmt_lit.push_str(levels.get_or_insert_with(|| {
                                    body.levels_below_instance(db, expr).replace('%', "%%")
                                }));
                                arg_tys.push(FmtArg {
                                    ty: Type::String,
                                    kind: FmtArgKind::InstanceName,
                                    time: false,
                                });
                                continue;
                            }
                            'l' | 'L' => {
                                // TODO support properly
                                fmt_lit.push_str("__.__");
                                continue;
                            }
                            _ => (),
                        }
                        // The flags, the field width and the precision in front of the
                        // conversion; hir_ty validated them. A * is an argument.
                        let mut spec = String::new();
                        while !c.is_ascii_alphabetic() {
                            if c == '*' {
                                let time = self.is_monitored_time(kind, args[i]);
                                arg_tys.push(FmtArg { time, ..Type::Integer.into() });
                                call_args.push(self.lower_expr(args[i]));
                                i += 1;
                            }
                            spec.push(c);
                            c = chars.next().unwrap()
                        }
                        fmt_lit.push('%');
                        let ty = match c {
                            'e'..='g' | 'E'..='G' | 'r' | 'R' => {
                                fmt_lit.push_str(&spec);
                                let kind = if matches!(c, 'r' | 'R') {
                                    fmt_lit.push_str("f%c");
                                    FmtArgKind::EngineerReal
                                } else {
                                    fmt_lit.push(c);
                                    FmtArgKind::Other
                                };

                                FmtArg { ty: Type::Real, kind, time: false }
                            }
                            'd' | 'D' | 'h' | 'H' | 'o' | 'O' => {
                                let (spec, zeros) = int_fmt_spec(&spec);
                                if zeros.is_some() {
                                    fmt_lit.push('0');
                                }
                                fmt_lit.push_str(&spec);
                                fmt_lit.push(match c {
                                    'h' => 'x',
                                    'H' => 'X',
                                    'o' | 'O' => 'o',
                                    _ => 'd',
                                });
                                Type::Integer.into()
                            }
                            'b' | 'B' => {
                                // the text of the number is the argument of a %s
                                let (spec, zeros) = int_fmt_spec(&spec);
                                fmt_lit.push_str(&spec);
                                fmt_lit.push('s');
                                let kind = FmtArgKind::Binary { min_digits: zeros.unwrap_or(0) };
                                FmtArg { ty: Type::Integer, kind, time: false }
                            }
                            // a character and a string are not filled with zeros
                            'c' | 'C' => {
                                fmt_lit.push_str(&int_fmt_spec(&spec).0);
                                fmt_lit.push('c');
                                Type::Integer.into()
                            }
                            's' | 'S' => {
                                fmt_lit.push_str(&int_fmt_spec(&spec).0);
                                fmt_lit.push('s');
                                Type::String.into()
                            }
                            _ => unreachable!("format specification %{spec}{c}"),
                        };

                        let time = self.is_monitored_time(kind, args[i]);
                        arg_tys.push(FmtArg { time, ..ty });
                        call_args.push(self.lower_expr(args[i]));
                        i += 1;
                    } else {
                        fmt_lit.push(c)
                    }
                }
            } else {
                let ty = self.resolved_ty(expr);
                let has_whitespace = fmt_lit.chars().last().map_or(false, |c| c.is_whitespace());
                if !has_whitespace {
                    fmt_lit.push(' ')
                }
                match ty {
                    Type::Real => fmt_lit.push_str("%g"),
                    Type::Integer => fmt_lit.push_str("%d"),
                    Type::String => fmt_lit.push_str("%s"),
                    Type::Void => {
                        fmt_lit.push(' ');
                        continue;
                    }
                    _ => unreachable!(),
                }

                let time = self.is_monitored_time(kind, expr);
                arg_tys.push(FmtArg { time, ..ty.into() });
                call_args.push(self.lower_expr(expr));
            }
        }
        if newline {
            fmt_lit.push('\n');
        }

        call_args[0] = self.ctx.sconst(&fmt_lit);
        arg_tys.into_boxed_slice()
    }
}
