use super::*;
use serde_json::json;

fn blocks(value: &str) -> Vec<Block> {
    parse(&MarkdownString { value, is_trusted: &Value::Null, support_theme_icons: true, support_html: false })
}

fn paragraph(block: &Block) -> &Inline {
    match block {
        Block::Paragraph(inline) => inline,
        other => panic!("not a paragraph: {other:?}"),
    }
}

#[test]
fn parses_a_typescript_hover() {
    let parsed = blocks("```typescript\nfunction main(): number\n```\nReturns the **answer** and `42`.");
    assert_eq!(parsed[0], Block::Code { language: "typescript".into(), text: "function main(): number".into() });
    let inline = paragraph(&parsed[1]);
    assert_eq!(inline.text, "Returns the answer and 42.");
    assert!(inline.spans.iter().any(|span| span.bold && &inline.text[span.range.clone()] == "answer"));
    assert!(inline.spans.iter().any(|span| span.code && &inline.text[span.range.clone()] == "42"));
}

#[test]
fn tight_list_items_keep_one_paragraph() {
    let parsed = blocks("- one *two*\n- three");
    let Block::List { start: None, items } = &parsed[0] else { panic!("{parsed:?}") };
    assert_eq!(items.len(), 2);
    assert_eq!(paragraph(&items[0][0]).text, "one two");
}

/// Every part of a link holds the one copy of its target, as each icon is a part.
#[test]
fn the_parts_of_a_link_share_its_target() {
    let parsed = parse(&MarkdownString { value: "[$(a) one **two** $(b)$(c)](https://example.com)", is_trusted: &Value::Null, support_theme_icons: true, support_html: false });
    let inline = paragraph(&parsed[0]);
    assert_eq!((inline.spans.len(), inline.icon_links.len()), (3, 3), "{inline:?}");
    let parts = inline.spans.iter().chain(inline.icon_links.iter().map(|(_, span)| span));
    let targets: std::collections::HashSet<_> = parts.map(|span| span.link.as_deref().unwrap().as_ptr()).collect();
    assert_eq!(targets.len(), 1);
}

/// An icon keeps its link alone: a copy of the style around it would repeat the color, of any length, per icon.
#[test]
fn a_links_icon_does_not_copy_the_style_around_it() {
    let value = "<span style=\"color:#ff0000;background-color:#00ff00;\">[$(a) **one** $(b)](https://example.com)</span>";
    let parsed = parse(&MarkdownString { value, is_trusted: &Value::Null, support_theme_icons: true, support_html: true });
    let inline = paragraph(&parsed[0]);
    assert!(inline.spans.iter().all(|span| span.html.color.as_deref() == Some("#ff0000")), "{inline:?}");
    assert_eq!(inline.icon_links.len(), 2);
    for (_, span) in &inline.icon_links {
        assert_eq!((span.link.as_deref(), span.link_index), (Some("https://example.com"), 1));
        assert_eq!(span.html, HtmlStyle::default());
    }
}

#[test]
fn drops_untrusted_command_links_and_html() {
    let parsed = blocks("[run](command:foo.bar) [web](https://example.com) <b>x</b>");
    let inline = paragraph(&parsed[0]);
    let links: Vec<_> = inline.spans.iter().filter_map(|span| span.link.as_deref()).collect();
    assert_eq!(links, ["https://example.com"]);
    let trusted = json!({ "enabledCommands": ["foo.bar"] });
    let parsed = parse(&MarkdownString { value: "[run](command:foo.bar?%5B1%5D)", is_trusted: &trusted, support_theme_icons: false, support_html: false });
    assert_eq!(paragraph(&parsed[0]).spans[0].link.as_deref(), Some("command:foo.bar?%5B1%5D"));
}

#[test]
fn theme_icons_split_the_text() {
    let parsed = blocks("$(error) failed $(sync~spin)");
    let inline = paragraph(&parsed[0]);
    assert_eq!(inline.text, " failed ");
    assert_eq!(inline.icons, [(0, "error".to_owned()), (8, "sync".to_owned())]);
    assert!(is_empty(&json!([{ "value": "" }, ""])));
    assert!(!is_empty(&json!([{ "value": "x" }])));
}

fn styled(value: &str, is_trusted: &Value, support_html: bool) -> Vec<(String, HtmlStyle)> {
    let parsed = parse(&MarkdownString { value, is_trusted, support_theme_icons: false, support_html });
    let inline = paragraph(&parsed[0]);
    inline.spans.iter().map(|span| (inline.text[span.range.clone()].to_owned(), span.html.clone())).collect()
}

fn color(color: &str) -> HtmlStyle {
    HtmlStyle { color: Some(color.into()), ..HtmlStyle::default() }
}

/// markdownRenderer.ts `allowedMarkdownHtmlAttributes`: a span keeps its `style` only when the whole value is color,
/// background-color, display:inline-block and border-radius in that order, each optional, colors as `#hex` or
/// `var(--vscode-…)`.
#[test]
fn a_span_keeps_only_the_styles_the_sanitizer_allows() {
    let style = |attribute: &str| {
        let value = format!("<span style=\"{attribute}\">x</span>");
        styled(&value, &Value::Null, true)[0].1.clone()
    };
    assert_eq!(style("color:#81b88b;"), color("#81b88b"));
    assert_eq!(style("color:var(--vscode-scmGraph-historyItemHoverAdditionsForeground);"), color("var(--vscode-scmGraph-historyItemHoverAdditionsForeground)"));
    let label = HtmlStyle { color: Some("var(--vscode-panel-background)".into()), background_color: Some("#007ACC".into()), inline_block: true, border_radius: Some(10.) };
    assert_eq!(style("color:var(--vscode-panel-background);background-color:#007ACC;display:inline-block;border-radius:10px;"), label);
    assert_eq!(style("background-color:var(--vscode-badge-background);border-radius:10px;"), HtmlStyle { background_color: Some("var(--vscode-badge-background)".into()), border_radius: Some(10.), ..HtmlStyle::default() });
    for rejected in ["color: #fff;", "color:red;", "color:#fff", "color:#;", "color:var(--vscode-);", "color:var(--other-color);", "background-color:#fff;color:#000;", "border-radius:10%;", "border-radius:px;", "font-weight:bold;", "color:#fff;font-weight:bold;"] {
        assert_eq!(style(rejected), HtmlStyle::default(), "{rejected}");
    }
    // Single quotes and other attributes around it, as scmHistory.ts writes its labels.
    let value = "<span title=\"main\" style='color:#fff;'>x</span>";
    assert_eq!(styled(value, &Value::Null, true)[0].1, color("#fff"));
}

/// `renderer.html` without `supportHtml` keeps `<span …>` and `</span>` of a trusted string only; with it every span
/// counts. Nested spans take the innermost color, and a span left open ends with its paragraph.
#[test]
fn html_spans_count_with_support_html_or_in_trusted_strings() {
    let value = "a <span style=\"color:#00ff00;\">b <span style=\"color:#ff0000;\">c</span> d</span> e";
    let colors = |spans: Vec<(String, HtmlStyle)>| spans.into_iter().map(|(text, style)| (text, style.color.map(|color| color.to_string()))).collect::<Vec<_>>();
    let expected = [("a ", None), ("b ", Some("#00ff00")), ("c", Some("#ff0000")), (" d", Some("#00ff00")), (" e", None)].map(|(text, color)| (text.to_owned(), color.map(str::to_owned)));
    assert_eq!(colors(styled(value, &Value::Null, true)), expected);
    assert_eq!(colors(styled(value, &Value::Bool(true), false)), expected);
    assert_eq!(colors(styled(value, &json!({ "enabledCommands": [] }), false)), expected);
    // Untrusted without supportHtml: the tags render nothing, their text stays.
    let plain = expected.clone().map(|(text, _)| (text, None));
    assert_eq!(colors(styled(value, &Value::Null, false)), plain);
    assert_eq!(colors(styled(value, &Value::Bool(false), false)), plain);
    // Other tags render nothing either way; an unclosed span does not reach the next paragraph.
    let parsed = parse(&MarkdownString { value: "<b>x</b> <span style=\"color:#fff;\">y\n\nz", is_trusted: &Value::Null, support_theme_icons: false, support_html: true });
    let first = paragraph(&parsed[0]);
    let colors: Vec<_> = first.spans.iter().map(|span| (&first.text[span.range.clone()], span.html.color.as_deref())).collect();
    assert_eq!(colors, [("x", None), (" ", None), ("y", Some("#fff"))]);
    assert_eq!(paragraph(&parsed[1]).spans[0].html, HtmlStyle::default());
}

/// Each `<span>` with a background is a box of its own, numbered in the order the spans open, even next to one of the
/// same style; text in a span without a background inside it stays in its box. Spans the renderer drops make none.
#[test]
fn each_span_with_a_background_is_a_box() {
    let label = "<span style=\"color:#fff;background-color:#007acc;border-radius:10px;\">";
    let value = format!("{label}a <span style=\"color:#000;\">b</span></span>{label}c</span> d <span style=\"color:#fff;\">e</span>");
    let boxes = |is_trusted: &Value, support_html: bool| {
        let parsed = parse(&MarkdownString { value: &value, is_trusted, support_theme_icons: false, support_html });
        let inline = paragraph(&parsed[0]);
        inline.spans.iter().map(|span| (inline.text[span.range.clone()].to_owned(), span.html_box)).collect::<Vec<_>>()
    };
    let expected = [("a ", 1), ("b", 1), ("c", 3), (" d ", 0), ("e", 0)].map(|(text, number)| (text.to_owned(), number));
    assert_eq!(boxes(&Value::Null, true), expected);
    assert_eq!(boxes(&Value::Bool(true), false), expected);
    assert!(boxes(&Value::Null, false).iter().all(|(_, number)| *number == 0));
}

fn table(block: &Block) -> Vec<Vec<(&str, bool, Option<CellAlign>)>> {
    match block {
        Block::Table(rows) => rows.iter().map(|row| row.iter().map(|cell| (cell.inline.text.as_str(), cell.header, cell.align)).collect()).collect(),
        other => panic!("not a table: {other:?}"),
    }
}

/// marked's GFM default parses a pipe table: the header row, the delimiter row's alignments, the body rows.
#[test]
fn a_pipe_table_parses_into_a_table_block() {
    let parsed = blocks("| A | B |\n|:--|--:|\n| x | **1** |");
    assert_eq!(parsed.len(), 1);
    assert_eq!(table(&parsed[0]), [vec![("A", true, Some(CellAlign::Left)), ("B", true, Some(CellAlign::Right))], vec![("x", false, Some(CellAlign::Left)), ("1", false, Some(CellAlign::Right))]]);
    let Block::Table(rows) = &parsed[0] else { unreachable!() };
    // The header cells are bold (the browser's `th`), and so is the strong text of a body cell.
    assert!(rows[0][0].inline.spans.iter().all(|span| span.bold));
    assert!(rows[1][1].inline.spans.iter().all(|span| span.bold));
}

/// With `supportHtml` an HTML block's table stays, as the sanitizer leaves `table`, `tr`, `th`, `td`, `b` and `align`:
/// the claude-code-usage quota tooltip, its `&nbsp;` bars a box where the span's style passes the attribute rule.
#[test]
fn an_html_table_with_support_html_parses_into_a_table_block() {
    let value = "**Quota**\n\n<table>\n<tr><th align=\"left\">Window</th><th></th><th align=\"right\">Share</th></tr>\n<tr><td align=\"left\"><b>5-hour</b></td><td><span style=\"background-color:#bbbbbb;font-size:48%;border-radius:3px;\"><span style=\"background-color:#4caf50;border-radius:3px;\">&nbsp;&nbsp;</span>&nbsp;</span></td><td align=\"right\">6%</td></tr>\n</table>\n\n$(flame) On pace";
    let parsed = parse(&MarkdownString { value, is_trusted: &Value::Null, support_theme_icons: true, support_html: true });
    assert_eq!(parsed.len(), 3, "{parsed:#?}");
    assert_eq!(paragraph(&parsed[0]).text, "Quota");
    assert_eq!(
        table(&parsed[1]),
        [
            vec![("Window", true, Some(CellAlign::Left)), ("", true, None), ("Share", true, Some(CellAlign::Right))],
            vec![("5-hour", false, Some(CellAlign::Left)), ("\u{a0}\u{a0}\u{a0}", false, None), ("6%", false, Some(CellAlign::Right))]
        ]
    );
    let Block::Table(rows) = &parsed[1] else { unreachable!() };
    assert!(rows[1][0].inline.spans.iter().all(|span| span.bold));
    // The outer span's style fails `allowedMarkdownHtmlAttributes` (`font-size`) and drops; the inner one's is kept.
    let bar = &rows[1][1].inline.spans;
    assert_eq!(bar.iter().map(|span| (span.range.clone(), span.html.background_color.as_deref())).collect::<Vec<_>>(), [(0..4, Some("#4caf50")), (4..6, None)]);
    assert_eq!(paragraph(&parsed[2]).text, " On pace");
    assert_eq!(paragraph(&parsed[2]).icons, [(0, "flame".to_owned())]);
}

/// Without `supportHtml` an untrusted string's HTML block renders nothing, as before.
#[test]
fn an_html_table_without_support_html_renders_nothing() {
    let parsed = blocks("**Quota**\n\n<table>\n<tr><td>x</td></tr>\n</table>");
    assert_eq!(parsed.len(), 1);
    assert_eq!(paragraph(&parsed[0]).text, "Quota");
}

/// An HTML block's text outside a table is a paragraph of its own, its white space collapsed and its tags dropped.
#[test]
fn html_block_text_is_a_paragraph_with_collapsed_white_space() {
    let value = "Before\n\n<div>\n  <b>a</b>   &amp;\n  <i>b</i><br>c\n</div>";
    let parsed = parse(&MarkdownString { value, is_trusted: &Value::Null, support_theme_icons: false, support_html: true });
    assert_eq!(parsed.len(), 2);
    assert_eq!(paragraph(&parsed[1]).text, "a & b\nc");
    let spans = &paragraph(&parsed[1]).spans;
    assert!(spans[0].bold && !spans[0].italic);
    assert!(spans.iter().any(|span| span.italic && &paragraph(&parsed[1]).text[span.range.clone()] == "b"));
}

/// A cell whose tags are left open closes them at its end, and a table left open closes at the end of the block.
#[test]
fn unclosed_html_table_parts_close_at_the_end_of_the_block() {
    let parsed = parse(&MarkdownString { value: "<table><tr><td><b>x<td>y", is_trusted: &Value::Null, support_theme_icons: false, support_html: true });
    assert_eq!(table(&parsed[0]), [vec![("x", false, None), ("y", false, None)]]);
    let Block::Table(rows) = &parsed[0] else { unreachable!() };
    assert!(rows[0][1].inline.spans.iter().all(|span| !span.bold));
    assert_eq!(super::plain_text(&parsed), "x y");
}

fn html(value: &str) -> Vec<Block> {
    parse(&MarkdownString { value, is_trusted: &Value::Null, support_theme_icons: false, support_html: true })
}

/// A text node that starts with a character of more than one byte (rscode#1437 review).
#[test]
fn html_text_that_starts_with_a_multi_byte_character_parses() {
    assert_eq!(table(&html("<table><tr><td>✓</td><td>—</td><td><b>Ä</b> 😀</td></tr></table>")[0]), [vec![("✓", false, None), ("—", false, None), ("Ä 😀", false, None)]]);
}

/// marked's output is one browser parse: a table goes on across a blank line, and markdown between `<td>` and `</td>`
/// renders in the cell.
#[test]
fn an_html_table_goes_on_across_blank_lines_and_markdown() {
    assert_eq!(table(&html("<table>\n<tr><td>a</td></tr>\n\n<tr><td>b</td></tr>\n</table>")[0]), [vec![("a", false, None)], vec![("b", false, None)]]);
    let parsed = html("<table><tr><td>\n\n**md**\n\n</td></tr></table>\n\nafter");
    assert_eq!(parsed.len(), 2);
    assert_eq!(table(&parsed[0]), [vec![("md", false, None)]]);
    let Block::Table(rows) = &parsed[0] else { unreachable!() };
    assert!(rows[0][0].inline.spans.iter().all(|span| span.bold));
    assert_eq!(paragraph(&parsed[1]).text, "after");
}

/// An `href` is read with its character references decoded, before the link checks.
#[test]
fn an_html_link_href_is_decoded_before_the_link_checks() {
    let parsed = html("<div><a href=\"https://x.dev/?a=1&amp;b=2\">x</a> <a href=\"command&#58;foo\">y</a></div>");
    let links: Vec<_> = paragraph(&parsed[0]).spans.iter().map(|span| span.link.as_deref()).collect();
    assert_eq!(links, [Some("https://x.dev/?a=1&b=2"), None, None]);
}

/// The elements DOMPurify drops with their contents render nothing; the allowed ones keep their text.
#[test]
fn forbidden_contents_render_nothing() {
    let parsed = html("<div>a<style>.x{color:red}</style><SCRIPT>alert(1)</script>b<svg><title>t</title></svg>c</div>");
    assert_eq!(paragraph(&parsed[0]).text, "abc");
    assert_eq!(table(&html("<table><thead><tr><th>h</th></tr></thead></table>")[0]), [vec![("h", true, None)]]);
}

/// An HTML table left open in a quote or a list item ends with it, in it (rscode#1437 review).
#[test]
fn an_unclosed_html_table_in_a_quote_or_item_ends_with_it() {
    for source in ["> <table><tr><td>x\n\nafter", "- <table><tr><td>x\n\nafter"] {
        let parsed = html(source);
        let inner = match &parsed[0] {
            Block::Quote(blocks) => blocks.as_slice(),
            Block::List { items, .. } => items[0].as_slice(),
            other => panic!("not a quote or a list: {other:?}"),
        };
        assert_eq!(table(&inner[0]), [vec![("x", false, None)]], "{source}");
        assert_eq!(paragraph(&parsed[1]).text, "after", "{source}");
    }
    let parsed = html("> <table>\n\nafter");
    let Block::Quote(blocks) = &parsed[0] else { panic!("not a quote: {:?}", parsed[0]) };
    assert_eq!(table(&blocks[0]), Vec::<Vec<_>>::new());
    assert_eq!(paragraph(&parsed[1]).text, "after");
}

/// A `>` in a quoted attribute value does not end the tag.
#[test]
fn a_quoted_attribute_value_may_hold_a_greater_than_sign() {
    let parsed = html("<div title=\"1 > 0\">ok <a href='https://x.dev/?q=a>b'>x</a></div>");
    let inline = paragraph(&parsed[0]);
    assert_eq!(inline.text, "ok x");
    assert_eq!(inline.spans.last().and_then(|span| span.link.as_deref()), Some("https://x.dev/?q=a>b"));
}

/// A forbidden element goes with all of its contents: the elements of its name nested in it, and the blocks up to its
/// end tag.
#[test]
fn a_forbidden_element_goes_with_its_nested_elements_and_blocks() {
    assert_eq!(paragraph(&html("<div>a<template><template>x</template>hidden</template>b</div>")[0]).text, "ab");
    let parsed = html("<template>\n\nhidden *text*\n\n- item\n\n</template>\n\nafter");
    assert_eq!(parsed.len(), 1, "{parsed:?}");
    assert_eq!(paragraph(&parsed[0]).text, "after");
    // A raw text element ends at its first end tag; inline in a paragraph it goes too.
    assert_eq!(paragraph(&html("<div>a<script><script>x</script>b</div>")[0]).text, "ab");
    assert_eq!(paragraph(&html("a <script>x</script>b")[0]).text, "a b");
}

/// The browser opens a `<b>` an HTML block leaves open again in the next paragraph, until its end tag; a markdown
/// emphasis ends its own style, not the HTML one.
#[test]
fn an_html_style_left_open_goes_on_into_the_next_block() {
    let parsed = html("<div><b>x</div>\n\nbold *it*</b> plain");
    fn bold(inline: &Inline) -> Vec<(&str, bool, bool)> {
        inline.spans.iter().map(|span| (&inline.text[span.range.clone()], span.bold, span.italic)).collect()
    }
    assert_eq!(bold(paragraph(&parsed[0])), [("x", true, false)]);
    assert_eq!(bold(paragraph(&parsed[1])), [("bold ", true, false), ("it", true, true), (" plain", false, false)]);
}

/// A block in a cell starts its own line in it.
#[test]
fn a_block_in_a_cell_starts_a_line() {
    assert_eq!(table(&html("<table><tr><td>a <div>b</div> c</td><td><p>d</p></td></tr></table>")[0]), [vec![("a\nb\nc", false, None), ("d", false, None)]]);
}

/// Every named character reference of the HTML standard decodes, and an unknown one stays as written.
#[test]
fn named_character_references_decode() {
    assert_eq!(table(&html("<table><tr><td>&euro; &reg; &trade; &amp; &notanentity;</td></tr></table>")[0]), [vec![("€ ® ™ & &notanentity;", false, None)]]);
}

/// An end tag in a cell does not reach the elements open outside its table, and the cell closes all of its own.
#[test]
fn a_cell_closes_its_own_styles_only() {
    let parsed = html("<div><b>outside<table><tr><td></b><i>x</td><td>y</td></tr></table>after</div>");
    let Block::Table(rows) = &parsed[1] else { panic!("not a table: {parsed:?}") };
    let styles = |inline: &Inline| (inline.spans[0].bold, inline.spans[0].italic);
    assert_eq!([styles(&rows[0][0].inline), styles(&rows[0][1].inline), styles(paragraph(&parsed[2]))], [(true, true), (true, false), (true, false)]);
}

/// Text after a table that an earlier HTML block opened is a paragraph that ends with its own block.
#[test]
fn text_after_a_carried_over_table_is_its_own_paragraph() {
    let parsed = html("<table><tr><td>x\n\n</td></tr></table>tail\n\nafter");
    assert_eq!(table(&parsed[0]), [vec![("x", false, None)]]);
    assert_eq!(parsed[1..].iter().map(|block| paragraph(block).text.as_str()).collect::<Vec<_>>(), ["tail", "after"]);
}

/// Tag-like text in a comment, a quoted attribute value or a raw text element does not end a forbidden element, and a
/// self-closing foreign element opens nothing.
#[test]
fn only_a_real_end_tag_ends_a_forbidden_element() {
    for source in [
        "<div><template><!-- </template> -->secret</template>ok</div>",
        "<template><i title=\"</template>\">secret</template>ok",
        "<div><template><i title=\"</template>\">secret</template>ok</div>",
        "<div><template><script>\"</template>\"</script>secret</template>ok</div>",
        "<div><template>a < b</template>ok</div>",
        "<div><svg><svg/>secret</svg>ok</div>",
        "<div><script><!-- </script>ok</div>",
        // In SVG `<title>` is no raw text element, in the HTML of its `<foreignObject>` it is one.
        "<div><svg><title>x</svg>ok</div>",
        "<div><template><svg><title>x</svg>secret</template>ok</div>",
        "<div><svg><foreignObject><title></foreignObject></svg></title>secret</foreignObject></svg>ok</div>",
        "<div><svg><foreignObject><section></svg>secret</section></foreignObject></svg>ok</div>",
        "<div><template><svg><template></template>secret</svg></template>ok</div>",
        "<div><svg><style/>secret</svg>ok</div>",
        "<div><noscript><template></noscript>secret</template></noscript>ok</div>",
        // A CDATA section is text in SVG, and a comment up to the first `>` in HTML.
        "<div><svg><![CDATA[ > </svg> ]]>secret</svg>ok</div>",
        "<div><template><![CDATA[ > </template>ok</div>",
        // A comment and a CDATA section go on over a blank line, a comment outside the element too.
        "<div><template><!-- a\n\n<p></template> -->secret</template>ok</p>",
        "<div><svg><![CDATA[ a\n\n<p></svg> ]]>secret</svg>ok</p>",
        "<div><!-- a\n\nhidden\n\n<p>hidden --> ok</p>",
        "<div><svg a=\"\n\nsecret\n\n<p></svg>ok</p>",
        // `--!>` ends a comment too, here, in a skipped element and over a blank line.
        "<div><!-- hidden --!>ok</div>",
        "<div><!-- hidden ---!>ok<!-- hidden --></div>",
        "<div><template><!-- </template> --!>secret</template>ok</div>",
        "<div><!-- a\n\nhidden\n\n<p>hidden --!>ok</p>",
        // The `/` of an unquoted attribute value does not close the element.
        "<div><svg a=b/>secret</svg>ok</div>",
        "<div><svg a=/>secret</svg>ok</div>",
        "<div><svg a=\"b\"/>ok</div>",
        "<div><svg a=b />ok</div>",
    ] {
        let parsed = html(source);
        assert_eq!(parsed.iter().map(|block| paragraph(block).text.as_str()).collect::<Vec<_>>(), ["ok"], "{source}");
    }
}

/// A comment that `--!>` ends hides nothing after it.
#[test]
fn text_after_an_incorrectly_closed_comment_shows() {
    let text = crate::markdown::plain_text(&html("<!-- note --!> Visible\n\nafter"));
    assert!(text.contains("Visible") && text.contains("after") && !text.contains("note"), "{text:?}");
}

/// The texts of one link share its target: a long one is not copied for each of them.
#[test]
fn the_spans_of_a_link_share_its_target() {
    let parsed = html("<p><a href=\"https://x.dev\">a<b>b</b>c</a></p>");
    let links: Vec<_> = paragraph(&parsed[0]).spans.iter().filter_map(|span| span.link.as_ref()).collect();
    assert!(links.len() == 3 && links.iter().all(|link| std::sync::Arc::ptr_eq(link, links[0])), "{links:?}");
}

/// `<br>` breaks the line of a tight item's text, which has no paragraph around it.
#[test]
fn a_br_in_a_tight_list_item_breaks_its_line() {
    let parsed = html("- a<br>b\n- c\n\nafter");
    let Block::List { items, .. } = &parsed[0] else { panic!("not a list: {parsed:?}") };
    assert_eq!(items.iter().map(|item| paragraph(&item[0]).text.as_str()).collect::<Vec<_>>(), ["a\nb", "c"]);
    assert_eq!(paragraph(&parsed[1]).text, "after");
}

/// A nested table's text lies in the outer cell, a line per row; its depth does not multiply the work.
#[test]
fn a_nested_table_is_text_in_the_outer_cell() {
    assert_eq!(table(&html("<table><tr><td>a<table><tr><td>b</td><td>c</td></tr><tr><td>d</td></tr></table>e</td><td>f</td></tr></table>")[0]), [vec![("a\nb\tc\nd\ne", false, None), ("f", false, None)]]);
    let deep = format!("{}{}", "<table><td>".repeat(4_000), "x".repeat(50_000));
    let parsed = html(&deep);
    let Block::Table(rows) = &parsed[0] else { panic!("not a table") };
    assert_eq!(rows[0][0].inline.text.len(), 50_000);
}

/// A cell of a nested table closes the elements it leaves open, at its end tag and where the next cell, row or the
/// table's end implies it, and does not close the ones outside.
#[test]
fn a_nested_cell_closes_its_own_elements() {
    for (open, close) in [("", ""), ("", "</td>"), ("<b>", "")] {
        let parsed = html(&format!("<table><tr><td>{open}before<table><tr><td></b><i><a href=\"https://x.dev\"><span style=\"color:#fff;\">x{close}<td>y</span></b>z</tr></table>after</td></tr></table>"));
        let Block::Table(rows) = &parsed[0] else { panic!("not a table: {parsed:?}") };
        let inline = &rows[0][0].inline;
        assert_eq!(inline.text, "before\nx\tyz\nafter");
        for (text, own) in [("before", false), ("x", true), ("y", false), ("z", false), ("after", false)] {
            let at = inline.text.find(text).unwrap();
            let span = inline.spans.iter().find(|span| span.range.contains(&at)).unwrap();
            assert_eq!((span.bold, span.italic, span.link.is_some(), span.html.color.is_some()), (!open.is_empty(), own, own, own), "{open}{close} {text}");
        }
    }
}

/// A `<table>` directly in a table ends that one.
#[test]
fn a_table_outside_the_cells_of_a_table_ends_it() {
    let parsed = html("<table><tr><td>a</td></tr><table><tr><td>b</td></tr></table>");
    assert_eq!(parsed.iter().map(table).collect::<Vec<_>>(), [[vec![("a", false, None)]], [vec![("b", false, None)]]]);
}

/// An end tag ends only an element of its own name, though `<b>` and `<strong>` look the same; markdown's emphasis is
/// `<strong>`, `<em>` and `<del>`.
#[test]
fn an_end_tag_closes_only_its_own_element() {
    for (open, close) in [("b", "strong"), ("strong", "b"), ("i", "em"), ("em", "i"), ("s", "del"), ("del", "s")] {
        let parsed = html(&format!("<div><{open}>x</{close}>y</{open}>z</div>"));
        let styled: Vec<_> = paragraph(&parsed[0]).spans.iter().map(|span| span.bold || span.italic || span.strike).collect();
        assert_eq!(styled, [true, true, false], "<{open}> </{close}>");
    }
    let parsed = html("<div><b>x\n\n**y** z");
    assert!(parsed.len() == 2 && parsed.iter().flat_map(|block| &paragraph(block).spans).all(|span| span.bold), "{parsed:?}");
}

/// Markdown emphasis and links in a skipped element go with it, and do not close what is open outside.
#[test]
fn markdown_styles_in_a_forbidden_element_go_with_it() {
    for (source, bold) in [
        ("<template>\n\n**hidden </template>visible**", false),
        ("<template>\n\n[hidden </template>visible](https://x.dev)", false),
        ("<div><b><template>\n\n**hidden** </template>visible", true),
        ("<div><b><!--\n\n**hidden**\n\n<p>hidden -->visible", true),
    ] {
        let parsed = html(source);
        let spans: Vec<_> = parsed.iter().flat_map(|block| &paragraph(block).spans).map(|span| (span.bold, span.link.is_some())).collect();
        assert_eq!((crate::markdown::plain_text(&parsed).trim(), spans), ("visible", vec![(bold, false)]), "{source}");
    }
}

/// The texts of a `<span>` share its colors, as those of a link its target.
#[test]
fn the_texts_of_a_span_share_its_colors() {
    let parsed = html("<div><span style=\"color:#ff0000;background-color:#00ff00;\">a<b>b</b>c</span></div>");
    let styles: Vec<_> = paragraph(&parsed[0]).spans.iter().map(|span| (span.html.color.as_ref().unwrap(), span.html.background_color.as_ref().unwrap())).collect();
    assert!(styles.len() == 3 && styles.iter().all(|(color, background)| std::sync::Arc::ptr_eq(color, styles[0].0) && std::sync::Arc::ptr_eq(background, styles[0].1)), "{styles:?}");
}

/// A skipped element ends at any depth, also of the kinds whose end tags look through the elements open in them.
#[test]
fn a_deep_forbidden_element_ends_with_its_end_tags() {
    for name in ["template", "svg"] {
        let parsed = html(&format!("<div>{}hidden{}after</div>", format!("<{name}>").repeat(2_000), format!("</{name}>").repeat(2_000)));
        assert_eq!(paragraph(&parsed[0]).text, "after", "{name}");
    }
    // The end tag of the outermost one ends all of them, after any number of others that end none.
    for (depth, unmatched) in [(2_000, 1), (100, 9_901), (5_000, 10_000)] {
        let parsed = html(&format!("<div><template>{}hidden{}</template>after</div>\n\nlast", "<svg>".repeat(depth), "</x>".repeat(unmatched)));
        assert_eq!(parsed.iter().map(|block| paragraph(block).text.as_str()).collect::<Vec<_>>(), ["after", "last"], "{depth} {unmatched}");
    }
    // One end tag too few keeps the rest hidden.
    assert_eq!(html(&format!("<div>{}{}after</div>", "<template>".repeat(600), "</template>".repeat(599))), []);
}

/// However deep the styles are, an end tag closes one of them, and `<a>` does not nest.
#[test]
fn deep_styles_close_one_at_a_time() {
    let parsed = html(&format!("<div>{}x</b>y{}z</div>", "<b>".repeat(600), "</b>".repeat(599)));
    assert_eq!(paragraph(&parsed[0]).spans.iter().map(|span| span.bold).collect::<Vec<_>>(), [true, true, false]);
    let parsed = html("<div><a href=\"https://x.dev\">x<a href=\"https://y.dev\">y</a>z</div>");
    assert_eq!(paragraph(&parsed[0]).spans.iter().map(|span| span.link.as_deref()).collect::<Vec<_>>(), [Some("https://x.dev"), Some("https://y.dev"), None]);
}

/// Any order of tags and markdown parses without a panic: the containers of both stay balanced.
#[test]
fn mixed_html_and_markdown_never_panics() {
    const PARTS: [&str; 50] = [
        "<table>", "</table>", "<tr>", "</tr>", "<td>", "</td>", "<th align=\"right\">", "</th>", "<div>", "</div>", "<p>", "</p>", "<br>", "<b>", "</b>", "<i>", "</i>", "<a href=\"https://x.dev\">", "</a>", "<span style=\"color:#fff;\">", "</span>",
        "<template>", "</template>", "<script>", "</script>", "<svg/>", "<svg>", "</svg>", "<title>", "&", "<![CDATA[", "]]>", "<!--", "-->", "\n", "\n\n", "\n\n", "\n\n", "\n\n> ", "\n\n- ", "\n- ", "  \n  ", "\n\n# ", "\n\n| a | b |\n|---|---|\n| ", " | ", "**", "*", "`", "é", "x",
    ];
    let mut state = 1u32;
    for _ in 0..20_000 {
        let mut source = String::new();
        for _ in 0..12 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            source.push_str(PARTS[(state >> 16) as usize % PARTS.len()]);
        }
        if std::panic::catch_unwind(|| html(&source)).is_err() {
            panic!("{source:?}");
        }
    }
}
