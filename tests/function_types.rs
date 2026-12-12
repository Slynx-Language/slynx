mod common;
#[test]
fn test_function_type() -> color_eyre::Result<()> {
    common::compile_ok("examples/functionTypes.slx")?;
    Ok(())
}
