use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use tree_sitter::{Language, Point};

use super::*;
use crate::engine::load_language;
use crate::grammar::{CaptureNames, GrammarOptions};
use crate::token_store::TokenUpdate;
use crate::tokens::{range_tokens_as_updates, tokens_with_metadata};

const VSCODE_WASM: &str = concat!(
    env!("VSCODE_SRC"),
    "/node_modules/@vscode/tree-sitter-wasm/wasm"
);
const VSCODE_QUERIES: &str = concat!(env!("VSCODE_SRC"), "/src/vs/editor/common/languages");
const ZED_TOML: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../port/fixtures/zed-toml"
);

fn read(path: String) -> Vec<u8> {
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn read_string(path: String) -> String {
    String::from_utf8(read(path)).expect("utf-8")
}

fn vscode_language(name: &str) -> Language {
    load_language(
        name,
        &read(format!("{VSCODE_WASM}/tree-sitter-{name}.wasm")),
    )
    .expect("grammar loads")
}

fn vscode_grammar(name: &str, encoded_language_id: u32) -> Arc<Grammar> {
    let injections =
        std::fs::read_to_string(format!("{VSCODE_QUERIES}/injections/{name}.scm")).ok();
    let highlights = read_string(format!("{VSCODE_QUERIES}/highlights/{name}.scm"));
    Arc::new(
        Grammar::new(GrammarOptions {
            language_id: name,
            encoded_language_id,
            base_scope: None,
            language: vscode_language(name),
            highlights: &highlights,
            injections: injections.as_deref(),
            capture_names: CaptureNames::Scopes,
        })
        .expect("queries compile"),
    )
}

fn typescript() -> Arc<Grammar> {
    static GRAMMAR: OnceLock<Arc<Grammar>> = OnceLock::new();
    GRAMMAR
        .get_or_init(|| vscode_grammar("typescript", 1))
        .clone()
}

fn regex() -> Arc<Grammar> {
    static GRAMMAR: OnceLock<Arc<Grammar>> = OnceLock::new();
    GRAMMAR.get_or_init(|| vscode_grammar("regex", 2)).clone()
}

fn toml() -> Arc<Grammar> {
    let language =
        load_language("toml", &read(format!("{ZED_TOML}/toml.wasm"))).expect("grammar loads");
    let highlights = read_string(format!("{ZED_TOML}/highlights.scm"));
    let injections = read_string(format!("{ZED_TOML}/injections.scm"));
    Arc::new(
        Grammar::new(GrammarOptions {
            language_id: "toml",
            encoded_language_id: 3,
            base_scope: Some("source.toml"),
            language,
            highlights: &highlights,
            injections: Some(&injections),
            capture_names: CaptureNames::Zed,
        })
        .expect("queries compile"),
    )
}

struct Languages(HashMap<&'static str, Arc<Grammar>>);

impl InjectionResolver for Languages {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>> {
        self.0.get(name.to_ascii_lowercase().as_str()).cloned()
    }
}

fn parsed(
    grammar: Arc<Grammar>,
    text: &TextBuffer,
    resolver: Option<Arc<dyn InjectionResolver>>,
) -> TreeSitterTree {
    let tree = TreeSitterTree::new(grammar, None, 1, resolver).expect("parser");
    tree.parse(text, 1).expect("first parse");
    tree
}

fn sexp(tree: &TreeSitterTree) -> String {
    tree.parsed().expect("tree").tree().root_node().to_sexp()
}

fn whole(text: &TextBuffer) -> TextRange {
    TextRange::new(Point::new(0, 0), end_of(text))
}

fn end_of(text: &TextBuffer) -> Point {
    text.position_at(text.len())
}

fn get_tokens_in_range(
    tree: &TreeSitterTree,
    text: &TextBuffer,
    range: TextRange,
    start: usize,
    end: usize,
) -> Vec<TokenUpdate> {
    let tokens = tree
        .parsed()
        .expect("tree")
        .tokenize(text, range, start, end)
        .expect("tokens");
    range_tokens_as_updates(start, &tokens_with_metadata(&tokens, |_, _, _| 0), None)
}

fn verify_tokens(tokens: &[TokenUpdate]) {
    for pair in tokens.windows(2) {
        assert_eq!(
            pair[0].start_offset_inclusive + pair[0].length,
            pair[1].start_offset_inclusive
        );
    }
}

fn tokens_content_size(tokens: &[TokenUpdate]) -> usize {
    tokens
        .last()
        .map_or(0, |token| token.start_offset_inclusive + token.length)
}

fn assert_tokens(content: &str, end: (usize, usize), expected: usize) {
    let text = TextBuffer::new(content);
    let tree = parsed(typescript(), &text, None);
    let tokens = get_tokens_in_range(
        &tree,
        &text,
        TextRange::new(Point::new(0, 0), Point::new(end.0, end.1)),
        0,
        text.len(),
    );
    verify_tokens(&tokens);
    assert_eq!(tokens.len(), expected);
    assert_eq!(tokens_content_size(&tokens), content.len());
}

fn delete_lines(
    text: &TextBuffer,
    start_row: usize,
    end_row: usize,
) -> (TextBuffer, ContentChange) {
    let range = TextRange::new(Point::new(start_row, 0), Point::new(end_row, 0));
    let range_offset = text.offset_at(range.start);
    let range_length = text.offset_at(range.end) - range_offset;
    let mut content = text.text().to_owned();
    content.replace_range(range_offset..range_offset + range_length, "");
    (
        TextBuffer::new(content),
        ContentChange {
            range,
            range_offset,
            range_length,
            text: String::new(),
        },
    )
}

fn replace(
    text: &TextBuffer,
    range_offset: usize,
    range_length: usize,
    insert: &str,
) -> (TextBuffer, ContentChange) {
    let range = TextRange::new(
        text.position_at(range_offset),
        text.position_at(range_offset + range_length),
    );
    let mut content = text.text().to_owned();
    content.replace_range(range_offset..range_offset + range_length, insert);
    (
        TextBuffer::new(content),
        ContentChange {
            range,
            range_offset,
            range_length,
            text: insert.to_owned(),
        },
    )
}

#[test]
fn grammars_load() {
    for name in ["css", "ini", "regex", "typescript"] {
        let language = vscode_language(name);
        assert!(language.node_kind_count() > 0, "{name}");
        let mut parser = create_parser().expect("parser");
        parser.set_language(&language).expect("language");
        assert!(parser.parse("a", None).is_some(), "{name}");
    }
    let tree = parsed(toml(), &TextBuffer::new("[a]\nb = 1\n"), None);
    assert_eq!(
        tree.parsed().expect("tree").tree().root_node().kind(),
        "document"
    );
}

#[test]
fn language_outlives_the_store_that_loaded_it() {
    let language = vscode_language("ini");
    for _ in 0..2 {
        let mut parser = create_parser().expect("parser");
        parser.set_language(&language).expect("language");
        let tree = parser.parse("[section]\nkey=value\n", None).expect("tree");
        assert!(!tree.root_node().has_error());
    }
}

#[test]
fn tree_and_grammar_cross_threads() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<TreeSitterTree>();
    assert_send_sync::<Grammar>();
    let text = TextBuffer::new("let x = 1;");
    let tree = Arc::new(TreeSitterTree::new(typescript(), None, 1, None).expect("parser"));
    let parse = std::thread::spawn({
        let tree = tree.clone();
        move || tree.parse(&text, 1)
    });
    assert_eq!(parse.join().expect("thread").expect("update").version_id, 1);
}

#[test]
fn three_changes_come_back_to_back() {
    let v1 = TextBuffer::new("/**\n**/\nclass x {\n}\n\n\n\n\nclass y {\n}");
    let tree = parsed(typescript(), &v1, None);
    let (v2, change2) = delete_lines(&v1, 6, 7);
    tree.handle_content_change(&[change2], 2, None);
    let (v3, change3) = delete_lines(&v2, 5, 6);
    tree.handle_content_change(&[change3], 3, None);
    let (v4, change4) = delete_lines(&v3, 4, 5);
    tree.handle_content_change(&[change4], 4, None);
    assert!(tree.parse(&v2, 2).is_none());
    let change = tree.parse(&v4, 4).expect("update");
    assert_eq!(change.version_id, 4);
    assert_eq!(change.ranges.len(), 1);
    assert_eq!(change.ranges[0].new_range_start_offset, 19);
    assert_eq!(change.ranges[0].new_range_end_offset, 21);
    assert_eq!(change.ranges[0].new_range.start.row, 3);
    assert_eq!(change.ranges[0].new_range.end.row, 5);
    assert_eq!(sexp(&tree), sexp(&parsed(typescript(), &v4, None)));
}

#[test]
fn a_parse_of_an_older_version_returns_nothing() {
    let v1 = TextBuffer::new("let a = 1;");
    let tree = parsed(typescript(), &v1, None);
    let (v2, change) = replace(&v1, 8, 1, "22");
    tree.handle_content_change(&[change], 2, None);
    assert!(tree.parse(&v1, 1).is_none());
    assert_eq!(tree.parsed().expect("tree").version_id(), 1);
    assert_eq!(tree.parse(&v2, 2).expect("update").version_id, 2);
    assert_eq!(sexp(&tree), sexp(&parsed(typescript(), &v2, None)));
}

#[test]
fn an_edit_changes_only_its_statement() {
    let v1 = TextBuffer::new("let a = 1;\nlet b = 2;\nlet c = 3;\n");
    let tree = parsed(typescript(), &v1, None);
    let (v2, change) = replace(&v1, 19, 1, "42");
    tree.handle_content_change(&[change], 2, None);
    let update = tree.parse(&v2, 2).expect("update");
    assert!(
        update
            .ranges
            .iter()
            .all(|range| range.new_range.start.row == 1 && range.new_range.end.row == 1),
        "{:?}",
        update.ranges
    );
}

#[test]
fn input_edit_ends_where_the_inserted_text_ends() {
    let change = ContentChange {
        range: TextRange::new(Point::new(2, 3), Point::new(4, 1)),
        range_offset: 20,
        range_length: 9,
        text: "ab\ncde".to_owned(),
    };
    let edit = input_edit(&change);
    assert_eq!(
        (edit.start_byte, edit.old_end_byte, edit.new_end_byte),
        (20, 29, 26)
    );
    assert_eq!(edit.new_end_position, Point::new(3, 3));
    assert_eq!(point_after(Point::new(1, 4), "xy"), Point::new(1, 6));
}

#[test]
fn file_single_line_file() {
    assert_tokens("console.log('x');", (0, 17), 9);
}

#[test]
fn file_with_new_lines_at_beginning_and_end() {
    assert_tokens("\nconsole.log('x');\n", (2, 0), 11);
}

#[test]
fn file_with_new_lines_at_beginning_and_end_crlf() {
    assert_tokens("\r\nconsole.log('x');\r\n", (2, 0), 11);
}

#[test]
fn file_with_empty_lines_in_the_middle() {
    assert_tokens("\nconsole.log('x');\n\nconsole.log('7');\n", (4, 0), 21);
}

#[test]
fn file_with_empty_lines_in_the_middle_crlf() {
    assert_tokens(
        "\r\nconsole.log('x');\r\n\r\nconsole.log('7');\r\n",
        (4, 0),
        21,
    );
}

#[test]
fn file_with_non_empty_lines_that_match_no_scopes() {
    assert_tokens("console.log('x');\n;\n{\n}\n", (4, 0), 16);
}

#[test]
fn file_with_non_empty_lines_that_match_no_scopes_crlf() {
    assert_tokens("console.log('x');\r\n;\r\n{\r\n}\r\n", (4, 0), 16);
}

#[test]
fn file_with_tree_sitter_token_that_spans_multiple_lines() {
    assert_tokens("/**\n**/\n\nconsole.log('x');\n\n", (5, 0), 12);
}

#[test]
fn file_with_tree_sitter_token_that_spans_multiple_lines_crlf() {
    assert_tokens("/**\r\n**/\r\n\r\nconsole.log('x');\r\n\r\n", (5, 0), 12);
}

#[test]
fn file_with_tabs() {
    assert_tokens(
        "function x() {\n\treturn true;\n}\n\nclass Y {\n\tprivate z = false;\n}",
        (6, 0),
        30,
    );
}

#[test]
fn file_with_tabs_crlf() {
    assert_tokens(
        "function x() {\r\n\treturn true;\r\n}\r\n\r\nclass Y {\r\n\tprivate z = false;\r\n}",
        (6, 0),
        30,
    );
}

#[test]
fn template_string() {
    assert_tokens("`t ${6}`", (0, 7), 6);
}

#[test]
fn many_nested_scopes() {
    let content = r#"y = new x(ttt({
	message: '{0} i\n\n [commandName]({1}).',
	args: ['Test', `command:${openSettingsCommand}?${encodeURIComponent('["SettingName"]')}`],
	// To make sure the translators don't break the link
	comment: ["{Locked=']({'}"]
}));"#;
    assert_eq!(content.len(), 238);
    assert_tokens(content, (5, 4), 65);
}

#[test]
fn viewport_guess_tokenizes_content_after_its_context() {
    let text = TextBuffer::new("class A {\n\tm() {\n\t\treturn 1;\n\t}\n}\n");
    let tree = TreeSitterTree::new(typescript(), None, 1, None).expect("parser");
    let guessed = tree
        .force_parse_and_tokenize_content(&text, 2, "\t\treturn 1;")
        .expect("tokens");
    assert_eq!(guessed.prefix_length, "class A {\n\tm() {\n".len() - 1);
    assert_eq!(
        guessed.tokens.last().expect("token").end_offset,
        "\t\treturn 1;".len()
    );
    assert!(
        guessed.tokens.iter().any(|token| token
            .scopes
            .iter()
            .any(|scope| scope.starts_with("keyword.control"))),
        "{:?}",
        guessed.tokens
    );
}

#[test]
fn injected_regex_tokens_carry_the_regex_language() {
    let content = "const r = /a+/g;";
    let text = TextBuffer::new(content);
    let resolver: Arc<dyn InjectionResolver> =
        Arc::new(Languages(HashMap::from([("regex", regex())])));
    let tree = parsed(typescript(), &text, Some(resolver));
    let tokens = tree
        .parsed()
        .expect("tree")
        .tokenize(
            &text,
            TextRange::new(Point::new(0, 0), end_of(&text)),
            0,
            text.len(),
        )
        .expect("tokens");
    let regex_start = content.find('/').expect("regex");
    let inside: Vec<_> = tokens
        .iter()
        .filter(|token| {
            token.end_offset > regex_start + 1
                && token.end_offset <= content.rfind('/').expect("regex")
        })
        .collect();
    assert!(!inside.is_empty(), "{tokens:?}");
    assert!(
        inside
            .iter()
            .all(|token| token.scopes.iter().any(|scope| &**scope == "source.regex")),
        "{tokens:?}"
    );
    assert!(
        inside.iter().all(|token| token.encoded_language_id == 2),
        "{tokens:?}"
    );

    let (edited, change) = replace(&text, regex_start + 1, 2, "b*c");
    tree.handle_content_change(&[change], 2, None);
    tree.parse(&edited, 2).expect("update");
    let captures = tree
        .parsed()
        .expect("tree")
        .captures(&edited, TextRange::new(Point::new(0, 0), end_of(&edited)));
    assert!(
        captures
            .iter()
            .any(|capture| capture.encoded_language_id == 2 && capture.start_index > regex_start),
        "{captures:?}"
    );
}

#[test]
fn unresolved_injections_are_skipped() {
    let text = TextBuffer::new("# note\nkey = 1\n");
    let resolver: Arc<dyn InjectionResolver> = Arc::new(Languages(HashMap::new()));
    let tree = parsed(toml(), &text, Some(resolver));
    let captures = tree
        .parsed()
        .expect("tree")
        .captures(&text, TextRange::new(Point::new(0, 0), end_of(&text)));
    assert!(
        captures
            .iter()
            .all(|capture| capture.encoded_language_id == 3)
    );
    assert!(captures.iter().any(|capture| &*capture.name == "comment"));
}

#[test]
fn zed_captures_take_textmate_scopes() {
    let content = "[table]\nkey = \"value\\n\"\n";
    let text = TextBuffer::new(content);
    let tree = parsed(toml(), &text, None);
    let captures = tree
        .parsed()
        .expect("tree")
        .captures(&text, TextRange::new(Point::new(0, 0), end_of(&text)));
    let scope_of = |capture_name: &str| {
        captures
            .iter()
            .find(|capture| &*capture.capture_name == capture_name)
            .map(|capture| capture.name.to_string())
    };
    assert_eq!(
        scope_of("property").as_deref(),
        Some("variable.other.property")
    );
    assert_eq!(scope_of("string").as_deref(), Some("string"));
    assert_eq!(
        scope_of("string.escape").as_deref(),
        Some("constant.character.escape")
    );
    assert_eq!(scope_of("operator").as_deref(), Some("keyword.operator"));
    let bracket = captures
        .iter()
        .find(|capture| capture.start_index == 0)
        .expect("bracket");
    assert_eq!(
        (&*bracket.name, bracket.bracket_indices.as_slice()),
        ("punctuation.section", [0].as_slice())
    );

    let tokens = tree
        .parsed()
        .expect("tree")
        .tokenize(
            &text,
            TextRange::new(Point::new(0, 0), end_of(&text)),
            0,
            text.len(),
        )
        .expect("tokens");
    assert_eq!(
        tokens[0]
            .scopes
            .iter()
            .map(|scope| &**scope)
            .collect::<Vec<_>>(),
        ["source.toml", "punctuation.section"]
    );
    assert_eq!(tokens[0].bracket.as_deref(), Some([0].as_slice()));
}

struct LineChunks {
    text: TextBuffer,
    furthest_read: AtomicUsize,
    on_first_read: Mutex<Option<(Sender<()>, Receiver<()>)>>,
}

impl TextSource for LineChunks {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn line_count(&self) -> usize {
        self.text.line_count()
    }

    fn line_length(&self, row: usize) -> usize {
        self.text.line_length(row)
    }

    fn line_content(&self, row: usize) -> &str {
        self.text.line_content(row)
    }

    fn offset_at(&self, position: Point) -> usize {
        self.text.offset_at(position)
    }

    fn position_at(&self, offset: usize) -> Point {
        self.text.position_at(offset)
    }

    fn chunk_at(&self, offset: usize) -> &[u8] {
        if let Some((started, edited)) = lock(&self.on_first_read).take() {
            started.send(()).expect("test waits");
            edited.recv().expect("test edits");
        }
        self.furthest_read.fetch_max(offset, Ordering::Relaxed);
        let rest = self.text.chunk_at(offset);
        let end = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .map_or(rest.len(), |line_break| line_break + 1);
        &rest[..end]
    }

    fn eol(&self) -> &str {
        self.text.eol()
    }
}

#[test]
fn an_edit_stops_a_running_parse() {
    let text_model = read_string(format!(
        "{}/src/vs/editor/common/model/textModel.ts",
        env!("VSCODE_SRC")
    ));
    let v1 = TextBuffer::new(text_model.repeat(4));
    let (v2, change) = replace(&v1, 0, 0, "// edited\n");
    let tree = Arc::new(TreeSitterTree::new(typescript(), None, 1, None).expect("parser"));
    let (started_sender, started) = channel();
    let (edited, edited_receiver) = channel();
    let source = LineChunks {
        text: v1.clone(),
        furthest_read: AtomicUsize::new(0),
        on_first_read: Mutex::new(Some((started_sender, edited_receiver))),
    };
    let parse = std::thread::spawn({
        let tree = tree.clone();
        move || {
            let update = tree.parse(&source, 1);
            (update, source.furthest_read.into_inner(), Instant::now())
        }
    });
    started.recv().expect("parse starts");
    tree.handle_content_change(&[change], 2, None);
    let edited_at = Instant::now();
    edited.send(()).expect("parse waits");
    let (update, furthest_read, returned_at) = parse.join().expect("thread");
    assert!(update.is_none());
    assert!(
        furthest_read < v1.len() / 64,
        "read up to {furthest_read} of {}",
        v1.len()
    );
    assert!(
        returned_at.duration_since(edited_at) < Duration::from_millis(250),
        "{:?}",
        returned_at.duration_since(edited_at)
    );
    assert!(tree.parsed().is_none());

    let update = tree.parse(&v2, 2).expect("update");
    assert_eq!(update.version_id, 2);
    assert_eq!(update.tree.version_id(), 2);
    assert_eq!(update.ranges[0].new_range_end_offset, v2.len());
    assert!(!update.tree.tree().root_node().has_error());
}

struct EditingResolver {
    languages: HashMap<&'static str, Arc<Grammar>>,
    edit: Mutex<Option<(Weak<TreeSitterTree>, ContentChange, u64)>>,
}

impl InjectionResolver for EditingResolver {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>> {
        if let Some((tree, change, version_id)) = lock(&self.edit).take() {
            tree.upgrade()
                .expect("tree")
                .handle_content_change(&[change], version_id, None);
        }
        self.languages.get(name).cloned()
    }
}

#[test]
fn an_edit_during_the_injection_parse_drops_the_whole_parse() {
    let v1 = TextBuffer::new("const r = /a+/g;\nconst s = 1;\n");
    let resolver = Arc::new(EditingResolver {
        languages: HashMap::from([("regex", regex())]),
        edit: Mutex::new(None),
    });
    let tree = Arc::new(
        TreeSitterTree::new(typescript(), None, 1, Some(resolver.clone())).expect("parser"),
    );
    tree.parse(&v1, 1).expect("first parse");
    let (v2, change2) = replace(&v1, 11, 2, "b*c");
    let (v3, change3) = replace(&v2, 28, 1, "42");
    tree.handle_content_change(&[change2], 2, None);
    *lock(&resolver.edit) = Some((Arc::downgrade(&tree), change3, 3));
    assert!(tree.parse(&v2, 2).is_none());
    let kept = tree.parsed().expect("tree");
    assert_eq!(kept.version_id(), 1);
    assert_eq!(kept.injection_layers.len(), 1);
    assert_eq!(kept.injection_layers[0].ranges[0].end_byte, 15);

    let update = tree.parse(&v3, 3).expect("update");
    assert!(
        update
            .ranges
            .iter()
            .any(|range| range.new_range_start_offset <= 11 && range.new_range_end_offset >= 14),
        "{:?}",
        update.ranges
    );
    assert!(
        update
            .ranges
            .iter()
            .any(|range| range.new_range.start.row <= 1 && range.new_range.end.row >= 1),
        "{:?}",
        update.ranges
    );
    let fresh = parsed(typescript(), &v3, Some(resolver));
    assert_eq!(sexp(&tree), sexp(&fresh));
    let layer_sexps = |tree: &TreeSitterTree| {
        tree.parsed()
            .expect("tree")
            .injection_layers
            .iter()
            .map(|layer| (layer.ranges.clone(), layer.tree.root_node().to_sexp()))
            .collect::<Vec<_>>()
    };
    assert_eq!(layer_sexps(&tree), layer_sexps(&fresh));
}

struct Installable(Mutex<HashMap<&'static str, Arc<Grammar>>>);

impl InjectionResolver for Installable {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>> {
        lock(&self.0).get(name).cloned()
    }
}

#[test]
fn an_installed_language_joins_the_tree_of_the_same_version() {
    let text = TextBuffer::new("const r = /a+/g;");
    let resolver = Arc::new(Installable(Mutex::new(HashMap::new())));
    let tree = parsed(typescript(), &text, Some(resolver.clone()));
    assert!(tree.parsed().expect("tree").injection_layers.is_empty());
    lock(&resolver.0).insert("regex", regex());
    assert!(tree.reparse_injections(&text, 2).is_none());
    assert_eq!(
        tree.parsed().expect("tree").unresolved_injections(),
        ["regex"]
    );
    let update = tree.reparse_injections(&text, 1).expect("update");
    assert!(update.tree.unresolved_injections().is_empty());
    assert_eq!(update.version_id, 1);
    assert_eq!(update.ranges.len(), 1);
    assert_eq!(
        (
            update.ranges[0].new_range_start_offset,
            update.ranges[0].new_range_end_offset
        ),
        (0, text.len())
    );
    let captures = update.tree.captures(&text, whole(&text));
    assert!(
        captures
            .iter()
            .any(|capture| capture.encoded_language_id == 2),
        "{captures:?}"
    );
    assert!(Arc::ptr_eq(&update.tree, &tree.parsed().expect("tree")));
}

fn typescript_with_injections(injections: &str) -> Arc<Grammar> {
    let highlights = read_string(format!("{VSCODE_QUERIES}/highlights/typescript.scm"));
    Arc::new(
        Grammar::new(GrammarOptions {
            language_id: "typescript",
            encoded_language_id: 1,
            base_scope: None,
            language: vscode_language("typescript"),
            highlights: &highlights,
            injections: Some(injections),
            capture_names: CaptureNames::Scopes,
        })
        .expect("queries compile"),
    )
}

#[test]
fn matches_of_one_host_share_a_layer() {
    let text = TextBuffer::new("const s = `a+${x}b*`;\nconst t = `c`;\n");
    let layers = |injections: &str| {
        let resolver: Arc<dyn InjectionResolver> =
            Arc::new(Languages(HashMap::from([("regex", regex())])));
        let tree = parsed(
            typescript_with_injections(injections),
            &text,
            Some(resolver),
        );
        let mut layers: Vec<Vec<(usize, usize)>> = tree
            .parsed()
            .expect("tree")
            .injection_layers
            .iter()
            .map(|layer| {
                layer
                    .ranges
                    .iter()
                    .map(|range| (range.start_byte, range.end_byte))
                    .collect()
            })
            .collect();
        layers.sort();
        layers
    };
    assert_eq!(
        layers(
            "((template_string (string_fragment) @injection.content) @injection.host \
             (#set! injection.language \"regex\"))"
        ),
        [vec![(11, 13), (17, 19)], vec![(33, 34)]]
    );
    assert_eq!(
        layers(
            "((template_string (string_fragment) @injection.content) \
             (#set! injection.language \"regex\"))"
        ),
        [vec![(11, 13)], vec![(17, 19)], vec![(33, 34)]]
    );
}

/// An edit looks for injections only where the host changed: the layers elsewhere stay as they were, and after
/// every edit the layers are those a fresh parse of the text finds, whether an edit adds a region, removes one,
/// changes what names one or grows a combined layer.
#[test]
fn injections_after_edits_are_those_of_a_fresh_parse() {
    let injections = "((regex) @injection.content (#set! injection.language \"regex\"))\n\
        ((template_string (string_fragment) @injection.content) @injection.host \
         (#set! injection.language \"regex\"))\n\
        ((comment) @injection.content (#set! injection.language \"regex\") (#set! injection.combined))\n\
        (call_expression function: (identifier) @_name (#eq? @_name \"css\") \
         arguments: (arguments (string (string_fragment) @injection.content)) (#set! injection.language \"regex\"))";
    let grammar = typescript_with_injections(injections);
    let counting = Arc::new(Counting(
        Languages(HashMap::from([("regex", regex())])),
        AtomicUsize::new(0),
    ));
    let resolver: Arc<dyn InjectionResolver> = counting.clone();
    let layers = |tree: &TreeSitterTree| {
        tree.parsed()
            .expect("tree")
            .injection_layers
            .iter()
            .map(|layer| {
                (
                    layer.depth,
                    layer.ranges.clone(),
                    layer.tree.root_node().to_sexp(),
                )
            })
            .collect::<Vec<_>>()
    };
    let mut text = TextBuffer::new(
        "const a = /a+/g;\n// x\nconst s = `b*${y}c`;\ncss('d+');\nconst b = /e/;\n// z\n",
    );
    let tree =
        TreeSitterTree::new(grammar.clone(), None, 1, Some(resolver.clone())).expect("parser");
    tree.parse(&text, 1).expect("first parse");
    let edits: [(&str, &str); 8] = [
        ("const a = /a+", "const a = /a+b"),
        ("// x", "// xy"),
        ("/a+b/g", "'a+b'"),
        ("css(", "cs("),
        ("cs(", "css("),
        ("${y}", "${y}f"),
        ("// z", "/* q */ // z"),
        ("const b", "const bb"),
    ];
    for (version, (find, insert)) in (2..).zip(edits) {
        let offset = text.text().find(find).expect("the text to edit");
        let (edited, change) = replace(&text, offset, find.len(), insert);
        tree.handle_content_change(&[change], version, None);
        counting.1.store(0, Ordering::Relaxed);
        tree.parse(&edited, version).expect("update");
        if version == 2 {
            assert_eq!(
                counting.1.load(Ordering::Relaxed),
                1,
                "only the edited region's injection is looked for again"
            );
        }
        let fresh = parsed(grammar.clone(), &edited, Some(resolver.clone()));
        assert_eq!(
            layers(&tree),
            layers(&fresh),
            "after {find:?} -> {insert:?}"
        );
        text = edited;
    }
}

struct Counting(Languages, AtomicUsize);

impl InjectionResolver for Counting {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>> {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.resolve(name)
    }
}

#[test]
fn guesses_and_queries_never_wait_for_a_parse() {
    let text = TextBuffer::new("class A {\n\tm() {\n\t\treturn 1;\n\t}\n}\n");
    let tree = Arc::new(parsed(typescript(), &text, None));
    let running_parse = lock(&tree.state);
    let (done, finished) = channel();
    std::thread::spawn({
        let tree = tree.clone();
        let text = text.clone();
        move || {
            let guessed = tree.force_parse_and_tokenize_content(&text, 2, "\t\treturn 1;");
            let tokens = tree
                .parsed()
                .and_then(|parsed| parsed.tokenize(&text, whole(&text), 0, text.len()));
            done.send((guessed.is_some(), tokens.is_some()))
                .expect("test waits");
        }
    });
    assert_eq!(
        finished
            .recv_timeout(Duration::from_secs(30))
            .expect("no wait"),
        (true, true)
    );
    drop(running_parse);
}

fn cargo_lock(packages: usize) -> String {
    let mut text = String::from("version = 4\n\n");
    for index in 0..packages {
        text.push_str(&format!(
            "[[package]]\nname = \"crate{index}\"\nversion = \"0.{index}.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{index:064x}\"\ndependencies = [\n \"libc\",\n \"rand_core 0.6.4\",\n]\n\n"
        ));
    }
    text
}

fn row_tokens(tree: &ParsedTree, text: &TextBuffer, row: usize) -> Vec<(usize, Vec<Arc<str>>)> {
    let start = text.offset_at(Point::new(row, 0));
    let end = start + text.line_length(row);
    let range = TextRange::new(Point::new(row, 0), Point::new(row, text.line_length(row)));
    tree.tokenize(text, range, start, end)
        .expect("tokens")
        .into_iter()
        .map(|token| (token.end_offset, token.scopes))
        .collect()
}

#[test]
fn keystrokes_at_a_line_start_in_a_large_toml_document_retokenize_only_their_table() {
    const PACKAGE_LINES: usize = 10;
    let mut text = TextBuffer::new(cargo_lock(2048));
    let tree = parsed(toml(), &text, None);
    let header = 2 + 1024 * PACKAGE_LINES;
    let mut version = 1;
    for row in [header, header + 1, header + 4, header + 6] {
        for keystroke in 0..4 {
            let offset = text.offset_at(Point::new(row, 0));
            let (next, change) = if keystroke % 2 == 0 {
                replace(&text, offset, 0, "x")
            } else {
                replace(&text, offset, 1, "")
            };
            let before = tree.parsed().expect("tree");
            let previous = std::mem::replace(&mut text, next);
            version += 1;
            tree.handle_content_change(&[change], version, None);
            let update = tree.parse(&text, version).expect("update");
            assert!(
                update.ranges.iter().all(|range| {
                    range.new_range.start.row >= header - PACKAGE_LINES
                        && range.new_range.end.row <= header + PACKAGE_LINES
                }),
                "keystroke {keystroke} at row {row}: {:?}",
                update.ranges
            );
            let reported = |row: usize| {
                update
                    .ranges
                    .iter()
                    .any(|range| range.new_range.start.row <= row && range.new_range.end.row >= row)
            };
            for unreported in
                (row - 2 * PACKAGE_LINES..row + 2 * PACKAGE_LINES).filter(|&row| !reported(row))
            {
                assert_eq!(
                    row_tokens(&before, &previous, unreported),
                    row_tokens(&update.tree, &text, unreported),
                    "keystroke {keystroke} at row {row} changed the tokens of row {unreported}"
                );
            }
        }
    }
}
