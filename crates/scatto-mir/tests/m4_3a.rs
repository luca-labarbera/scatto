use scatto_hir::{ModuleSource, analyze};
use scatto_mir::lower;
use scatto_types::check;

#[test]
fn std_http_calls_are_recognised_but_not_lowered() {
    let source = "import std.http\n\n\
        async fn fetch() -> Result<String, HttpError> effects [Network, Task] {\n\
            let options = http.defaults()\n\
            let response = (await http.get(\"https://example.com/\", options))?\n\
            let body = (await http.body_text(response, 1024))?\n\
            return Ok(body)\n\
        }\n";
    let analysis = analyze([ModuleSource::new("src/main.sctt", source)]);
    let checked = check(&analysis);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let program = checked.program.expect("checked program");
    let error = lower(&program).expect_err("std.http must not lower yet");
    assert!(format!("{error:?}").contains("std.http"), "{error:?}");
}
