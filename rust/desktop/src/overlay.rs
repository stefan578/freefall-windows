//! Frame-mapped drawing scene. Only the Windows surface owns native handles.

use std::collections::BTreeMap;
use std::time::Instant;

use freefall_client_core::drawing::{
    DrawFeedback, DrawRefresh, DrawRequest, Drawing, same_element,
};
use freefall_client_core::plan::Mapping;
use freefall_client_core::protocol::AxElement;
use freefall_lines::commands::{Command, Elements, Parsed};
use freefall_lines::draw::{self, DrawBudget};
use serde_json::{Value, json};

#[cfg(windows)]
mod windows;

#[derive(Clone)]
struct Mark {
    command: Command,
    mapping: Mapping,
    bounds: [f64; 4],
    born: Instant,
    element: Option<AxElement>,
    scroll: f64,
    #[cfg(windows)]
    anchor: Option<windows::WindowAnchor>,
    #[cfg(windows)]
    anchor_checked: bool,
}

impl Mark {
    fn kept(&self) -> bool {
        self.command.args.get("keep").and_then(Value::as_bool) == Some(true)
    }
    fn id(&self) -> Option<&str> {
        self.command.args.get("id").and_then(Value::as_str)
    }
}

#[derive(Clone)]
struct Scene {
    marks: Vec<Mark>,
    budget: DrawBudget,
    secure: Vec<[f64; 4]>,
    allowed: Option<Vec<[f64; 4]>>,
}

impl Scene {
    fn new() -> Self {
        // The brain enforces per-model-turn limits. The client independently
        // enforces the rolling rate and retained-mark limits.
        let budget = DrawBudget {
            per_turn: i64::MAX,
            answers_per_turn: i64::MAX,
            ..DrawBudget::default()
        };
        Self {
            marks: Vec::new(),
            budget,
            secure: Vec::new(),
            allowed: None,
        }
    }

    fn stage(&self, request: &DrawRequest, epoch: Instant) -> Result<Self, String> {
        let mapping = request.mapping;
        if mapping.frame.contains(&0)
            || !mapping.region.iter().all(|n| n.is_finite())
            || mapping.region[2] <= 0.0
            || mapping.region[3] <= 0.0
        {
            return Err("no_frame_mapping".into());
        }
        let elements = Elements {
            table: request
                .command
                .element
                .as_ref()
                .map_or(Value::Null, |r| json!(r.table)),
            items: request
                .elements
                .iter()
                .filter_map(|element| {
                    Some((i64::from(element.n?), serde_json::to_value(element).ok()?))
                })
                .collect::<BTreeMap<_, _>>(),
        };
        let parsed = freefall_lines::parse_line(
            &request.command.line,
            Some(i64::from(mapping.frame[0])),
            Some(i64::from(mapping.frame[1])),
            0,
            Some(&elements),
            true,
        )
        .ok_or("bad_command: invalid drawing")?;
        let command = match parsed {
            Parsed::Command(command) => command,
            Parsed::Rejected(error) => return Err(format!("bad_command: {}", error.reason)),
        };
        let verb = draw::base_verb(&command.verb);
        if !draw::is_draw_verb(verb) {
            return Err("bad_command: not a drawing".into());
        }
        let mut next = self.clone();
        next.secure = request
            .secure_rects
            .iter()
            .map(|rect| global_rect(mapping, rect.map(|n| n as f64)))
            .collect();
        next.allowed = request.allowed.clone();
        next.prune();
        if let Some(why) = next
            .budget
            .check(verb, &command.args, epoch.elapsed().as_secs_f64())
        {
            return Err(format!("draw_limit: {why}"));
        }
        if verb == "clear" {
            next.marks.clear();
            return Ok(next);
        }
        let bounds = bounds(&command, mapping.frame)?;
        if verb == "erase" {
            if let Some(id) = command.args.get("id").and_then(Value::as_str) {
                next.marks.retain(|mark| mark.id() != Some(id));
            } else {
                next.marks.retain(|mark| !intersects(mark.bounds, bounds));
            }
            for mark in self.marks.iter().filter(|mark| {
                mark.kept() && !next.marks.iter().any(|retained| retained.born == mark.born)
            }) {
                next.budget
                    .dismissed(&mark.id().map(|id| vec![id.to_owned()]).unwrap_or_default());
            }
            return Ok(next);
        }
        if request
            .secure_rects
            .iter()
            .any(|rect| intersects(bounds, rect.map(|n| n as f64)))
        {
            return Err("draw_secure_field: drawing overlaps a password field".into());
        }
        if let Some(allowed) = &request.allowed {
            let global = global_rect(mapping, bounds);
            if !allowed.iter().any(|rect| contains(*rect, global)) {
                return Err("off_target_window: drawing is outside the shared app".into());
            }
        }
        if let Some(id) = command.args.get("id").and_then(Value::as_str) {
            next.marks.retain(|mark| mark.id() != Some(id));
        }
        if next.marks.len() >= 24 {
            let index = next
                .marks
                .iter()
                .position(|mark| !mark.kept())
                .ok_or("draw_limit: every drawing is kept")?;
            next.marks.remove(index);
        }
        next.marks.push(Mark {
            command,
            mapping,
            bounds,
            born: Instant::now(),
            element: request.elements.first().cloned(),
            scroll: 0.0,
            #[cfg(windows)]
            anchor: None,
            #[cfg(windows)]
            anchor_checked: false,
        });
        Ok(next)
    }

    fn visible(&self, mark: &Mark) -> bool {
        let rect = global_rect(mark.mapping, mark.bounds);
        !self.secure.iter().any(|secure| intersects(rect, *secure))
            && self
                .allowed
                .as_ref()
                .is_none_or(|allowed| allowed.iter().any(|allowed| contains(*allowed, rect)))
    }

    fn prune(&mut self) -> bool {
        let before = self.marks.len();
        self.marks
            .retain(|mark| mark.kept() || mark.born.elapsed().as_secs_f64() < 6.0);
        before != self.marks.len()
    }
}

pub struct Overlay {
    scene: Scene,
    epoch: Instant,
    last_render: Instant,
    #[cfg(windows)]
    surface: Option<windows::Surface>,
    simulated: bool,
    feedback: Vec<DrawFeedback>,
}

impl Overlay {
    pub fn new(simulated: bool) -> Result<Self, String> {
        #[cfg(not(windows))]
        if !simulated {
            return Err("native drawing is available on Windows".into());
        }
        Ok(Self {
            scene: Scene::new(),
            epoch: Instant::now(),
            last_render: Instant::now(),
            #[cfg(windows)]
            surface: if simulated {
                None
            } else {
                Some(windows::Surface::new()?)
            },
            simulated,
            feedback: Vec::new(),
        })
    }

    fn present(&mut self, scene: &Scene) -> Result<(), String> {
        #[cfg(windows)]
        if let Some(surface) = &mut self.surface {
            surface.present(scene)?;
        }
        #[cfg(not(windows))]
        let _ = scene;
        self.last_render = Instant::now();
        Ok(())
    }
}

impl Drawing for Overlay {
    fn draw(&mut self, request: &DrawRequest) -> Result<Value, String> {
        let mut next = self.scene.stage(request, self.epoch)?;
        #[cfg(windows)]
        if let Some(surface) = &self.surface {
            surface.track(&mut next);
        }
        self.present(&next)?;
        self.scene = next;
        Ok(json!({"via":"overlay","simulated":self.simulated}))
    }
    fn active(&self) -> bool {
        !self.scene.marks.is_empty()
    }
    fn references(&self) -> Vec<AxElement> {
        self.scene
            .marks
            .iter()
            .filter_map(|mark| mark.element.clone())
            .collect()
    }
    fn refresh(&mut self, frame: DrawRefresh) -> Result<(), String> {
        let mut next = self.scene.clone();
        next.secure = frame
            .secure_rects
            .iter()
            .map(|rect| global_rect(frame.mapping, rect.map(|n| n as f64)))
            .collect();
        next.allowed = frame.allowed.clone();
        let mut changed = next.secure != self.scene.secure || next.allowed != self.scene.allowed;
        let mut removed = Vec::new();
        next.marks.retain_mut(|mark| {
            let old = mark.bounds;
            if let Some(original) = &mark.element {
                let matches: Vec<&AxElement> = frame
                    .elements
                    .iter()
                    .filter(|element| same_element(element, original))
                    .collect();
                if matches.len() != 1 {
                    if let Some(id) = mark.id() {
                        removed.push(id.to_owned());
                    }
                    changed = true;
                    return false;
                }
                mark.command.args.insert(
                    "element".into(),
                    serde_json::to_value(matches[0]).unwrap_or(Value::Null),
                );
                mark.element = Some(matches[0].clone());
                mark.mapping = frame.mapping;
                match bounds(&mark.command, frame.mapping.frame) {
                    Ok(bounds) => mark.bounds = bounds,
                    Err(_) => {
                        changed = true;
                        return false;
                    }
                }
            } else if mark.mapping.region != frame.mapping.region {
                mark.mapping.region = frame.mapping.region;
                changed = true;
            }
            if old != mark.bounds {
                changed = true;
            }
            let unsafe_area = frame
                .secure_rects
                .iter()
                .any(|rect| intersects(mark.bounds, rect.map(|n| n as f64)))
                || frame.allowed.as_ref().is_some_and(|allowed| {
                    !allowed
                        .iter()
                        .any(|rect| contains(*rect, global_rect(mark.mapping, mark.bounds)))
                });
            if unsafe_area {
                if let Some(id) = mark.id() {
                    removed.push(id.to_owned());
                }
                changed = true;
                return false;
            }
            true
        });
        for mark in self.scene.marks.iter().filter(|mark| {
            mark.kept() && !next.marks.iter().any(|retained| retained.born == mark.born)
        }) {
            next.budget
                .dismissed(&mark.id().map(|id| vec![id.to_owned()]).unwrap_or_default());
        }
        if changed {
            self.present(&next)?;
            self.scene = next;
        }
        if !removed.is_empty() {
            self.feedback.push(DrawFeedback::Event(
                json!({"kind":"dismissed","ids":removed,"by":"client"}),
            ));
        }
        Ok(())
    }
    fn tick(&mut self) -> Result<Vec<DrawFeedback>, String> {
        let mut changed = self.scene.prune();
        #[cfg(windows)]
        if let Some(surface) = &self.surface {
            for action in surface.actions() {
                match action {
                    windows::Action::Clear => {
                        self.scene.marks.clear();
                        self.scene.budget.cleared();
                        changed = true;
                        self.feedback
                            .push(DrawFeedback::Event(json!({"kind":"cleared","by":"user"})));
                    }
                    windows::Action::Dismiss(born) => {
                        if let Some(index) =
                            self.scene.marks.iter().position(|mark| mark.born == born)
                        {
                            let mark = self.scene.marks.remove(index);
                            let ids = mark.id().map(|id| vec![id.to_owned()]).unwrap_or_default();
                            if mark.kept() {
                                self.scene.budget.dismissed(&ids);
                            }
                            changed = true;
                            self.feedback.push(DrawFeedback::Event(
                                json!({"kind":"dismissed","ids":ids,"by":"user"}),
                            ));
                        }
                    }
                    windows::Action::EraseWindow(born) => {
                        if let Some(anchor) = self
                            .scene
                            .marks
                            .iter()
                            .find(|mark| mark.born == born)
                            .and_then(|mark| mark.anchor.clone())
                        {
                            let mut ids = Vec::new();
                            let mut kept = Vec::new();
                            self.scene.marks.retain(|mark| {
                                if mark
                                    .anchor
                                    .as_ref()
                                    .is_some_and(|window| window.same_window(&anchor))
                                {
                                    if let Some(id) = mark.id() {
                                        ids.push(id.to_owned());
                                    }
                                    if mark.kept() {
                                        kept.push(
                                            mark.id()
                                                .map(|id| vec![id.to_owned()])
                                                .unwrap_or_default(),
                                        );
                                    }
                                    false
                                } else {
                                    true
                                }
                            });
                            for names in kept {
                                self.scene.budget.dismissed(&names);
                            }
                            changed = true;
                            self.feedback.push(DrawFeedback::Event(
                                json!({"kind":"dismissed","ids":ids,"by":"user"}),
                            ));
                        }
                    }
                    windows::Action::Copy(born) => {
                        if let Some(mark) = self.scene.marks.iter().find(|mark| mark.born == born)
                            && let Err(error) = surface.copy_text(text(&mark.command))
                        {
                            self.feedback.push(DrawFeedback::Status(error));
                        }
                    }
                    windows::Action::Insert(born) => {
                        if let Some(mark) = self.scene.marks.iter().find(|mark| mark.born == born) {
                            self.feedback
                                .push(DrawFeedback::AnswerInsert(text(&mark.command).to_owned()));
                        }
                    }
                    windows::Action::Scroll(born, delta) => {
                        if let Some(mark) =
                            self.scene.marks.iter_mut().find(|mark| mark.born == born)
                        {
                            mark.scroll = (mark.scroll + f64::from(delta)).clamp(0.0, 100_000.0);
                            changed = true;
                        }
                    }
                }
            }
            let (tracked, events) = surface.track(&mut self.scene);
            changed |= tracked;
            self.feedback.extend(events);
        }
        let animating = self.scene.marks.iter().any(|mark| {
            let age = mark.born.elapsed().as_secs_f64();
            ["stroke", "pen", "marker"].contains(&draw::base_verb(&mark.command.verb))
                && age < ink_duration(&mark.command)
                || (!mark.kept() && age > 5.5)
        });
        if changed || animating && self.last_render.elapsed().as_millis() >= 33 {
            self.present(&self.scene.clone())?;
        }
        #[cfg(windows)]
        if let Some(surface) = &mut self.surface {
            surface.pump();
        }
        Ok(std::mem::take(&mut self.feedback))
    }
    fn clear(&mut self) -> Result<bool, String> {
        let had_marks = !self.scene.marks.is_empty();
        let mut next = self.scene.clone();
        next.marks.clear();
        next.budget.cleared();
        self.present(&next)?;
        self.scene = next;
        Ok(had_marks)
    }
}

fn ink_duration(command: &Command) -> f64 {
    let path = points(command);
    let length: f64 = path
        .windows(2)
        .map(|pair| (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]))
        .sum();
    length
        / command
            .args
            .get("speed")
            .and_then(Value::as_f64)
            .unwrap_or(700.0)
            .max(1.0)
}

fn num(command: &Command, name: &str) -> f64 {
    command
        .args
        .get(name)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}
fn text(command: &Command) -> &str {
    command
        .args
        .get("text")
        .or_else(|| command.args.get("label"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn points(command: &Command) -> Vec<[f64; 2]> {
    if let Some(points) = command.args.get("pts").and_then(Value::as_array) {
        return points
            .iter()
            .filter_map(|point| Some([point.get(0)?.as_f64()?, point.get(1)?.as_f64()?]))
            .collect();
    }
    let mut out = vec![[num(command, "x"), num(command, "y")]];
    for point in command
        .args
        .get("moves")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(dx), Some(dy)) = (
            point.get(0).and_then(Value::as_f64),
            point.get(1).and_then(Value::as_f64),
        ) {
            let last = *out.last().unwrap_or(&[0.0, 0.0]);
            out.push([last[0] + dx, last[1] + dy]);
        }
    }
    out
}

fn bounds(command: &Command, frame: [u32; 2]) -> Result<[f64; 4], String> {
    let verb = draw::base_verb(&command.verb);
    let element = command.args.get("element").map(|element| {
        [
            element["x"].as_f64().unwrap_or(0.0),
            element["y"].as_f64().unwrap_or(0.0),
            element["w"].as_f64().unwrap_or(1.0),
            element["h"].as_f64().unwrap_or(1.0),
        ]
    });
    let x = element.map_or(num(command, "x"), |r| r[0]);
    let y = element.map_or(num(command, "y"), |r| r[1]);
    let mut rect = match verb {
        "clear" => [0.0, 0.0, 0.0, 0.0],
        "erase" if command.args.contains_key("id") => [0.0, 0.0, 0.0, 0.0],
        "box" | "highlight" | "ellipse" | "erase" => {
            element.unwrap_or([x, y, num(command, "w"), num(command, "h")])
        }
        "circle" if element.is_some() => element.unwrap_or([x, y, 1.0, 1.0]),
        "circle" => {
            let r = num(command, "r");
            [x - r, y - r, r * 2.0, r * 2.0]
        }
        "line" | "arrow" => {
            let (x1, y1, x2, y2) = element.map_or(
                (
                    num(command, "x1"),
                    num(command, "y1"),
                    num(command, "x2"),
                    num(command, "y2"),
                ),
                |r| (r[0], r[1], r[0] + r[2], r[1] + r[3]),
            );
            let curved = verb == "arrow"
                && command.args.get("straight").and_then(Value::as_bool) != Some(true);
            let control = if curved {
                [
                    (x1 + x2) * 0.5 - (y2 - y1) * 0.12,
                    (y1 + y2) * 0.5 + (x2 - x1) * 0.12,
                ]
            } else {
                [x1, y1]
            };
            let margin = if verb == "arrow" {
                11.0 + command
                    .args
                    .get("width")
                    .and_then(Value::as_f64)
                    .unwrap_or(3.0)
                    * 1.6
            } else {
                2.0
            };
            let min_x = x1.min(x2).min(control[0]);
            let min_y = y1.min(y2).min(control[1]);
            let max_x = x1.max(x2).max(control[0]);
            let max_y = y1.max(y2).max(control[1]);
            [
                min_x - margin,
                min_y - margin,
                max_x - min_x + margin * 2.0,
                max_y - min_y + margin * 2.0,
            ]
        }
        "pen" | "marker" | "stroke" => {
            let pts = points(command);
            let min_x = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
            let min_y = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_x = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            let max_y = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
            [
                min_x - 12.0,
                min_y - 12.0,
                max_x - min_x + 24.0,
                max_y - min_y + 24.0,
            ]
        }
        "step" => {
            let center = element.map_or([x, y], |r| [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5]);
            [
                center[0] - 18.0,
                center[1] - 18.0,
                36.0 + (text(command).chars().count() as f64 * 12.0),
                42.0,
            ]
        }
        "label" | "text" | "card" | "answer" => {
            let x = if element.is_some() || command.args.contains_key("x") {
                x
            } else {
                20.0
            };
            let y = element.map_or(
                if command.args.contains_key("y") {
                    y
                } else {
                    20.0
                },
                |r| r[1] + r[3] + 8.0,
            );
            let width = (f64::from(frame[0]) - x - 8.0).clamp(1.0, 520.0);
            let columns = (width / 11.0).floor().max(1.0) as usize;
            let rows = text(command)
                .lines()
                .map(|line| line.chars().count().max(1).div_ceil(columns))
                .sum::<usize>()
                .max(1);
            [
                x,
                y,
                width,
                (rows as f64 * 25.0 + 54.0).min((f64::from(frame[1]) - y).max(1.0)),
            ]
        }
        _ => return Err("bad_command: unsupported drawing shape".into()),
    };
    if !text(command).is_empty() && !["label", "text", "card", "answer", "step"].contains(&verb) {
        rect[2] = rect[2].max(text(command).chars().count() as f64 * 12.0);
        rect[3] += 30.0;
    }
    if [
        "box",
        "highlight",
        "ellipse",
        "circle",
        "arrow",
        "line",
        "stroke",
        "pen",
        "marker",
    ]
    .contains(&verb)
    {
        let margin = command
            .args
            .get("width")
            .and_then(Value::as_f64)
            .unwrap_or(3.0)
            * 0.5
            + 3.0;
        rect[0] -= margin;
        rect[1] -= margin;
        rect[2] += margin * 2.0;
        rect[3] += margin * 2.0;
    }
    let x0 = rect[0].clamp(0.0, f64::from(frame[0]));
    let y0 = rect[1].clamp(0.0, f64::from(frame[1]));
    let x1 = (rect[0] + rect[2]).clamp(x0, f64::from(frame[0]));
    let y1 = (rect[1] + rect[3]).clamp(y0, f64::from(frame[1]));
    Ok([x0, y0, x1 - x0, y1 - y0])
}

fn intersects(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && a[0] + a[2] > b[0] && a[1] < b[1] + b[3] && a[1] + a[3] > b[1]
}
fn contains(a: [f64; 4], b: [f64; 4]) -> bool {
    b[0] >= a[0] && b[1] >= a[1] && b[0] + b[2] <= a[0] + a[2] && b[1] + b[3] <= a[1] + a[3]
}
fn global_rect(mapping: Mapping, rect: [f64; 4]) -> [f64; 4] {
    let sx = mapping.region[2] / f64::from(mapping.frame[0]);
    let sy = mapping.region[3] / f64::from(mapping.frame[1]);
    [
        mapping.region[0] + rect[0] * sx,
        mapping.region[1] + rect[1] * sy,
        rect[2] * sx,
        rect[3] * sy,
    ]
}

#[derive(Clone, Copy)]
struct Color {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}
fn color(command: &Command, opacity: f64) -> Color {
    let name = command
        .args
        .get("color")
        .and_then(Value::as_str)
        .unwrap_or("mint");
    let (r, g, b, alpha) = match name {
        "red" => (255, 80, 80, 255),
        "orange" => (255, 160, 64, 255),
        "yellow" => (255, 224, 70, 255),
        "green" => (70, 210, 110, 255),
        "mint" => (90, 235, 190, 255),
        "teal" => (30, 190, 175, 255),
        "cyan" => (70, 220, 255, 255),
        "blue" => (75, 145, 255, 255),
        "indigo" => (120, 110, 245, 255),
        "purple" => (185, 100, 245, 255),
        "pink" => (250, 120, 195, 255),
        "brown" => (170, 115, 75, 255),
        "gray" => (170, 175, 185, 255),
        "white" => (255, 255, 255, 255),
        "black" => (20, 23, 30, 255),
        hex if hex.starts_with('#') && (hex.len() == 7 || hex.len() == 9) => {
            let component = |a, b| u8::from_str_radix(&hex[a..b], 16).unwrap_or(255);
            (
                component(1, 3),
                component(3, 5),
                component(5, 7),
                if hex.len() == 9 { component(7, 9) } else { 255 },
            )
        }
        _ => (90, 235, 190, 255),
    };
    Color {
        r,
        g,
        b,
        a: (f64::from(alpha) * opacity.clamp(0.0, 1.0)) as u8,
    }
}

struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
    clip: Option<[i32; 4]>,
}
impl Canvas {
    fn new(width: usize, height: usize) -> Result<Self, String> {
        let count = width
            .checked_mul(height)
            .filter(|count| *count <= 33_554_432)
            .ok_or("drawing surface exceeds 32 megapixels")?;
        if width == 0 || height == 0 {
            return Err("drawing surface is empty".into());
        }
        Ok(Self {
            width,
            height,
            pixels: vec![0; count * 4],
            clip: None,
        })
    }
    fn blend(&mut self, x: i32, y: i32, c: Color, coverage: f64) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        if self
            .clip
            .is_some_and(|r| x < r[0] || y < r[1] || x >= r[2] || y >= r[3])
        {
            return;
        }
        let a = (f64::from(c.a) * coverage.clamp(0.0, 1.0)).round() as u32;
        let inverse = 255 - a;
        let i = (y as usize * self.width + x as usize) * 4;
        for (channel, source) in [c.b, c.g, c.r].into_iter().enumerate() {
            self.pixels[i + channel] =
                ((u32::from(source) * a + u32::from(self.pixels[i + channel]) * inverse + 127)
                    / 255) as u8;
        }
        self.pixels[i + 3] =
            (a + (u32::from(self.pixels[i + 3]) * inverse + 127) / 255).min(255) as u8;
    }
    fn line(&mut self, a: [f64; 2], b: [f64; 2], width: f64, c: Color) {
        let radius = width.max(1.0) / 2.0;
        let min_x = (a[0].min(b[0]) - radius - 1.0).floor().max(0.0) as i32;
        let max_x = (a[0].max(b[0]) + radius + 1.0)
            .ceil()
            .min(self.width as f64) as i32;
        let min_y = (a[1].min(b[1]) - radius - 1.0).floor().max(0.0) as i32;
        let max_y = (a[1].max(b[1]) + radius + 1.0)
            .ceil()
            .min(self.height as f64) as i32;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let length = dx * dx + dy * dy;
        for y in min_y..max_y {
            for x in min_x..max_x {
                let t = if length > 0.0 {
                    (((f64::from(x) + 0.5 - a[0]) * dx + (f64::from(y) + 0.5 - a[1]) * dy) / length)
                        .clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let distance = ((f64::from(x) + 0.5 - a[0] - t * dx).powi(2)
                    + (f64::from(y) + 0.5 - a[1] - t * dy).powi(2))
                .sqrt();
                self.blend(x, y, c, (radius + 0.5 - distance).clamp(0.0, 1.0));
            }
        }
    }
    fn fill(&mut self, rect: [f64; 4], c: Color) {
        let x0 = rect[0].floor().max(0.0) as i32;
        let y0 = rect[1].floor().max(0.0) as i32;
        let x1 = (rect[0] + rect[2]).ceil().min(self.width as f64) as i32;
        let y1 = (rect[1] + rect[3]).ceil().min(self.height as f64) as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                self.blend(x, y, c, 1.0);
            }
        }
    }
    fn outline(&mut self, rect: [f64; 4], width: f64, c: Color) {
        let [x, y, w, h] = rect;
        for (a, b) in [
            ([x, y], [x + w, y]),
            ([x + w, y], [x + w, y + h]),
            ([x + w, y + h], [x, y + h]),
            ([x, y + h], [x, y]),
        ] {
            self.line(a, b, width, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::protocol::WireCommand;
    fn request(line: &str) -> DrawRequest {
        DrawRequest {
            command: WireCommand {
                cmd_id: "draw".into(),
                line: line.into(),
                seq: Some(1),
                frame_seq: Some(1),
                mode: None,
                confirmed: None,
                element: None,
                target: None,
                activate: None,
            },
            mapping: Mapping {
                region: [-500.0, 0.0, 1000.0, 800.0],
                frame: [1000, 800],
            },
            elements: vec![],
            secure_rects: vec![],
            allowed: None,
        }
    }
    #[test]
    fn fake_surface_acknowledges_only_valid_safe_drawings() {
        let mut overlay = Overlay::new(true).unwrap();
        assert_eq!(
            overlay
                .draw(&request("box 10 20 100 50 @one keep"))
                .unwrap()["via"],
            "overlay"
        );
        let mut secure = request("box 10 20 100 50");
        secure.secure_rects.push([20, 25, 10, 10]);
        assert!(
            overlay
                .draw(&secure)
                .unwrap_err()
                .contains("draw_secure_field")
        );
        assert_eq!(overlay.scene.marks.len(), 1);
        assert!(overlay.draw(&request("box -10 20 10 10")).is_err());
        assert!(overlay.draw(&request("clear")).is_ok());
        assert!(overlay.scene.marks.is_empty());
    }
    #[test]
    fn every_parser_shape_can_be_staged() {
        let scene = Scene::new();
        for line in [
            "box 10 10 50 30",
            "highlight 10 10 50 30",
            "circle 50 50 20",
            "ellipse 10 10 50 30",
            "line 10 10 100 100",
            "arrow 10 10 100 100",
            "stroke 10 10 40 30 80 10",
            "step 1 50 50",
            "label 10 10 \"hello\"",
            "card 10 10 \"hello\"",
            "text 10 10 \"hello\"",
            "pen 10 10 20 20 10 -10",
            "marker 10 10 20 20",
            "answer \"hello\"",
            "erase @gone",
            "clear",
        ] {
            assert!(
                scene
                    .stage(&request(&line.replace("\\\"", "\"")), Instant::now())
                    .is_ok(),
                "{line}"
            );
        }
    }
    #[test]
    fn curved_arrow_bounds_cover_its_bend_and_reject_secure_fields_below_endpoints() {
        let request = request("arrow 20 200 980 200");
        let scene = Scene::new().stage(&request, Instant::now()).unwrap();
        let bounds = scene.marks[0].bounds;
        for i in 0..=100 {
            let t = f64::from(i) / 100.0;
            let point = [
                (1.0 - t).powi(2) * 20.0 + 2.0 * (1.0 - t) * t * 500.0 + t.powi(2) * 980.0,
                (1.0 - t).powi(2) * 200.0 + 2.0 * (1.0 - t) * t * 315.2 + t.powi(2) * 200.0,
                0.1,
                0.1,
            ];
            assert!(contains(bounds, point));
        }
        let mut protected = request;
        protected.secure_rects.push([495, 250, 10, 10]);
        assert!(
            Scene::new()
                .stage(&protected, Instant::now())
                .err()
                .expect("secure field below the arrow bend must be rejected")
                .contains("draw_secure_field")
        );
    }
    #[test]
    fn raster_is_premultiplied_and_negative_monitor_origins_map() {
        let mut canvas = Canvas::new(10, 10).unwrap();
        canvas.blend(
            2,
            3,
            Color {
                r: 200,
                g: 100,
                b: 50,
                a: 128,
            },
            1.0,
        );
        let pixel = &canvas.pixels[(3 * 10 + 2) * 4..(3 * 10 + 2) * 4 + 4];
        assert_eq!(pixel, [25, 50, 100, 128]);
        assert_eq!(
            global_rect(request("clear").mapping, [10.0, 20.0, 30.0, 40.0]),
            [-490.0, 20.0, 30.0, 40.0]
        );
    }
    #[test]
    fn pixel_clipping_cannot_paint_outside_the_security_checked_rectangle() {
        let mut canvas = Canvas::new(20, 20).unwrap();
        canvas.clip = Some([5, 5, 10, 10]);
        canvas.fill(
            [0.0, 0.0, 20.0, 20.0],
            Color {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
        );
        for y in 0..20 {
            for x in 0..20 {
                assert_eq!(
                    canvas.pixels[(y * 20 + x) * 4 + 3] != 0,
                    (5..10).contains(&x) && (5..10).contains(&y)
                );
            }
        }
    }
    #[test]
    fn retained_budget_is_freed_by_rectangle_erase_and_named_replacement() {
        let mut overlay = Overlay::new(true).unwrap();
        for n in 0..8 {
            overlay
                .draw(&request(&format!("box 100 100 40 40 @m{n} keep")))
                .unwrap();
        }
        assert!(
            overlay
                .draw(&request("box 200 200 40 40 @ninth keep"))
                .is_err()
        );
        overlay.draw(&request("erase 80 80 100 100")).unwrap();
        assert!(overlay.scene.marks.is_empty());
        assert!(
            overlay
                .draw(&request("box 200 200 40 40 @ninth keep"))
                .is_ok()
        );
        overlay
            .draw(&request("box 300 300 40 40 @ninth keep"))
            .unwrap();
        assert_eq!(overlay.scene.marks.len(), 1);
    }
    #[test]
    fn fresh_secure_fields_remove_existing_marks_and_element_coordinates_follow_identity() {
        let mut overlay = Overlay::new(true).unwrap();
        let mut anchored = request("box #1 @moving keep");
        anchored.command.element = Some(freefall_client_core::protocol::ElementRef {
            table: "one".into(),
            n: 1,
        });
        let element = AxElement {
            n: Some(1),
            role: "button".into(),
            id: Some("save".into()),
            x: 100,
            y: 100,
            w: 80,
            h: 30,
            ..Default::default()
        };
        anchored.elements.push(element.clone());
        overlay.draw(&anchored).unwrap();
        let moved = AxElement {
            x: 200,
            y: 150,
            ..element
        };
        overlay
            .refresh(DrawRefresh {
                mapping: anchored.mapping,
                elements: vec![moved],
                secure_rects: vec![],
                allowed: None,
            })
            .unwrap();
        assert_eq!(overlay.scene.marks[0].command.args["element"]["x"], 200);
        overlay
            .refresh(DrawRefresh {
                mapping: anchored.mapping,
                elements: vec![],
                secure_rects: vec![],
                allowed: None,
            })
            .unwrap();
        assert!(overlay.scene.marks.is_empty());
        overlay
            .draw(&request("box 100 100 40 40 @secure keep"))
            .unwrap();
        overlay
            .refresh(DrawRefresh {
                mapping: anchored.mapping,
                elements: vec![],
                secure_rects: vec![[110, 110, 20, 20]],
                allowed: None,
            })
            .unwrap();
        assert!(overlay.scene.marks.is_empty());
    }
}
