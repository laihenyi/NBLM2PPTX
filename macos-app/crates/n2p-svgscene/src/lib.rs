//! 把 Nano Banana 3（`SVG_LAYERING`）回傳的 SVG 解析成與 PPTX 無關的 [`Scene`]。
//!
//! 只處理支援清單內的元素；遇到清單外元素時回傳 [`SceneError::Unsupported`]，
//! 讓呼叫端把該頁退回本機流程。

mod model;
mod parse;
mod path;
mod style;
mod text;

pub use model::{
    Clip, Effect, Geom, Item, Layer, Paint, PathCmd, Raster, RectF, Scene, SceneError, Shape, Stop,
    Stroke, TextAnchor, TextItem, TextLine, TextRunSpec,
};
pub use parse::parse;
