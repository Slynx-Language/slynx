mod common;

/// Discovers and compiles every `.slx` example in `examples/numerics/`.
/// Each file is a focused test case for integer widths, their limits and the
/// values that do or do not fit them.
/// Files marked with `// xfail:` are expected to be rejected (or to panic)
/// today; files marked with `// xpass:` are expected to compile even though they
/// should eventually be rejected. Any change in their outcome is reported so the
/// marker can be updated.
#[test]
fn numerics_examples() {
    common::run_examples("examples/numerics", "numerics");
}

#[test]
fn accepts_literals_wider_than_i32() {
    common::compile_source_ok("func main(): void { let value: uint32 = 0xFFFFFFFF; }");
    common::compile_source_ok("func main(): void { let value: sint64 = 9223372036854775807; }");
}

#[test]
fn reports_out_of_range_literals_against_the_target_type() {
    let err = common::compile_source_err("func main(): void { let value: sint32 = 0xFFFFFFFF; }");

    assert!(
        err.contains("out of bounds"),
        "expected an out-of-bounds error, got:\n{err}"
    );
    assert!(
        !err.contains("not recognized by the lexer"),
        "out-of-range literals should not be reported as lexer errors, got:\n{err}"
    );
}

#[test]
fn rejects_literals_outside_the_literal_storage_as_malformed() {
    let err =
        common::compile_source_err("func main(): void { let value: uint64 = 0x8000000000000000; }");

    assert!(
        err.contains("malformed"),
        "expected a malformed-number error, got:\n{err}"
    );
}
