use super::*;

#[test]
fn the_recorder_lists_the_sections_read_while_it_runs() {
    let configuration = Configuration::default();
    configuration.get_value(Some("before"), &Overrides::default());
    read_recorder::start();
    configuration.get_value(Some("editor.fontSize"), &Overrides::default());
    configuration.get_value(None, &Overrides::default());
    assert_eq!(read_recorder::stop(), [Some("editor.fontSize".to_owned()), None]);
    configuration.get_value(Some("after"), &Overrides::default());
    assert_eq!(read_recorder::stop(), Vec::<Option<String>>::new());
}
