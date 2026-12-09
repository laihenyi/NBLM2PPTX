//! `<text>`／`<tspan>` → [`TextItem`]。
//!
//! 換行規則：帶 `x`、`y` 屬性或非零 `dy` 的 `tspan` 開始新的一行；其他 `tspan` 只切換文字樣式。
//! `textPath`：記下參照路徑（場景座標），整段文字只有一行，起點設為 (0, 0)。
//! 空白依 SVG 預設（`xml:space="default"`）收合：換行與 Tab 視為空白，連續空白只留一個，行首行尾去除。

use crate::model::{Paint, TextAnchor, TextItem, TextLine, TextRunSpec};
use crate::parse::{Ctx, Doc, El, N, Props, local_geom};
use crate::path::{Affine, parse_transform};
use crate::style::{ColorVal, first_family, parse_color, parse_number, parse_weight};

/// 預設字級（CSS `medium`）。
const DEFAULT_FONT_SIZE: f64 = 16.0;

struct Builder {
    tf: Affine,
    lines: Vec<TextLine>,
    /// 目前這一行的起點（元素自身座標）。
    x: f64,
    y: f64,
    runs: Vec<TextRunSpec>,
    /// `textPath` 參照的路徑（場景座標）與它的 `text-anchor`。
    on_path: Option<Vec<crate::model::PathCmd>>,
    path_anchor: Option<TextAnchor>,
}

fn anchor_of(props: &Props) -> TextAnchor {
    match props.get("text-anchor").map(|a| a.trim()) {
        Some("middle") => TextAnchor::Middle,
        Some("end") => TextAnchor::End,
        _ => TextAnchor::Start,
    }
}

/// `textPath` 參照的路徑，套用文字的座標轉換與路徑自身的 `transform`。
fn path_of(doc: &Doc<'_>, text_path: &El, tf: &Affine) -> Option<Vec<crate::model::PathCmd>> {
    let target = doc
        .ids
        .get(text_path.href()?.trim().trim_start_matches('#'))?;
    let tf = match target.attr("transform").and_then(parse_transform) {
        Some(own) => tf.then(&own),
        None => *tf,
    };
    Some(tf.transform_cmds(&local_geom(target)?.cmds()))
}

impl Builder {
    fn flush(&mut self) {
        let mut runs = std::mem::take(&mut self.runs);
        if let Some(first) = runs.first_mut() {
            first.text = first.text.trim_start().to_owned();
        }
        if let Some(last) = runs.last_mut() {
            last.text = last.text.trim_end().to_owned();
        }
        runs.retain(|r| !r.text.is_empty());
        if runs.is_empty() {
            return;
        }
        let (x, y) = self.tf.apply(self.x, self.y);
        self.lines.push(TextLine { x, y, runs });
    }

    fn new_line(&mut self, x: f64, y: f64) {
        self.flush();
        self.x = x;
        self.y = y;
    }

    fn push(&mut self, run: TextRunSpec) {
        if let Some(prev) = self.runs.last_mut()
            && same_style(prev, &run)
        {
            // 跨元素邊界的連續空白也要收合。
            if prev.text.ends_with(' ') && run.text.starts_with(' ') {
                prev.text.push_str(&run.text[1..]);
            } else {
                prev.text.push_str(&run.text);
            }
            return;
        }
        self.runs.push(run);
    }
}

fn same_style(a: &TextRunSpec, b: &TextRunSpec) -> bool {
    a.family == b.family
        && a.weight == b.weight
        && a.size == b.size
        && a.fill == b.fill
        && a.letter_spacing == b.letter_spacing
}

fn collapse_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for c in raw.chars() {
        let c = if matches!(c, '\n' | '\r' | '\t') {
            ' '
        } else {
            c
        };
        if c == ' ' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out
}

/// 文字的填色：缺值為黑；漸層取第一個色標；`none` 回傳 `None`（不輸出）。
fn text_fill(doc: &Doc<'_>, props: &Props) -> Option<[u8; 3]> {
    match props.get("fill").and_then(|f| parse_color(f)) {
        None => Some([0, 0, 0]),
        Some(ColorVal::Rgb(rgb, _)) => Some(rgb),
        Some(ColorVal::None) => None,
        Some(ColorVal::Url(id)) => {
            match doc.gradient(&id, (0.0, 0.0, 1.0, 1.0), &Affine::IDENTITY, 1.0) {
                Some(Paint::Linear { stops, .. } | Paint::Radial { stops, .. }) => {
                    stops.first().map(|s| s.rgb).or(Some([0, 0, 0]))
                }
                _ => Some([0, 0, 0]),
            }
        }
    }
}

fn run_style(doc: &Doc<'_>, props: &Props, scale: f64, text: String) -> Option<TextRunSpec> {
    let fill = text_fill(doc, props)?;
    let size = props
        .get("font-size")
        .and_then(|s| parse_number(s))
        .filter(|s| *s > 0.0)
        .unwrap_or(DEFAULT_FONT_SIZE);
    let letter_spacing = props
        .get("letter-spacing")
        .and_then(|s| parse_number(s))
        .unwrap_or(0.0);
    Some(TextRunSpec {
        text,
        family: props.get("font-family").and_then(|f| first_family(f)),
        weight: props.get("font-weight").map_or(400, |w| parse_weight(w)),
        size: size * scale,
        fill,
        letter_spacing: letter_spacing * scale,
    })
}

fn first_num(el: &El, key: &str) -> Option<f64> {
    el.num(key)
}

fn hidden(props: &Props) -> bool {
    props.get("display").is_some_and(|d| d.trim() == "none")
        || props
            .get("visibility")
            .is_some_and(|v| matches!(v.trim(), "hidden" | "collapse"))
}

fn walk_children(doc: &Doc<'_>, el: &El, props: &Props, scale: f64, b: &mut Builder) {
    for node in &el.children {
        match node {
            N::Text(raw) => {
                let text = collapse_whitespace(raw);
                if !text.is_empty()
                    && let Some(run) = run_style(doc, props, scale, text)
                {
                    b.push(run);
                }
            }
            N::El(child) if child.name == "textPath" => {
                let child_props = doc.props(child, props);
                if hidden(&child_props) {
                    continue;
                }
                if b.on_path.is_none() {
                    b.on_path = path_of(doc, child, &b.tf);
                    b.path_anchor = Some(anchor_of(&child_props));
                }
                walk_children(doc, child, &child_props, scale, b);
            }
            N::El(child) if child.name == "tspan" => {
                let child_props = doc.props(child, props);
                if hidden(&child_props) {
                    continue;
                }
                let dy = first_num(child, "dy").unwrap_or(0.0);
                let starts_line =
                    child.attr("x").is_some() || child.attr("y").is_some() || dy != 0.0;
                if starts_line {
                    let x = first_num(child, "x").unwrap_or(b.x)
                        + first_num(child, "dx").unwrap_or(0.0);
                    let y = first_num(child, "y").unwrap_or(b.y) + dy;
                    b.new_line(x, y);
                }
                walk_children(doc, child, &child_props, scale, b);
            }
            N::El(_) => {}
        }
    }
}

/// 把一個 `<text>` 轉成 [`TextItem`]；沒有可見文字時回傳 `None`。`ctx.inherited` 是 `<text>` 自身的計算樣式。
pub(crate) fn build_text(doc: &Doc<'_>, el: &El, ctx: &Ctx) -> Option<TextItem> {
    let props = &ctx.inherited;
    let mut b = Builder {
        tf: ctx.tf,
        lines: Vec::new(),
        x: first_num(el, "x").unwrap_or(0.0) + first_num(el, "dx").unwrap_or(0.0),
        y: first_num(el, "y").unwrap_or(0.0) + first_num(el, "dy").unwrap_or(0.0),
        runs: Vec::new(),
        on_path: None,
        path_anchor: None,
    };
    walk_children(doc, el, props, ctx.tf.mean_scale(), &mut b);
    b.flush();
    if b.lines.is_empty() {
        return None;
    }
    let anchor = b.path_anchor.unwrap_or_else(|| anchor_of(props));
    let mut lines = b.lines;
    if b.on_path.is_some() {
        // 沿路徑的文字只有一行：把所有片段併成一行，起點設為 (0, 0)。
        let runs = lines.drain(..).flat_map(|l| l.runs).collect();
        lines.push(TextLine {
            x: 0.0,
            y: 0.0,
            runs,
        });
    }
    Some(TextItem {
        lines,
        anchor,
        rot_deg: if b.on_path.is_some() {
            0.0
        } else {
            // x 軸經 transform 後的方向即基線方向（斜切只動 y 軸，不影響）。
            ctx.tf.b.atan2(ctx.tf.a).to_degrees()
        },
        on_path: b.on_path,
    })
}
