//! 樣式：CSS 規則（class／type／id 選擇器）、`style` 屬性、顏色與數值。

/// 一條 CSS 規則。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CssRule {
    pub selectors: Vec<Selector>,
    pub decls: Vec<(String, String)>,
}

/// 簡單選擇器（複合選擇器只取最後一段，例如 `g .title` 視為 `.title`）。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selector {
    pub tag: Option<String>,
    pub class: Option<String>,
    pub id: Option<String>,
}

impl Selector {
    pub fn matches(&self, tag: &str, classes: &[&str], id: Option<&str>) -> bool {
        self.tag.as_deref().is_none_or(|t| t == "*" || t == tag)
            && self.class.as_deref().is_none_or(|c| classes.contains(&c))
            && self.id.as_deref().is_none_or(|i| Some(i) == id)
    }
}

/// 找下一個不在引號或括號內的目標字元。
fn find_top_level(s: &str, targets: &[char]) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth -= 1,
                _ if depth <= 0 && targets.contains(&c) => return Some(i),
                _ => {}
            },
        }
    }
    None
}

/// 找與 `open`（位於 `s[start]` 的 `{`）配對的 `}`。
fn matching_brace(s: &str, start: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for (i, c) in s[start..].char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' => quote = Some(c),
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(start + i);
                    }
                }
                _ => {}
            },
        }
    }
    None
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// 解析樣式表。`@import …;` 與 `@font-face {…}`、`@media {…}` 等 at-rule 一律略過。
pub(crate) fn parse_css(css: &str) -> Vec<CssRule> {
    let css = strip_comments(css);
    let mut rules = Vec::new();
    let mut rest = css.as_str();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if rest.starts_with('@') {
            // at-rule：以 `;` 結束（如 @import url('…;…');），或帶一個區塊。
            match find_top_level(rest, &[';', '{']) {
                Some(i) if rest[i..].starts_with(';') => rest = &rest[i + 1..],
                Some(i) => match matching_brace(rest, i) {
                    Some(end) => rest = &rest[end + 1..],
                    None => break,
                },
                None => break,
            }
            continue;
        }
        let Some(open) = find_top_level(rest, &['{']) else {
            break;
        };
        let Some(close) = matching_brace(rest, open) else {
            break;
        };
        let selectors = rest[..open]
            .split(',')
            .filter_map(parse_selector)
            .collect::<Vec<_>>();
        let decls = parse_decls(&rest[open + 1..close]);
        if !selectors.is_empty() && !decls.is_empty() {
            rules.push(CssRule { selectors, decls });
        }
        rest = &rest[close + 1..];
    }
    rules
}

fn parse_selector(raw: &str) -> Option<Selector> {
    let last = raw.split_whitespace().last()?;
    let last = last.rsplit(['>', '+', '~']).next()?;
    if last.is_empty() || last.contains(':') || last.contains('[') {
        return None;
    }
    let mut sel = Selector {
        tag: None,
        class: None,
        id: None,
    };
    let mut buf = String::new();
    let mut kind = 't';
    let flush = |kind: char, buf: &mut String, sel: &mut Selector| {
        if !buf.is_empty() {
            let v = std::mem::take(buf);
            match kind {
                '.' => sel.class = Some(v),
                '#' => sel.id = Some(v),
                _ => sel.tag = Some(v),
            }
        }
    };
    for c in last.chars() {
        if c == '.' || c == '#' {
            flush(kind, &mut buf, &mut sel);
            kind = c;
        } else {
            buf.push(c);
        }
    }
    flush(kind, &mut buf, &mut sel);
    Some(sel)
}

/// 解析宣告區塊（也用於 `style` 屬性）。
pub(crate) fn parse_decls(block: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = block;
    loop {
        let end = find_top_level(rest, &[';']).unwrap_or(rest.len());
        let decl = &rest[..end];
        if let Some(colon) = decl.find(':') {
            let key = decl[..colon].trim().to_ascii_lowercase();
            let value = decl[colon + 1..]
                .trim()
                .trim_end_matches("!important")
                .trim();
            if !key.is_empty() && !value.is_empty() {
                out.push((key, value.to_owned()));
            }
        }
        if end >= rest.len() {
            break;
        }
        rest = &rest[end + 1..];
    }
    out
}

/// 顏色值。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ColorVal {
    None,
    Rgb([u8; 3], f32),
    Url(String),
}

pub(crate) fn parse_color(raw: &str) -> Option<ColorVal> {
    let v = raw.trim();
    let lower = v.to_ascii_lowercase();
    if lower == "none" || lower == "transparent" {
        return Some(ColorVal::None);
    }
    if lower.starts_with("url(") {
        let inner = v[4..].split(')').next()?.trim().trim_matches(['\'', '"']);
        return Some(ColorVal::Url(inner.trim_start_matches('#').to_owned()));
    }
    if let Some(hex) = lower.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        let expand = |s: &str| -> Option<Vec<u8>> {
            s.chars()
                .map(|c| c.to_digit(16).map(|d| (d * 17) as u8))
                .collect()
        };
        let pairs = |s: &str| -> Option<Vec<u8>> {
            (0..s.len() / 2)
                .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
                .collect()
        };
        let bytes = match hex.len() {
            3 | 4 => expand(hex)?,
            6 | 8 => pairs(hex)?,
            _ => return None,
        };
        let alpha = bytes.get(3).map_or(1.0, |a| *a as f32 / 255.0);
        return Some(ColorVal::Rgb([bytes[0], bytes[1], bytes[2]], alpha));
    }
    if lower.starts_with("rgb") {
        let inner = v.split_once('(')?.1.split(')').next()?;
        let parts: Vec<&str> = inner
            .split([',', ' ', '/'])
            .filter(|s| !s.is_empty())
            .collect();
        let chan = |s: &str| -> Option<u8> {
            Some(match s.strip_suffix('%') {
                Some(p) => (p.parse::<f64>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8,
                None => s.parse::<f64>().ok()?.round().clamp(0.0, 255.0) as u8,
            })
        };
        let rgb = [
            chan(parts.first()?)?,
            chan(parts.get(1)?)?,
            chan(parts.get(2)?)?,
        ];
        let alpha = parts.get(3).and_then(|a| parse_fraction(a)).unwrap_or(1.0) as f32;
        return Some(ColorVal::Rgb(rgb, alpha));
    }
    named_color(&lower).map(|rgb| ColorVal::Rgb(rgb, 1.0))
}

fn named_color(name: &str) -> Option<[u8; 3]> {
    Some(match name {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "lime" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "orange" => [255, 165, 0],
        "gold" => [255, 215, 0],
        "gray" | "grey" => [128, 128, 128],
        "silver" => [192, 192, 192],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "brown" => [165, 42, 42],
        "navy" => [0, 0, 128],
        "purple" => [128, 0, 128],
        "pink" => [255, 192, 203],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "maroon" => [128, 0, 0],
        "teal" => [0, 128, 128],
        "olive" => [128, 128, 0],
        "beige" => [245, 245, 220],
        "ivory" => [255, 255, 240],
        "wheat" => [245, 222, 179],
        "tan" => [210, 180, 140],
        _ => return None,
    })
}

/// 數值（去掉 `px`、`pt` 等單位）。
pub(crate) fn parse_number(raw: &str) -> Option<f64> {
    let v = raw.trim();
    let end = v
        .char_indices()
        .find(|(i, c)| {
            !(c.is_ascii_digit()
                || *c == '.'
                || ((*c == '-' || *c == '+') && *i == 0)
                || *c == 'e'
                || *c == 'E')
        })
        .map_or(v.len(), |(i, _)| i);
    let n: f64 = v[..end].parse().ok()?;
    Some(if v[end..].trim() == "pt" {
        n * 4.0 / 3.0
    } else {
        n
    })
}

/// `0.5`、`50%` → 0.5。
pub(crate) fn parse_fraction(raw: &str) -> Option<f64> {
    let v = raw.trim();
    match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|n| n / 100.0),
        None => v.parse().ok(),
    }
}

/// `font-weight` → 數值。
pub(crate) fn parse_weight(raw: &str) -> u16 {
    match raw.trim() {
        "bold" | "bolder" => 700,
        "lighter" => 300,
        "normal" => 400,
        other => other.parse().unwrap_or(400),
    }
}

/// `font-family` 清單的第一個非泛用字型名。
pub(crate) fn first_family(raw: &str) -> Option<String> {
    raw.split(',')
        .map(|f| f.trim().trim_matches(['\'', '"']).trim())
        .find(|f| {
            !f.is_empty()
                && !matches!(
                    f.to_ascii_lowercase().as_str(),
                    "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui"
                )
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_with_semicolons_inside_url_is_skipped() {
        let rules = parse_css("@import url('fonts.css?family=A:wght@500;600;700');.t{fill:#fff}");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].selectors[0].class.as_deref(), Some("t"));
    }

    #[test]
    fn font_face_block_is_skipped() {
        let rules = parse_css("@font-face{font-family:X;src:url(a.woff)} text{font-size:10px}");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].selectors[0].tag.as_deref(), Some("text"));
    }

    #[test]
    fn non_ascii_hex_color_is_rejected_not_panicking() {
        assert_eq!(parse_color("#aé123"), None);
        assert_eq!(parse_color("#é"), None);
    }

    #[test]
    fn colors_parse() {
        assert_eq!(
            parse_color("#abc"),
            Some(ColorVal::Rgb([0xaa, 0xbb, 0xcc], 1.0))
        );
        assert_eq!(
            parse_color("rgba(10, 20, 30, 0.5)"),
            Some(ColorVal::Rgb([10, 20, 30], 0.5))
        );
        assert_eq!(parse_color("url(#g1)"), Some(ColorVal::Url("g1".into())));
        assert_eq!(parse_color("none"), Some(ColorVal::None));
        assert_eq!(
            parse_color("white"),
            Some(ColorVal::Rgb([255, 255, 255], 1.0))
        );
    }

    #[test]
    fn family_skips_generic_names() {
        assert_eq!(
            first_family("'Noto Sans TC', sans-serif").as_deref(),
            Some("Noto Sans TC")
        );
        assert_eq!(first_family("serif"), None);
    }
}
