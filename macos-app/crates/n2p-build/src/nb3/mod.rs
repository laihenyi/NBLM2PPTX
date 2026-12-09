//! NB3（Nano Banana 3）圖層模式：把 [`n2p_svgscene::Scene`] 組成可編輯的投影片。

// Task 8 的 build_page_from_scene 接上之前，這些函式只有測試在用。
#![allow(dead_code)]

pub(crate) mod composite;
pub(crate) mod quality;
pub(crate) mod raster;
pub(crate) mod text;
