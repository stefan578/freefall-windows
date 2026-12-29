//! An embedding desktop owns the drawing surface; the session owns its
//! frame provenance, element identity and secure-field checks.

use crate::plan::Mapping;
use crate::protocol::{AxElement, WireCommand};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct DrawRequest {
    pub command: WireCommand,
    pub mapping: Mapping,
    /// Only the referenced, freshly revalidated element is exposed here.
    pub elements: Vec<AxElement>,
    /// Password-field rectangles in frame pixels, values never included.
    pub secure_rects: Vec<[i64; 4]>,
    /// Private mode's current per-window mask, in global physical pixels.
    pub allowed: Option<Vec<[f64; 4]>>,
}

#[derive(Debug, Clone)]
pub struct DrawRefresh {
    pub mapping: Mapping,
    /// Fresh matches for the surface's existing element identities only.
    pub elements: Vec<AxElement>,
    pub secure_rects: Vec<[i64; 4]>,
    pub allowed: Option<Vec<[f64; 4]>>,
}

pub fn same_element(a: &AxElement, b: &AxElement) -> bool {
    a.role == b.role && a.id == b.id && a.title == b.title && a.label == b.label && a.placeholder == b.placeholder
}

#[derive(Debug, Clone)]
pub enum DrawFeedback {
    Event(Value),
    AnswerInsert(String),
    Status(String),
}

pub trait Drawing {
    /// Success means the drawing reached the actual surface.
    fn draw(&mut self, request: &DrawRequest) -> Result<Value, String>;
    fn active(&self) -> bool;
    fn references(&self) -> Vec<AxElement>;
    fn refresh(&mut self, frame: DrawRefresh) -> Result<(), String>;
    /// Render expiry/animation; return schema-valid draw.event payloads.
    fn tick(&mut self) -> Result<Vec<DrawFeedback>, String>;
    /// Return whether any mark was present before clearing.
    fn clear(&mut self) -> Result<bool, String>;
}

pub fn is_draw_line(line: &str) -> bool {
    let word = line.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    freefall_lines::draw::is_any_draw_verb(&freefall_lines::draw::alias(&word))
}
