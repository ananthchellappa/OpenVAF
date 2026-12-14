use super::*;

pub(crate) const PATH_SEGMENT_TS: TokenSet = TokenSet::new(&[IDENT, ROOT_KW]);

/// "hierarchical_identifier ::= [ $root . ] { identifier [ [ constant_expression ] ] . }
/// identifier" (Verilog-AMS 2023, Syntax 6-9), "Hierarchical names consist of instance names
/// separated by periods, where an instance name can be an array element." (6.7): a name in
/// front of a period can have an index (`x[0].mid`). The index is a part of the `PATH` that
/// its period belongs to, behind the `PATH` of the names in front of it. An index that no
/// period follows is none of a path: it selects a bit of a bus (`x1.w[0]`).
pub(crate) fn path(p: &mut Parser) -> CompletedMarker {
    assert!(p.at_ts(PATH_SEGMENT_TS));
    let path = p.start();
    // `$root` has no index
    let mut is_name = p.at(IDENT);
    p.expect_ts(PATH_SEGMENT_TS);
    let mut qual = path.complete(p, PATH);
    loop {
        let index = is_name && p.at_path_index();
        if !index && !p.at(T![.]) {
            break;
        }
        let path = qual.precede(p);
        if index {
            p.bump(T!['[']);
            expr(p);
            if !(p.expect(T![']']) && p.at(T![.])) {
                qual = path.complete(p, PATH);
                break;
            }
        }
        p.bump(T![.]);
        is_name = p.at(IDENT);
        p.expect_ts(PATH_SEGMENT_TS);
        qual = path.complete(p, PATH);
    }
    qual
}
