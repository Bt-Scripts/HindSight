use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Script,
    Css,
    Html,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub line: usize,
    pub marker: &'static str,
}

pub fn lang_for(path: &Path) -> Option<Lang> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some(Lang::Rust),
        "ts" | "mts" | "cts" | "js" | "mjs" | "cjs" | "json" => Some(Lang::Script),
        "css" => Some(Lang::Css),
        "html" | "htm" => Some(Lang::Html),
        _ => None,
    }
}

pub fn scan(source: &str, lang: Lang) -> Vec<Finding> {
    let chars: Vec<char> = source.chars().collect();
    match lang {
        Lang::Html => scan_html(&chars),
        other => scan_code(&chars, other, 1),
    }
}

fn scan_html(chars: &[char]) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut line = 1;
    let mut i = 0;
    while i < chars.len() {
        if starts_with(chars, i, "<!--") {
            findings.push(Finding { line, marker: "<!--" });
            i += 4;
            continue;
        }
        if let Some((tag, lang)) = embedded_block(chars, i) {
            let open_end = find_from(chars, i, ">").map_or(chars.len(), |p| p + 1);
            let close_tag = format!("</{tag}");
            let close = find_ci(chars, open_end, &close_tag).unwrap_or(chars.len());
            line += count_newlines(&chars[i..open_end]);
            findings.extend(scan_code(&chars[open_end..close], lang, line));
            line += count_newlines(&chars[open_end..close]);
            i = close.max(open_end);
            if i == close && i < chars.len() {
                i += close_tag.len();
            }
            continue;
        }
        if chars[i] == '\n' {
            line += 1;
        }
        i += 1;
    }
    findings
}

fn embedded_block(chars: &[char], i: usize) -> Option<(&'static str, Lang)> {
    if starts_with_ci(chars, i, "<script") {
        return Some(("script", Lang::Script));
    }
    if starts_with_ci(chars, i, "<style") {
        return Some(("style", Lang::Css));
    }
    None
}

fn scan_code(chars: &[char], lang: Lang, first_line: usize) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut line = first_line;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            findings.push(Finding { line, marker: "/*" });
            i += 2;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') && lang != Lang::Css {
            findings.push(Finding { line, marker: "//" });
            i += 2;
            continue;
        }
        if lang == Lang::Rust {
            if let Some(end) = rust_raw_string_end(chars, i) {
                line += count_newlines(&chars[i..end]);
                i = end;
                continue;
            }
            if c == '\'' {
                i = rust_quote_end(chars, i);
                continue;
            }
        }
        if is_string_delimiter(c, lang) {
            let end = quoted_end(chars, i, c);
            line += count_newlines(&chars[i..end]);
            i = end;
            continue;
        }
        i += 1;
    }
    findings
}

fn is_string_delimiter(c: char, lang: Lang) -> bool {
    match lang {
        Lang::Rust => c == '"',
        Lang::Script => c == '"' || c == '\'' || c == '`',
        Lang::Css | Lang::Html => c == '"' || c == '\'',
    }
}

fn quoted_end(chars: &[char], start: usize, quote: char) -> usize {
    let mut i = start + 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            c if c == quote => return i + 1,
            _ => i += 1,
        }
    }
    chars.len()
}

fn rust_quote_end(chars: &[char], start: usize) -> usize {
    if chars.get(start + 1) == Some(&'\\') {
        let mut i = start + 2;
        while i < chars.len() && chars[i] != '\'' {
            i += 1;
        }
        return (i + 1).min(chars.len());
    }
    if chars.get(start + 2) == Some(&'\'') {
        return start + 3;
    }
    start + 1
}

fn rust_raw_string_end(chars: &[char], start: usize) -> Option<usize> {
    if start > 0 && is_ident_char(chars[start - 1]) {
        return None;
    }
    let mut i = start;
    if chars.get(i) == Some(&'b') {
        i += 1;
    }
    if chars.get(i) != Some(&'r') {
        return None;
    }
    i += 1;
    let mut hashes = 0;
    while chars.get(i) == Some(&'#') {
        hashes += 1;
        i += 1;
    }
    if chars.get(i) != Some(&'"') {
        return None;
    }
    i += 1;
    while i < chars.len() {
        if chars[i] == '"' && (0..hashes).all(|h| chars.get(i + 1 + h) == Some(&'#')) {
            return Some(i + 1 + hashes);
        }
        i += 1;
    }
    Some(chars.len())
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn count_newlines(chars: &[char]) -> usize {
    chars.iter().filter(|&&c| c == '\n').count()
}

fn starts_with(chars: &[char], at: usize, pattern: &str) -> bool {
    pattern
        .chars()
        .enumerate()
        .all(|(k, p)| chars.get(at + k) == Some(&p))
}

fn starts_with_ci(chars: &[char], at: usize, pattern: &str) -> bool {
    pattern
        .chars()
        .enumerate()
        .all(|(k, p)| chars.get(at + k).is_some_and(|c| c.eq_ignore_ascii_case(&p)))
}

fn find_from(chars: &[char], from: usize, pattern: &str) -> Option<usize> {
    (from..chars.len()).find(|&i| starts_with(chars, i, pattern))
}

fn find_ci(chars: &[char], from: usize, pattern: &str) -> Option<usize> {
    (from..chars.len()).find(|&i| starts_with_ci(chars, i, pattern))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn markers(source: &str, lang: Lang) -> Vec<(usize, &'static str)> {
        scan(source, lang)
            .into_iter()
            .map(|f| (f.line, f.marker))
            .collect()
    }

    #[test]
    fn finds_rust_line_and_block_comments() {
        let src = "fn a() {}\n// x\nfn b() {} /* y */\n/// doc\n//! inner\n";
        assert_eq!(
            markers(src, Lang::Rust),
            vec![(2, "//"), (3, "/*"), (4, "//"), (5, "//")]
        );
    }

    #[test]
    fn ignores_markers_inside_rust_strings() {
        let src = "let u = \"https://x.y/*z*/\";\nlet r = r#\"// not \"a\" comment\"#;\nlet b = b\"//\";\n";
        assert!(markers(src, Lang::Rust).is_empty());
    }

    #[test]
    fn rust_lifetimes_and_chars_do_not_confuse_scanner() {
        let src = "fn f<'a>(x: &'a str) -> char { let q = '\"'; let s = '/'; '\\'' }\n// c\n";
        assert_eq!(markers(src, Lang::Rust), vec![(2, "//")]);
    }

    #[test]
    fn finds_script_comments_but_not_strings() {
        let src = "const a = 'http://x';\nconst b = `//${a}`;\n/** doc */\nconst c = \"/*\"; // tail\n";
        assert_eq!(markers(src, Lang::Script), vec![(3, "/*"), (4, "//")]);
    }

    #[test]
    fn css_only_block_comments_count() {
        let src = "a { background: url(//x); }\n/* c */\n";
        assert_eq!(markers(src, Lang::Css), vec![(2, "/*")]);
    }

    #[test]
    fn html_comments_and_embedded_code() {
        let src = "<div title=\"a//b\">x</div>\n<!-- c -->\n<script>\nlet a = 1; // s\n</script>\n<style>\n/* k */\n</style>\n";
        assert_eq!(
            markers(src, Lang::Html),
            vec![(2, "<!--"), (4, "//"), (7, "/*")]
        );
    }

    #[test]
    fn clean_sources_have_no_findings() {
        assert!(markers("fn main() { let x = 1 / 2; }\n", Lang::Rust).is_empty());
        assert!(markers("const x = 4 / 2;\n", Lang::Script).is_empty());
    }

    #[test]
    fn lang_detection_by_extension() {
        assert_eq!(lang_for(Path::new("a/b.rs")), Some(Lang::Rust));
        assert_eq!(lang_for(Path::new("x.MJS")), Some(Lang::Script));
        assert_eq!(lang_for(Path::new("pi.html")), Some(Lang::Html));
        assert_eq!(lang_for(Path::new("Cargo.toml")), None);
    }
}
