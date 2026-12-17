//! Office document text extraction for Quick Look: Word, Excel, PowerPoint,
//! OpenDocument, and RTF. Modern Office and OpenDocument files are ZIP archives of XML;
//! the preview pulls headings, paragraphs, tables, sheets and slides into a small
//! markdown-like text document. Legacy binary .doc, .xls and .ppt files are parsed from
//! their compound-file streams. All reads, archive expansion and output are capped.

use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::path::Path;

use crate::protocol::ErrorCode;
use crate::xml::{Event, Reader};
use crate::zip::{Archive, Budget};

const READ_LIMIT: usize = 64 * 1024 * 1024;
const ARCHIVE_BUDGET: usize = 64 * 1024 * 1024;
const TEXT_LIMIT: usize = 256 * 1024;
const MAX_SHEET_ROWS: usize = 200;
const MAX_SHEET_COLUMNS: usize = 26;
const MAX_SHEETS: usize = 12;
const MAX_SLIDES: usize = 40;
const MAX_STRING_CHARS: usize = 1024;

/// Extracted office document preview.
#[derive(Debug)]
pub struct Document {
    /// Markdown-like plain text: `#`/`##` headings and paragraphs.
    pub text: String,
    /// One short line describing the document.
    pub caption: String,
}

/// Renders a visual page preview of an Office document in the host process. On macOS this
/// uses the system Quick Look thumbnail generator, so the result looks like a rendered PDF
/// page. Returns `None` on other systems or when rendering fails; the caller then uses text
/// extraction through the sandboxed helper.
pub fn rendered_page(path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("nimbus-office-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).ok()?;
        let size = max.clamp(64, 2048).to_string();
        let mut child = Command::new("/usr/bin/qlmanage")
            .args(["-t", "-s", &size, "-o"])
            .arg(&dir)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if started.elapsed() >= Duration::from_secs(4) {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
        let image = std::fs::read_dir(&dir).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .find(|file| file.extension().is_some_and(|ext| ext == "png"))
                .and_then(|file| std::fs::read(file).ok())
                .and_then(|bytes| crate::decode_image_capped(&bytes, max).ok())
        });
        let _ = std::fs::remove_dir_all(&dir);
        image
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, max);
        None
    }
}

/// Extracts a preview from an Office, OpenDocument or RTF file.
pub fn preview(path: &Path) -> Result<Document, (ErrorCode, String)> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(extension.as_str(), "doc" | "xls" | "ppt") {
        return legacy_preview(path, &extension);
    }
    let bytes = read_file(path)?;
    if extension == "rtf" {
        let text = rtf(&bytes);
        return Ok(Document {
            text,
            caption: "Rich Text document".into(),
        });
    }
    if bytes.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]) {
        return Err((
            ErrorCode::Unsupported,
            "This Office file is encrypted or uses the legacy binary format".into(),
        ));
    }
    let archive = Archive::open(&bytes).map_err(|err| {
        if err.contains("password") {
            (ErrorCode::Invalid, err)
        } else {
            (
                ErrorCode::Invalid,
                format!("Not a valid Office document: {err}"),
            )
        }
    })?;
    let mut budget = Budget::new(ARCHIVE_BUDGET);
    let (text, caption) = match extension.as_str() {
        "docx" | "docm" => docx(&archive, &mut budget)?,
        "xlsx" | "xlsm" => xlsx(&archive, &mut budget)?,
        "pptx" | "pptm" => pptx(&archive, &mut budget)?,
        "odt" => odf(&archive, &mut budget, OdfKind::Text)?,
        "ods" => odf(&archive, &mut budget, OdfKind::Spreadsheet)?,
        "odp" => odf(&archive, &mut budget, OdfKind::Presentation)?,
        _ => {
            return Err((ErrorCode::Invalid, "Not a supported Office document".into()));
        }
    };
    Ok(Document { text, caption })
}

fn read_file(path: &Path) -> Result<Vec<u8>, (ErrorCode, String)> {
    let file = std::fs::File::open(path)
        .map_err(|err| (ErrorCode::Invalid, format!("Cannot open the file: {err}")))?;
    let mut bytes = Vec::new();
    file.take((READ_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| (ErrorCode::Invalid, format!("Cannot read the file: {err}")))?;
    if bytes.len() > READ_LIMIT {
        return Err((
            ErrorCode::Invalid,
            "The Office file is larger than 64 MiB".into(),
        ));
    }
    if bytes.is_empty() {
        return Err((ErrorCode::Invalid, "The Office file is empty".into()));
    }
    Ok(bytes)
}

fn invalid(message: impl Into<String>) -> (ErrorCode, String) {
    (ErrorCode::Invalid, message.into())
}

fn read_xml(
    archive: &Archive,
    name: &str,
    budget: &mut Budget,
) -> Result<String, (ErrorCode, String)> {
    let Some(bytes) = archive.read(name, budget).map_err(invalid)? else {
        return Err(invalid(format!("This document is missing {name}")));
    };
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_optional(
    archive: &Archive,
    name: &str,
    budget: &mut Budget,
) -> Result<Option<String>, (ErrorCode, String)> {
    match archive.read(name, budget).map_err(invalid)? {
        Some(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        None => Ok(None),
    }
}

fn xml_error(err: String) -> (ErrorCode, String) {
    invalid(format!("Cannot read the document XML: {err}"))
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

struct Out {
    text: String,
    truncated: bool,
}

impl Out {
    fn new() -> Self {
        Out {
            text: String::new(),
            truncated: false,
        }
    }

    fn push(&mut self, text: &str) {
        if self.truncated || text.is_empty() {
            return;
        }
        if self.text.len() + text.len() <= TEXT_LIMIT {
            self.text.push_str(text);
            return;
        }
        let mut end = TEXT_LIMIT.saturating_sub(self.text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        self.text.push_str(&text[..end]);
        self.truncated = true;
    }

    fn line(&mut self, text: &str) {
        self.push(text);
        self.push("\n");
    }

    fn finish(mut self) -> String {
        if self.truncated {
            if !self.text.ends_with('\n') {
                self.text.push('\n');
            }
            self.text.push_str("… preview cut short\n");
        }
        self.text
    }
}

fn heading_prefix(style: &str) -> &'static str {
    let lower = style.to_ascii_lowercase();
    if lower == "title" {
        return "# ";
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let level = rest.trim().parse::<u32>().unwrap_or(1);
        return match level {
            1 => "# ",
            2 => "## ",
            _ => "### ",
        };
    }
    ""
}

fn docx(archive: &Archive, budget: &mut Budget) -> Result<(String, String), (ErrorCode, String)> {
    let xml = read_xml(archive, "word/document.xml", budget)?;
    let mut reader = Reader::new(&xml);
    let mut out = Out::new();
    let mut para = String::new();
    let mut style = String::new();
    let mut in_text = 0usize;
    let mut in_table = 0usize;
    let mut in_cell = 0usize;
    let mut row = String::new();
    while let Some(event) = reader.next() {
        match event.map_err(xml_error)? {
            Event::Start {
                name,
                attrs,
                self_closing,
            } => match name.as_str() {
                "p" => {
                    para.clear();
                    style.clear();
                }
                "pStyle" => {
                    if let Some(value) = attr(&attrs, "val") {
                        style = value.to_string();
                    }
                }
                "t" => {
                    if !self_closing {
                        in_text += 1;
                    }
                }
                "tab" => para.push('\t'),
                "br" | "cr" => para.push(' '),
                "tbl" => {
                    if !self_closing {
                        in_table += 1;
                    }
                }
                "tc" => {
                    if !self_closing {
                        in_cell += 1;
                    }
                }
                "tr" => row.clear(),
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "t" => in_text = in_text.saturating_sub(1),
                "p" => {
                    let text = para.trim();
                    if in_cell > 0 {
                        if !text.is_empty() {
                            if !row.is_empty() && !row.ends_with(" | ") {
                                row.push(' ');
                            }
                            row.push_str(text);
                        }
                    } else if !text.is_empty() {
                        let prefix = heading_prefix(&style);
                        if prefix.is_empty() {
                            out.line(text);
                        } else {
                            out.line(&format!("{prefix}{text}"));
                        }
                    } else if !out.text.is_empty() && !out.text.ends_with("\n\n") {
                        out.line("");
                    }
                    para.clear();
                }
                "tc" => {
                    if in_cell > 0 {
                        in_cell -= 1;
                        if in_cell == 0 {
                            row.push_str(" | ");
                        }
                    }
                }
                "tr" => {
                    let line = row.trim_end_matches([' ', '|']).trim();
                    if !line.is_empty() {
                        out.line(line);
                    }
                    row.clear();
                }
                "tbl" => {
                    in_table = in_table.saturating_sub(1);
                    if in_table == 0 {
                        let line = row.trim_end_matches([' ', '|']).trim();
                        if !line.is_empty() {
                            out.line(line);
                        }
                        row.clear();
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_text > 0 {
                    para.push_str(&text);
                }
            }
        }
    }
    Ok((out.finish(), "Word document".into()))
}

fn shared_strings(
    archive: &Archive,
    budget: &mut Budget,
) -> Result<Vec<String>, (ErrorCode, String)> {
    let Some(xml) = read_optional(archive, "xl/sharedStrings.xml", budget)? else {
        return Ok(Vec::new());
    };
    let mut reader = Reader::new(&xml);
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_text = 0usize;
    while let Some(event) = reader.next() {
        match event.map_err(xml_error)? {
            Event::Start {
                name, self_closing, ..
            } => match name.as_str() {
                "si" => current.clear(),
                "t" if !self_closing => in_text += 1,
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "t" => in_text = in_text.saturating_sub(1),
                "si" => {
                    if strings.len() < 50_000 {
                        strings.push(current.chars().take(MAX_STRING_CHARS).collect());
                    }
                    current.clear();
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_text > 0 {
                    current.push_str(&text);
                }
            }
        }
    }
    Ok(strings)
}

fn sheet_list(
    archive: &Archive,
    budget: &mut Budget,
) -> Result<Vec<(String, String)>, (ErrorCode, String)> {
    let rels_xml = read_optional(archive, "xl/_rels/workbook.xml.rels", budget)?;
    let mut rels: Vec<(String, String)> = Vec::new();
    if let Some(xml) = rels_xml {
        let mut reader = Reader::new(&xml);
        while let Some(event) = reader.next() {
            if let Event::Start {
                name,
                attrs,
                self_closing,
            } = event.map_err(xml_error)?
                && name == "Relationship"
            {
                if let (Some(id), Some(target)) = (attr(&attrs, "Id"), attr(&attrs, "Target")) {
                    rels.push((id.to_string(), normalize_target(target)));
                }
                let _ = self_closing;
            }
        }
    }
    let mut sheets = Vec::new();
    if let Some(xml) = read_optional(archive, "xl/workbook.xml", budget)? {
        let mut reader = Reader::new(&xml);
        while let Some(event) = reader.next() {
            if let Event::Start { name, attrs, .. } = event.map_err(xml_error)?
                && name == "sheet"
            {
                let sheet_name = attr(&attrs, "name").unwrap_or("Sheet").to_string();
                let path = attr(&attrs, "id")
                    .and_then(|id| rels.iter().find(|(rel, _)| rel == id))
                    .map(|(_, target)| target.clone())
                    .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", sheets.len() + 1));
                if archive.has(&path) {
                    sheets.push((sheet_name, path));
                }
            }
        }
    }
    if sheets.is_empty() {
        let mut found: Vec<(u32, String)> = archive
            .names()
            .filter_map(|name| {
                let rest = name.strip_prefix("xl/worksheets/sheet")?;
                let digits = rest.strip_suffix(".xml")?;
                let number = digits.parse::<u32>().ok()?;
                Some((number, name.to_string()))
            })
            .collect();
        found.sort_by_key(|(number, _)| *number);
        for (index, (_, path)) in found.into_iter().enumerate() {
            sheets.push((format!("Sheet {}", index + 1), path));
        }
    }
    Ok(sheets)
}

fn normalize_target(target: &str) -> String {
    let target = target.trim().trim_start_matches('/');
    if target.starts_with("xl/") {
        target.to_string()
    } else {
        format!("xl/{target}")
    }
}

fn column_index(reference: &str) -> usize {
    let mut index = 0usize;
    for byte in reference.bytes() {
        if byte.is_ascii_alphabetic() {
            index = index * 26 + usize::from(byte.to_ascii_uppercase() - b'A' + 1);
        } else {
            break;
        }
    }
    index.saturating_sub(1)
}

fn parse_sheet(xml: &str, shared: &[String], out: &mut Out) -> usize {
    let mut reader = Reader::new(xml);
    let mut cells: Vec<Option<String>> = Vec::new();
    let mut reference = String::new();
    let mut cell_type = String::new();
    let mut value = String::new();
    let mut inline = String::new();
    let mut in_value = false;
    let mut in_inline = false;
    let mut in_text = false;
    let mut in_formula = false;
    let mut rows = 0usize;
    while let Some(event) = reader.next() {
        let Ok(event) = event else {
            break;
        };
        match event {
            Event::Start {
                name,
                attrs,
                self_closing,
            } => match name.as_str() {
                "c" => {
                    reference = attr(&attrs, "r").unwrap_or("").to_string();
                    cell_type = attr(&attrs, "t").unwrap_or("").to_string();
                    value.clear();
                    inline.clear();
                    let _ = self_closing;
                }
                "v" if !self_closing => in_value = true,
                "is" if !self_closing => in_inline = true,
                "t" if !self_closing && in_inline => in_text = true,
                "f" if !self_closing => in_formula = true,
                "row" if !self_closing => cells.clear(),
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "v" => in_value = false,
                "is" => in_inline = false,
                "t" => in_text = false,
                "f" => in_formula = false,
                "c" => {
                    let raw = if cell_type == "inlineStr" {
                        inline.trim().to_string()
                    } else {
                        value.trim().to_string()
                    };
                    let text = match cell_type.as_str() {
                        "s" => raw
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| shared.get(index))
                            .cloned()
                            .unwrap_or_default(),
                        "b" => {
                            if raw == "1" {
                                "TRUE".into()
                            } else if raw.is_empty() {
                                String::new()
                            } else {
                                "FALSE".into()
                            }
                        }
                        _ => raw,
                    };
                    if !text.is_empty() {
                        let column = column_index(&reference);
                        if column < MAX_SHEET_COLUMNS {
                            if cells.len() <= column {
                                cells.resize(column + 1, None);
                            }
                            cells[column] = Some(text.replace(['\n', '\r'], " "));
                        }
                    }
                    reference.clear();
                    cell_type.clear();
                    value.clear();
                    inline.clear();
                }
                "row" => {
                    if rows >= MAX_SHEET_ROWS {
                        out.line("… more rows not shown");
                        return rows;
                    }
                    let line = cells
                        .iter()
                        .map(|cell| cell.as_deref().unwrap_or(""))
                        .collect::<Vec<_>>()
                        .join("\t");
                    let line = line.trim_end_matches('\t');
                    if !line.trim().is_empty() {
                        out.line(line);
                        rows += 1;
                    }
                    cells.clear();
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_formula {
                    continue;
                }
                if in_value {
                    value.push_str(&text);
                } else if in_text {
                    inline.push_str(&text);
                }
            }
        }
    }
    rows
}

fn xlsx(archive: &Archive, budget: &mut Budget) -> Result<(String, String), (ErrorCode, String)> {
    let shared = shared_strings(archive, budget)?;
    let sheets = sheet_list(archive, budget)?;
    if sheets.is_empty() {
        return Err(invalid("This workbook has no readable sheets"));
    }
    let total = sheets.len();
    let mut out = Out::new();
    let mut shown = 0usize;
    for (name, path) in sheets {
        if shown >= MAX_SHEETS {
            out.line("… more sheets not shown");
            break;
        }
        let Some(xml) = read_optional(archive, &path, budget)? else {
            continue;
        };
        if shown > 0 {
            out.line("");
        }
        out.line(&format!("## Sheet: {name}"));
        let rows = parse_sheet(&xml, &shared, &mut out);
        if rows == 0 {
            out.line("(empty sheet)");
        }
        shown += 1;
    }
    let caption = if total == 1 {
        "Spreadsheet · 1 sheet".into()
    } else {
        format!("Spreadsheet · {total} sheets")
    };
    Ok((out.finish(), caption))
}

fn slide_paths(archive: &Archive) -> Vec<String> {
    let mut slides: Vec<(u32, String)> = archive
        .names()
        .filter_map(|name| {
            let rest = name.strip_prefix("ppt/slides/slide")?;
            let digits = rest.strip_suffix(".xml")?;
            let number = digits.parse::<u32>().ok()?;
            Some((number, name.to_string()))
        })
        .collect();
    slides.sort_by_key(|(number, _)| *number);
    slides.into_iter().map(|(_, name)| name).collect()
}

fn pptx(archive: &Archive, budget: &mut Budget) -> Result<(String, String), (ErrorCode, String)> {
    let slides = slide_paths(archive);
    if slides.is_empty() {
        return Err(invalid("This presentation has no readable slides"));
    }
    let total = slides.len();
    let mut out = Out::new();
    let mut shown = 0usize;
    for (index, path) in slides.into_iter().enumerate() {
        if shown >= MAX_SLIDES {
            out.line("… more slides not shown");
            break;
        }
        let Some(xml) = read_optional(archive, &path, budget)? else {
            continue;
        };
        if shown > 0 {
            out.line("");
        }
        out.line(&format!("## Slide {}", index + 1));
        let mut reader = Reader::new(&xml);
        let mut para = String::new();
        let mut in_text = 0usize;
        let mut lines = 0usize;
        while let Some(event) = reader.next() {
            let Ok(event) = event else {
                break;
            };
            match event {
                Event::Start {
                    name, self_closing, ..
                } => match name.as_str() {
                    "p" => para.clear(),
                    "t" if !self_closing => in_text += 1,
                    "br" => para.push(' '),
                    _ => {}
                },
                Event::End { name } => match name.as_str() {
                    "t" => in_text = in_text.saturating_sub(1),
                    "p" => {
                        let text = para.trim();
                        if !text.is_empty() {
                            out.line(text);
                            lines += 1;
                        }
                        para.clear();
                    }
                    _ => {}
                },
                Event::Text(text) => {
                    if in_text > 0 {
                        para.push_str(&text);
                    }
                }
            }
        }
        if lines == 0 {
            out.line("(no text on this slide)");
        }
        shown += 1;
    }
    let caption = if total == 1 {
        "Presentation · 1 slide".into()
    } else {
        format!("Presentation · {total} slides")
    };
    Ok((out.finish(), caption))
}

#[derive(Clone, Copy)]
enum OdfKind {
    Text,
    Spreadsheet,
    Presentation,
}

fn odf(
    archive: &Archive,
    budget: &mut Budget,
    kind: OdfKind,
) -> Result<(String, String), (ErrorCode, String)> {
    let xml = read_xml(archive, "content.xml", budget)?;
    let mut reader = Reader::new(&xml);
    let mut out = Out::new();
    let mut para = String::new();
    let mut in_para = 0usize;
    let mut in_cell = 0usize;
    let mut in_row = false;
    let mut row = String::new();
    let mut slides = 0usize;
    let separator = match kind {
        OdfKind::Spreadsheet => "\t",
        _ => " | ",
    };
    while let Some(event) = reader.next() {
        let Ok(event) = event else {
            break;
        };
        match event {
            Event::Start {
                name,
                attrs,
                self_closing,
            } => match name.as_str() {
                "page" if matches!(kind, OdfKind::Presentation) && !self_closing => {
                    if slides > 0 {
                        out.line("");
                    }
                    slides += 1;
                    if slides > MAX_SLIDES {
                        out.line("… more slides not shown");
                        break;
                    }
                    let label = attr(&attrs, "name")
                        .filter(|name| !name.trim().is_empty())
                        .map(|name| format!("## Slide {slides}: {name}"))
                        .unwrap_or_else(|| format!("## Slide {slides}"));
                    out.line(&label);
                }
                "p" | "h" if !self_closing => {
                    para.clear();
                    in_para += 1;
                }
                "table" if !self_closing => {}
                "table-row" if !self_closing => {
                    row.clear();
                    in_row = true;
                }
                "table-cell" if !self_closing => in_cell += 1,
                "s" | "tab" | "line-break" if in_para > 0 => match name.as_str() {
                    "s" => para.push(' '),
                    "tab" => para.push('\t'),
                    _ => para.push('\n'),
                },
                _ => {}
            },
            Event::End { name } => match name.as_str() {
                "p" | "h" => {
                    in_para = in_para.saturating_sub(1);
                    let text = para.trim();
                    if in_cell > 0 {
                        if !text.is_empty() {
                            if !row.is_empty() && !row.ends_with(separator) {
                                row.push(' ');
                            }
                            row.push_str(text);
                        }
                    } else if !text.is_empty() {
                        if name == "h" {
                            out.line(&format!("## {text}"));
                        } else {
                            out.line(text);
                        }
                    } else if !out.text.is_empty() && !out.text.ends_with("\n\n") {
                        out.line("");
                    }
                    para.clear();
                }
                "table-cell" => {
                    if in_cell > 0 {
                        in_cell -= 1;
                        if in_cell == 0 {
                            row.push_str(separator);
                        }
                    }
                }
                "table-row" => {
                    let line = row.trim_end_matches(['\t', '|', ' ']).trim();
                    if !line.is_empty() {
                        out.line(line);
                    }
                    row.clear();
                    in_row = false;
                }
                "table" if in_row => {
                    let line = row.trim_end_matches(separator).trim();
                    if !line.is_empty() {
                        out.line(line);
                    }
                    row.clear();
                    in_row = false;
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_para > 0 {
                    para.push_str(&text);
                }
            }
        }
    }
    if matches!(kind, OdfKind::Presentation) && slides == 0 {
        return Err(invalid("This presentation has no readable slides"));
    }
    let caption = match kind {
        OdfKind::Text => "OpenDocument text",
        OdfKind::Spreadsheet => "OpenDocument spreadsheet",
        OdfKind::Presentation => "OpenDocument presentation",
    };
    Ok((out.finish(), caption.into()))
}

fn utf16_le_text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn cp1252(byte: u8) -> char {
    match byte {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8a => 'Š',
        0x8b => '‹',
        0x8c => 'Œ',
        0x8e => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9a => 'š',
        0x9b => '›',
        0x9c => 'œ',
        0x9e => 'ž',
        0x9f => 'Ÿ',
        other => char::from(other),
    }
}

const RTF_SKIP: &[&[u8]] = &[
    b"fonttbl",
    b"colortbl",
    b"stylesheet",
    b"info",
    b"pict",
    b"header",
    b"footer",
    b"headerl",
    b"headerr",
    b"footerl",
    b"footerr",
    b"object",
    b"themedata",
    b"colorschememapping",
    b"datastore",
    b"latentstyles",
    b"lists",
    b"listtable",
    b"listoverridetable",
    b"rsidtbl",
    b"generator",
    b"xmlnstbl",
];

fn rtf(bytes: &[u8]) -> String {
    let mut out = Out::new();
    let mut depth = 0i32;
    let mut skip_depth: Option<i32> = None;
    let mut index = 0usize;
    let bytes = &bytes[..bytes.len().min(READ_LIMIT)];
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'{' => {
                depth += 1;
                index += 1;
            }
            b'}' => {
                if skip_depth.is_some_and(|skip| depth <= skip) {
                    skip_depth = None;
                }
                depth -= 1;
                index += 1;
            }
            b'\\' => {
                index += 1;
                let Some(&next) = bytes.get(index) else {
                    break;
                };
                if next.is_ascii_alphabetic() {
                    let start = index;
                    while index < bytes.len() && bytes[index].is_ascii_alphabetic() {
                        index += 1;
                    }
                    let word = &bytes[start..index];
                    let mut sign = 1i32;
                    if bytes.get(index) == Some(&b'-') {
                        sign = -1;
                        index += 1;
                    }
                    let digits_start = index;
                    while index < bytes.len() && bytes[index].is_ascii_digit() {
                        index += 1;
                    }
                    let number = if index > digits_start {
                        std::str::from_utf8(&bytes[digits_start..index])
                            .ok()
                            .and_then(|text| text.parse::<i32>().ok())
                            .unwrap_or(0)
                            * sign
                    } else {
                        0
                    };
                    // One space after a control word is its delimiter, not text.
                    if bytes.get(index) == Some(&b' ') {
                        index += 1;
                    }
                    if skip_depth.is_some() {
                        continue;
                    }
                    if RTF_SKIP.contains(&word) {
                        skip_depth = Some(depth);
                        continue;
                    }
                    match word {
                        b"par" | b"line" => out.line(""),
                        b"tab" => out.push("\t"),
                        b"u" => {
                            let code = if number < 0 {
                                (number + 65_536) as u32
                            } else {
                                number as u32
                            };
                            if let Some(ch) = char::from_u32(code) {
                                out.push(&ch.to_string());
                            }
                            if bytes.get(index) == Some(&b'?') {
                                index += 1;
                            }
                        }
                        b"emdash" => out.push("—"),
                        b"endash" => out.push("–"),
                        b"lquote" => out.push("‘"),
                        b"rquote" => out.push("’"),
                        b"ldblquote" => out.push("“"),
                        b"rdblquote" => out.push("”"),
                        b"bullet" => out.push("•"),
                        _ => {}
                    }
                } else {
                    index += 1;
                    if skip_depth.is_some() {
                        continue;
                    }
                    match next {
                        b'\'' => {
                            if index + 1 < bytes.len() {
                                let high = hex_digit(bytes[index]);
                                let low = hex_digit(bytes[index + 1]);
                                if let (Some(high), Some(low)) = (high, low) {
                                    out.push(&cp1252(high * 16 + low).to_string());
                                    index += 2;
                                }
                            }
                        }
                        b'\\' => out.push("\\"),
                        b'{' => out.push("{"),
                        b'}' => out.push("}"),
                        b'~' => out.push(" "),
                        b'_' => out.push("-"),
                        b'*' => skip_depth = Some(depth),
                        b'\n' | b'\r' => {}
                        _ => {}
                    }
                }
            }
            b'\r' | b'\n' => index += 1,
            _ => {
                if skip_depth.is_none() {
                    out.push(&cp1252(byte).to_string());
                }
                index += 1;
            }
        }
    }
    out.finish()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn legacy_preview(path: &Path, extension: &str) -> Result<Document, (ErrorCode, String)> {
    let bytes = read_file(path)?;
    let mut compound = cfb::CompoundFile::open(std::io::Cursor::new(bytes))
        .map_err(|err| invalid(format!("Not a valid legacy Office file: {err}")))?;
    match extension {
        "doc" => legacy_doc(&mut compound),
        "xls" => legacy_xls(&mut compound),
        "ppt" => legacy_ppt(&mut compound),
        _ => Err(invalid("Not a supported Office document")),
    }
}

fn read_cfb_stream<F: Read + Seek>(
    compound: &mut cfb::CompoundFile<F>,
    name: &str,
) -> Result<Option<Vec<u8>>, (ErrorCode, String)> {
    if !compound.exists(name) {
        return Ok(None);
    }
    let stream = compound
        .open_stream(name)
        .map_err(|err| invalid(format!("Cannot read the {name} stream: {err}")))?;
    let mut limited = stream.take((READ_LIMIT + 1) as u64);
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|err| invalid(format!("Cannot read the {name} stream: {err}")))?;
    if bytes.len() > READ_LIMIT {
        return Err(invalid(format!("The {name} stream is larger than 64 MiB")));
    }
    Ok(Some(bytes))
}

fn legacy_doc<F: Read + Seek>(
    compound: &mut cfb::CompoundFile<F>,
) -> Result<Document, (ErrorCode, String)> {
    let word = read_cfb_stream(compound, "WordDocument")?
        .ok_or_else(|| invalid("This Word file has no WordDocument stream"))?;
    if word.len() < 0x1aa {
        return Err(invalid("This Word file is too short to read"));
    }
    let flags = u16::from_le_bytes([word[0x0a], word[0x0b]]);
    let table_name = if flags & 0x0200 != 0 {
        "1Table"
    } else {
        "0Table"
    };
    let table = read_cfb_stream(compound, table_name)?;
    let mut raw = String::new();
    if let Some(table) = table {
        let ccp_text =
            u32::from_le_bytes([word[0x4c], word[0x4d], word[0x4e], word[0x4f]]) as usize;
        let fc_clx =
            u32::from_le_bytes([word[0x1a2], word[0x1a3], word[0x1a4], word[0x1a5]]) as usize;
        let lcb_clx =
            u32::from_le_bytes([word[0x1a6], word[0x1a7], word[0x1a8], word[0x1a9]]) as usize;
        if lcb_clx > 0
            && fc_clx
                .checked_add(lcb_clx)
                .is_some_and(|end| end <= table.len())
        {
            raw = doc_piece_table(&word, &table[fc_clx..fc_clx + lcb_clx], ccp_text);
        }
    }
    let text = clean_legacy_text(&raw);
    if text.trim().is_empty() {
        return Err(invalid("This Word file has no readable text"));
    }
    let mut out = Out::new();
    for line in text.lines() {
        out.line(line);
    }
    Ok(Document {
        text: out.finish(),
        caption: "Word document".into(),
    })
}

fn doc_plc_pcd(clx: &[u8]) -> Option<&[u8]> {
    let mut pos = 0usize;
    while pos < clx.len() {
        match clx[pos] {
            0x01 => {
                let len = u16::from_le_bytes([*clx.get(pos + 1)?, *clx.get(pos + 2)?]) as usize;
                pos = pos.checked_add(3)?.checked_add(len)?;
            }
            0x02 => {
                let len = u32::from_le_bytes([
                    *clx.get(pos + 1)?,
                    *clx.get(pos + 2)?,
                    *clx.get(pos + 3)?,
                    *clx.get(pos + 4)?,
                ]) as usize;
                let start = pos + 5;
                let end = start.checked_add(len)?;
                return clx.get(start..end);
            }
            _ => return None,
        }
    }
    None
}

fn doc_piece_table(word: &[u8], clx: &[u8], ccp_text: usize) -> String {
    let Some(plc) = doc_plc_pcd(clx) else {
        return String::new();
    };
    if plc.len() < 16 {
        return String::new();
    }
    let pieces = (plc.len() - 4) / 12;
    if pieces == 0 {
        return String::new();
    }
    let cps_end = 4 * (pieces + 1);
    if cps_end > plc.len() {
        return String::new();
    }
    let cp = |index: usize| -> usize {
        let at = index * 4;
        u32::from_le_bytes([plc[at], plc[at + 1], plc[at + 2], plc[at + 3]]) as usize
    };
    let mut out = String::new();
    for index in 0..pieces {
        let cp_start = cp(index);
        let cp_end = cp(index + 1);
        if cp_start >= ccp_text || cp_end <= cp_start {
            continue;
        }
        let pcd = cps_end + index * 8;
        if pcd + 8 > plc.len() {
            break;
        }
        let fc_raw = u32::from_le_bytes([plc[pcd + 2], plc[pcd + 3], plc[pcd + 4], plc[pcd + 5]]);
        let count = cp_end.min(ccp_text).saturating_sub(cp_start);
        if fc_raw & 0x4000_0000 != 0 {
            let offset = ((fc_raw & 0x3fff_ffff) as usize) / 2;
            let Some(slice) = word.get(offset..offset.saturating_add(count)) else {
                continue;
            };
            for byte in slice {
                out.push(cp1252(*byte));
            }
        } else {
            let offset = (fc_raw & 0x3fff_ffff) as usize;
            let byte_len = count.saturating_mul(2);
            let Some(slice) = word.get(offset..offset.saturating_add(byte_len)) else {
                continue;
            };
            out.push_str(&utf16_le_text(slice));
        }
        if out.len() > TEXT_LIMIT * 2 {
            break;
        }
    }
    out
}

fn clean_legacy_text(raw: &str) -> String {
    let mut text = String::new();
    let mut in_instruction = 0usize;
    for ch in raw.chars() {
        match ch {
            '\u{13}' => in_instruction += 1,
            '\u{14}' => in_instruction = in_instruction.saturating_sub(1),
            '\u{15}' => {}
            '\r' | '\n' | '\u{0b}' | '\u{0c}' | '\u{07}' => text.push('\n'),
            '\t' => text.push('\t'),
            c if in_instruction == 0 && !c.is_control() => text.push(c),
            _ => {}
        }
        if text.len() > TEXT_LIMIT * 2 {
            break;
        }
    }
    let mut cleaned = String::new();
    let mut blank = false;
    for line in text.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            if blank || cleaned.is_empty() {
                continue;
            }
            blank = true;
            cleaned.push('\n');
        } else {
            blank = false;
            cleaned.push_str(line);
            cleaned.push('\n');
        }
    }
    cleaned.trim_end().to_string()
}

fn legacy_ppt<F: Read + Seek>(
    compound: &mut cfb::CompoundFile<F>,
) -> Result<Document, (ErrorCode, String)> {
    let stream = read_cfb_stream(compound, "PowerPoint Document")?
        .ok_or_else(|| invalid("This PowerPoint file has no document stream"))?;
    let mut raw = String::new();
    ppt_records(&stream, &mut raw, 0);
    let text = clean_legacy_text(&raw);
    if text.trim().is_empty() {
        return Err(invalid("This presentation has no readable text"));
    }
    let mut out = Out::new();
    for line in text.lines() {
        out.line(line);
    }
    Ok(Document {
        text: out.finish(),
        caption: "Presentation · legacy".into(),
    })
}

fn ppt_records(data: &[u8], out: &mut String, depth: usize) {
    let mut pos = 0usize;
    while pos + 8 <= data.len() && out.len() <= TEXT_LIMIT * 2 {
        let ver_inst = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let record_type = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        let len = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let start = pos + 8;
        let Some(end) = start.checked_add(len) else {
            break;
        };
        if end > data.len() {
            break;
        }
        let body = &data[start..end];
        let version = ver_inst & 0x000f;
        if version == 0x000f {
            if depth < 8 {
                ppt_records(body, out, depth + 1);
            }
        } else if record_type == 4000 {
            out.push_str(&utf16_le_text(body));
            out.push('\n');
        } else if record_type == 4008 {
            for byte in body {
                out.push(cp1252(*byte));
            }
            out.push('\n');
        }
        pos = end;
    }
}

struct LegacyWorkbook {
    names: Vec<String>,
    sheets: Vec<BTreeMap<u32, BTreeMap<u32, String>>>,
}

fn legacy_xls<F: Read + Seek>(
    compound: &mut cfb::CompoundFile<F>,
) -> Result<Document, (ErrorCode, String)> {
    let biff8 = compound.exists("Workbook");
    let stream = if biff8 {
        read_cfb_stream(compound, "Workbook")?
            .ok_or_else(|| invalid("This workbook has no workbook stream"))?
    } else {
        read_cfb_stream(compound, "Book")?
            .ok_or_else(|| invalid("This workbook has no workbook stream"))?
    };
    let workbook = parse_biff(&stream, biff8);
    if workbook.sheets.is_empty() {
        return Err(invalid("This workbook has no readable sheets"));
    }
    let total = workbook.sheets.len();
    let mut out = Out::new();
    for (index, sheet) in workbook.sheets.iter().take(MAX_SHEETS).enumerate() {
        if index > 0 {
            out.line("");
        }
        let name = workbook
            .names
            .get(index)
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| format!("Sheet {}", index + 1));
        out.line(&format!("## Sheet: {name}"));
        if sheet.is_empty() {
            out.line("(empty sheet)");
            continue;
        }
        let mut rows = 0usize;
        for columns in sheet.values() {
            if rows >= MAX_SHEET_ROWS {
                out.line("… more rows not shown");
                break;
            }
            let last = columns
                .keys()
                .copied()
                .filter(|column| (*column as usize) < MAX_SHEET_COLUMNS)
                .max();
            let Some(last) = last else {
                continue;
            };
            let mut line = String::new();
            for column in 0..=last {
                if let Some(text) = columns.get(&column) {
                    line.push_str(text);
                }
                if column != last {
                    line.push('\t');
                }
            }
            let line = line.trim_end_matches('\t');
            if !line.trim().is_empty() {
                out.line(line);
                rows += 1;
            }
        }
    }
    let caption = if total == 1 {
        "Spreadsheet · 1 sheet".into()
    } else {
        format!("Spreadsheet · {total} sheets")
    };
    Ok(Document {
        text: out.finish(),
        caption,
    })
}

fn insert_cell(sheet: &mut BTreeMap<u32, BTreeMap<u32, String>>, row: u32, col: u32, text: String) {
    if row as usize >= MAX_SHEET_ROWS || col as usize >= MAX_SHEET_COLUMNS || text.trim().is_empty()
    {
        return;
    }
    sheet.entry(row).or_default().insert(col, text);
}

fn parse_biff(stream: &[u8], biff8: bool) -> LegacyWorkbook {
    let mut workbook = LegacyWorkbook {
        names: Vec::new(),
        sheets: Vec::new(),
    };
    let mut shared: Vec<String> = Vec::new();
    let mut current: Option<BTreeMap<u32, BTreeMap<u32, String>>> = None;
    let mut pos = 0usize;
    while pos + 4 <= stream.len() {
        let id = u16::from_le_bytes([stream[pos], stream[pos + 1]]);
        let len = u16::from_le_bytes([stream[pos + 2], stream[pos + 3]]) as usize;
        let start = pos + 4;
        let Some(end) = start.checked_add(len) else {
            break;
        };
        if end > stream.len() {
            break;
        }
        let data = &stream[start..end];
        pos = end;
        match id {
            0x0085 => {
                if data.len() >= 8 {
                    let cch = data[6] as usize;
                    let flags = data[7];
                    let name = if flags & 0x01 != 0 {
                        data.get(8..8 + cch * 2)
                            .map(utf16_le_text)
                            .unwrap_or_default()
                    } else {
                        data.get(8..8 + cch)
                            .map(|bytes| bytes.iter().map(|b| cp1252(*b)).collect())
                            .unwrap_or_default()
                    };
                    workbook.names.push(name);
                }
            }
            0x00fc if biff8 => {
                shared = parse_sst(data);
            }
            0x0809 => {
                if data.len() >= 4 {
                    let kind = u16::from_le_bytes([data[2], data[3]]);
                    if kind == 0x0010 {
                        current = Some(BTreeMap::new());
                    }
                }
            }
            0x000a => {
                if let Some(sheet) = current.take()
                    && workbook.sheets.len() < MAX_SHEETS
                {
                    workbook.sheets.push(sheet);
                }
            }
            _ => {}
        }
        let Some(sheet) = &mut current else {
            continue;
        };
        match id {
            0x00fd if biff8 && data.len() >= 10 => {
                let row = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col = u16::from_le_bytes([data[2], data[3]]) as u32;
                let index = u32::from_le_bytes([data[6], data[7], data[8], data[9]]) as usize;
                if let Some(text) = shared.get(index) {
                    insert_cell(sheet, row, col, text.clone());
                }
            }
            0x0204 if data.len() >= 7 => {
                let row = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col = u16::from_le_bytes([data[2], data[3]]) as u32;
                if let Some(text) = biff_string(data, 6, biff8) {
                    insert_cell(sheet, row, col, text.replace(['\n', '\r'], " "));
                }
            }
            0x0203 if data.len() >= 14 => {
                let row = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col = u16::from_le_bytes([data[2], data[3]]) as u32;
                let value = f64::from_le_bytes([
                    data[6], data[7], data[8], data[9], data[10], data[11], data[12], data[13],
                ]);
                insert_cell(sheet, row, col, format_number(value));
            }
            0x027e if data.len() >= 10 => {
                let row = u16::from_le_bytes([data[0], data[1]]) as u32;
                let col = u16::from_le_bytes([data[2], data[3]]) as u32;
                let rk = u32::from_le_bytes([data[6], data[7], data[8], data[9]]);
                insert_cell(sheet, row, col, format_number(rk_number(rk)));
            }
            0x00bd if data.len() >= 6 => {
                let row = u16::from_le_bytes([data[0], data[1]]) as u32;
                let first = u16::from_le_bytes([data[2], data[3]]) as u32;
                let count = (data.len() - 6) / 6;
                for index in 0..count {
                    let at = 4 + index * 6 + 2;
                    let rk =
                        u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
                    insert_cell(
                        sheet,
                        row,
                        first + index as u32,
                        format_number(rk_number(rk)),
                    );
                }
            }
            _ => {}
        }
    }
    workbook
}

fn parse_sst(data: &[u8]) -> Vec<String> {
    let mut strings = Vec::new();
    if data.len() < 8 {
        return strings;
    }
    let mut pos = 8usize;
    while pos + 3 <= data.len() && strings.len() < 50_000 {
        let cch = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        let flags = data[pos + 2];
        pos += 3;
        let high = flags & 0x01 != 0;
        let ext = flags & 0x04 != 0;
        let rich = flags & 0x08 != 0;
        let mut runs = 0usize;
        let mut ext_size = 0usize;
        if rich {
            if pos + 2 > data.len() {
                break;
            }
            runs = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
            pos += 2;
        }
        if ext {
            if pos + 4 > data.len() {
                break;
            }
            ext_size = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            pos += 4;
        }
        let byte_len = if high { cch * 2 } else { cch };
        let Some(slice) = data.get(pos..pos.saturating_add(byte_len)) else {
            break;
        };
        let text = if high {
            utf16_le_text(slice)
        } else {
            slice.iter().map(|b| cp1252(*b)).collect()
        };
        strings.push(text.chars().take(MAX_STRING_CHARS).collect());
        pos = pos
            .saturating_add(byte_len)
            .saturating_add(runs.saturating_mul(4))
            .saturating_add(ext_size);
    }
    strings
}

fn biff_string(data: &[u8], at: usize, biff8: bool) -> Option<String> {
    if !biff8 {
        let cch = *data.get(at)? as usize;
        let slice = data.get(at + 1..at + 1 + cch)?;
        return Some(slice.iter().map(|b| cp1252(*b)).collect());
    }
    let cch = u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]) as usize;
    let flags = *data.get(at + 2)?;
    let high = flags & 0x01 != 0;
    let mut start = at + 3;
    if flags & 0x08 != 0 {
        start += 2;
    }
    if flags & 0x04 != 0 {
        let ext = u32::from_le_bytes([
            *data.get(start)?,
            *data.get(start + 1)?,
            *data.get(start + 2)?,
            *data.get(start + 3)?,
        ]) as usize;
        start += 4;
        let byte_len = if high { cch * 2 } else { cch };
        let slice = data.get(start..start + byte_len)?;
        let _ = ext;
        return Some(if high {
            utf16_le_text(slice)
        } else {
            slice.iter().map(|b| cp1252(*b)).collect()
        });
    }
    let len = if high { cch * 2 } else { cch };
    let slice = data.get(start..start + len)?;
    Some(if high {
        utf16_le_text(slice)
    } else {
        slice.iter().map(|b| cp1252(*b)).collect()
    })
}

fn rk_number(rk: u32) -> f64 {
    let value = if rk & 0x02 != 0 {
        (rk as i32 >> 2) as f64
    } else {
        let bits = (rk & 0xffff_fffc) as u64;
        f64::from_bits(bits << 32)
    };
    if rk & 0x01 != 0 { value / 100.0 } else { value }
}

fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.10}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn build_zip(files: &[(&str, &[u8], u16)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, method) in files {
            let local_offset = out.len() as u32;
            let payload = if *method == 8 {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(data).expect("write");
                encoder.finish().expect("finish")
            } else {
                data.to_vec()
            };
            let crc = crc32(data);
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&payload);
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let central_offset = out.len() as u32;
        let central_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&central_size.to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn write_temp(extension: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join(format!("doc.{extension}"));
        std::fs::write(&path, bytes).expect("write");
        (dir, path)
    }

    fn build_cfb(streams: &[(&str, &[u8])]) -> Vec<u8> {
        let mut compound =
            cfb::CompoundFile::create(std::io::Cursor::new(Vec::new())).expect("compound");
        for (name, data) in streams {
            let mut stream = compound.create_stream(name).expect("stream");
            stream.write_all(data).expect("write");
        }
        compound.flush().expect("flush");
        compound.into_inner().into_inner()
    }

    fn legacy_doc_bytes() -> Vec<u8> {
        let text = b"Hello Word\rSecond line\r";
        let mut word = vec![0u8; 0x800 + text.len()];
        word[0] = 0xec;
        word[1] = 0xa5;
        word[0x0a..0x0c].copy_from_slice(&0x0200u16.to_le_bytes());
        word[0x4c..0x50].copy_from_slice(&(text.len() as u32).to_le_bytes());
        word[0x800..].copy_from_slice(text);
        let fc = (0x800u32 * 2) | 0x4000_0000;
        let mut plc = Vec::new();
        plc.extend_from_slice(&0u32.to_le_bytes());
        plc.extend_from_slice(&(text.len() as u32).to_le_bytes());
        plc.extend_from_slice(&[0, 0]);
        plc.extend_from_slice(&fc.to_le_bytes());
        plc.extend_from_slice(&[0, 0]);
        let mut clx = vec![0x02u8];
        clx.extend_from_slice(&(plc.len() as u32).to_le_bytes());
        clx.extend_from_slice(&plc);
        word[0x1a2..0x1a6].copy_from_slice(&0u32.to_le_bytes());
        word[0x1a6..0x1aa].copy_from_slice(&(clx.len() as u32).to_le_bytes());
        build_cfb(&[("WordDocument", &word), ("1Table", &clx)])
    }

    fn ppt_record(version: u8, instance: u16, record_type: u16, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let ver_inst = (instance << 4) | u16::from(version);
        out.extend_from_slice(&ver_inst.to_le_bytes());
        out.extend_from_slice(&record_type.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn legacy_ppt_bytes() -> Vec<u8> {
        let mut chars = Vec::new();
        for unit in "Slide title".encode_utf16() {
            chars.extend_from_slice(&unit.to_le_bytes());
        }
        let mut body = Vec::new();
        body.extend_from_slice(&ppt_record(0, 0, 4000, &chars));
        body.extend_from_slice(&ppt_record(0, 0, 4008, b"Second line"));
        let document = ppt_record(0x0f, 0, 1000, &body);
        build_cfb(&[("PowerPoint Document", &document)])
    }

    fn biff_record(id: u16, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn legacy_xls_bytes() -> Vec<u8> {
        let mut stream = Vec::new();
        stream.extend_from_slice(&biff_record(0x0809, &[0x00, 0x06, 0x05, 0x00]));
        let mut boundsheet = Vec::new();
        boundsheet.extend_from_slice(&0u32.to_le_bytes());
        boundsheet.extend_from_slice(&0u16.to_le_bytes());
        boundsheet.push(6);
        boundsheet.push(0);
        boundsheet.extend_from_slice(b"Budget");
        stream.extend_from_slice(&biff_record(0x0085, &boundsheet));
        let mut sst = Vec::new();
        sst.extend_from_slice(&2u32.to_le_bytes());
        sst.extend_from_slice(&2u32.to_le_bytes());
        for word in ["Item", "Tea"] {
            sst.extend_from_slice(&(word.len() as u16).to_le_bytes());
            sst.push(0);
            sst.extend_from_slice(word.as_bytes());
        }
        stream.extend_from_slice(&biff_record(0x00fc, &sst));
        stream.extend_from_slice(&biff_record(0x000a, &[]));
        stream.extend_from_slice(&biff_record(0x0809, &[0x00, 0x06, 0x10, 0x00]));
        let labelsst = |row: u16, col: u16, index: u32| {
            let mut data = Vec::new();
            data.extend_from_slice(&row.to_le_bytes());
            data.extend_from_slice(&col.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            data.extend_from_slice(&index.to_le_bytes());
            data
        };
        stream.extend_from_slice(&biff_record(0x00fd, &labelsst(0, 0, 0)));
        stream.extend_from_slice(&biff_record(0x00fd, &labelsst(1, 0, 1)));
        let mut number = Vec::new();
        number.extend_from_slice(&0u16.to_le_bytes());
        number.extend_from_slice(&1u16.to_le_bytes());
        number.extend_from_slice(&0u16.to_le_bytes());
        number.extend_from_slice(&3.5f64.to_le_bytes());
        stream.extend_from_slice(&biff_record(0x0203, &number));
        let mut rk = Vec::new();
        rk.extend_from_slice(&1u16.to_le_bytes());
        rk.extend_from_slice(&1u16.to_le_bytes());
        rk.extend_from_slice(&0u16.to_le_bytes());
        rk.extend_from_slice(&170u32.to_le_bytes());
        stream.extend_from_slice(&biff_record(0x027e, &rk));
        stream.extend_from_slice(&biff_record(0x000a, &[]));
        build_cfb(&[("Workbook", &stream)])
    }

    #[test]
    fn docx_headings_paragraphs_and_tables_are_extracted() {
        let xml = br#"<?xml version="1.0"?><w:document xmlns:w="x"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Title</w:t></w:r></w:p>
            <w:p><w:r><w:t>Hello &amp; welcome</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
            <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        </w:body></w:document>"#;
        let zip = build_zip(&[("word/document.xml", xml, 8)]);
        let (_dir, path) = write_temp("docx", &zip);
        let doc = preview(&path).expect("docx");
        assert_eq!(doc.caption, "Word document");
        assert!(doc.text.contains("# Title"), "{}", doc.text);
        assert!(doc.text.contains("Hello & welcome"), "{}", doc.text);
        assert!(doc.text.contains("A | B"), "{}", doc.text);
    }

    #[test]
    fn xlsx_sheets_and_shared_strings_are_extracted() {
        let workbook = br#"<workbook><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
        let rels = br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#;
        let shared = br#"<sst><si><t>Item</t></si><si><t>Cost</t></si><si><t>Tea</t></si></sst>"#;
        let sheet = br#"<worksheet><sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
            <row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>3.5</v></c></row>
        </sheetData></worksheet>"#;
        let zip = build_zip(&[
            ("xl/workbook.xml", workbook, 8),
            ("xl/_rels/workbook.xml.rels", rels, 8),
            ("xl/sharedStrings.xml", shared, 8),
            ("xl/worksheets/sheet1.xml", sheet, 8),
        ]);
        let (_dir, path) = write_temp("xlsx", &zip);
        let doc = preview(&path).expect("xlsx");
        assert!(doc.text.contains("## Sheet: Budget"), "{}", doc.text);
        assert!(doc.text.contains("Item\tCost"), "{}", doc.text);
        assert!(doc.text.contains("Tea\t3.5"), "{}", doc.text);
        assert_eq!(doc.caption, "Spreadsheet · 1 sheet");
    }

    #[test]
    fn pptx_slides_are_extracted_in_order() {
        let slide1 = br#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody>
            <a:p><a:r><a:t>Slide one</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let slide2 = br#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree><p:sp><p:txBody>
            <a:p><a:r><a:t>Slide two</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#;
        let zip = build_zip(&[
            ("ppt/slides/slide2.xml", slide2, 8),
            ("ppt/slides/slide1.xml", slide1, 8),
        ]);
        let (_dir, path) = write_temp("pptx", &zip);
        let doc = preview(&path).expect("pptx");
        assert!(doc.text.contains("## Slide 1\nSlide one"), "{}", doc.text);
        assert!(doc.text.contains("## Slide 2\nSlide two"), "{}", doc.text);
        assert_eq!(doc.caption, "Presentation · 2 slides");
    }

    #[test]
    fn odt_paragraphs_and_tables_are_extracted() {
        let content = br#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="tb">
            <office:body><office:text><text:h>Heading</text:h>
            <text:p>Hello <text:s/>world</text:p>
            <table:table><table:table-row><table:table-cell><text:p>One</text:p></table:table-cell>
            <table:table-cell><text:p>Two</text:p></table:table-cell></table:table-row></table:table>
            </office:text></office:body></office:document-content>"#;
        let zip = build_zip(&[("content.xml", content, 8)]);
        let (_dir, path) = write_temp("odt", &zip);
        let doc = preview(&path).expect("odt");
        assert!(doc.text.contains("## Heading"), "{}", doc.text);
        assert!(doc.text.contains("Hello  world"), "{}", doc.text);
        assert!(doc.text.contains("One | Two"), "{}", doc.text);
    }

    #[test]
    fn rtf_text_is_extracted() {
        let rtf = br"{\rtf1\ansi{\fonttbl\f0 Helvetica;}\f0 Hello \b bold\b0  and \u8364? euro\par Second line}";
        let (_dir, path) = write_temp("rtf", rtf);
        let doc = preview(&path).expect("rtf");
        assert!(doc.text.contains("Hello bold and € euro"), "{}", doc.text);
        assert!(doc.text.contains("Second line"), "{}", doc.text);
    }

    #[test]
    fn legacy_doc_text_is_extracted() {
        let bytes = legacy_doc_bytes();
        let (_dir, path) = write_temp("doc", &bytes);
        let doc = preview(&path).expect("doc");
        assert!(doc.text.contains("Hello Word"), "{}", doc.text);
        assert!(doc.text.contains("Second line"), "{}", doc.text);
        assert_eq!(doc.caption, "Word document");
    }

    #[test]
    fn legacy_ppt_text_is_extracted() {
        let bytes = legacy_ppt_bytes();
        let (_dir, path) = write_temp("ppt", &bytes);
        let doc = preview(&path).expect("ppt");
        assert!(doc.text.contains("Slide title"), "{}", doc.text);
        assert!(doc.text.contains("Second line"), "{}", doc.text);
        assert_eq!(doc.caption, "Presentation · legacy");
    }

    #[test]
    fn legacy_xls_cells_are_extracted() {
        let bytes = legacy_xls_bytes();
        let (_dir, path) = write_temp("xls", &bytes);
        let doc = preview(&path).expect("xls");
        assert!(doc.text.contains("## Sheet: Budget"), "{}", doc.text);
        assert!(doc.text.contains("Item\t3.5"), "{}", doc.text);
        assert!(doc.text.contains("Tea\t42"), "{}", doc.text);
        assert_eq!(doc.caption, "Spreadsheet · 1 sheet");
    }

    #[test]
    fn malformed_legacy_files_are_clean_errors() {
        let (_dir, path) = write_temp("doc", b"not a compound file");
        let (code, _) = preview(&path).expect_err("legacy");
        assert_eq!(code, ErrorCode::Invalid);
    }

    #[test]
    fn malformed_archives_are_clean_errors() {
        let (_dir, path) = write_temp("docx", b"not a zip at all");
        assert!(preview(&path).is_err());
        let (_dir, path) = write_temp("pptx", &build_zip(&[("other.txt", b"hi", 0)]));
        assert!(preview(&path).is_err());
    }
}
