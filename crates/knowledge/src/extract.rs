//! Text extraction for uploaded knowledge documents.

use std::io::{Cursor, Read, Write};
use std::process::{Command, Stdio};

use flate2::read::ZlibDecoder;

use crate::error::{KnowledgeError, Result};

/// Largest raw document accepted for extraction.
pub const MAX_EXTRACT_BYTES: usize = 32 * 1024 * 1024;

/// Extracts plain text from a supported MIME type.
pub fn extract_text(mime: &str, bytes: &[u8]) -> Result<String> {
    if bytes.len() > MAX_EXTRACT_BYTES {
        return Err(KnowledgeError::Extraction(format!(
            "file is larger than {MAX_EXTRACT_BYTES} bytes"
        )));
    }
    let mime = mime
        .split(';')
        .next()
        .unwrap_or(mime)
        .trim()
        .to_ascii_lowercase();
    let text = match mime.as_str() {
        "text/plain" | "text/markdown" => String::from_utf8_lossy(bytes).into_owned(),
        "text/html" => strip_markup(&String::from_utf8_lossy(bytes)),
        "application/pdf" => extract_pdf(bytes)?,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            extract_zip_xml(bytes, &["word/document.xml"])?
        }
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            extract_zip_xml(bytes, &["ppt/slides/"])?
        }
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => {
            extract_zip_xml(bytes, &["xl/sharedStrings.xml", "xl/worksheets/sheet"])?
        }
        other => {
            return Err(KnowledgeError::Extraction(format!(
                "unsupported MIME type {other}"
            )));
        }
    };
    if text.trim().is_empty() {
        return Err(KnowledgeError::Extraction(
            "no extractable text found".to_owned(),
        ));
    }
    Ok(text)
}

fn extract_zip_xml(bytes: &[u8], prefixes: &[&str]) -> Result<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| KnowledgeError::Extraction(err.to_string()))?;
    let mut output = String::new();
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|err| KnowledgeError::Extraction(err.to_string()))?;
        let name = file
            .name()
            .map_err(|err| KnowledgeError::Extraction(err.to_string()))?
            .into_owned();
        if prefixes.iter().any(|prefix| {
            if prefix.ends_with('/') {
                name.starts_with(prefix)
            } else {
                name == *prefix || (prefix.contains("sheet") && name.starts_with(prefix))
            }
        }) && name.ends_with(".xml")
        {
            let mut xml = String::new();
            file.read_to_string(&mut xml)
                .map_err(|err| KnowledgeError::Extraction(err.to_string()))?;
            let text = strip_markup(&xml);
            if !text.is_empty() {
                output.push_str(&text);
                output.push('\n');
            }
        }
    }
    Ok(output)
}

fn extract_pdf(bytes: &[u8]) -> Result<String> {
    if let Some(text) = extract_pdf_with_poppler(bytes) {
        return Ok(text);
    }
    extract_pdf_heuristic(bytes)
}

/// Uses Poppler's mature layout-preserving extractor when the worker image
/// ships `pdftotext`. The input is passed on stdin, so no temporary file or
/// shell is involved. Failure falls back to the bounded Rust parser.
fn extract_pdf_with_poppler(bytes: &[u8]) -> Option<String> {
    let mut child = Command::new("pdftotext")
        .args(["-layout", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes).ok()?;
    }
    let output = child.wait_with_output().ok()?;
    if !output.status.success() || output.stdout.len() > MAX_EXTRACT_BYTES * 2 {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    (!text.trim().is_empty()).then_some(text)
}

fn extract_pdf_heuristic(bytes: &[u8]) -> Result<String> {
    let raw = String::from_utf8_lossy(bytes);
    let mut output = String::new();
    let mut cursor = 0;
    while let Some(stream_start) = raw[cursor..].find("stream") {
        let start = cursor + stream_start + "stream".len();
        let start = start
            + raw[start..]
                .find('\n')
                .map(|offset| offset + 1)
                .unwrap_or(0);
        let Some(relative_end) = raw[start..].find("endstream") else {
            break;
        };
        let end = start + relative_end;
        let dictionary_start = raw[..cursor + stream_start].rfind("<<").unwrap_or(0);
        let compressed = raw[dictionary_start..cursor + stream_start].contains("/FlateDecode");
        let mut decoded = Vec::new();
        if compressed {
            let mut decoder = ZlibDecoder::new(&bytes[start..end]);
            let _ = decoder.read_to_end(&mut decoded);
        } else {
            decoded.extend_from_slice(&bytes[start..end]);
        }
        let content = String::from_utf8_lossy(&decoded);
        let text = pdf_strings(&content);
        if !text.is_empty() {
            output.push_str(&text);
            output.push('\n');
        }
        cursor = end + "endstream".len();
    }
    if output.trim().is_empty() {
        let text = pdf_strings(&raw);
        if !text.trim().is_empty() {
            output = text;
        }
    }
    Ok(output)
}

fn pdf_strings(content: &str) -> String {
    let bytes = content.as_bytes();
    let mut output = String::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'(' {
            index += 1;
            continue;
        }
        index += 1;
        let mut depth = 1usize;
        let mut raw = Vec::new();
        while index < bytes.len() && depth > 0 {
            match bytes[index] {
                b'(' => {
                    depth += 1;
                    raw.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth > 0 {
                        raw.push(b')');
                    }
                }
                b'\\' if index + 1 < bytes.len() => {
                    index += 1;
                    match bytes[index] {
                        b'n' => raw.push(b'\n'),
                        b'r' => raw.push(b'\r'),
                        b't' => raw.push(b'\t'),
                        b'(' | b')' | b'\\' => raw.push(bytes[index]),
                        digit @ b'0'..=b'7' => {
                            let mut value = u16::from(digit - b'0');
                            for _ in 0..2 {
                                if index + 1 < bytes.len()
                                    && (b'0'..=b'7').contains(&bytes[index + 1])
                                {
                                    index += 1;
                                    value = value * 8 + u16::from(bytes[index] - b'0');
                                } else {
                                    break;
                                }
                            }
                            raw.push((value & 0xff) as u8);
                        }
                        other => raw.push(other),
                    }
                }
                byte => raw.push(byte),
            }
            index += 1;
        }
        if !raw.is_empty() {
            output.push_str(&String::from_utf8_lossy(&raw));
            output.push(' ');
        }
    }
    output
}

fn strip_markup(input: &str) -> String {
    let mut output = String::new();
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !output.ends_with(char::is_whitespace) {
                    output.push(' ');
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => output.push(ch),
            _ => {}
        }
    }
    output
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_html_and_pdf_text_are_extracted() {
        assert_eq!(extract_text("text/plain", b"hello").unwrap(), "hello");
        assert_eq!(
            extract_text("text/html", b"<h1>Hello</h1><p>world &amp; more</p>").unwrap(),
            "Hello world & more"
        );
        let pdf = b"%PDF-1.4\nBT (Hello PDF) Tj ET\n";
        assert_eq!(
            extract_text("application/pdf", pdf).unwrap().trim(),
            "Hello PDF"
        );
    }

    #[test]
    fn docx_xml_is_extracted_from_the_zip() {
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut bytes);
            writer
                .start_file(
                    "word/document.xml",
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            std::io::Write::write_all(&mut writer, b"<w:p><w:t>Hello</w:t></w:p>").unwrap();
            writer.finish().unwrap();
        }
        let text = extract_text(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            bytes.get_ref(),
        )
        .unwrap();
        assert_eq!(text.trim(), "Hello");
    }
}
