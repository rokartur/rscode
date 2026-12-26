//! markdownRenderer.ts `renderMarkdown` up to the DOM: an `IMarkdownString` parsed (pulldown-cmark in place of
//! marked) into the blocks and styled text the views draw.

use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq)]
pub enum Block {
    Paragraph(Inline),
    Heading(u8, Inline),
    /// A fenced or indented code block: its language alias and text without the last newline.
    Code { language: String, text: String },
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Quote(Vec<Block>),
    Rule,
    /// A GFM pipe table, or a `<table>` kept with `supportHtml`: its rows of cells, the header row's first.
    Table(Vec<Vec<TableCell>>),
}

/// A `<th>` or `<td>`: its text, and its `align` (marked's from the delimiter row, or the `align` attribute
/// `allowedMarkdownHtmlAttributes` keeps).
#[derive(Debug, Default, PartialEq)]
pub struct TableCell {
    pub inline: Inline,
    pub header: bool,
    pub align: Option<CellAlign>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellAlign {
    Left,
    Center,
    Right,
}

/// The text of a paragraph or heading with its styled ranges and, with `supportThemeIcons`, its `$(icon)`s.
#[derive(Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<Span>,
    /// The byte offset in `text` each icon sits at, and its codicon id.
    pub icons: Vec<(usize, String)>,
    /// The icons inside a link: the index in `icons` and the link as a span with an empty range, as an icon has no text.
    pub icon_links: Vec<(usize, Span)>,
    /// The paragraph is a `history-item-hover-references` section's (scmHistory.ts `toHistoryItemHoverContent`): its
    /// labels as flex items 4px apart, their codicons at scm.css' sizes. The hover sets it, the parse never does.
    pub labels: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// The link target, kept only where `isLinkAllowed` lets it through. The spans and icons of a link share it.
    pub link: Option<Arc<str>>,
    /// Which `<a>` of the markdown the span belongs to, counted from 1; 0 outside links.
    pub link_index: usize,
    /// The link has the keyboard focus (`a:focus`); the workbench hover sets it, parsing never does.
    pub focused: bool,
    /// The style of the `<span style>`s around the text that the renderer keeps.
    pub html: HtmlStyle,
    /// The `<span>` whose background the text is in, numbered from 1 in the order the spans open; 0 without one. A
    /// view draws the text of one such span as one box.
    pub html_box: usize,
}

/// The declarations of a `<span style>` that `allowedMarkdownHtmlAttributes` keeps, colors as written (`#hex` or
/// `var(--vscode-…)`): `color` and `background-color` of the innermost span that sets them, `display:inline-block` and
/// `border-radius` of the innermost span.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HtmlStyle {
    /// The texts of a `<span>` share its colors.
    pub color: Option<Arc<str>>,
    pub background_color: Option<Arc<str>>,
    pub inline_block: bool,
    /// In pixels.
    pub border_radius: Option<f32>,
}

/// `IMarkdownString` with the fields the renderer reads.
pub struct MarkdownString<'a> {
    pub value: &'a str,
    pub is_trusted: &'a Value,
    pub support_theme_icons: bool,
    pub support_html: bool,
}

impl<'a> MarkdownString<'a> {
    pub fn from_value(value: &'a Value) -> Self {
        MarkdownString { value: value["value"].as_str().unwrap_or_default(), is_trusted: &value["isTrusted"], support_theme_icons: value["supportThemeIcons"] == true, support_html: value["supportHtml"] == true }
    }

    /// `isTrusted` as the renderer tests it: `true` or any `{ enabledCommands }`.
    fn is_trusted(&self) -> bool {
        matches!(self.is_trusted, Value::Bool(true) | Value::Object(_))
    }

    /// `isTrusted`: `true`, or `{ enabledCommands }` naming the command.
    pub fn allows_command(&self, command: &str) -> bool {
        match self.is_trusted {
            Value::Bool(trusted) => *trusted,
            Value::Object(trust) => trust["enabledCommands"].as_array().is_some_and(|commands| commands.iter().any(|enabled| enabled == command)),
            _ => false,
        }
    }
}

/// `isEmptyMarkdownString`.
pub fn is_empty(markdown: &Value) -> bool {
    match markdown {
        Value::Array(strings) => strings.iter().all(is_empty),
        Value::String(text) => text.is_empty(),
        Value::Object(_) => markdown["value"].as_str().is_none_or(str::is_empty),
        _ => true,
    }
}

/// The rendered text as `innerText` reads it, runs of spaces and tabs collapsed (markdownHoverParticipant.ts
/// `getAccessibleContent`).
pub fn plain_text(blocks: &[Block]) -> String {
    let mut lines = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => lines.push(inline.text.clone()),
            Block::Code { text, .. } => lines.push(text.clone()),
            Block::List { items, .. } => lines.extend(items.iter().map(|item| plain_text(item))),
            Block::Quote(blocks) => lines.push(plain_text(blocks)),
            Block::Rule => {}
            // innerText: a row's cells a tab apart.
            Block::Table(rows) => lines.extend(rows.iter().map(|row| row.iter().map(|cell| cell.inline.text.as_str()).collect::<Vec<_>>().join("\t"))),
        }
    }
    let text = lines.join("\n");
    let mut collapsed = String::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            collapsed.push('\n');
        }
        collapsed.push_str(&line.split([' ', '\t']).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" "));
    }
    collapsed
}

/// `renderMarkdown`'s parse with marked's GFM defaults, tables included. Of inline HTML only `<span>` tags count, with
/// `supportHtml` or, without it, in a trusted string (its `renderer.html` override keeps those and drops the rest); their
/// text stays in either case, and other tags render nothing. An HTML block renders only with `supportHtml`, as the
/// sanitizer leaves it (`html_block`).
pub fn parse(markdown: &MarkdownString) -> Vec<Block> {
    parse_blocks(markdown, false)
}

/// `parse` with each image as the text commentsTreeViewer.ts `getRenderedComment` puts in its place: "Image: {alt}",
/// or "Image" without alt text.
pub fn parse_labeling_images(markdown: &MarkdownString) -> Vec<Block> {
    parse_blocks(markdown, true)
}

fn parse_blocks(markdown: &MarkdownString, label_images: bool) -> Vec<Block> {
    // preprocessMarkdownString: values that are too long would freeze the UI.
    let value = match markdown.value.char_indices().nth(100_000) {
        Some((end, _)) => format!("{}…", &markdown.value[..end]),
        None => markdown.value.to_owned(),
    };
    let mut builder = Builder { markdown, stack: vec![Container::Root(Vec::new())], styles: OpenStyles::default(), html_spans: Vec::new(), html_span_count: 0, links: 0, image_alt: None, label_images, html_block: None, skip: None };
    for event in Parser::new_ext(&value, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES) {
        builder.event(event);
    }
    builder.close_open_tables();
    match builder.stack.pop() {
        Some(Container::Root(blocks)) => blocks,
        _ => unreachable!("every container closes before the root"),
    }
}

enum Container {
    Root(Vec<Block>),
    Paragraph(Inline),
    Heading(u8, Inline),
    Code { language: String, text: String },
    List { start: Option<u64>, items: Vec<Vec<Block>> },
    Item(Vec<Block>),
    Quote(Vec<Block>),
    /// The rows so far and, of a GFM table, each column's alignment.
    Table { rows: Vec<Vec<TableCell>>, alignments: Vec<Alignment> },
    Row { cells: Vec<TableCell>, header: bool },
    /// A cell, with the HTML tables open in it, whose text is laid out in it (`nested_table_tag`): for each, whether a
    /// cell of it is open. `outside` has what was open where the cell and each of those started, the innermost last.
    Cell { cell: TableCell, outside: Vec<Outside>, tables: Vec<bool> },
}

/// The elements that style their text: two bold, two italic and three struck through. marked writes `**` as `<strong>`,
/// `*` as `<em>` and `~~` as `<del>`.
const STYLE_TAGS: [&str; 7] = ["b", "strong", "i", "em", "s", "del", "strike"];

/// The open styles as a text reads them, so that neither a text nor an end tag looks through the elements: how many of
/// each of `STYLE_TAGS` are open, as an end tag ends only an element of its own name, and the link with its number. `<a>` does not nest, a second one ends the first.
#[derive(Clone, Default)]
struct OpenStyles {
    tags: [usize; STYLE_TAGS.len()],
    link: Option<(Option<Arc<str>>, usize)>,
}

impl OpenStyles {
    /// Whether a text is bold, italic and struck through.
    fn flags(&self) -> (bool, bool, bool) {
        let [b, strong, i, em, s, del, strike] = self.tags;
        (b + strong > 0, i + em > 0, s + del + strike > 0)
    }
}

/// What is open outside a cell: its end tags do not reach these, and its end leaves only these open.
#[derive(Clone, Default)]
struct Outside {
    styles: OpenStyles,
    /// The number of the last `<span>` opened before it.
    spans: usize,
}

/// An open `<span>`: its number, its own style, and the index in `html_spans` of the one whose color and whose background
/// its text has.
struct OpenSpan {
    number: usize,
    style: HtmlStyle,
    color: Option<usize>,
    background: Option<usize>,
}

struct Builder<'a, 'b> {
    markdown: &'a MarkdownString<'b>,
    stack: Vec<Container>,
    styles: OpenStyles,
    /// The `<span>`s open in the current paragraph, each with its number and the style the sanitizer keeps (none when
    /// it drops it).
    html_spans: Vec<OpenSpan>,
    /// The `<span>`s opened so far.
    html_span_count: usize,
    links: usize,
    /// The alt text of the image being parsed, while `label_images` replaces it.
    image_alt: Option<String>,
    label_images: bool,
    /// The raw text of the HTML block being parsed, with `supportHtml`.
    html_block: Option<String>,
    /// The element DOMPurify drops with its contents that is open, while the parser skips to its end.
    skip: Option<Skip>,
}

/// An open element of `FORBID_CONTENTS`: the elements open from it on that decide where it ends, the raw text element
/// open (itself or one in it), whose text holds no tags up to its first end tag, the end of the comment or CDATA section
/// that is open, and the stack depth where it opened, below which a block that ends is kept. A comment that goes on in
/// the next HTML block is one without elements.
struct Skip {
    open: Vec<SkippedElement>,
    /// The indices in `open` of the elements of each name, the innermost last.
    named: Vec<(&'static str, Vec<usize>)>,
    until: Option<&'static str>,
    raw: Option<&'static str>,
    depth: usize,
}

struct SkippedElement {
    name: &'static str,
    kind: SkippedKind,
    /// Its tags follow the rules of foreign content: no raw text elements, and a `/>` ends an element.
    foreign: bool,
    /// The index of the innermost element around it that `is_barrier`. Only the innermost open element's count of HTML
    /// elements changes, so this stays true while the element is open.
    barrier: Option<usize>,
    /// The index of the innermost integration point, itself or one around it.
    integration: Option<usize>,
}

impl SkippedElement {
    /// Whether an end tag, but `</template>`, does not reach out of it: an HTML element, or an integration point with one
    /// open in it.
    fn is_barrier(&self) -> bool {
        matches!(self.kind, SkippedKind::Html | SkippedKind::Integration(1..))
    }
}

enum SkippedKind {
    Html,
    Foreign,
    /// An SVG or MathML element that holds HTML, with the number of HTML elements open in it.
    Integration(usize),
}

impl Skip {
    fn new(until: Option<&'static str>, depth: usize) -> Skip {
        Skip { open: Vec::new(), named: Vec::new(), until, raw: None, depth }
    }

    /// The index of the innermost open element that `is_barrier`.
    fn barrier(&self) -> Option<usize> {
        let last = self.open.last()?;
        if last.is_barrier() { Some(self.open.len() - 1) } else { last.barrier }
    }

    fn push(&mut self, name: &'static str, kind: SkippedKind, foreign: bool) {
        let index = self.open.len();
        let integration = if matches!(kind, SkippedKind::Integration(_)) { Some(index) } else { self.open.last().and_then(|element| element.integration) };
        self.open.push(SkippedElement { name, kind, foreign, barrier: self.barrier(), integration });
        match self.named.iter_mut().find(|(named, _)| *named == name) {
            Some((_, indices)) => indices.push(index),
            None => self.named.push((name, vec![index])),
        }
    }

    /// Closes the element at `index` with those in it.
    fn close(&mut self, index: usize) {
        for element in self.open.drain(index..) {
            if let Some((_, indices)) = self.named.iter_mut().find(|(named, _)| *named == element.name) {
                indices.pop();
            }
        }
    }

    /// The index in `open` of the element an end tag `name` ends. One of a foreign element ends it from any element in
    /// it but an HTML one, one of an HTML element does not reach out of an integration point, and `</template>` always
    /// ends the innermost template. This looks through no elements, so many end tags in a deep element stay cheap.
    fn ended_by(&self, name: &str) -> Option<usize> {
        let index = *self.named.iter().find(|(named, _)| name.eq_ignore_ascii_case(named))?.1.last()?;
        let reached = name.eq_ignore_ascii_case("template") || self.barrier().is_none_or(|barrier| {
            let html = matches!(self.open[barrier].kind, SkippedKind::Html);
            index > barrier || index == barrier && html && self.open.last().and_then(|element| element.integration).is_none_or(|integration| integration < barrier)
        });
        reached.then_some(index)
    }
}

impl Builder<'_, '_> {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, false),
            Event::Code(text) => self.text(&text, true),
            Event::SoftBreak => self.text(" ", false),
            Event::HardBreak => self.text("\n", false),
            Event::Rule => self.push_block(Block::Rule),
            Event::InlineHtml(html) => self.inline_html(&html),
            Event::Html(html) => {
                if let Some(block) = &mut self.html_block {
                    block.push_str(&html);
                }
            }
            Event::FootnoteReference(_) | Event::TaskListMarker(_) => {}
            Event::InlineMath(text) | Event::DisplayMath(text) => self.text(&text, false),
        }
    }

    fn start(&mut self, tag: Tag) {
        if matches!(self.stack.last(), Some(Container::Table { .. } | Container::Row { .. })) && matches!(tag, Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::List(_) | Tag::BlockQuote(_)) {
            self.close_open_tables();
        }
        let container = match tag {
            Tag::Paragraph => Container::Paragraph(Inline::default()),
            Tag::Heading { level, .. } => Container::Heading(level as u8, Inline::default()),
            Tag::CodeBlock(kind) => {
                let language = match kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or_default().to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                Container::Code { language, text: String::new() }
            }
            Tag::List(start) => Container::List { start, items: Vec::new() },
            Tag::Item => Container::Item(Vec::new()),
            Tag::BlockQuote(_) => Container::Quote(Vec::new()),
            Tag::Strong => return self.style_tag("strong", false),
            Tag::Emphasis => return self.style_tag("em", false),
            Tag::Strikethrough => return self.style_tag("del", false),
            Tag::Image { .. } if self.label_images => return self.image_alt = Some(String::new()),
            Tag::Link { .. } if self.skip.is_some() => return,
            Tag::Link { dest_url, .. } => {
                self.links += 1;
                return self.styles.link = Some((self.allowed_link(&dest_url), self.links));
            }
            Tag::HtmlBlock => return self.html_block = self.markdown.support_html.then(String::new),
            Tag::Table(alignments) => Container::Table { rows: Vec::new(), alignments },
            Tag::TableHead => Container::Row { cells: Vec::new(), header: true },
            Tag::TableRow => Container::Row { cells: Vec::new(), header: false },
            Tag::TableCell => {
                let (header, column) = match self.stack.last() {
                    Some(Container::Row { cells, header }) => (*header, cells.len()),
                    _ => (false, 0),
                };
                let align = match self.stack.iter().rev().find_map(|container| if let Container::Table { alignments, .. } = container { Some(alignments) } else { None }).and_then(|alignments| alignments.get(column)) {
                    Some(Alignment::Left) => Some(CellAlign::Left),
                    Some(Alignment::Center) => Some(CellAlign::Center),
                    Some(Alignment::Right) => Some(CellAlign::Right),
                    _ => None,
                };
                Container::Cell { cell: TableCell { header, align, ..TableCell::default() }, outside: vec![self.outside()], tables: Vec::new() }
            }
            _ => return,
        };
        self.stack.push(container);
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            // The innermost style of its kind: an HTML element left open in it stays open after it.
            TagEnd::Strong => self.style_tag("strong", true),
            TagEnd::Emphasis => self.style_tag("em", true),
            TagEnd::Strikethrough => self.style_tag("del", true),
            TagEnd::Link => self.close_link(),
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html_block.take() {
                    self.html_block(&html);
                }
            }
            TagEnd::TableCell | TagEnd::TableHead | TagEnd::TableRow | TagEnd::Table => self.close_table_part(),
            TagEnd::Image => {
                if let Some(alt) = self.image_alt.take() {
                    let label = if alt.is_empty() {
                        crate::nls::localize_key(Some("vs/workbench/contrib/comments/browser/commentsTreeViewer#image"), "Image").into_owned()
                    } else {
                        crate::nls::localize_args("vs/workbench/contrib/comments/browser/commentsTreeViewer#imageWithLabel", "Image: {0}", &[&alt])
                    };
                    self.text(&label, false);
                }
            }
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_) => {
                // An HTML table left open in this quote or item ends with it.
                self.close_open_tables();
                // The browser closes the spans a block leaves open at its end.
                self.html_spans.clear();
                let block = match self.stack.pop().expect("an open container") {
                    Container::Paragraph(inline) => Block::Paragraph(inline),
                    Container::Heading(level, inline) => Block::Heading(level, inline),
                    Container::Code { language, mut text } => {
                        if text.ends_with('\n') {
                            text.pop();
                        }
                        Block::Code { language, text }
                    }
                    Container::List { start, items } => Block::List { start, items },
                    Container::Quote(blocks) => Block::Quote(blocks),
                    Container::Item(blocks) => {
                        if self.skipping() {
                            return;
                        }
                        if let Some(Container::List { items, .. }) = self.stack.last_mut() {
                            items.push(blocks);
                        }
                        return;
                    }
                    Container::Root(_) => unreachable!("the root never closes"),
                    Container::Table { .. } | Container::Row { .. } | Container::Cell { .. } => unreachable!("table parts close in close_table_part"),
                };
                self.push_block(block);
            }
            _ => {}
        }
    }

    /// Closes the cell, row or table on top of the stack into its parent.
    fn close_table_part(&mut self) {
        match self.stack.pop() {
            Some(Container::Cell { mut cell, outside, .. }) => {
                // The browser closes the elements a cell leaves open at its end.
                if let Some(outside) = outside.into_iter().next() {
                    self.styles = outside.styles;
                }
                self.html_spans.clear();
                trim_end(&mut cell.inline);
                match self.stack.last_mut() {
                    Some(Container::Row { cells, .. }) => cells.push(cell),
                    _ => {}
                }
            }
            Some(Container::Row { cells, .. }) => {
                if let Some(Container::Table { rows, .. }) = self.stack.last_mut() {
                    rows.push(cells);
                }
            }
            Some(Container::Table { rows, .. }) => self.push_block(Block::Table(rows)),
            Some(other) => self.stack.push(other),
            None => {}
        }
    }

    fn outside(&self) -> Outside {
        Outside { styles: self.styles.clone(), spans: self.html_span_count }
    }

    /// Opens or closes one of `STYLE_TAGS`. A cell is a marker in the browser's list of active formatting elements: an end
    /// tag in it does not reach the elements open outside. Markdown's tags in a skipped element are part of it: they open
    /// and close nothing outside.
    fn style_tag(&mut self, name: &str, closing: bool) {
        if self.skip.is_some() {
            return;
        }
        let Some(tag) = STYLE_TAGS.iter().position(|tag| *tag == name) else { return };
        if !closing {
            self.styles.tags[tag] += 1;
        } else if self.styles.tags[tag] > self.outside_styles().map_or(0, |outside| outside.tags[tag]) {
            self.styles.tags[tag] -= 1;
        }
    }

    /// The end of a link, which does not reach one open outside the cell or the skipped element either.
    fn close_link(&mut self) {
        if self.skip.is_none() {
            self.styles.link = self.outside_styles().and_then(|outside| outside.link.clone());
        }
    }

    /// The styles open outside the innermost open cell, `None` outside a cell.
    fn outside_styles(&self) -> Option<&OpenStyles> {
        let outside = self.stack.iter().rev().find_map(|container| if let Container::Cell { outside, .. } = container { Some(outside) } else { None })?;
        outside.last().map(|outside| &outside.styles)
    }

    /// Whether a block that ends now opened inside a skipped element, and goes with it. A block that opened before the
    /// element is kept, and the blocks after it in its parent are skipped.
    fn skipping(&mut self) -> bool {
        let depth = self.stack.len();
        match &mut self.skip {
            Some(skip) => {
                let skipped = depth >= skip.depth;
                skip.depth = skip.depth.min(depth);
                skipped
            }
            None => false,
        }
    }

    fn push_block(&mut self, block: Block) {
        if self.skipping() {
            return;
        }
        match self.stack.last_mut().expect("the root") {
            Container::Root(blocks) | Container::Item(blocks) | Container::Quote(blocks) => blocks.push(block),
            // Markdown between an HTML block's `<td>` and `</td>`: its text goes on in the cell, a line below the text
            // before it.
            Container::Cell { cell, .. } => {
                let inline = match block {
                    Block::Paragraph(inline) | Block::Heading(_, inline) => inline,
                    block => {
                        let text = plain_text(std::slice::from_ref(&block));
                        Inline { spans: vec![Span { range: 0..text.len(), ..Span::default() }], text, ..Inline::default() }
                    }
                };
                let target = &mut cell.inline;
                if !target.text.is_empty() && !target.text.ends_with('\n') && !inline.text.is_empty() {
                    target.text.push('\n');
                }
                let offset = target.text.len();
                target.text.push_str(&inline.text);
                target.spans.extend(inline.spans.into_iter().map(|span| Span { range: span.range.start + offset..span.range.end + offset, bold: span.bold || cell.header, ..span }));
                let icons = target.icons.len();
                target.icon_links.extend(inline.icon_links.into_iter().map(|(icon, span)| (icon + icons, Span { range: span.range.start + offset..span.range.end + offset, ..span })));
                target.icons.extend(inline.icons.into_iter().map(|(at, icon)| (at + offset, icon)));
            }
            _ => {}
        }
    }

    /// Text of a tight list item has no paragraph around it, so it opens one.
    fn text(&mut self, text: &str, code: bool) {
        if self.skip.is_some() {
            return;
        }
        if let Some(alt) = &mut self.image_alt {
            return alt.push_str(text);
        }
        if let Some(Container::Code { text: code_text, .. }) = self.stack.last_mut() {
            return code_text.push_str(text);
        }
        if matches!(self.stack.last(), Some(Container::Table { .. } | Container::Row { .. })) {
            return;
        }
        if matches!(self.stack.last(), Some(Container::Item(_) | Container::Quote(_) | Container::Root(_))) {
            self.stack.push(Container::Paragraph(Inline::default()));
            self.append(text, code);
            let Some(Container::Paragraph(inline)) = self.stack.pop() else { unreachable!("pushed above") };
            return self.push_or_merge(inline);
        }
        self.append(text, code);
    }

    /// Consecutive loose texts of a tight item join one paragraph.
    fn push_or_merge(&mut self, inline: Inline) {
        let blocks = match self.stack.last_mut() {
            Some(Container::Item(blocks) | Container::Quote(blocks) | Container::Root(blocks)) => blocks,
            _ => return,
        };
        if let Some(Block::Paragraph(last)) = blocks.last_mut() {
            let offset = last.text.len();
            last.text.push_str(&inline.text);
            last.spans.extend(inline.spans.into_iter().map(|span| Span { range: span.range.start + offset..span.range.end + offset, ..span }));
            let icons = last.icons.len();
            last.icon_links.extend(inline.icon_links.into_iter().map(|(icon, span)| (icon + icons, Span { range: span.range.start + offset..span.range.end + offset, ..span })));
            last.icons.extend(inline.icons.into_iter().map(|(at, icon)| (at + offset, icon)));
            return;
        }
        blocks.push(Block::Paragraph(inline));
    }

    fn append(&mut self, text: &str, code: bool) {
        let (bold, italic, strike) = self.styles.flags();
        let mut span = Span { code, bold, italic, strike, ..Span::default() };
        if let Some((link, index)) = &self.styles.link {
            (span.link, span.link_index) = (link.clone(), *index);
        }
        if let Some(innermost) = self.html_spans.last() {
            (span.html.inline_block, span.html.border_radius) = (innermost.style.inline_block, innermost.style.border_radius);
            span.html.color = innermost.color.and_then(|index| self.html_spans[index].style.color.clone());
            if let Some(background) = innermost.background.map(|index| &self.html_spans[index]) {
                span.html.background_color.clone_from(&background.style.background_color);
                span.html_box = background.number;
            }
        }
        let support_icons = self.markdown.support_theme_icons && !code;
        let inline = match self.stack.last_mut() {
            Some(Container::Paragraph(inline) | Container::Heading(_, inline)) => inline,
            // The browser's `th { font-weight: bold }`.
            Some(Container::Cell { cell, .. }) => {
                span.bold |= cell.header;
                &mut cell.inline
            }
            _ => return,
        };
        let mut rest = text;
        while !rest.is_empty() {
            let (before, icon, after) = match support_icons.then(|| split_icon(rest)).flatten() {
                Some((before, icon, after)) => (before, Some(icon), after),
                None => (rest, None, ""),
            };
            if !before.is_empty() {
                let start = inline.text.len();
                inline.text.push_str(before);
                inline.spans.push(Span { range: start..inline.text.len(), ..span.clone() });
            }
            if let Some(icon) = icon {
                if span.link.is_some() {
                    let at = inline.text.len();
                    inline.icon_links.push((inline.icons.len(), Span { range: at..at, link: span.link.clone(), link_index: span.link_index, ..Span::default() }));
                }
                inline.icons.push((inline.text.len(), icon.to_owned()));
            }
            rest = after;
        }
    }

    /// An inline HTML tag: a `<span>` opens or closes a style when `renderer.html` keeps it (`supportHtml`, or a
    /// trusted string and its `^(<span[^>]+>)|(<\/\s*span>)$`), any other tag renders nothing.
    fn inline_html(&mut self, html: &str) {
        if self.skip.is_some() {
            self.skip_html(html);
            return;
        }
        if self.markdown.support_html && html.starts_with('<') && html.ends_with('>') {
            if self.start_skip(html) {
                return;
            }
            // The elements `sanitizeRenderedMarkdown` keeps in a paragraph, as in an HTML block.
            let name = html[1..].trim_start_matches('/').split(|char: char| char.is_ascii_whitespace() || char == '/' || char == '>').next().unwrap_or_default().to_ascii_lowercase();
            if name == "br" {
                return self.text("\n", false);
            }
            if matches!(name.as_str(), "b" | "strong" | "i" | "em" | "s" | "del" | "strike" | "a") {
                return self.html_tag(html);
            }
        }
        let span_only = || (html.starts_with("<span") && !html.starts_with("<span>")) || html == "</span>";
        let kept = self.markdown.support_html || (self.markdown.is_trusted() && span_only());
        match kept.then(|| html_span_tag(html)).flatten() {
            Some(HtmlTag::Open(style)) => {
                self.html_span_count += 1;
                let index = self.html_spans.len();
                let parent = self.html_spans.last();
                let color = style.color.as_ref().map(|_| index).or(parent.and_then(|parent| parent.color));
                let background = style.background_color.as_ref().map(|_| index).or(parent.and_then(|parent| parent.background));
                self.html_spans.push(OpenSpan { number: self.html_span_count, style, color, background });
            }
            Some(HtmlTag::Close) => {
                // As in `style_tag`, not a span open outside the cell.
                let outside = match self.stack.last() {
                    Some(Container::Cell { outside, tables, .. }) if !tables.is_empty() => outside.last().map_or(0, |outside| outside.spans),
                    _ => 0,
                };
                self.html_spans.pop_if(|span| span.number > outside);
            }
            None => {}
        }
    }

    /// An HTML block with `supportHtml`, as `sanitizeRenderedMarkdown` leaves it: tables of `<tr>`, `<th>` and `<td>` with
    /// their `align`; `<b>`, `<strong>`, `<i>`, `<em>`, `<s>`, `<del>`, `<span style>` and `<a href>` as in a paragraph;
    /// `<br>` a line break; `<p>`, `<div>` and the other blocks a new paragraph. Other tags render nothing and keep their
    /// text; runs of white space collapse to one space, as the browser lays the text out.
    fn html_block(&mut self, html: &str) {
        let mut rest = html;
        while !rest.is_empty() {
            if self.skip.is_some() {
                rest = self.skip_html(rest);
                continue;
            }
            if rest.starts_with("<!--") {
                // One without its end in this block goes on, over the markdown, into the next.
                let Some(after) = after_comment(rest) else {
                    self.skip = Some(Skip::new(Some("-->"), self.stack.len()));
                    break;
                };
                rest = after;
                continue;
            }
            if starts_tag(rest) {
                // The HTML parser drops a tag the text ends in; a skipped element's contents still go.
                let Some(end) = tag_end(rest) else {
                    self.start_skip(rest);
                    break;
                };
                let tag = &rest[..=end];
                rest = &rest[end + 1..];
                if !self.start_skip(tag) {
                    self.html_tag(tag);
                }
                continue;
            }
            // The first character is text even when it is a `<` that opens no tag.
            let first = rest.chars().next().map_or(1, char::len_utf8);
            let end = rest[first..].find('<').map_or(rest.len(), |end| end + first);
            self.html_text(&decode_entities(&rest[..end]));
            rest = &rest[end..];
        }
        // marked hands the browser its whole output in one parse, so a table goes on across a blank line into the next
        // block (`close_open_tables` ends it), and so do the `<b>`, `<i>`, `<s>` and `<a>` it leaves open, which the
        // browser opens again in the next paragraph until their end tag; the text and the spans end with the block. An
        // HTML block never starts in a paragraph, so one on top of the stack is its own.
        self.close_html_paragraph();
        self.html_spans.clear();
    }

    /// DOMPurify's `FORBID_CONTENTS`: a start tag of one of these elements skips it with its contents, through the
    /// following blocks until its end tag.
    fn start_skip(&mut self, tag: &str) -> bool {
        let Some(name) = forbidden_contents(tag) else { return false };
        let foreign = matches!(name, "svg" | "math");
        if !(foreign && is_self_closing(tag)) {
            let mut skip = Skip::new(None, self.stack.len());
            skip.push(name, if foreign { SkippedKind::Foreign } else { SkippedKind::Html }, foreign);
            skip.raw = raw_text_element(tag);
            self.skip = Some(skip);
        }
        true
    }

    /// Skips `html` up to the end tag of the open skipped element, and returns the rest: none when it does not end in it.
    fn skip_html<'h>(&mut self, html: &'h str) -> &'h str {
        let mut rest = html;
        while let Some(skip) = &mut self.skip {
            if let Some(end) = skip.until {
                let after = if end == "-->" { after_comment_end(rest) } else { rest.find(end).map(|at| &rest[at + end.len()..]) };
                let Some(after) = after else { return "" };
                rest = after;
                skip.until = None;
                if skip.open.is_empty() {
                    self.skip = None;
                }
                continue;
            }
            // `<plaintext>` has no end tag: the rest of the document is its text.
            let Some(at) = rest.find('<').filter(|_| skip.raw != Some("plaintext")) else { return "" };
            rest = &rest[at..];
            if skip.raw.is_none() {
                if rest.starts_with("<!--") {
                    let Some(after) = after_comment(rest) else {
                        skip.until = Some("-->");
                        return "";
                    };
                    rest = after;
                    continue;
                }
                // Text in foreign content, a comment up to the first `>` elsewhere.
                if rest.starts_with("<![CDATA[") && skip.open.last().is_some_and(|element| element.foreign) {
                    skip.until = Some("]]>");
                    continue;
                }
            }
            let ends_raw = skip.raw.is_some_and(|raw| rest.starts_with("</") && is_tag_name(&rest[2..], raw));
            if !(ends_raw || skip.raw.is_none() && starts_tag(rest)) {
                rest = &rest[1..];
                continue;
            }
            // A tag without its `>` takes the rest of the text.
            let Some(end) = tag_end(rest) else { return "" };
            let tag = &rest[..=end];
            rest = &rest[end + 1..];
            if let Some(name) = tag.strip_prefix("</") {
                // The end tag of a raw text element in the skipped one ends only that.
                if skip.raw.take().is_some_and(|raw| raw != skip.open[0].name) {
                    continue;
                }
                let name = name.split(|char: char| char.is_ascii_whitespace() || matches!(char, '>' | '/')).next().unwrap_or_default();
                if let Some(index) = skip.ended_by(name) {
                    skip.close(index);
                } else if let Some(SkippedElement { kind: SkippedKind::Integration(html), .. }) = skip.open.last_mut() {
                    *html = html.saturating_sub(1);
                }
                if skip.open.is_empty() {
                    self.skip = None;
                }
                continue;
            }
            let in_foreign = skip.open.last().is_some_and(|element| element.foreign);
            let root = ["svg", "math"].into_iter().find(|name| is_tag_name(&tag[1..], name));
            if (in_foreign || root.is_some()) && is_self_closing(tag) {
                continue;
            }
            let integration = ["annotation-xml", "desc", "foreignobject", "mi", "mn", "mo", "ms", "mtext", "title"].into_iter().find(|name| in_foreign && is_tag_name(&tag[1..], name));
            if let Some(name) = root {
                skip.push(name, SkippedKind::Foreign, true);
            } else if let Some(name) = integration {
                // MathML's `<annotation-xml>` holds HTML only when its `encoding` says so.
                let html = name != "annotation-xml" || html_attribute(&tag[1 + name.len()..tag.len() - 1], "encoding").is_some_and(|encoding| encoding.eq_ignore_ascii_case("text/html") || encoding.eq_ignore_ascii_case("application/xhtml+xml"));
                skip.push(name, if html { SkippedKind::Integration(0) } else { SkippedKind::Foreign }, !html);
            } else if let Some(name) = [skip.open[0].name, "template"].into_iter().find(|name| is_tag_name(&tag[1..], name)) {
                skip.push(name, if in_foreign { SkippedKind::Foreign } else { SkippedKind::Html }, in_foreign);
            } else if !in_foreign {
                skip.raw = raw_text_element(tag);
                const VOID: [&str; 13] = ["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
                if skip.raw.is_none() && !VOID.into_iter().any(|name| is_tag_name(&tag[1..], name)) && let Some(SkippedElement { kind: SkippedKind::Integration(html), .. }) = skip.open.last_mut() {
                    *html += 1;
                }
            }
        }
        rest
    }

    /// Closes the HTML table parts a block before left open: at the end of the markdown, and before a markdown block
    /// that starts in a table but outside a cell, which the browser lays out before the table instead.
    fn close_open_tables(&mut self) {
        while matches!(self.stack.last(), Some(Container::Table { .. } | Container::Row { .. } | Container::Cell { .. })) {
            self.close_html_container();
        }
    }

    fn html_tag(&mut self, html: &str) {
        let tag = &html[1..html.len() - 1];
        let (closing, tag) = match tag.strip_prefix('/') {
            Some(tag) => (true, tag),
            None => (false, tag),
        };
        let name_end = tag.find(|char: char| char.is_ascii_whitespace() || char == '/').unwrap_or(tag.len());
        let name = tag[..name_end].to_ascii_lowercase();
        let attributes = &tag[name_end..];
        if STYLE_TAGS.contains(&name.as_str()) {
            return self.style_tag(&name, closing);
        }
        if self.nested_table_tag(&name, closing) {
            return;
        }
        match (name.as_str(), closing) {
            ("span", _) => self.inline_html(html),
            ("a", false) => {
                self.links += 1;
                let link = html_attribute(attributes, "href").and_then(|href| self.allowed_link(&decode_entities(href)));
                self.styles.link = Some((link, self.links));
            }
            ("a", true) => self.close_link(),
            ("br", _) => {
                match self.stack.last() {
                    Some(Container::Table { .. } | Container::Row { .. }) => return,
                    Some(Container::Root(_) | Container::Item(_) | Container::Quote(_)) => self.stack.push(Container::Paragraph(Inline::default())),
                    _ => {}
                }
                self.append("\n", false);
            }
            ("table", false) => {
                self.close_html_paragraph();
                // One in a table but outside its cells ends that table.
                if matches!(self.stack.last(), Some(Container::Table { .. } | Container::Row { .. })) {
                    self.close_html_until(|container| matches!(container, Container::Table { .. }));
                }
                self.stack.push(Container::Table { rows: Vec::new(), alignments: Vec::new() });
            }
            ("table", true) => self.close_html_until(|container| matches!(container, Container::Table { .. })),
            ("tr", false) => {
                self.close_html_while(|container| matches!(container, Container::Cell { .. } | Container::Row { .. }));
                if matches!(self.stack.last(), Some(Container::Table { .. })) {
                    self.stack.push(Container::Row { cells: Vec::new(), header: false });
                }
            }
            ("tr", true) => self.close_html_until(|container| matches!(container, Container::Row { .. })),
            ("th" | "td", false) => {
                self.close_html_while(|container| matches!(container, Container::Cell { .. }));
                if matches!(self.stack.last(), Some(Container::Table { .. })) {
                    self.stack.push(Container::Row { cells: Vec::new(), header: false });
                }
                if matches!(self.stack.last(), Some(Container::Row { .. })) {
                    let align = match html_attribute(attributes, "align").map(str::to_ascii_lowercase).as_deref() {
                        Some("left") => Some(CellAlign::Left),
                        Some("center") => Some(CellAlign::Center),
                        Some("right") => Some(CellAlign::Right),
                        _ => None,
                    };
                    self.stack.push(Container::Cell { cell: TableCell { header: name == "th", align, ..TableCell::default() }, outside: vec![self.outside()], tables: Vec::new() });
                }
            }
            ("th" | "td", true) => self.close_html_until(|container| matches!(container, Container::Cell { .. })),
            ("p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "ul" | "ol" | "li" | "dl" | "dt" | "dd" | "hr" | "details" | "figure", _) => match self.stack.last() {
                // A block in a cell lays its text out on lines of its own.
                Some(Container::Cell { .. }) => self.separate_in_cell("\n"),
                _ => self.close_html_paragraph(),
            },
            _ => {}
        }
    }

    /// A tag of a table in a cell: its rows are lines of the outer cell and its cells a tab apart, as `plain_text` writes
    /// a table. Written there at once, since a table per level would copy the innermost text once for each of them.
    fn nested_table_tag(&mut self, name: &str, closing: bool) -> bool {
        let spans = self.html_span_count;
        let Some(Container::Cell { outside, tables, .. }) = self.stack.last_mut() else { return false };
        match name {
            "table" if !closing => {
                // One in a table but outside its cells ends that table.
                if tables.last() != Some(&false) {
                    tables.push(false);
                }
                self.separate_in_cell("\n");
                return true;
            }
            "table" | "tr" | "th" | "td" => {}
            _ => return false,
        }
        // Each of these ends the open cell of the innermost table, and the cell the elements left open in it.
        let Some(open) = tables.last_mut() else { return false };
        if std::mem::take(open) && let Some(cell) = outside.pop() {
            self.styles = cell.styles;
            while self.html_spans.pop_if(|span| span.number > cell.spans).is_some() {}
        }
        match (name, closing) {
            ("th" | "td", true) => return true,
            ("th" | "td", false) => {
                *open = true;
                outside.push(Outside { styles: self.styles.clone(), spans });
            }
            ("table", _) => drop(tables.pop()),
            _ => {}
        }
        self.separate_in_cell(if matches!(name, "th" | "td") { "\t" } else { "\n" });
        true
    }

    /// Writes `separator` after the text of the cell on top of the stack, unless it is at the start of a line.
    fn separate_in_cell(&mut self, separator: &str) {
        let Some(Container::Cell { cell, .. }) = self.stack.last_mut() else { return };
        let line_end = if cell.inline.text.ends_with('\n') { "\n" } else { "" };
        trim_end(&mut cell.inline);
        if !cell.inline.text.is_empty() {
            self.append(if line_end.is_empty() { separator } else { line_end }, false);
        }
    }

    /// Text of an HTML block: white space collapsed, none at the start of a line, and outside a paragraph or cell a new
    /// paragraph; white space between table parts renders nothing.
    fn html_text(&mut self, text: &str) {
        let mut collapsed = String::with_capacity(text.len());
        for char in text.chars() {
            match char {
                ' ' | '\t' | '\r' | '\x0c' | '\n' => {
                    if !collapsed.ends_with(' ') {
                        collapsed.push(' ');
                    }
                }
                char => collapsed.push(char),
            }
        }
        let at_line_start = match self.stack.last() {
            Some(Container::Paragraph(inline)) => inline.text.is_empty() || inline.text.ends_with([' ', '\n']),
            Some(Container::Cell { cell, .. }) => cell.inline.text.is_empty() || cell.inline.text.ends_with([' ', '\t', '\n']),
            Some(Container::Table { .. } | Container::Row { .. }) => return,
            Some(Container::Root(_) | Container::Item(_) | Container::Quote(_)) => {
                if collapsed.trim_start_matches(' ').is_empty() {
                    return;
                }
                self.stack.push(Container::Paragraph(Inline::default()));
                true
            }
            _ => false,
        };
        let text = if at_line_start { collapsed.trim_start_matches(' ') } else { collapsed.as_str() };
        if !text.is_empty() {
            self.append(text, false);
        }
    }

    /// Closes the paragraph an HTML block's text opened.
    fn close_html_paragraph(&mut self) {
        if matches!(self.stack.last(), Some(Container::Paragraph(_))) {
            self.close_html_container();
        }
    }

    /// Closes the containers on top of the stack while `matches` holds of them.
    fn close_html_while(&mut self, matches: impl Fn(&Container) -> bool) {
        while self.stack.last().is_some_and(&matches) {
            self.close_html_container();
        }
    }

    /// A closing tag: closes the containers up to the innermost one it matches, if one is open in the table.
    fn close_html_until(&mut self, matches: impl Fn(&Container) -> bool) {
        let open = self.stack.iter().rev().take_while(|container| matches!(container, Container::Paragraph(_) | Container::Table { .. } | Container::Row { .. } | Container::Cell { .. })).any(&matches);
        if !open {
            return;
        }
        while let Some(top) = self.stack.last() {
            let last = matches(top);
            self.close_html_container();
            if last {
                return;
            }
        }
    }

    fn close_html_container(&mut self) {
        match self.stack.last() {
            Some(Container::Paragraph(_)) => {
                let Some(Container::Paragraph(mut inline)) = self.stack.pop() else { unreachable!("matched above") };
                self.html_spans.clear();
                trim_end(&mut inline);
                if !inline.text.is_empty() || !inline.icons.is_empty() {
                    self.push_block(Block::Paragraph(inline));
                }
            }
            Some(Container::Table { .. } | Container::Row { .. } | Container::Cell { .. }) => self.close_table_part(),
            _ => drop(self.stack.pop()),
        }
    }

    /// The link checks of `renderMarkdown`: `data:` and `javascript:` links, and `command:` links the string does not
    /// trust, drop to their text.
    fn allowed_link(&self, href: &str) -> Option<Arc<str>> {
        let lower = href.to_ascii_lowercase();
        if href.is_empty() || lower.starts_with("data:") || lower.contains("javascript:") {
            return None;
        }
        if let Some(command) = lower.strip_prefix("command:") {
            let id = href["command:".len()..].trim_start_matches("///");
            let id = id.split('?').next().unwrap_or_default();
            if command.trim_start_matches("///").starts_with("_workbench.downloadresource") || !self.markdown.allows_command(id) {
                return None;
            }
        }
        Some(href.into())
    }
}

/// The name of a start tag whose element DOMPurify drops with its contents: `DEFAULT_FORBID_CONTENTS` less the elements
/// `allowedMarkdownHtmlTags` keeps (`colgroup`, `thead`, `video`).
fn forbidden_contents(tag: &str) -> Option<&'static str> {
    const FORBIDDEN: [&str; 23] = ["annotation-xml", "audio", "desc", "foreignobject", "head", "iframe", "math", "mi", "mn", "mo", "ms", "mtext", "noembed", "noframes", "noscript", "plaintext", "script", "selectedcontent", "style", "svg", "template", "title", "xmp"];
    let name = tag.strip_prefix('<')?.split(|char: char| char.is_ascii_whitespace() || char == '>' || char == '/').next()?;
    FORBIDDEN.into_iter().find(|forbidden| name.eq_ignore_ascii_case(forbidden))
}

/// Whether `text` starts with the tag name `name`.
fn is_tag_name(text: &str, name: &str) -> bool {
    text.as_bytes().get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name.as_bytes())) && text[name.len()..].starts_with(|char: char| char.is_ascii_whitespace() || char == '>' || char == '/')
}

/// The name of a start tag whose element the HTML parser reads as text up to its end tag.
fn raw_text_element(tag: &str) -> Option<&'static str> {
    ["iframe", "noembed", "noframes", "plaintext", "script", "style", "textarea", "title", "xmp"].into_iter().find(|name| is_tag_name(&tag[1..], name))
}

/// Whether `tag` ends in a `/>` whose `/` is not part of an unquoted attribute value.
fn is_self_closing(tag: &str) -> bool {
    scan_tag(tag).is_some_and(|(_, self_closing)| self_closing)
}

/// Whether `html` starts with a tag, a declaration or a processing instruction, not with a `<` of the text.
fn starts_tag(html: &str) -> bool {
    html.strip_prefix('<').is_some_and(|html| html.starts_with(|char: char| char.is_ascii_alphabetic() || matches!(char, '/' | '!' | '?')))
}

/// What follows the comment `html` starts with, `None` when it does not end in it. `<!-->` and `<!--->` are whole comments.
fn after_comment(html: &str) -> Option<&str> {
    let comment = html.strip_prefix("<!--")?;
    comment.strip_prefix('>').or_else(|| comment.strip_prefix("->")).or_else(|| after_comment_end(comment))
}

/// What follows the end of the open comment `html` is in: the first `-->` or, as the HTML tokenizer has it, `--!>`.
fn after_comment_end(html: &str) -> Option<&str> {
    html.match_indices('>').find(|(at, _)| html[..*at].ends_with("--") || html[..*at].ends_with("--!")).map(|(at, _)| &html[at + 1..])
}

/// The byte offset of the `>` that ends the tag `html` starts with: one in a quoted attribute value does not.
fn tag_end(html: &str) -> Option<usize> {
    scan_tag(html).map(|(end, _)| end)
}

/// `tag_end`, and whether the tag is self-closing: the states of the HTML standard's tokenizer from "tag name" on.
fn scan_tag(html: &str) -> Option<(usize, bool)> {
    #[derive(Clone, Copy)]
    enum State {
        TagName,
        BeforeName,
        Name,
        AfterName,
        BeforeValue,
        Unquoted,
        Quoted(u8),
    }
    let name = if html.starts_with("</") { 2 } else { 1 };
    // A declaration, a processing instruction or an end tag without a name is a comment up to the first `>`.
    if !html[name..].starts_with(|char: char| char.is_ascii_alphabetic()) {
        return html.find('>').map(|end| (end, false));
    }
    let mut state = State::TagName;
    let mut self_closing = false;
    for (at, byte) in html.bytes().enumerate().skip(name) {
        let space = byte.is_ascii_whitespace();
        state = match (state, byte) {
            (State::Quoted(quote), _) if byte == quote => State::BeforeName,
            (State::Quoted(_), _) => state,
            (_, b'>') => return Some((at, self_closing)),
            (State::BeforeValue, b'"' | b'\'') => State::Quoted(byte),
            (State::BeforeValue, _) if !space => State::Unquoted,
            (State::Unquoted, _) if space => State::BeforeName,
            (State::BeforeValue | State::Unquoted, _) => state,
            (_, b'/') => State::BeforeName,
            (State::Name | State::AfterName, b'=') => State::BeforeValue,
            (State::TagName, _) if space => State::BeforeName,
            (State::Name, _) if space => State::AfterName,
            (State::BeforeName | State::AfterName, _) if !space => State::Name,
            _ => state,
        };
        self_closing = byte == b'/' && matches!(state, State::BeforeName);
    }
    None
}

/// `inline` without the spaces and line breaks at its end, which the browser does not draw at the end of a block.
fn trim_end(inline: &mut Inline) {
    let len = inline.text.trim_end_matches([' ', '\n']).len();
    if len == inline.text.len() {
        return;
    }
    inline.text.truncate(len);
    // Both are in text order, so only the last ones reach past the end.
    while inline.spans.last().is_some_and(|span| span.range.start >= len) {
        inline.spans.pop();
    }
    if let Some(span) = inline.spans.last_mut() {
        span.range.end = span.range.end.min(len);
    }
    for (at, _) in inline.icons.iter_mut().rev().take_while(|(at, _)| *at > len) {
        *at = len;
    }
    for (_, span) in inline.icon_links.iter_mut().rev().take_while(|(_, span)| span.range.start > len) {
        span.range = len..len;
    }
}

/// The text of `html` with its character references decoded, as the HTML parser reads them: named and numeric ones
/// that end in `;`; any other `&` stays as written.
fn decode_entities(html: &str) -> std::borrow::Cow<'_, str> {
    if !html.contains('&') {
        return std::borrow::Cow::Borrowed(html);
    }
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('&') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        let reference = rest.bytes().skip(1).take(33).position(|byte| byte == b';').map(|end| &rest[1..1 + end]);
        let decoded = reference.and_then(|reference| match reference {
            "nbsp" => Some('\u{a0}'.into()),
            "amp" => Some('&'.into()),
            "lt" => Some('<'.into()),
            "gt" => Some('>'.into()),
            "quot" => Some('"'.into()),
            "apos" => Some('\''.into()),
            named if !named.starts_with('#') => named_reference(named),
            numeric => {
                let number = numeric.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                Some(char::from_u32(code).filter(|char| *char != '\0').unwrap_or('\u{fffd}').into())
            }
        });
        match (reference, decoded) {
            (Some(reference), Some(decoded)) => {
                text.push_str(&decoded);
                rest = &rest[reference.len() + 2..];
            }
            _ => {
                text.push('&');
                rest = &rest[1..];
            }
        }
    }
    text.push_str(rest);
    std::borrow::Cow::Owned(text)
}

/// A named character reference of the HTML standard, from the table of all of them that CommonMark reads too.
fn named_reference(name: &str) -> Option<String> {
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let source = format!("&{name};");
    let mut text = String::new();
    for event in Parser::new(&source) {
        if let Event::Text(part) = event {
            text.push_str(&part);
        }
    }
    (text != source).then_some(text)
}

/// The first `$(name)` or `$(name~modifier)` of `text`: the text before it, the codicon id, the rest.
pub(crate) fn split_icon(text: &str) -> Option<(&str, &str, &str)> {
    let mut search = 0;
    while let Some(found) = text[search..].find("$(") {
        let start = search + found;
        let body_start = start + 2;
        if let Some(close) = text[body_start..].find(')') {
            let body = &text[body_start..body_start + close];
            let name = body.split('~').next().unwrap_or_default();
            if !name.is_empty() && name.chars().all(|char| char.is_ascii_alphanumeric() || char == '-') {
                return Some((&text[..start], name, &text[body_start + close + 1..]));
            }
        }
        search = body_start;
    }
    None
}

enum HtmlTag {
    Open(HtmlStyle),
    Close,
}

/// `html` as the DOM reads it if it is a `<span>` start or end tag: a start tag with the style that
/// markdownRenderer.ts `allowedMarkdownHtmlAttributes` keeps, none when it drops the attribute.
fn html_span_tag(html: &str) -> Option<HtmlTag> {
    let tag = html.strip_prefix('<')?.strip_suffix('>')?;
    if let Some(name) = tag.strip_prefix('/') {
        return name.trim_end().eq_ignore_ascii_case("span").then_some(HtmlTag::Close);
    }
    let name_end = tag.find(|char: char| char.is_ascii_whitespace() || char == '/').unwrap_or(tag.len());
    if !tag[..name_end].eq_ignore_ascii_case("span") {
        return None;
    }
    let style = html_attribute(&tag[name_end..], "style").and_then(span_style).unwrap_or_default();
    Some(HtmlTag::Open(style))
}

/// The value of the first attribute named `name` among `attributes`, as the HTML tokenizer reads them.
fn html_attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attributes;
    loop {
        rest = rest.trim_start_matches(|char: char| char.is_ascii_whitespace() || char == '/');
        if rest.is_empty() {
            return None;
        }
        let name_end = rest.find(|char: char| char.is_ascii_whitespace() || char == '=' || char == '/').unwrap_or(rest.len());
        let attribute = &rest[..name_end.max(1)];
        rest = rest[name_end.max(1)..].trim_start_matches(|char: char| char.is_ascii_whitespace());
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start_matches(|char: char| char.is_ascii_whitespace());
            let (found, next) = match after.chars().next() {
                Some(quote @ ('"' | '\'')) => match after[1..].find(quote) {
                    Some(end) => (&after[1..1 + end], &after[2 + end..]),
                    None => (&after[1..], ""),
                },
                _ => {
                    let end = after.find(|char: char| char.is_ascii_whitespace()).unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
            (value, rest) = (found, next);
        }
        if attribute.eq_ignore_ascii_case(name) {
            return Some(value);
        }
    }
}

/// The `style` of a span when it matches `allowedMarkdownHtmlAttributes`' `^(color:(#hex|var(--vscode-…));)?
/// (background-color:…;)?(display:inline-block;)?(border-radius:[0-9]+px;)?$`, the whole attribute dropped otherwise.
fn span_style(value: &str) -> Option<HtmlStyle> {
    let mut style = HtmlStyle::default();
    let mut rest = value;
    if let Some(after) = rest.strip_prefix("color:") {
        let (color, after) = css_color_declaration(after)?;
        (style.color, rest) = (Some(color.into()), after);
    }
    if let Some(after) = rest.strip_prefix("background-color:") {
        let (color, after) = css_color_declaration(after)?;
        (style.background_color, rest) = (Some(color.into()), after);
    }
    if let Some(after) = rest.strip_prefix("display:inline-block;") {
        (style.inline_block, rest) = (true, after);
    }
    if let Some(after) = rest.strip_prefix("border-radius:") {
        let digits = after.find(|char: char| !char.is_ascii_digit()).unwrap_or(after.len());
        rest = after[digits..].strip_prefix("px;").filter(|_| digits > 0)?;
        style.border_radius = after[..digits].parse().ok();
    }
    rest.is_empty().then_some(style)
}

/// `(#[0-9a-fA-F]+|var\(--vscode(-[a-zA-Z0-9]+)+\));`: the color and the text after its `;`.
fn css_color_declaration(text: &str) -> Option<(&str, &str)> {
    let end = text.find(';')?;
    let color = &text[..end];
    let valid = match color.strip_prefix('#') {
        Some(hex) => !hex.is_empty() && hex.chars().all(|char| char.is_ascii_hexdigit()),
        None => color
            .strip_prefix("var(--vscode-")
            .and_then(|name| name.strip_suffix(')'))
            .is_some_and(|name| name.split('-').all(|part| !part.is_empty() && part.chars().all(|char| char.is_ascii_alphanumeric()))),
    };
    valid.then(|| (color, &text[end + 1..]))
}
