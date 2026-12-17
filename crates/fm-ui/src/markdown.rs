//! CommonMark parsing for rendered Markdown previews: headings, paragraphs, quotes, lists,
//! code blocks, rules, tables and inline styles, built into a small data model that the UI
//! draws with the active theme palette.

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::preview::Span;

/// One inline run of text with its Markdown style flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    /// The text itself.
    pub text: String,
    /// Strong emphasis.
    pub bold: bool,
    /// Emphasis.
    pub italic: bool,
    /// Inline code.
    pub code: bool,
    /// Strikethrough.
    pub strike: bool,
    /// Link text.
    pub link: bool,
}

impl Inline {
    fn same_style(&self, other: &Inline) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.code == other.code
            && self.strike == other.strike
            && self.link == other.link
    }
}

/// One rendered Markdown block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A heading with its level (1 to 6).
    Heading {
        /// Heading level.
        level: u8,
        /// Heading text.
        spans: Vec<Inline>,
    },
    /// A body paragraph.
    Paragraph(Vec<Inline>),
    /// A block quote paragraph.
    Quote(Vec<Inline>),
    /// One list item.
    ListItem {
        /// Nesting depth, starting at 0.
        depth: usize,
        /// Bullet or number prefix.
        marker: String,
        /// Item text.
        spans: Vec<Inline>,
    },
    /// A fenced or indented code block.
    Code {
        /// The fenced info string's first word, when there is one.
        language: Option<String>,
        /// Raw code text.
        text: String,
        /// Highlighted lines, filled by the preview loader.
        spans: Vec<Vec<Span>>,
    },
    /// A horizontal rule.
    Rule,
    /// A table with a header row and body rows.
    Table {
        /// Header cells.
        header: Vec<Vec<Inline>>,
        /// Body rows of cells.
        rows: Vec<Vec<Vec<Inline>>>,
    },
}

#[derive(Clone, Copy, Debug, Default)]
struct Style {
    bold: bool,
    italic: bool,
    code: bool,
    strike: bool,
    link: bool,
}

#[derive(Clone, Debug)]
struct ListInfo {
    ordered: bool,
    next: u64,
}

#[derive(Clone, Debug)]
struct ItemInfo {
    depth: usize,
    marker: String,
    used: bool,
}

struct TableBuild {
    header: Vec<Vec<Inline>>,
    rows: Vec<Vec<Vec<Inline>>>,
    row: Vec<Vec<Inline>>,
}

#[derive(Default)]
struct State {
    blocks: Vec<Block>,
    spans: Vec<Inline>,
    style: Style,
    heading: Option<u8>,
    items: Vec<ItemInfo>,
    quote_depth: usize,
    list_stack: Vec<ListInfo>,
    table: Option<TableBuild>,
    code: Option<CodeBuild>,
}

struct CodeBuild {
    language: Option<String>,
    text: String,
}

impl State {
    fn push_text(&mut self, text: &str, force_code: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(code) = &mut self.code {
            code.text.push_str(text);
            return;
        }
        let style = Inline {
            text: String::new(),
            bold: self.style.bold,
            italic: self.style.italic,
            code: self.style.code || force_code,
            strike: self.style.strike,
            link: self.style.link,
        };
        if let Some(last) = self.spans.last_mut()
            && last.same_style(&style)
        {
            last.text.push_str(text);
            return;
        }
        self.spans.push(Inline {
            text: text.to_string(),
            ..style
        });
    }

    fn flush(&mut self) {
        if self.spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        if let Some(level) = self.heading.take() {
            self.blocks.push(Block::Heading { level, spans });
            return;
        }
        if let Some(item) = self.items.last_mut() {
            let marker = if item.used {
                String::new()
            } else {
                item.used = true;
                item.marker.clone()
            };
            let depth = item.depth;
            self.blocks.push(Block::ListItem {
                depth,
                marker,
                spans,
            });
            return;
        }
        if self.quote_depth > 0 {
            self.blocks.push(Block::Quote(spans));
        } else {
            self.blocks.push(Block::Paragraph(spans));
        }
    }
}

/// Parses Markdown text into renderable blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let mut state = State::default();
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => state.heading = Some(level as u8),
                Tag::BlockQuote(_) => state.quote_depth += 1,
                Tag::CodeBlock(kind) => {
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split_whitespace()
                            .next()
                            .map(str::to_string)
                            .filter(|lang| !lang.is_empty()),
                        CodeBlockKind::Indented => None,
                    };
                    state.code = Some(CodeBuild {
                        language,
                        text: String::new(),
                    });
                }
                Tag::List(start) => {
                    if !state.spans.is_empty() {
                        state.flush();
                    }
                    state.list_stack.push(ListInfo {
                        ordered: start.is_some(),
                        next: start.unwrap_or(1),
                    });
                }
                Tag::Item => {
                    let depth = state.list_stack.len().saturating_sub(1);
                    let marker = match state.list_stack.last_mut() {
                        Some(top) if top.ordered => {
                            let marker = format!("{}.", top.next);
                            top.next += 1;
                            marker
                        }
                        _ => "•".to_string(),
                    };
                    state.items.push(ItemInfo {
                        depth,
                        marker,
                        used: false,
                    });
                }
                Tag::Table(_) => {
                    state.table = Some(TableBuild {
                        header: Vec::new(),
                        rows: Vec::new(),
                        row: Vec::new(),
                    });
                }
                Tag::TableHead => {
                    state.spans.clear();
                }
                Tag::TableRow => {
                    if let Some(table) = &mut state.table {
                        table.row.clear();
                    }
                }
                Tag::TableCell => {
                    state.spans.clear();
                }
                Tag::Strong => state.style.bold = true,
                Tag::Emphasis => state.style.italic = true,
                Tag::Strikethrough => state.style.strike = true,
                Tag::Link { .. } => state.style.link = true,
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if state.table.is_none() {
                        state.flush();
                    }
                }
                TagEnd::Heading(_) => state.flush(),
                TagEnd::BlockQuote(_) => {
                    state.flush();
                    state.quote_depth = state.quote_depth.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    if let Some(code) = state.code.take() {
                        let text = code.text.trim_end_matches(['\n', '\r']).to_string();
                        if !text.is_empty() {
                            state.blocks.push(Block::Code {
                                language: code.language,
                                text,
                                spans: Vec::new(),
                            });
                        }
                    }
                }
                TagEnd::List(_) => {
                    state.flush();
                    state.list_stack.pop();
                }
                TagEnd::Item => {
                    state.flush();
                    state.items.pop();
                }
                TagEnd::Table => {
                    if let Some(mut table) = state.table.take() {
                        if table.header.is_empty() && !table.row.is_empty() {
                            table.header = std::mem::take(&mut table.row);
                        }
                        state.blocks.push(Block::Table {
                            header: table.header,
                            rows: table.rows,
                        });
                    }
                }
                TagEnd::TableHead => {
                    if let Some(table) = &mut state.table {
                        table.header = std::mem::take(&mut table.row);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(table) = &mut state.table {
                        let row = std::mem::take(&mut table.row);
                        table.rows.push(row);
                    }
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut state.spans);
                    if let Some(table) = &mut state.table {
                        table.row.push(cell);
                    }
                }
                TagEnd::Strong => state.style.bold = false,
                TagEnd::Emphasis => state.style.italic = false,
                TagEnd::Strikethrough => state.style.strike = false,
                TagEnd::Link => state.style.link = false,
                _ => {}
            },
            Event::Text(text) => state.push_text(&text, false),
            Event::Code(text) => state.push_text(&text, true),
            Event::SoftBreak => state.push_text(" ", false),
            Event::HardBreak => state.push_text("\n", false),
            Event::Rule => state.blocks.push(Block::Rule),
            Event::TaskListMarker(checked) => {
                state.push_text(if checked { "☑ " } else { "☐ " }, false);
            }
            Event::FootnoteReference(name) => {
                state.push_text(&format!("[{name}]"), false);
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                state.push_text(&text, true);
            }
            Event::Html(_) | Event::InlineHtml(_) => {}
        }
    }
    state.flush();
    state.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(spans: &[Inline]) -> String {
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    #[test]
    fn headings_paragraphs_styles_and_links_parse() {
        let blocks = parse(
            "# Title\n\nSome **bold** and *italic* with `code`, ~~gone~~ and [a link](https://example.com).\n",
        );
        assert!(matches!(
            &blocks[0],
            Block::Heading { level: 1, spans } if texts(spans) == "Title"
        ));
        let Block::Paragraph(spans) = &blocks[1] else {
            panic!("expected a paragraph");
        };
        assert!(spans.iter().any(|span| span.text == "bold" && span.bold));
        assert!(
            spans
                .iter()
                .any(|span| span.text == "italic" && span.italic)
        );
        assert!(spans.iter().any(|span| span.text == "code" && span.code));
        assert!(spans.iter().any(|span| span.text == "gone" && span.strike));
        assert!(spans.iter().any(|span| span.text == "a link" && span.link));
    }

    #[test]
    fn lists_get_markers_and_depth() {
        let blocks = parse("- one\n- two\n  - child\n\n1. first\n2. second\n");
        let mut items = Vec::new();
        for block in &blocks {
            if let Block::ListItem {
                depth,
                marker,
                spans,
            } = block
            {
                items.push((texts(spans), *depth, marker.clone()));
            }
        }
        assert_eq!(
            items,
            vec![
                ("one".to_string(), 0, "•".to_string()),
                ("two".to_string(), 0, "•".to_string()),
                ("child".to_string(), 1, "•".to_string()),
                ("first".to_string(), 0, "1.".to_string()),
                ("second".to_string(), 0, "2.".to_string()),
            ]
        );
    }

    #[test]
    fn code_blocks_quotes_rules_and_tables_parse() {
        let blocks = parse(
            "```rust\nfn main() {}\n```\n\n> quoted text\n\n---\n\n| Name | Value |\n| --- | --- |\n| A | 1 |\n| B | 2 |\n",
        );
        assert!(blocks.iter().any(|block| matches!(
            block,
            Block::Code { language, text, .. }
                if language.as_deref() == Some("rust") && text == "fn main() {}"
        )));
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, Block::Quote(spans) if texts(spans) == "quoted text"))
        );
        assert!(blocks.iter().any(|block| matches!(block, Block::Rule)));
        let Block::Table { header, rows } = blocks
            .iter()
            .find(|block| matches!(block, Block::Table { .. }))
            .expect("table")
        else {
            panic!("expected a table");
        };
        assert_eq!(header.len(), 2);
        assert_eq!(texts(&header[0]), "Name");
        assert_eq!(rows.len(), 2);
        assert_eq!(texts(&rows[1][1]), "2");
    }

    #[test]
    fn task_list_markers_show_in_items() {
        let blocks = parse("- [x] done\n- [ ] todo\n");
        let items: Vec<String> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::ListItem { spans, .. } => Some(texts(spans)),
                _ => None,
            })
            .collect();
        assert_eq!(items, vec!["☑ done".to_string(), "☐ todo".to_string()]);
    }
}
