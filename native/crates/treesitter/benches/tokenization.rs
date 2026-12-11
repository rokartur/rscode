//! TextMate against tree-sitter on one large TypeScript file (upstream's `textModel.ts` repeated to 50,000 lines),
//! and Zed's TOML grammar on a large TOML file, each engine driven as `app/src/syntax.rs` drives it: the first
//! colored lines of a file just opened, the whole file tokenized in the background, and one keystroke tokenized
//! again (docs/performance.md, "Tokenization benchmark").
//!
//! `cd native && timeout 300 cargo gc bench -p treesitter --bench tokenization -- <filter>`;
//! `TOKENIZATION_MEMORY=textmate|tree-sitter|toml` prints instead what one engine holds for the file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use bench_metrics::{BenchMeasurement, CountingAllocator, MetricReport};
use criterion::Criterion;
use serde_json::Value;
use textmate::{Registry, ScopeStack, State, Theme, Token};
use treesitter::tree_sitter::Point;
use treesitter::{
    CaptureNames, ContentChange, Grammar, GrammarOptions, InjectionResolver, TextRange, TextSource,
    TokenQuality, TokensUpdate, TreeSitterTokens, TreeSitterTree, chunk_range_changes,
    load_language, range_tokens_as_updates, tokens_with_metadata,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator::new(std::alloc::System);

const UPSTREAM: &str = env!("VSCODE_SRC");
const LINES: usize = 50_000;
const VIEWPORT_LINES: usize = 50;
const EDITED_LINE: usize = 25_000;

fn upstream(path: &str) -> PathBuf {
    Path::new(UPSTREAM).join(path)
}

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../port/fixtures/zed-toml")
        .join(path)
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn repeated(path: &Path) -> String {
    let source = read(path);
    let copies = LINES.div_ceil(source.lines().count());
    source.repeat(copies)
}

fn typescript_file() -> String {
    repeated(&upstream("src/vs/editor/common/model/textModel.ts"))
}

fn toml_file() -> String {
    repeated(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"))
}

fn strict_json(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|&c| c != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '*' && chars.next_if_eq(&'/').is_some() {
                        break;
                    }
                }
            }
            ']' | '}' => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn theme_rules(file: &str, rules: &mut Vec<Value>) {
    let theme: Value = serde_json::from_str(&strict_json(&read(&upstream(&format!(
        "extensions/theme-defaults/themes/{file}"
    )))))
    .unwrap();
    if let Some(include) = theme["include"].as_str() {
        theme_rules(include.trim_start_matches("./"), rules);
    }
    rules.extend(
        theme["tokenColors"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned(),
    );
}

fn dark_modern() -> Theme {
    let mut rules = Vec::new();
    theme_rules("dark_modern.json", &mut rules);
    Theme::new(&rules)
}

fn textmate_registry() -> Registry {
    let mut extensions = Vec::new();
    for entry in std::fs::read_dir(upstream("extensions")).unwrap() {
        let location = entry.unwrap().path();
        if let Ok(manifest) = std::fs::read_to_string(location.join("package.json")) {
            extensions.push((location, serde_json::from_str::<Value>(&manifest).unwrap()));
        }
    }
    extensions.sort_by(|a, b| a.0.cmp(&b.0));
    Registry::new(
        extensions
            .iter()
            .map(|(location, manifest)| (location.as_path(), manifest)),
    )
}

fn tokenize_lines(
    grammar: &textmate::Grammar,
    lines: &[String],
    tokens: &mut Vec<(Vec<Token>, State)>,
    end: usize,
) {
    while tokens.len() < end.min(lines.len()) {
        let previous = tokens.last().map(|(_, state)| state);
        let tokenized = grammar
            .tokenize_line(&lines[tokens.len()], previous)
            .unwrap();
        tokens.push(tokenized);
    }
}

fn colored_textmate_tokens(theme: &Theme, tokens: &[(Vec<Token>, State)]) -> usize {
    tokens[..VIEWPORT_LINES]
        .iter()
        .flat_map(|(tokens, _)| tokens)
        .filter(|token| theme.style(&token.scopes).foreground != theme.defaults().foreground)
        .count()
}

struct TextMateDocument {
    lines: Vec<String>,
    tokens: Vec<(Vec<Token>, State)>,
}

impl TextMateDocument {
    fn tokenized(grammar: &textmate::Grammar, lines: Vec<String>) -> Self {
        let mut tokens = Vec::new();
        tokenize_lines(grammar, &lines, &mut tokens, usize::MAX);
        TextMateDocument { lines, tokens }
    }

    fn type_at_line_start(&mut self, grammar: &textmate::Grammar, insert: bool) -> usize {
        let line = &mut self.lines[EDITED_LINE];
        if insert {
            line.insert(0, 'x');
        } else {
            line.remove(0);
        }
        let mut retokenized = 0;
        for row in EDITED_LINE..self.lines.len() {
            let previous = &self.tokens[row - 1].1;
            let (tokens, state) = grammar
                .tokenize_line(&self.lines[row], Some(previous))
                .unwrap();
            let unchanged = state.same_as(&self.tokens[row].1);
            self.tokens[row] = (tokens, state);
            retokenized += 1;
            if unchanged {
                break;
            }
        }
        retokenized
    }
}

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

struct Languages {
    regex: Arc<Grammar>,
}

impl InjectionResolver for Languages {
    fn resolve(&self, name: &str) -> Option<Arc<Grammar>> {
        name.eq_ignore_ascii_case("regex")
            .then(|| self.regex.clone())
    }
}

struct GrammarFiles {
    base_scope: Option<&'static str>,
    capture_names: CaptureNames,
    highlights: PathBuf,
    injections: Option<PathBuf>,
    language_id: &'static str,
    name: &'static str,
    wasm: PathBuf,
}

fn vscode_grammar(name: &'static str, injections: bool) -> GrammarFiles {
    let queries = upstream("src/vs/editor/common/languages");
    GrammarFiles {
        base_scope: None,
        capture_names: CaptureNames::Scopes,
        highlights: queries.join(format!("highlights/{name}.scm")),
        injections: injections.then(|| queries.join(format!("injections/{name}.scm"))),
        language_id: name,
        name,
        wasm: upstream(&format!(
            "node_modules/@vscode/tree-sitter-wasm/wasm/tree-sitter-{name}.wasm"
        )),
    }
}

fn zed_toml_grammar() -> GrammarFiles {
    GrammarFiles {
        base_scope: Some("source.toml"),
        capture_names: CaptureNames::Zed,
        highlights: fixture("highlights.scm"),
        injections: Some(fixture("injections.scm")),
        language_id: "toml",
        name: "toml",
        wasm: fixture("toml.wasm"),
    }
}

fn load(files: &GrammarFiles, encoded_language_id: u32) -> Arc<Grammar> {
    let wasm = std::fs::read(&files.wasm).unwrap();
    let injections = files.injections.as_deref().map(read);
    Arc::new(
        Grammar::new(GrammarOptions {
            base_scope: files.base_scope,
            capture_names: files.capture_names,
            encoded_language_id,
            highlights: &read(&files.highlights),
            injections: injections.as_deref(),
            language: load_language(files.name, &wasm).unwrap(),
            language_id: files.language_id,
        })
        .unwrap(),
    )
}

struct Mirror {
    line_starts: Vec<usize>,
    text: String,
}

impl Mirror {
    fn new(text: String) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
        Mirror { line_starts, text }
    }

    fn line_end(&self, row: usize) -> usize {
        self.line_starts
            .get(row + 1)
            .map_or(self.text.len(), |next| next - 1)
    }

    fn apply(&mut self, change: &ContentChange) {
        let start = change.range_offset;
        self.text
            .replace_range(start..start + change.range_length, &change.text);
        let shift = change.text.len() as isize - change.range_length as isize;
        for line_start in &mut self.line_starts[change.range.start.row + 1..] {
            *line_start = line_start.wrapping_add_signed(shift);
        }
    }
}

impl TextSource for Mirror {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    fn line_length(&self, row: usize) -> usize {
        self.line_end(row) - self.line_starts[row]
    }

    fn line_content(&self, row: usize) -> &str {
        &self.text[self.line_starts[row]..self.line_end(row)]
    }

    fn offset_at(&self, position: Point) -> usize {
        let row = position.row.min(self.line_starts.len() - 1);
        (self.line_starts[row] + position.column).min(self.text.len())
    }

    fn position_at(&self, offset: usize) -> Point {
        let row = self.line_starts.partition_point(|&start| start <= offset) - 1;
        Point::new(row, offset - self.line_starts[row])
    }

    fn chunk_at(&self, offset: usize) -> &[u8] {
        self.text.as_bytes().get(offset..).unwrap_or_default()
    }

    fn eol(&self) -> &str {
        "\n"
    }
}

#[derive(Default)]
struct ScopeSets {
    ids: [HashMap<Vec<Arc<str>>, u32>; 2],
    stacks: Vec<Rc<ScopeStack>>,
}

impl ScopeSets {
    fn id(&mut self, scopes: &[Arc<str>], brackets: bool) -> u32 {
        if let Some(&id) = self.ids[usize::from(brackets)].get(scopes) {
            return id;
        }
        let names: Vec<&str> = scopes.iter().map(|scope| &**scope).collect();
        self.stacks.push(ScopeStack::from_names(&names));
        let id = self.stacks.len() as u32 - 1;
        self.ids[usize::from(brackets)].insert(scopes.to_vec(), id);
        id
    }
}

struct TreeSitterDocument {
    mirror: Mirror,
    scope_sets: ScopeSets,
    tokens: TreeSitterTokens,
    tree: TreeSitterTree,
    version: u64,
}

impl TreeSitterDocument {
    fn open(grammar: &Arc<Grammar>, languages: Option<&Arc<Languages>>, text: &str) -> Self {
        let mirror = Mirror::new(text.to_string());
        let resolver = languages.map(|languages| languages.clone() as Arc<dyn InjectionResolver>);
        let tree = TreeSitterTree::new(grammar.clone(), None, 1, resolver).unwrap();
        let mut document = TreeSitterDocument {
            tokens: TreeSitterTokens::new(mirror.len(), 1, 0),
            mirror,
            scope_sets: ScopeSets::default(),
            tree,
            version: 1,
        };
        document.guess_viewport();
        document
    }

    fn guess_viewport(&mut self) {
        let last = VIEWPORT_LINES - 1;
        let end_offset = self
            .mirror
            .offset_at(Point::new(last, self.mirror.line_length(last)));
        let guessed = self
            .tree
            .force_parse_and_tokenize_content(&self.mirror, 0, &self.mirror.text[..end_offset])
            .unwrap();
        let scope_sets = &mut self.scope_sets;
        let tokens = tokens_with_metadata(&guessed.tokens, |scopes, _, brackets| {
            scope_sets.id(scopes, brackets)
        });
        let updates = range_tokens_as_updates(0, &tokens, Some(guessed.prefix_length));
        let last = updates.last().unwrap();
        let old_range_length = last.start_offset_inclusive + last.length;
        self.tokens.update_tokens_in_store(
            self.version,
            &[TokensUpdate {
                old_range_length: Some(old_range_length),
                new_tokens: updates,
            }],
            TokenQuality::ViewportGuess,
        );
    }

    fn parse_and_tokenize(&mut self) -> usize {
        let update = self.tree.parse(&self.mirror, self.version).unwrap();
        let chunks = chunk_range_changes(&update.ranges, &self.mirror);
        for chunk in &chunks {
            let tokens = update
                .tree
                .tokenize(
                    &self.mirror,
                    chunk.range,
                    chunk.start_offset,
                    chunk.end_offset,
                )
                .unwrap_or_default();
            let scope_sets = &mut self.scope_sets;
            let tokens = tokens_with_metadata(&tokens, |scopes, _, brackets| {
                scope_sets.id(scopes, brackets)
            });
            let new_tokens = range_tokens_as_updates(chunk.start_offset, &tokens, None);
            self.tokens.update_tokens_in_store(
                self.version,
                &[TokensUpdate {
                    old_range_length: None,
                    new_tokens,
                }],
                TokenQuality::Accurate,
            );
        }
        chunks.len()
    }

    fn type_at_line_start(&mut self, insert: bool) -> usize {
        let start = Point::new(EDITED_LINE, 0);
        let range_offset = self.mirror.offset_at(start);
        let change = if insert {
            ContentChange {
                range: TextRange::new(start, start),
                range_offset,
                range_length: 0,
                text: "x".into(),
            }
        } else {
            ContentChange {
                range: TextRange::new(start, Point::new(EDITED_LINE, 1)),
                range_offset,
                range_length: 1,
                text: String::new(),
            }
        };
        self.version += 1;
        self.tree
            .handle_content_change(std::slice::from_ref(&change), self.version, None);
        self.mirror.apply(&change);
        self.tokens
            .handle_content_changed(&[change], self.version, self.mirror.len());
        self.parse_and_tokenize()
    }

    fn colored_tokens(&self, theme: &Theme) -> usize {
        (0..VIEWPORT_LINES)
            .flat_map(|row| {
                let start = self.mirror.line_starts[row];
                self.tokens.get_tokens(start, self.mirror.line_end(row))
            })
            .skip(1)
            .step_by(2)
            .filter(|&id| {
                theme.style(&self.scope_sets.stacks[id as usize]).foreground
                    != theme.defaults().foreground
            })
            .count()
    }
}

struct Fixture {
    languages: Arc<Languages>,
    theme: Theme,
    toml: Arc<Grammar>,
    toml_text: String,
    typescript: Arc<Grammar>,
    typescript_text: String,
}

impl Fixture {
    fn new() -> Self {
        Fixture {
            languages: Arc::new(Languages {
                regex: load(&vscode_grammar("regex", false), 2),
            }),
            theme: dark_modern(),
            toml: load(&zed_toml_grammar(), 3),
            toml_text: toml_file(),
            typescript: load(&vscode_grammar("typescript", true), 1),
            typescript_text: typescript_file(),
        }
    }
}

fn first_colored_lines(c: &mut Criterion<BenchMeasurement>, fixture: &Fixture) {
    let mut group = c.benchmark_group("first colored lines");
    let report = MetricReport::new();
    let registry = textmate_registry();
    let grammar = registry.grammar("typescript").unwrap();
    let lines = lines_of(&fixture.typescript_text);
    group.bench_function("typescript/textmate", |b| {
        report.iter(b, || {
            let mut tokens = Vec::new();
            tokenize_lines(&grammar, &lines, &mut tokens, VIEWPORT_LINES);
            assert!(colored_textmate_tokens(&fixture.theme, &tokens) > 0);
            tokens
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("typescript/textmate, grammar not loaded", |b| {
        report.iter(b, || {
            let registry = textmate_registry();
            let grammar = registry.grammar("typescript").unwrap();
            let mut tokens = Vec::new();
            tokenize_lines(&grammar, &lines, &mut tokens, VIEWPORT_LINES);
            assert!(colored_textmate_tokens(&fixture.theme, &tokens) > 0);
            tokens
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("typescript/tree-sitter", |b| {
        report.iter(b, || {
            let document = TreeSitterDocument::open(
                &fixture.typescript,
                Some(&fixture.languages),
                &fixture.typescript_text,
            );
            assert!(document.colored_tokens(&fixture.theme) > 0);
            document
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("typescript/tree-sitter, grammar not loaded", |b| {
        report.iter(b, || {
            let grammar = load(&vscode_grammar("typescript", true), 1);
            let document = TreeSitterDocument::open(
                &grammar,
                Some(&fixture.languages),
                &fixture.typescript_text,
            );
            assert!(document.colored_tokens(&fixture.theme) > 0);
            document
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("toml/tree-sitter (Zed)", |b| {
        report.iter(b, || {
            let document = TreeSitterDocument::open(&fixture.toml, None, &fixture.toml_text);
            assert!(document.colored_tokens(&fixture.theme) > 0);
            document
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("toml/tree-sitter (Zed), grammar not loaded", |b| {
        report.iter(b, || {
            let grammar = load(&zed_toml_grammar(), 3);
            let document = TreeSitterDocument::open(&grammar, None, &fixture.toml_text);
            assert!(document.colored_tokens(&fixture.theme) > 0);
            document
        })
    });
    report.print("  ");
    group.finish();
}

fn whole_file(c: &mut Criterion<BenchMeasurement>, fixture: &Fixture) {
    let mut group = c.benchmark_group("whole file");
    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(30));
    let report = MetricReport::new();
    let registry = textmate_registry();
    let grammar = registry.grammar("typescript").unwrap();
    let lines = lines_of(&fixture.typescript_text);
    group.bench_function("typescript/textmate", |b| {
        report.iter(b, || {
            let mut tokens = Vec::new();
            tokenize_lines(&grammar, &lines, &mut tokens, usize::MAX);
            assert_eq!(tokens.len(), lines.len());
            tokens
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("typescript/tree-sitter", |b| {
        report.iter(b, || {
            let mut document = TreeSitterDocument::open(
                &fixture.typescript,
                Some(&fixture.languages),
                &fixture.typescript_text,
            );
            assert!(document.parse_and_tokenize() > 50);
            assert!(document.tokens.has_tokens(Some((0, document.mirror.len()))));
            document
        })
    });
    report.print("  ");
    let report = MetricReport::new();
    group.bench_function("toml/tree-sitter (Zed)", |b| {
        report.iter(b, || {
            let mut document = TreeSitterDocument::open(&fixture.toml, None, &fixture.toml_text);
            assert!(document.parse_and_tokenize() > 50);
            assert!(document.tokens.has_tokens(Some((0, document.mirror.len()))));
            document
        })
    });
    report.print("  ");
    group.finish();
}

fn keystroke(c: &mut Criterion<BenchMeasurement>, fixture: &Fixture) {
    let mut group = c.benchmark_group("keystroke at line 25000");
    let report = MetricReport::new();
    let registry = textmate_registry();
    let grammar = registry.grammar("typescript").unwrap();
    let mut document = TextMateDocument::tokenized(&grammar, lines_of(&fixture.typescript_text));
    let lines =
        document.type_at_line_start(&grammar, true) + document.type_at_line_start(&grammar, false);
    eprintln!("typescript/textmate: {lines} lines tokenized again per two keystrokes");
    let mut insert = true;
    group.bench_function("typescript/textmate", |b| {
        report.iter(b, || {
            let retokenized = document.type_at_line_start(&grammar, insert);
            insert = !insert;
            retokenized
        })
    });
    report.print("  ");
    for (name, grammar, languages, text) in [
        (
            "typescript/tree-sitter",
            &fixture.typescript,
            Some(&fixture.languages),
            &fixture.typescript_text,
        ),
        (
            "toml/tree-sitter (Zed)",
            &fixture.toml,
            None,
            &fixture.toml_text,
        ),
    ] {
        let report = MetricReport::new();
        let mut document = TreeSitterDocument::open(grammar, languages, text);
        document.parse_and_tokenize();
        let first = document.type_at_line_start(true) + document.type_at_line_start(false);
        let chunks = document.type_at_line_start(true) + document.type_at_line_start(false);
        eprintln!(
            "{name}: {first} chunks tokenized again for the first two keystrokes, {chunks} for the next two"
        );
        let mut insert = true;
        group.bench_function(name, |b| {
            report.iter(b, || {
                let chunks = document.type_at_line_start(insert);
                insert = !insert;
                chunks
            })
        });
        report.print("  ");
        assert!(document.tokens.has_tokens(Some((0, document.mirror.len()))));
    }
    group.finish();
}

fn resident_kib() -> i64 {
    let status = read(Path::new("/proc/self/status"));
    let line = status
        .lines()
        .find(|line| line.starts_with("VmRSS:"))
        .unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn live_bytes() -> i64 {
    bench_metrics::allocation_stats().unwrap().live_bytes()
}

fn memory(engine: &str) {
    let text = match engine {
        "toml" => toml_file(),
        _ => typescript_file(),
    };
    let lines = lines_of(&text);
    let (resident, live) = (resident_kib(), live_bytes());
    let held: Box<dyn std::any::Any> = match engine {
        "textmate" => {
            let registry = textmate_registry();
            let grammar = registry.grammar("typescript").unwrap();
            let mut tokens = Vec::new();
            tokenize_lines(&grammar, &lines, &mut tokens, usize::MAX);
            Box::new((registry, grammar, tokens))
        }
        "tree-sitter" | "toml" => {
            let (grammar, languages) = match engine {
                "toml" => (load(&zed_toml_grammar(), 3), None),
                _ => (
                    load(&vscode_grammar("typescript", true), 1),
                    Some(Arc::new(Languages {
                        regex: load(&vscode_grammar("regex", false), 2),
                    })),
                ),
            };
            let mut document = TreeSitterDocument::open(&grammar, languages.as_ref(), &text);
            document.parse_and_tokenize();
            Box::new((grammar, languages, document))
        }
        _ => panic!("TOKENIZATION_MEMORY is textmate, tree-sitter or toml, not {engine}"),
    };
    println!(
        "{engine}: {} lines, {} bytes: resident memory +{} KiB, live heap +{} KiB",
        lines.len(),
        text.len(),
        resident_kib() - resident,
        (live_bytes() - live) / 1024
    );
    drop(held);
}

fn main() {
    if let Ok(engine) = std::env::var("TOKENIZATION_MEMORY") {
        memory(&engine);
        return;
    }
    let fixture = Fixture::new();
    let mut criterion = Criterion::default()
        .with_measurement(BenchMeasurement::from_env_or_exit())
        .configure_from_args();
    first_colored_lines(&mut criterion, &fixture);
    whole_file(&mut criterion, &fixture);
    keystroke(&mut criterion, &fixture);
    criterion.final_summary();
}
