//! Scene 模型：與 PPTX 無關的中間表示。所有座標都是場景座標（viewBox 單位），已套用 transform。

/// 解析後的整頁場景。
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// `(min_x, min_y, width, height)`。
    pub view_box: (f64, f64, f64, f64),
    /// 依文件順序 = 由下到上。
    pub layers: Vec<Layer>,
}

/// 一個圖層：根 `<svg>` 的直接 `<g>` 子節點。根層的 `<use>` 自成一層（id 取被引用的元素）；
/// 相鄰的散落形狀併成一層（id 為 `root{序號}`），維持文件順序。
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Raster(Raster),
    Shape(Shape),
    Text(TextItem),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

/// 內嵌點陣圖。擺放位置一律取 `<image>` 的 `x/y/width/height`，圖片拉伸填滿（不看像素尺寸與 `preserveAspectRatio`）。
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    pub mime: String,
    pub data_b64: String,
    pub rect: RectF,
    pub clip: Option<Clip>,
    /// 所有祖先與自身 `opacity` 的乘積。
    pub opacity: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Clip {
    Rect { rect: RectF, rx: f64 },
    Path(Vec<PathCmd>),
}

/// 絕對座標的路徑命令（弧線、二次貝茲已轉成三次貝茲）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo(f64, f64),
    LineTo(f64, f64),
    CubicTo(f64, f64, f64, f64, f64, f64),
    Close,
}

/// 向量形狀。`fill`／`stroke` 的 alpha 已乘上 `opacity`（DrawingML 沒有群組透明度）。
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub geom: Geom,
    pub fill: Paint,
    pub stroke: Option<Stroke>,
    /// 所有祖先與自身 `opacity` 的乘積（僅供參考，已併入 fill／stroke 的 alpha）。
    pub opacity: f32,
    pub effect: Option<Effect>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Geom {
    Rect { rect: RectF, rx: f64 },
    Path(Vec<PathCmd>),
    Line { x1: f64, y1: f64, x2: f64, y2: f64 },
}

/// 填色。漸層端點一律為場景絕對座標。
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    None,
    Solid {
        rgb: [u8; 3],
        alpha: f32,
    },
    Linear {
        stops: Vec<Stop>,
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
    },
    Radial {
        stops: Vec<Stop>,
        cx: f64,
        cy: f64,
        r: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub offset: f32,
    pub rgb: [u8; 3],
    pub alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub rgb: [u8; 3],
    pub alpha: f32,
    pub width: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    Shadow {
        dx: f64,
        dy: f64,
        blur: f64,
        rgb: [u8; 3],
        alpha: f32,
    },
    Glow {
        radius: f64,
        rgb: [u8; 3],
        alpha: f32,
    },
}

/// 一個 `<text>` 元素。
#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    pub lines: Vec<TextLine>,
    pub anchor: TextAnchor,
    /// 沿路徑排列的文字（`textPath`）；此時 `lines` 只有一行，x 與 y 為 0。
    pub on_path: Option<Vec<PathCmd>>,
    /// 文字基線相對水平的角度（度，順時針為正），取自 `transform` 的旋轉分量；
    /// 各行起點（`x`、`y`）是旋轉中心。沿路徑文字為 0（角度由路徑決定）。
    pub rot_deg: f64,
}

/// 一行文字。`y` 是基線。
#[derive(Debug, Clone, PartialEq)]
pub struct TextLine {
    pub x: f64,
    pub y: f64,
    pub runs: Vec<TextRunSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextRunSpec {
    pub text: String,
    pub family: Option<String>,
    pub weight: u16,
    pub size: f64,
    pub fill: [u8; 3],
    pub letter_spacing: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAnchor {
    #[default]
    Start,
    Middle,
    End,
}

#[derive(Debug, thiserror::Error)]
pub enum SceneError {
    #[error("SVG 解析失敗：{0}")]
    Xml(String),
    /// 清單外元素名稱（去重、排序）。
    #[error("SVG 含不支援的元素：{0:?}")]
    Unsupported(Vec<String>),
    #[error("SVG 內容不合法：{0}")]
    Invalid(String),
}

impl Raster {
    /// 解碼內嵌圖片為 RGBA。
    pub fn decode(&self) -> Result<image::RgbaImage, SceneError> {
        let cleaned: String = self
            .data_b64
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let bytes = n2p_core::b64::decode(&cleaned)
            .map_err(|e| SceneError::Invalid(format!("圖片 Base64：{e}")))?;
        let img = image::load_from_memory(&bytes)
            .map_err(|e| SceneError::Invalid(format!("圖片解碼：{e}")))?;
        Ok(img.to_rgba8())
    }
}
