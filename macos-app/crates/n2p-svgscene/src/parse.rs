//! SVG → Scene：建 DOM、清單外偵測、樣式繼承、形狀／圖片／漸層／裁切。

use std::collections::{BTreeSet, HashMap};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::model::{
    Clip, Effect, Geom, Item, Layer, Paint, PathCmd, Raster, RectF, Scene, SceneError, Shape, Stop,
    Stroke,
};
use crate::path::{Affine, cmds_bbox, ellipse_cmds, numbers, parse_path, parse_transform};
use crate::style::{
    ColorVal, CssRule, parse_color, parse_css, parse_decls, parse_fraction, parse_number,
};

// ── DOM ─────────────────────────────────────────────────────────────────────

#[derive(Debug)]
pub(crate) struct El {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<N>,
}

#[derive(Debug)]
pub(crate) enum N {
    El(El),
    Text(String),
}

impl El {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn href(&self) -> Option<&str> {
        self.attr("href").or_else(|| self.attr("xlink:href"))
    }

    pub fn elements(&self) -> impl Iterator<Item = &El> {
        self.children.iter().filter_map(|n| match n {
            N::El(e) => Some(e),
            N::Text(_) => None,
        })
    }

    pub fn num(&self, key: &str) -> Option<f64> {
        self.attr(key).and_then(|v| numbers(v).first().copied())
    }

    fn text_content(&self, out: &mut String) {
        for n in &self.children {
            match n {
                N::Text(t) => out.push_str(t),
                N::El(e) => e.text_content(out),
            }
        }
    }
}

fn xml_err(e: impl std::fmt::Display) -> SceneError {
    SceneError::Xml(e.to_string())
}

fn start_el(start: &BytesStart<'_>) -> Result<El, SceneError> {
    let raw = start.name();
    let name = raw.as_ref();
    let name = name.strip_prefix("svg:").unwrap_or(name).to_owned();
    let mut attrs = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(xml_err)?;
        let key = attr.key.as_ref().to_owned();
        let value = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(xml_err)?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(El {
        name,
        attrs,
        children: Vec::new(),
    })
}

fn push(stack: &mut [El], node: N) {
    if let Some(parent) = stack.last_mut() {
        if let (N::Text(new), Some(N::Text(prev))) = (&node, parent.children.last_mut()) {
            prev.push_str(new);
            return;
        }
        parent.children.push(node);
    }
}

fn build_dom(svg: &str) -> Result<El, SceneError> {
    let mut reader = Reader::from_str(svg);
    let cfg = reader.config_mut();
    cfg.trim_text_start = false;
    cfg.trim_text_end = false;
    cfg.check_end_names = true;
    let mut stack: Vec<El> = Vec::new();
    let mut root = None;
    loop {
        match reader.read_event().map_err(xml_err)? {
            Event::Start(s) => stack.push(start_el(&s)?),
            Event::Empty(s) => {
                let el = start_el(&s)?;
                if stack.is_empty() {
                    root.get_or_insert(el);
                } else {
                    push(&mut stack, N::El(el));
                }
            }
            Event::End(_) => {
                let el = stack.pop().ok_or_else(|| xml_err("結束標籤多於開始標籤"))?;
                if stack.is_empty() {
                    root.get_or_insert(el);
                } else {
                    push(&mut stack, N::El(el));
                }
            }
            Event::Text(t) => {
                let raw = t.into_inner();
                let text = quick_xml::escape::unescape(raw.as_ref())
                    .map_err(xml_err)?
                    .into_owned();
                push(&mut stack, N::Text(text));
            }
            Event::CData(t) => push(&mut stack, N::Text(t.into_inner().into_owned())),
            Event::GeneralRef(r) => {
                let text = match r.resolve_char_ref().map_err(xml_err)? {
                    Some(ch) => ch.to_string(),
                    None => match r.into_inner().as_ref() {
                        "lt" => "<".into(),
                        "gt" => ">".into(),
                        "amp" => "&".into(),
                        "quot" => "\"".into(),
                        "apos" => "'".into(),
                        _ => String::new(),
                    },
                };
                push(&mut stack, N::Text(text));
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let root = root.ok_or_else(|| xml_err("沒有根元素"))?;
    if root.name != "svg" {
        return Err(SceneError::Invalid(format!(
            "根元素是 <{}>，不是 <svg>",
            root.name
        )));
    }
    Ok(root)
}

// ── 支援清單 ─────────────────────────────────────────────────────────────────

const SUPPORTED: &[&str] = &[
    "svg",
    "g",
    "defs",
    "style",
    "image",
    "rect",
    "path",
    "line",
    "polyline",
    "polygon",
    "ellipse",
    "circle",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "filter",
    "text",
    "tspan",
    "textPath",
    "use",
    "title",
    "desc",
    "metadata",
];

/// 不檢查內容的元素（濾鏡內任何 fe*、說明文字）。
const OPAQUE: &[&str] = &["filter", "title", "desc", "metadata", "style"];

fn collect_unsupported(el: &El, out: &mut BTreeSet<String>) {
    if !SUPPORTED.contains(&el.name.as_str()) {
        out.insert(el.name.clone());
        return;
    }
    if OPAQUE.contains(&el.name.as_str()) {
        return;
    }
    if el.name == "image"
        && !el
            .href()
            .is_some_and(|h| h.trim_start().starts_with("data:image/"))
    {
        out.insert("image（外部連結）".into());
    }
    for child in el.elements() {
        collect_unsupported(child, out);
    }
}

// ── 樣式 ────────────────────────────────────────────────────────────────────

pub(crate) type Props = HashMap<String, String>;

const PRESENTATION: &[&str] = &[
    "fill",
    "fill-opacity",
    "stroke",
    "stroke-opacity",
    "stroke-width",
    "opacity",
    "font-family",
    "font-size",
    "font-weight",
    "letter-spacing",
    "text-anchor",
    "display",
    "visibility",
    "stop-color",
    "stop-opacity",
    "clip-path",
    "filter",
];

const INHERITED: &[&str] = &[
    "fill",
    "fill-opacity",
    "stroke",
    "stroke-opacity",
    "stroke-width",
    "font-family",
    "font-size",
    "font-weight",
    "letter-spacing",
    "text-anchor",
    "visibility",
];

pub(crate) struct Doc<'a> {
    pub ids: HashMap<&'a str, &'a El>,
    pub css: Vec<CssRule>,
}

impl<'a> Doc<'a> {
    fn new(root: &'a El) -> Self {
        let mut ids = HashMap::new();
        let mut css_text = String::new();
        fn visit<'a>(el: &'a El, ids: &mut HashMap<&'a str, &'a El>, css: &mut String) {
            if let Some(id) = el.attr("id") {
                ids.entry(id).or_insert(el);
            }
            if el.name == "style" {
                el.text_content(css);
                css.push('\n');
            }
            for c in el.elements() {
                visit(c, ids, css);
            }
        }
        visit(root, &mut ids, &mut css_text);
        Doc {
            ids,
            css: parse_css(&css_text),
        }
    }

    /// 元素的計算樣式：繼承值 < 呈現屬性 < CSS 規則 < `style` 屬性。
    pub fn props(&self, el: &El, inherited: &Props) -> Props {
        let mut p: Props = inherited
            .iter()
            .filter(|(k, _)| INHERITED.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (k, v) in &el.attrs {
            if PRESENTATION.contains(&k.as_str()) {
                p.insert(k.clone(), v.clone());
            }
        }
        let classes: Vec<&str> = el
            .attr("class")
            .map_or_else(Vec::new, |c| c.split_whitespace().collect());
        let id = el.attr("id");
        for rule in &self.css {
            if rule
                .selectors
                .iter()
                .any(|s| s.matches(&el.name, &classes, id))
            {
                for (k, v) in &rule.decls {
                    p.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(style) = el.attr("style") {
            for (k, v) in parse_decls(style) {
                p.insert(k, v);
            }
        }
        p
    }

    fn el(&self, id: &str) -> Option<&'a El> {
        self.ids.get(id.trim_start_matches('#')).copied()
    }

    /// 沿 `href` 繼承鏈找屬性（漸層可從另一個漸層繼承屬性，最多 5 層）。
    fn attr_chain(&self, start: &'a El, key: &str) -> Option<&'a str> {
        let mut cur = start;
        for _ in 0..5 {
            if let Some(v) = cur.attr(key) {
                return Some(v);
            }
            cur = cur.href().and_then(|h| self.el(h))?;
        }
        None
    }

    /// 漸層的色標，沿 `href` 繼承（最多 5 層）。
    fn stops(&self, grad: &El, alpha_mult: f32) -> Vec<Stop> {
        let mut cur = grad;
        for _ in 0..5 {
            let stops: Vec<Stop> = cur
                .elements()
                .filter(|e| e.name == "stop")
                .map(|s| {
                    let p = self.props(s, &Props::new());
                    let (rgb, a) = match p.get("stop-color").and_then(|c| parse_color(c)) {
                        Some(ColorVal::Rgb(rgb, a)) => (rgb, a),
                        _ => ([0, 0, 0], 1.0),
                    };
                    let op = p
                        .get("stop-opacity")
                        .and_then(|o| parse_fraction(o))
                        .unwrap_or(1.0) as f32;
                    Stop {
                        offset: s
                            .attr("offset")
                            .and_then(parse_fraction)
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0) as f32,
                        rgb,
                        alpha: (a * op * alpha_mult).clamp(0.0, 1.0),
                    }
                })
                .collect();
            if !stops.is_empty() {
                return stops;
            }
            match cur.href().and_then(|h| self.el(h)) {
                Some(next) => cur = next,
                None => break,
            }
        }
        Vec::new()
    }

    /// 解析 `url(#id)` 指向的漸層；`bbox` 是元素在自身使用者座標的外框。
    pub fn gradient(
        &self,
        id: &str,
        bbox: (f64, f64, f64, f64),
        tf: &Affine,
        alpha_mult: f32,
    ) -> Option<Paint> {
        let g = self.el(id)?;
        let stops = self.stops(g, alpha_mult);
        if stops.is_empty() {
            return None;
        }
        let attr_chain = |key: &str| self.attr_chain(g, key);
        let user_space = attr_chain("gradientUnits") == Some("userSpaceOnUse");
        let gt = attr_chain("gradientTransform")
            .and_then(parse_transform)
            .unwrap_or(Affine::IDENTITY);
        let (bx, by, bw, bh) = bbox;
        let val = |key: &str, default: f64| -> f64 {
            match attr_chain(key) {
                Some(v) if user_space => parse_number(v).unwrap_or(default),
                Some(v) => parse_fraction(v).unwrap_or(default),
                None => default,
            }
        };
        let map = |x: f64, y: f64| -> (f64, f64) {
            let (x, y) = gt.apply(x, y);
            let (x, y) = if user_space {
                (x, y)
            } else {
                (bx + x * bw, by + y * bh)
            };
            tf.apply(x, y)
        };
        match g.name.as_str() {
            "linearGradient" => {
                let (x1, y1) = map(val("x1", 0.0), val("y1", 0.0));
                let (x2, y2) = map(val("x2", 1.0), val("y2", 0.0));
                Some(Paint::Linear {
                    stops,
                    x1,
                    y1,
                    x2,
                    y2,
                })
            }
            "radialGradient" => {
                let (cx, cy) = map(val("cx", 0.5), val("cy", 0.5));
                let r = val("r", 0.5);
                let r = if user_space { r } else { r * (bw + bh) / 2.0 };
                Some(Paint::Radial {
                    stops,
                    cx,
                    cy,
                    r: r * tf.mean_scale() * gt.mean_scale(),
                })
            }
            _ => None,
        }
    }

    /// 解析顏色值為 Paint（漸層需 bbox）。
    pub fn paint(
        &self,
        value: Option<&String>,
        default_black: bool,
        alpha_mult: f32,
        bbox: (f64, f64, f64, f64),
        tf: &Affine,
    ) -> Paint {
        let parsed = value.and_then(|v| parse_color(v));
        match parsed {
            Some(ColorVal::Rgb(rgb, a)) => Paint::Solid {
                rgb,
                alpha: (a * alpha_mult).clamp(0.0, 1.0),
            },
            Some(ColorVal::Url(id)) => self
                .gradient(&id, bbox, tf, alpha_mult)
                .unwrap_or(Paint::None),
            Some(ColorVal::None) => Paint::None,
            None if default_black && value.is_none() => Paint::Solid {
                rgb: [0, 0, 0],
                alpha: alpha_mult.clamp(0.0, 1.0),
            },
            None => Paint::None,
        }
    }

    /// 裁切路徑（`clip-path="url(#id)"`），以參照元素的座標轉換。
    fn clip(&self, value: &str, tf: &Affine) -> Option<Clip> {
        let id = match parse_color(value)? {
            ColorVal::Url(id) => id,
            _ => return None,
        };
        let cp = self.el(&id)?;
        let tf = match cp.attr("transform").and_then(parse_transform) {
            Some(own) => tf.then(&own),
            None => *tf,
        };
        let shape = cp
            .elements()
            .find(|e| GEOMETRY.contains(&e.name.as_str()))?;
        let shape_tf = match shape.attr("transform").and_then(parse_transform) {
            Some(own) => tf.then(&own),
            None => tf,
        };
        match local_geom(shape)? {
            LocalGeom::Rect { rect, rx } if shape_tf.is_axis_aligned() => {
                let r = map_rect(&rect, &shape_tf);
                Some(Clip::Rect {
                    rect: r,
                    rx: rx * shape_tf.a.abs(),
                })
            }
            other => Some(Clip::Path(shape_tf.transform_cmds(&other.cmds()))),
        }
    }

    /// 濾鏡效果（`filter="url(#id)"`），位移與模糊依 `tf` 換到場景座標。
    ///
    /// - 含 `feDropShadow`：陰影（取第一個）。
    /// - 含 `feGaussianBlur` 與 `feOffset`：陰影（模糊＋位移＋`feFlood` 色）。
    /// - 含 `feGaussianBlur` 與 `feMerge`、沒有 `feOffset`：柔光，半徑 = 2 × `stdDeviation`。
    /// - 其他：`None`。
    fn effect(&self, value: &str, tf: &Affine) -> Option<Effect> {
        let id = match parse_color(value)? {
            ColorVal::Url(id) => id,
            _ => return None,
        };
        let filter = self.el(&id).filter(|f| f.name == "filter")?;
        let prim = |name: &str| filter.elements().find(|e| e.name == name);
        let flood = |el: Option<&El>| {
            let rgb = match el.and_then(|e| e.attr("flood-color")).and_then(parse_color) {
                Some(ColorVal::Rgb(rgb, _)) => rgb,
                _ => [0, 0, 0],
            };
            let alpha = el
                .and_then(|e| e.attr("flood-opacity"))
                .and_then(parse_fraction)
                .unwrap_or(1.0)
                .clamp(0.0, 1.0) as f32;
            (rgb, alpha)
        };
        let shadow = |dx: f64, dy: f64, std: f64, (rgb, alpha): ([u8; 3], f32)| {
            let (dx, dy) = (tf.a * dx + tf.c * dy, tf.b * dx + tf.d * dy);
            Effect::Shadow {
                dx,
                dy,
                blur: std * tf.mean_scale(),
                rgb,
                alpha,
            }
        };
        if let Some(ds) = prim("feDropShadow") {
            // SVG 預設：dx = dy = stdDeviation = 2。
            return Some(shadow(
                ds.num("dx").unwrap_or(2.0),
                ds.num("dy").unwrap_or(2.0),
                ds.num("stdDeviation").unwrap_or(2.0),
                flood(Some(ds)),
            ));
        }
        let blur = prim("feGaussianBlur")?;
        let std = blur.num("stdDeviation").unwrap_or(0.0);
        let color = flood(prim("feFlood"));
        if let Some(off) = prim("feOffset") {
            return Some(shadow(
                off.num("dx").unwrap_or(0.0),
                off.num("dy").unwrap_or(0.0),
                std,
                color,
            ));
        }
        prim("feMerge")?;
        Some(Effect::Glow {
            radius: std * 2.0 * tf.mean_scale(),
            rgb: color.0,
            alpha: color.1,
        })
    }
}

// ── 幾何 ────────────────────────────────────────────────────────────────────

const GEOMETRY: &[&str] = &[
    "rect", "path", "line", "polyline", "polygon", "ellipse", "circle",
];

pub(crate) enum LocalGeom {
    Rect { rect: RectF, rx: f64 },
    Path(Vec<PathCmd>),
    Line(f64, f64, f64, f64),
}

impl LocalGeom {
    pub fn cmds(&self) -> Vec<PathCmd> {
        match self {
            LocalGeom::Rect { rect, rx } if *rx > 0.0 => rounded_rect_cmds(rect, *rx),
            LocalGeom::Rect { rect, .. } => vec![
                PathCmd::MoveTo(rect.x, rect.y),
                PathCmd::LineTo(rect.right(), rect.y),
                PathCmd::LineTo(rect.right(), rect.bottom()),
                PathCmd::LineTo(rect.x, rect.bottom()),
                PathCmd::Close,
            ],
            LocalGeom::Path(c) => c.clone(),
            LocalGeom::Line(x1, y1, x2, y2) => {
                vec![PathCmd::MoveTo(*x1, *y1), PathCmd::LineTo(*x2, *y2)]
            }
        }
    }

    fn bbox(&self) -> (f64, f64, f64, f64) {
        match self {
            LocalGeom::Rect { rect, .. } => (rect.x, rect.y, rect.w, rect.h),
            other => cmds_bbox(&other.cmds()).unwrap_or((0.0, 0.0, 0.0, 0.0)),
        }
    }
}

fn rounded_rect_cmds(r: &RectF, rx: f64) -> Vec<PathCmd> {
    let rx = rx.min(r.w / 2.0).min(r.h / 2.0);
    let mut out = vec![
        PathCmd::MoveTo(r.x + rx, r.y),
        PathCmd::LineTo(r.right() - rx, r.y),
    ];
    crate::path::arc_to_cubics(
        r.right() - rx,
        r.y,
        rx,
        rx,
        0.0,
        false,
        true,
        r.right(),
        r.y + rx,
        &mut out,
    );
    out.push(PathCmd::LineTo(r.right(), r.bottom() - rx));
    crate::path::arc_to_cubics(
        r.right(),
        r.bottom() - rx,
        rx,
        rx,
        0.0,
        false,
        true,
        r.right() - rx,
        r.bottom(),
        &mut out,
    );
    out.push(PathCmd::LineTo(r.x + rx, r.bottom()));
    crate::path::arc_to_cubics(
        r.x + rx,
        r.bottom(),
        rx,
        rx,
        0.0,
        false,
        true,
        r.x,
        r.bottom() - rx,
        &mut out,
    );
    out.push(PathCmd::LineTo(r.x, r.y + rx));
    crate::path::arc_to_cubics(
        r.x,
        r.y + rx,
        rx,
        rx,
        0.0,
        false,
        true,
        r.x + rx,
        r.y,
        &mut out,
    );
    out.push(PathCmd::Close);
    out
}

fn points_cmds(raw: &str, close: bool) -> Option<Vec<PathCmd>> {
    let n = numbers(raw);
    if n.len() < 4 {
        return None;
    }
    let mut out = vec![PathCmd::MoveTo(n[0], n[1])];
    out.extend(n[2..].chunks_exact(2).map(|p| PathCmd::LineTo(p[0], p[1])));
    if close {
        out.push(PathCmd::Close);
    }
    Some(out)
}

pub(crate) fn local_geom(el: &El) -> Option<LocalGeom> {
    let n = |k: &str| el.num(k).unwrap_or(0.0);
    match el.name.as_str() {
        "rect" => {
            let (w, h) = (n("width"), n("height"));
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let rx = el
                .num("rx")
                .or_else(|| el.num("ry"))
                .unwrap_or(0.0)
                .max(0.0);
            Some(LocalGeom::Rect {
                rect: RectF {
                    x: n("x"),
                    y: n("y"),
                    w,
                    h,
                },
                rx,
            })
        }
        "path" => parse_path(el.attr("d")?)
            .filter(|c| !c.is_empty())
            .map(LocalGeom::Path),
        "line" => Some(LocalGeom::Line(n("x1"), n("y1"), n("x2"), n("y2"))),
        "polyline" => points_cmds(el.attr("points")?, false).map(LocalGeom::Path),
        "polygon" => points_cmds(el.attr("points")?, true).map(LocalGeom::Path),
        "ellipse" => {
            let (rx, ry) = (n("rx"), n("ry"));
            (rx > 0.0 && ry > 0.0).then(|| LocalGeom::Path(ellipse_cmds(n("cx"), n("cy"), rx, ry)))
        }
        "circle" => {
            let r = n("r");
            (r > 0.0).then(|| LocalGeom::Path(ellipse_cmds(n("cx"), n("cy"), r, r)))
        }
        _ => None,
    }
}

/// 只有平移縮放時的矩形轉換（處理負縮放）。
fn map_rect(r: &RectF, tf: &Affine) -> RectF {
    let (x0, y0) = tf.apply(r.x, r.y);
    let (x1, y1) = tf.apply(r.right(), r.bottom());
    RectF {
        x: x0.min(x1),
        y: y0.min(y1),
        w: (x1 - x0).abs(),
        h: (y1 - y0).abs(),
    }
}

/// 任意轉換後的外框。
fn map_bbox(r: &RectF, tf: &Affine) -> RectF {
    let pts = [
        tf.apply(r.x, r.y),
        tf.apply(r.right(), r.y),
        tf.apply(r.x, r.bottom()),
        tf.apply(r.right(), r.bottom()),
    ];
    let x0 = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let y0 = pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let x1 = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let y1 = pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    RectF {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

// ── 走訪 ────────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub(crate) struct Ctx {
    pub tf: Affine,
    pub opacity: f32,
    pub clip: Option<Clip>,
    /// 最近一個認得的濾鏡效果（群組的濾鏡套到子元素）。
    pub effect: Option<Effect>,
    pub inherited: Props,
    /// 正在展開的 `use` 目標 id，用來偵測循環引用。
    pub uses: Vec<String>,
}

/// `use` 巢狀展開的上限。
const MAX_USE_DEPTH: usize = 16;

fn opacity_of(p: &Props, key: &str) -> f32 {
    p.get(key)
        .and_then(|v| parse_fraction(v))
        .unwrap_or(1.0)
        .clamp(0.0, 1.0) as f32
}

fn walk(doc: &Doc<'_>, el: &El, ctx: &Ctx, out: &mut Vec<Item>) -> Result<(), SceneError> {
    let props = doc.props(el, &ctx.inherited);
    if props.get("display").is_some_and(|d| d.trim() == "none")
        || props
            .get("visibility")
            .is_some_and(|v| matches!(v.trim(), "hidden" | "collapse"))
    {
        return Ok(());
    }
    let tf = match el.attr("transform") {
        Some(t) => ctx.tf.then(
            &parse_transform(t).ok_or_else(|| SceneError::Invalid(format!("transform：{t}")))?,
        ),
        None => ctx.tf,
    };
    let opacity = ctx.opacity * opacity_of(&props, "opacity");
    let clip = match props.get("clip-path") {
        Some(v) if v.trim() != "none" => doc.clip(v, &tf).or_else(|| ctx.clip.clone()),
        _ => ctx.clip.clone(),
    };
    let effect = props
        .get("filter")
        .and_then(|v| doc.effect(v, &tf))
        .or(ctx.effect);
    let here = Ctx {
        tf,
        opacity,
        clip,
        effect,
        inherited: props,
        uses: ctx.uses.clone(),
    };
    match el.name.as_str() {
        "g" | "svg" => {
            for child in el.elements() {
                walk(doc, child, &here, out)?;
            }
        }
        "use" => expand_use(doc, el, here, out)?,
        "image" => out.extend(raster(el, &here).map(Item::Raster)),
        "text" => out.extend(crate::text::build_text(doc, el, &here).map(Item::Text)),
        name if GEOMETRY.contains(&name) => out.extend(shape(doc, el, &here).map(Item::Shape)),
        _ => {}
    }
    Ok(())
}

/// 展開 `<use>`：等同一個 `<g>`（帶 `use` 的樣式與 `transform`，再位移 `x`、`y`）包住參照元素的副本。
fn expand_use(
    doc: &Doc<'_>,
    el: &El,
    mut here: Ctx,
    out: &mut Vec<Item>,
) -> Result<(), SceneError> {
    let Some(href) = el.href() else {
        return Ok(());
    };
    let id = href.trim().trim_start_matches('#').to_owned();
    if here.uses.contains(&id) || here.uses.len() >= MAX_USE_DEPTH {
        return Err(SceneError::Invalid(format!("use 循環引用：#{id}")));
    }
    let Some(target) = doc.el(&id) else {
        return Ok(());
    };
    let (x, y) = (el.num("x").unwrap_or(0.0), el.num("y").unwrap_or(0.0));
    here.tf = here.tf.then(&Affine {
        e: x,
        f: y,
        ..Affine::IDENTITY
    });
    here.uses.push(id);
    walk(doc, target, &here, out)
}

fn shape(doc: &Doc<'_>, el: &El, ctx: &Ctx) -> Option<Shape> {
    let local = local_geom(el)?;
    let bbox = local.bbox();
    let p = &ctx.inherited;
    let fill_alpha = opacity_of(p, "fill-opacity") * ctx.opacity;
    let fill = if matches!(local, LocalGeom::Line(..)) {
        Paint::None
    } else {
        doc.paint(p.get("fill"), true, fill_alpha, bbox, &ctx.tf)
    };
    let stroke = match p.get("stroke").and_then(|s| parse_color(s)) {
        Some(ColorVal::Rgb(rgb, a)) => Some((rgb, a)),
        Some(ColorVal::Url(id)) => match doc.gradient(&id, bbox, &ctx.tf, 1.0) {
            Some(Paint::Linear { stops, .. } | Paint::Radial { stops, .. }) => {
                stops.first().map(|s| (s.rgb, s.alpha))
            }
            _ => None,
        },
        _ => None,
    }
    .map(|(rgb, a)| Stroke {
        rgb,
        alpha: (a * opacity_of(p, "stroke-opacity") * ctx.opacity).clamp(0.0, 1.0),
        width: p
            .get("stroke-width")
            .and_then(|w| parse_number(w))
            .unwrap_or(1.0)
            * ctx.tf.mean_scale(),
    });
    let geom = match local {
        LocalGeom::Rect { rect, rx } if ctx.tf.is_axis_aligned() => Geom::Rect {
            rect: map_rect(&rect, &ctx.tf),
            rx: rx * ctx.tf.a.abs(),
        },
        LocalGeom::Line(x1, y1, x2, y2) => {
            let (x1, y1) = ctx.tf.apply(x1, y1);
            let (x2, y2) = ctx.tf.apply(x2, y2);
            Geom::Line { x1, y1, x2, y2 }
        }
        other => Geom::Path(ctx.tf.transform_cmds(&other.cmds())),
    };
    if matches!(fill, Paint::None) && stroke.is_none() {
        return None;
    }
    Some(Shape {
        geom,
        fill,
        stroke,
        opacity: ctx.opacity,
        effect: ctx.effect,
    })
}

fn raster(el: &El, ctx: &Ctx) -> Option<Raster> {
    let href = el.href()?.trim();
    let rest = href.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mut meta_parts = meta.split(';');
    let mime = meta_parts.next()?.trim().to_ascii_lowercase();
    if !meta_parts.any(|m| m.trim() == "base64") || !mime.starts_with("image/") {
        return None;
    }
    let n = |k: &str| el.num(k).unwrap_or(0.0);
    let local = RectF {
        x: n("x"),
        y: n("y"),
        w: n("width"),
        h: n("height"),
    };
    if local.w <= 0.0 || local.h <= 0.0 {
        return None;
    }
    let rect = if ctx.tf.is_axis_aligned() {
        map_rect(&local, &ctx.tf)
    } else {
        map_bbox(&local, &ctx.tf)
    };
    Some(Raster {
        mime,
        data_b64: data.to_owned(),
        rect,
        clip: ctx.clip.clone(),
        opacity: ctx.opacity,
    })
}

// ── 入口 ────────────────────────────────────────────────────────────────────

/// 把 SVG 解析成 Scene。含清單外元素時回傳 [`SceneError::Unsupported`]。
pub fn parse(svg: &str) -> Result<Scene, SceneError> {
    let root = build_dom(svg)?;
    let mut unsupported = BTreeSet::new();
    collect_unsupported(&root, &mut unsupported);
    if !unsupported.is_empty() {
        return Err(SceneError::Unsupported(unsupported.into_iter().collect()));
    }

    let view_box = match root.attr("viewBox").map(numbers) {
        Some(v) if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 => (v[0], v[1], v[2], v[3]),
        _ => match (root.num("width"), root.num("height")) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => (0.0, 0.0, w, h),
            _ => return Err(SceneError::Invalid("缺少 viewBox 與 width／height".into())),
        },
    };

    let doc = Doc::new(&root);
    let root_props = doc.props(&root, &Props::new());
    let base = Ctx {
        tf: Affine::IDENTITY,
        opacity: opacity_of(&root_props, "opacity"),
        clip: None,
        effect: None,
        inherited: root_props,
        uses: Vec::new(),
    };

    let mut layers: Vec<Layer> = Vec::new();
    // 上一個圖層是否為散落形狀合成的層（相鄰的散落形狀併在一起）。
    let mut scattered_open = false;
    for (index, child) in root.elements().enumerate() {
        match child.name.as_str() {
            "defs" | "style" | "clipPath" | "linearGradient" | "radialGradient" | "filter"
            | "title" | "desc" | "metadata" => continue,
            _ => {}
        }
        let mut items = Vec::new();
        walk(&doc, child, &base, &mut items)?;
        match child.name.as_str() {
            "g" => {
                let id = child
                    .attr("id")
                    .map_or_else(|| format!("g{index}"), str::to_owned);
                layers.push(Layer { id, items });
                scattered_open = false;
            }
            // 頂層的 `use` 通常引用一個物件群組：自成一層，沿用被引用的 id。
            "use" => {
                if items.is_empty() {
                    continue;
                }
                let target = child
                    .href()
                    .and_then(|h| h.strip_prefix('#'))
                    .map_or_else(|| format!("use{index}"), str::to_owned);
                layers.push(Layer {
                    id: unique_id(&layers, target),
                    items,
                });
                scattered_open = false;
            }
            _ => {
                if items.is_empty() {
                    continue;
                }
                if scattered_open && let Some(last) = layers.last_mut() {
                    last.items.extend(items);
                } else {
                    layers.push(Layer {
                        id: unique_id(&layers, format!("root{index}")),
                        items,
                    });
                    scattered_open = true;
                }
            }
        }
    }
    Ok(Scene { view_box, layers })
}

/// 圖層 id 重複時加上 `-2`、`-3`……
fn unique_id(layers: &[Layer], id: String) -> String {
    if !layers.iter().any(|l| l.id == id) {
        return id;
    }
    (2..)
        .map(|n| format!("{id}-{n}"))
        .find(|candidate| !layers.iter().any(|l| &l.id == candidate))
        .expect("無窮序列必有未使用的 id")
}
