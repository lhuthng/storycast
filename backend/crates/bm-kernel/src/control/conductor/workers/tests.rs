use super::*;

#[test]
fn shell_path_single_quotes_and_escapes_quotes() {
    assert_eq!(shell_path("/srv/my worker"), "'/srv/my worker'");
    assert_eq!(shell_path("/tmp/it's"), "'/tmp/it'\\''s'");
    assert_eq!(shell_path("~/bm-worker"), "~/'bm-worker'");
    assert_eq!(shell_path("~"), "~");
}
