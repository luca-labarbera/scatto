use std::fs;
use std::path::Path;

#[test]
fn formatter_golden_covers_the_m1_surface_and_is_idempotent() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/fmt");
    let input = fs::read_to_string(fixture.join("surface.sctt")).unwrap();
    let expected = fs::read_to_string(fixture.join("surface.expected")).unwrap();

    let formatted = scatto_fmt::format(&input).unwrap();
    assert_eq!(formatted, expected);
    assert_eq!(scatto_fmt::format(&formatted).unwrap(), expected);
}

#[test]
fn formatter_preserves_typed_hole_syntax() {
    let input = "fn main()->Int{\nreturn   ??calculate\n}\n";
    let expected = "fn main() -> Int {\n    return ??calculate\n}\n";
    let formatted = scatto_fmt::format(input).unwrap();
    assert_eq!(formatted, expected);
    assert_eq!(scatto_fmt::format(&formatted).unwrap(), expected);
}
