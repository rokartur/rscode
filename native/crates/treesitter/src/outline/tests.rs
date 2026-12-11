use super::*;
use crate::{create_parser, load_language};

const ZED_TOML: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../port/fixtures/zed-toml"
);

#[test]
fn the_items_of_an_outline_query_nest_by_containment() {
    let language = load_language(
        "toml",
        &std::fs::read(format!("{ZED_TOML}/toml.wasm")).unwrap(),
    )
    .unwrap();
    let outline = std::fs::read_to_string(format!("{ZED_TOML}/outline.scm")).unwrap();
    let query = OutlineQuery::new(&language, &outline)
        .unwrap()
        .expect("an @item and an @name");
    let text = "title = \"x\"\n[server]\nport = 1\n[[items]]\nname = \"a\"\n";
    let mut parser = create_parser().unwrap();
    parser.set_language(&language).unwrap();
    let tree = parser.parse(text, None).unwrap();
    let items = query.items(&tree, text);
    let found: Vec<(usize, &str, &str, (usize, usize))> = items
        .iter()
        .map(|item| {
            (
                item.depth,
                item.name.as_str(),
                item.kind.as_str(),
                (item.name_start.row, item.name_start.column),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (0, "title", "pair", (0, 0)),
            (0, "server", "table", (1, 1)),
            (1, "port", "pair", (2, 0)),
            (0, "items", "table_array_element", (3, 2)),
            (1, "name", "pair", (4, 0))
        ]
    );
    assert!(
        OutlineQuery::new(&language, "(pair) @item")
            .unwrap()
            .is_none(),
        "no @name"
    );
}
