//! 路徑資料解析（`M L H V C S Q T A Z`）、弧線轉三次貝茲、仿射轉換。

use std::f64::consts::{FRAC_PI_2, PI};

use crate::model::PathCmd;

/// 2D 仿射矩陣：`(x, y) → (a·x + c·y + e, b·x + d·y + f)`。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    pub const IDENTITY: Affine = Affine {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (
            self.a * x + self.c * y + self.e,
            self.b * x + self.d * y + self.f,
        )
    }

    /// `self ∘ other`：先套 `other`，再套 `self`。
    pub fn then(&self, other: &Affine) -> Affine {
        Affine {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }

    /// 是否只有平移與縮放（無旋轉、無傾斜）。
    pub fn is_axis_aligned(&self) -> bool {
        self.b.abs() < 1e-9 && self.c.abs() < 1e-9
    }

    /// 平均縮放倍率（用於字級、線寬）。
    pub fn mean_scale(&self) -> f64 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }

    pub fn transform_cmds(&self, cmds: &[PathCmd]) -> Vec<PathCmd> {
        cmds.iter()
            .map(|c| match *c {
                PathCmd::MoveTo(x, y) => {
                    let (x, y) = self.apply(x, y);
                    PathCmd::MoveTo(x, y)
                }
                PathCmd::LineTo(x, y) => {
                    let (x, y) = self.apply(x, y);
                    PathCmd::LineTo(x, y)
                }
                PathCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                    let (x1, y1) = self.apply(x1, y1);
                    let (x2, y2) = self.apply(x2, y2);
                    let (x, y) = self.apply(x, y);
                    PathCmd::CubicTo(x1, y1, x2, y2, x, y)
                }
                PathCmd::Close => PathCmd::Close,
            })
            .collect()
    }
}

/// 解析 `transform` 屬性（`matrix`、`translate`、`scale`、`rotate`、`skewX`、`skewY`）。
pub(crate) fn parse_transform(text: &str) -> Option<Affine> {
    let mut result = Affine::IDENTITY;
    let mut rest = text.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        let open = rest.find('(')?;
        let close = open + rest[open..].find(')')?;
        let name = rest[..open].trim();
        let args = numbers(&rest[open + 1..close]);
        let m = match (name, args.as_slice()) {
            ("matrix", [a, b, c, d, e, f]) => Affine {
                a: *a,
                b: *b,
                c: *c,
                d: *d,
                e: *e,
                f: *f,
            },
            ("translate", [tx]) => translate(*tx, 0.0),
            ("translate", [tx, ty]) => translate(*tx, *ty),
            ("scale", [s]) => scale(*s, *s),
            ("scale", [sx, sy]) => scale(*sx, *sy),
            ("rotate", [deg]) => rotate(*deg),
            ("rotate", [deg, cx, cy]) => translate(*cx, *cy)
                .then(&rotate(*deg))
                .then(&translate(-cx, -cy)),
            ("skewX", [deg]) => Affine {
                c: deg.to_radians().tan(),
                ..Affine::IDENTITY
            },
            ("skewY", [deg]) => Affine {
                b: deg.to_radians().tan(),
                ..Affine::IDENTITY
            },
            _ => return None,
        };
        result = result.then(&m);
        rest = &rest[close + 1..];
    }
    Some(result)
}

fn translate(tx: f64, ty: f64) -> Affine {
    Affine {
        e: tx,
        f: ty,
        ..Affine::IDENTITY
    }
}

fn scale(sx: f64, sy: f64) -> Affine {
    Affine {
        a: sx,
        d: sy,
        ..Affine::IDENTITY
    }
}

fn rotate(deg: f64) -> Affine {
    let (s, c) = deg.to_radians().sin_cos();
    Affine {
        a: c,
        b: s,
        c: -s,
        d: c,
        e: 0.0,
        f: 0.0,
    }
}

/// 解析以空白或逗號分隔的數字串（容許 `1.5.5`、`-1-2` 這類緊湊寫法）。
pub(crate) fn numbers(text: &str) -> Vec<f64> {
    let mut lexer = Lexer::new(text);
    let mut out = Vec::new();
    while let Some(n) = lexer.number() {
        out.push(n);
    }
    out
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            s: text.as_bytes(),
            i: 0,
        }
    }

    fn skip_separators(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',')
        {
            self.i += 1;
        }
    }

    fn peek_command(&mut self) -> Option<u8> {
        self.skip_separators();
        self.s.get(self.i).copied().filter(u8::is_ascii_alphabetic)
    }

    fn at_number(&mut self) -> bool {
        self.skip_separators();
        matches!(self.s.get(self.i), Some(b'0'..=b'9' | b'-' | b'+' | b'.'))
    }

    fn number(&mut self) -> Option<f64> {
        if !self.at_number() {
            return None;
        }
        let start = self.i;
        if matches!(self.s[self.i], b'-' | b'+') {
            self.i += 1;
        }
        let mut seen_dot = false;
        let mut seen_digit = false;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'0'..=b'9' => seen_digit = true,
                b'.' if !seen_dot => seen_dot = true,
                _ => break,
            }
            self.i += 1;
        }
        if seen_digit && self.i < self.s.len() && matches!(self.s[self.i], b'e' | b'E') {
            let save = self.i;
            self.i += 1;
            if self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+') {
                self.i += 1;
            }
            let exp_start = self.i;
            while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                self.i += 1;
            }
            if self.i == exp_start {
                self.i = save;
            }
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }

    /// 弧線旗標：單一個 `0` 或 `1`，可與下一個數字相連。
    fn flag(&mut self) -> Option<bool> {
        self.skip_separators();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }
}

/// 解析 path `d`。回傳絕對座標命令；格式錯誤時回傳 `None`。
pub(crate) fn parse_path(d: &str) -> Option<Vec<PathCmd>> {
    let mut lx = Lexer::new(d);
    let mut out = Vec::new();
    let (mut cx, mut cy) = (0.0, 0.0);
    let (mut sx, mut sy) = (0.0, 0.0);
    // 上一段的控制點（供 S／T 反射）。
    let mut last_cubic: Option<(f64, f64)> = None;
    let mut last_quad: Option<(f64, f64)> = None;
    let mut cmd = b'M';

    loop {
        if let Some(c) = lx.peek_command() {
            cmd = c;
            lx.i += 1;
        } else if !lx.at_number() {
            break;
        } else if cmd == b'M' {
            cmd = b'L';
        } else if cmd == b'm' {
            cmd = b'l';
        } else if cmd.eq_ignore_ascii_case(&b'Z') {
            // `Z` 後面直接接數字而沒有新命令：格式錯誤（避免無窮迴圈）。
            return None;
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        let mut next_cubic = None;
        let mut next_quad = None;
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(PathCmd::MoveTo(x, y));
                (cx, cy, sx, sy) = (x, y, x, y);
            }
            b'L' => {
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(PathCmd::LineTo(x, y));
                (cx, cy) = (x, y);
            }
            b'H' => {
                let x = lx.number()? + ox;
                out.push(PathCmd::LineTo(x, cy));
                cx = x;
            }
            b'V' => {
                let y = lx.number()? + oy;
                out.push(PathCmd::LineTo(cx, y));
                cy = y;
            }
            b'C' => {
                let (x1, y1) = (lx.number()? + ox, lx.number()? + oy);
                let (x2, y2) = (lx.number()? + ox, lx.number()? + oy);
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(PathCmd::CubicTo(x1, y1, x2, y2, x, y));
                next_cubic = Some((x2, y2));
                (cx, cy) = (x, y);
            }
            b'S' => {
                let (x1, y1) = match last_cubic {
                    Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                    None => (cx, cy),
                };
                let (x2, y2) = (lx.number()? + ox, lx.number()? + oy);
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(PathCmd::CubicTo(x1, y1, x2, y2, x, y));
                next_cubic = Some((x2, y2));
                (cx, cy) = (x, y);
            }
            b'Q' => {
                let (qx, qy) = (lx.number()? + ox, lx.number()? + oy);
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(quad_to_cubic(cx, cy, qx, qy, x, y));
                next_quad = Some((qx, qy));
                (cx, cy) = (x, y);
            }
            b'T' => {
                let (qx, qy) = match last_quad {
                    Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                    None => (cx, cy),
                };
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                out.push(quad_to_cubic(cx, cy, qx, qy, x, y));
                next_quad = Some((qx, qy));
                (cx, cy) = (x, y);
            }
            b'A' => {
                let rx = lx.number()?;
                let ry = lx.number()?;
                let rot = lx.number()?;
                let large = lx.flag()?;
                let sweep = lx.flag()?;
                let (x, y) = (lx.number()? + ox, lx.number()? + oy);
                arc_to_cubics(cx, cy, rx, ry, rot, large, sweep, x, y, &mut out);
                (cx, cy) = (x, y);
            }
            b'Z' => {
                out.push(PathCmd::Close);
                (cx, cy) = (sx, sy);
            }
            _ => return None,
        }
        last_cubic = next_cubic;
        last_quad = next_quad;
    }
    Some(out)
}

fn quad_to_cubic(x0: f64, y0: f64, qx: f64, qy: f64, x: f64, y: f64) -> PathCmd {
    PathCmd::CubicTo(
        x0 + 2.0 / 3.0 * (qx - x0),
        y0 + 2.0 / 3.0 * (qy - y0),
        x + 2.0 / 3.0 * (qx - x),
        y + 2.0 / 3.0 * (qy - y),
        x,
        y,
    )
}

/// SVG 弧線（端點參數化）轉三次貝茲，每段不超過 90°（SVG 規格附錄 F.6.5）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn arc_to_cubics(
    x0: f64,
    y0: f64,
    rx: f64,
    ry: f64,
    rot_deg: f64,
    large: bool,
    sweep: bool,
    x: f64,
    y: f64,
    out: &mut Vec<PathCmd>,
) {
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if (x0 - x).abs() < 1e-12 && (y0 - y).abs() < 1e-12 {
        return;
    }
    if rx < 1e-12 || ry < 1e-12 {
        out.push(PathCmd::LineTo(x, y));
        return;
    }
    let (sin_phi, cos_phi) = rot_deg.to_radians().sin_cos();
    let dx2 = (x0 - x) / 2.0;
    let dy2 = (y0 - y) / 2.0;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = (num / den).max(0.0).sqrt();
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let ccx = cos_phi * cxp - sin_phi * cyp + (x0 + x) / 2.0;
    let ccy = sin_phi * cxp + cos_phi * cyp + (y0 + y) / 2.0;

    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut delta = angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    ) % (2.0 * PI);
    if !sweep && delta > 0.0 {
        delta -= 2.0 * PI;
    } else if sweep && delta < 0.0 {
        delta += 2.0 * PI;
    }

    let segments = (delta.abs() / FRAC_PI_2 - 1e-9).ceil().max(1.0) as usize;
    let step = delta / segments as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |t: f64| -> (f64, f64) {
        let (s, c) = t.sin_cos();
        (
            ccx + rx * c * cos_phi - ry * s * sin_phi,
            ccy + rx * c * sin_phi + ry * s * cos_phi,
        )
    };
    let deriv = |t: f64| -> (f64, f64) {
        let (s, c) = t.sin_cos();
        (
            -rx * s * cos_phi - ry * c * sin_phi,
            -rx * s * sin_phi + ry * c * cos_phi,
        )
    };
    for i in 0..segments {
        let t0 = theta1 + step * i as f64;
        let t1 = t0 + step;
        let (p0x, p0y) = point(t0);
        let (d0x, d0y) = deriv(t0);
        let (p1x, p1y) = if i + 1 == segments { (x, y) } else { point(t1) };
        let (d1x, d1y) = deriv(t1);
        out.push(PathCmd::CubicTo(
            p0x + k * d0x,
            p0y + k * d0y,
            p1x - k * d1x,
            p1y - k * d1y,
            p1x,
            p1y,
        ));
    }
}

/// 橢圓轉成 4 段三次貝茲（未轉換座標）。
pub(crate) fn ellipse_cmds(cx: f64, cy: f64, rx: f64, ry: f64) -> Vec<PathCmd> {
    let mut out = vec![PathCmd::MoveTo(cx + rx, cy)];
    let mut x = cx + rx;
    let mut y = cy;
    for (tx, ty) in [(cx, cy + ry), (cx - rx, cy), (cx, cy - ry), (cx + rx, cy)] {
        arc_to_cubics(x, y, rx, ry, 0.0, false, true, tx, ty, &mut out);
        (x, y) = (tx, ty);
    }
    out.push(PathCmd::Close);
    out
}

/// 路徑外框（只看端點與控制點，足夠用於漸層 objectBoundingBox）。
pub(crate) fn cmds_bbox(cmds: &[PathCmd]) -> Option<(f64, f64, f64, f64)> {
    let mut pts = Vec::new();
    for c in cmds {
        match *c {
            PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => pts.push((x, y)),
            PathCmd::CubicTo(x1, y1, x2, y2, x, y) => pts.extend([(x1, y1), (x2, y2), (x, y)]),
            PathCmd::Close => {}
        }
    }
    let (mut x0, mut y0) = (f64::INFINITY, f64::INFINITY);
    let (mut x1, mut y1) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (x, y) in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    x0.is_finite().then_some((x0, y0, x1 - x0, y1 - y0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_paren_before_open_is_rejected_not_panicking() {
        assert_eq!(parse_transform("translate)10("), None);
        assert_eq!(parse_transform("scale(2) translate)1("), None);
    }

    #[test]
    fn compact_numbers_split_correctly() {
        assert_eq!(numbers("1.5.5-2e1,3"), vec![1.5, 0.5, -20.0, 3.0]);
    }

    #[test]
    fn relative_moveto_continues_as_lineto() {
        let cmds = parse_path("m10 10 5 0 0 5z").unwrap();
        assert_eq!(
            cmds,
            vec![
                PathCmd::MoveTo(10.0, 10.0),
                PathCmd::LineTo(15.0, 10.0),
                PathCmd::LineTo(15.0, 15.0),
                PathCmd::Close
            ]
        );
    }

    #[test]
    fn arc_flags_may_touch_numbers() {
        let cmds = parse_path("M0 0A50 50 0 0150 50").unwrap();
        assert!(
            matches!(cmds.last(), Some(PathCmd::CubicTo(.., x, y)) if (*x - 50.0).abs() < 1e-9 && (*y - 50.0).abs() < 1e-9)
        );
    }

    #[test]
    fn rotate_about_center_keeps_center_fixed() {
        let t = parse_transform("rotate(90 10 10)").unwrap();
        let (x, y) = t.apply(10.0, 10.0);
        assert!((x - 10.0).abs() < 1e-9 && (y - 10.0).abs() < 1e-9);
        let (x, y) = t.apply(20.0, 10.0);
        assert!((x - 10.0).abs() < 1e-9 && (y - 20.0).abs() < 1e-9);
    }
}
