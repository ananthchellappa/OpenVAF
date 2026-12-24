//! An event expression that has no expression, because the parser found none (a `<`
//! without the name of a port, empty parentheses, a global event in parentheses), is
//! refused with the error of the parser alone. The global events and the event functions
//! stay what they are.

use hir::CompilationDB;

/// The errors of `text`: the first line of each
fn errors(text: &str) -> Vec<String> {
    let db = CompilationDB::new_virtual(text).unwrap();
    let diagnostics = db.compilation_unit().test_diagnostics(&db);
    diagnostics.lines().filter(|line| line.starts_with("error")).map(str::to_owned).collect()
}

/// The file ends behind the `<`. The text is a constant because its point is its last
/// byte: an editor adds a line end to a file.
#[test]
fn port_flow_at_the_end_of_the_file() {
    let errors = errors("module m;\nanalog @(<");
    assert_eq!(errors[0], "error: unexpected token EOF; expected identifier");
    assert_eq!(errors.len(), 5, "{errors:?}");
    assert!(errors.iter().all(|error| error.starts_with("error: unexpected token EOF; ")));
}

/// `initial_step`, with an analysis and beside an event function: no diagnostic
#[test]
fn global_events() {
    for event in ["initial_step", "initial_step(\"dc\")", "initial_step or cross(V(a))"] {
        let db = CompilationDB::new_virtual(&format!(
            "`include \"disciplines.vams\"\nmodule m(a);\ninout a;\nelectrical a;\nreal x;\n\
             analog @({event}) x = 1.0;\nendmodule\n"
        ))
        .unwrap();
        assert_eq!(db.compilation_unit().test_diagnostics(&db), "", "{event}");
    }
}
