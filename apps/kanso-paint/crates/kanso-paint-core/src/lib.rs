//! Editor data is ordered bottom to top. Image buffers are shared across
//! history entries and detached with Arc::make_mut on first modification.
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub mod files;
pub mod filters;
mod render;
pub mod tools;
pub use render::*;

pub type Color = [u8; 4];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Rectangle,
    Ellipse,
    Triangle,
    Star,
    Polygon,
    Arrow,
    Line,
    Curve,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Content {
    Pixels(#[serde(skip)] Arc<RgbaImage>),
    Text {
        text: String,
        font: String,
        size: f64,
        bold: bool,
        italic: bool,
        align: usize,
        // Initial v1 documents only stored the measured text bounds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<bool>,
    },
    Shape {
        shape: Shape,
        fill: Option<Color>,
        stroke: Option<Color>,
        width: f64,
        radius: f64,
        points: Vec<(f64, f64)>,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub name: String,
    /// Group identifiers are scoped to a single layer.
    #[serde(default)]
    pub group: Option<u32>,
    pub visible: bool,
    pub locked: bool,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub angle: f64,
    pub color: Color,
    pub kind: Content,
}
impl Object {
    pub fn new(name: &str, kind: Content, x: f64, y: f64, w: f64, h: f64) -> Self {
        Self {
            name: name.into(),
            group: None,
            visible: true,
            locked: false,
            x,
            y,
            w,
            h,
            angle: 0.,
            color: [0, 0, 0, 255],
            kind,
        }
    }
    pub fn pixels(image: RgbaImage) -> Self {
        let (w, h) = image.dimensions();
        Self::new(
            "Pixels",
            Content::Pixels(Arc::new(image)),
            0.,
            0.,
            w as f64,
            h as f64,
        )
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f64,
    pub blend: Blend,
    pub objects: Vec<Object>,
    pub filters: Vec<filters::Filter>,
}
impl Layer {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            visible: true,
            locked: false,
            opacity: 1.,
            blend: Blend::Normal,
            objects: vec![],
            filters: vec![],
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub width: u32,
    pub height: u32,
    pub layers: Vec<Layer>,
    pub filters: Vec<filters::Filter>,
}
impl Document {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            layers: vec![Layer::new("Layer 1")],
            filters: vec![],
        }
    }
    pub fn from_image(image: RgbaImage) -> Self {
        let mut doc = Self::new(image.width(), image.height());
        doc.layers[0].objects.push(Object::pixels(image));
        doc
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub doc: Document,
    pub layer: usize,
    pub selected: Vec<usize>,
    pub selection: Option<tools::Selection>,
}
impl State {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            layer: 0,
            selected: vec![],
            selection: None,
        }
    }
    pub fn layer(&self) -> &Layer {
        &self.doc.layers[self.layer]
    }
    pub fn layer_mut(&mut self) -> &mut Layer {
        &mut self.doc.layers[self.layer]
    }
    pub fn object(&self) -> Option<&Object> {
        self.layer().objects.get(*self.selected.last()?)
    }
    pub fn object_mut(&mut self) -> Option<&mut Object> {
        let idx = *self.selected.last()?;
        self.layer_mut().objects.get_mut(idx)
    }
    pub fn editable(&self) -> bool {
        self.layer().visible && !self.layer().locked
    }
}
pub const MAX_DIM: u32 = 16384;
pub const MAX_PIXELS: u64 = 40_000_000;
mod edit;
pub use edit::*;
pub mod palette;
