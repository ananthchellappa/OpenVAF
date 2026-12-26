//! `$swrite` and `$sformat` in a model that VerilogAE compiles. No library owns texts
//! there: the call is a function that gives the empty string, in the functions of the
//! variables and in the function that works the parameters out, whatever strings the module
//! has.
//!
//! `$sscanf` scans nothing there: its value is -1 and its destinations keep their values.

use std::ffi::{c_char, c_void};
use std::ptr;

use camino::Utf8PathBuf;
use verilogae::api::{FatPtr, Meta, Opts, Slice};

/// A function of a variable (see `gen_func_obj` in `src/back.rs`)
type VarFun = extern "C" fn(
    usize,
    *mut FatPtr<f64>,
    *mut FatPtr<f64>,
    *mut FatPtr<f64>,
    *mut FatPtr<i32>,
    *mut *const c_char,
    *mut FatPtr<f64>,
    *mut FatPtr<i32>,
    *mut FatPtr<f64>,
    *mut c_void,
);

/// Compiles the module `text` and returns the value of its first `(* retrieve *)` variable,
/// a real one that reads no potential, no flow and no parameter
fn first_value(case: &str, text: &str) -> f64 {
    let dir = Utf8PathBuf::try_from(std::env::temp_dir()).unwrap();
    let file = dir.join(format!("openvaf_vae_{case}.va"));
    std::fs::write(&file, text).unwrap();
    let cache = dir.join(format!("openvaf_vae_{case}_cache"));
    // A list without elements that is not null: the lists of `Opts::default()` are null,
    // which a debug build does not read (`slice::from_raw_parts` in `Slice::read`).
    let none = || Slice::<Slice<u8>>::from(&[][..]);
    let opts = Opts {
        cache_dir: Slice::from_raw_parts(cache.as_str().as_ptr(), cache.as_str().len()),
        include_dirs: none(),
        macro_flags: none(),
        allow_lints: none(),
        warn_lints: none(),
        deny_lints: none(),
        cg_flags: none(),
        ..Opts::default()
    };
    let lib = verilogae::load(&file, true, &opts).unwrap();
    let fun = unsafe { *lib.get::<VarFun>(b"fun.0\0").unwrap() };
    let mut temperature = FatPtr { ptr: ptr::null_mut(), meta: Meta { scalar: 300.0 } };
    let mut value = f64::NAN;
    fun(
        0,
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        &mut temperature,
        &mut value as *mut f64 as *mut c_void,
    );
    // the library is unloaded and removed with its folder
    drop(lib);
    let _ = std::fs::remove_dir_all(&cache);
    value
}

/// A module `name` with the string `s` and the real variable `x`, whose value is asked for
fn module(name: &str, stmts: &str) -> String {
    format!(
        "module {name};\n    (* retrieve *) real x;\n    string s;\n    analog begin\n{stmts}    \
         end\nendmodule\n"
    )
}

/// The text is read in a module that has no empty string of its own (no parameter, no
/// string that is read before it is assigned): the call has a function, and the text is not
/// the one that the task would make. It is the empty string, for `$sformat` as well. The
/// function that works the parameters out has the call where the value of a parameter calls
/// a function with the task: it is compiled.
#[test]
fn str_format() {
    if stdx::IS_CI && cfg!(windows) {
        return;
    }

    let text = module(
        "vae_swrite",
        "        $swrite(s, \"%d\", 5);\n        x = (s == \"5\") ? 1.0 : 2.0;\n",
    );
    assert_eq!(first_value("swrite", &text), 2.0, "$swrite without an empty string");

    let text = module(
        "vae_sformat",
        "        $sformat(s, \"k=%d\", 5);\n        x = (s == \"\") ? 1.0 : 2.0;\n",
    );
    assert_eq!(first_value("sformat", &text), 1.0, "$sformat is the empty string");

    let text = "module vae_param;
    analog function real f;
        input k;
        integer k;
        string t;
        begin
            $swrite(t, \"n%d\", k);
            f = (t == \"n3\") ? 1.0 : 2.0;
        end
    endfunction
    parameter real p = f(3);
    (* retrieve *) real x;
    analog begin
        x = 4.0;
    end
endmodule
";
    assert_eq!(first_value("param", text), 4.0, "$swrite in the value of a parameter");
}

/// `$sscanf` in a model that VerilogAE compiles: nothing is scanned. The value of the call
/// is -1, as where the string ends before the first conversion, and every destination keeps
/// the value it has.
#[test]
fn sscanf() {
    if stdx::IS_CI && cfg!(windows) {
        return;
    }

    let text = "module vae_sscanf;
    (* retrieve *) real x;
    integer got, i;
    real r;
    string s, t;
    analog begin
        i = 7;
        r = 2.5;
        s = \"old\";
        got = $sscanf(\"12 3.5 word\", \"%d %g %s %m\", i, r, s, t);
        x = (got == -1 && i == 7 && r == 2.5 && s == \"old\") ? 1.0 : 2.0;
    end
endmodule
";
    assert_eq!(first_value("sscanf", text), 1.0, "$sscanf scans nothing");
}
