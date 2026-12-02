//! Draft-only pure model for screenshot markup.
//!
//! Intended destination: `browser/markup.rs`. It deliberately has no GPUI,
//! WebView, request, or entity dependency. The editor owns pointer capture and
//! converts canvas coordinates through `ImageContentRect` before calling this
//! model.

use std::io::Cursor;

use base64::Engine as _;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

use super::design::Shot;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageContentRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ImageContentRect {
    /// Pointer-down uses this to reject letterbox space. Continuing a drag
    /// still uses `normalize`, which intentionally clamps to an image edge.
    pub fn contains(self, x: f32, y: f32) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.
            && self.height > 0.
            && x >= self.x
            && x <= self.x + self.width
            && y >= self.y
            && y <= self.y + self.height
    }

    /// Converts a canvas point into the image content coordinate system. The
    /// returned coordinate is clamped, so a drag beginning in letterbox space
    /// cannot produce marks outside the source image.
    pub fn normalize(self, x: f32, y: f32) -> Option<Point> {
        if !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.
            || self.height <= 0.
        {
            return None;
        }
        let nx = ((x - self.x) / self.width).clamp(0., 1.);
        let ny = ((y - self.y) / self.height).clamp(0., 1.);
        (nx.is_finite() && ny.is_finite()).then_some(Point { x: nx, y: ny })
    }

    pub fn denormalize(self, point: Point) -> (f32, f32) {
        (
            self.x + point.x * self.width,
            self.y + point.y * self.height,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn bounded(self) -> Option<Self> {
        (self.x.is_finite() && self.y.is_finite()).then_some(Self {
            x: self.x.clamp(0., 1.),
            y: self.y.clamp(0., 1.),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tool {
    Pen,
    Rectangle,
    Ellipse,
    Arrow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Color(pub [u8; 4]);

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub tool: Tool,
    /// Pen points are a polyline. Shape marks retain exactly their drag start
    /// and end, preserving reverse drags for later UI redraw.
    pub points: Vec<Point>,
    pub color: Color,
    /// Width is normalized against the smaller source dimension.
    pub width: f32,
}

impl Mark {
    pub fn new(tool: Tool, points: Vec<Point>, color: Color, width: f32) -> Option<Self> {
        let valid_count = match tool {
            Tool::Pen => !points.is_empty(),
            // A shape is defined by exactly one drag. Silently ignoring extra
            // points would make a future pointer-sampling bug invisible.
            _ => points.len() == 2,
        };
        if !valid_count || !width.is_finite() || width <= 0. {
            return None;
        }
        let points = points
            .into_iter()
            .map(Point::bounded)
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            tool,
            points,
            color,
            width: width.clamp(0.001, 0.2),
        })
    }

    /// Uses the same generated geometry as PNG rendering, so the GPUI canvas
    /// can paint a live preview without maintaining a second coordinate model.
    pub fn canvas_points(&self, content: ImageContentRect) -> Vec<(f32, f32)> {
        self.points
            .iter()
            .copied()
            .map(|point| content.denormalize(point))
            .collect()
    }

    /// Returns one path for a pen, rectangle, or ellipse. An arrow returns its
    /// shaft followed by two head paths. A one-point pen remains a dot path.
    pub fn canvas_paths(&self, content: ImageContentRect) -> Vec<Vec<(f32, f32)>> {
        normalized_paths(self)
            .into_iter()
            .map(|path| {
                path.into_iter()
                    .map(|point| content.denormalize(point))
                    .collect()
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct Markup {
    pub source_shot_id: String,
    pub width: u32,
    pub height: u32,
    pub marks: Vec<Mark>,
}

impl Markup {
    pub fn from_shot(shot: &Shot) -> Self {
        Self {
            source_shot_id: shot.id.clone(),
            width: shot.width,
            height: shot.height,
            marks: Vec::new(),
        }
    }

    pub fn push(&mut self, mark: Mark) {
        self.marks.push(mark);
    }

    /// Removes one complete mark. A drag is a single undo unit regardless of
    /// the number of sampled pen points.
    pub fn undo(&mut self) -> Option<Mark> {
        self.marks.pop()
    }

    pub fn render_copy(&self, source: &Shot) -> Result<Shot, String> {
        if source.id != self.source_shot_id
            || source.width != self.width
            || source.height != self.height
        {
            return Err("Screenshot source changed".into());
        }
        let bytes = decode_png(&source.png_data_url)?;
        let image = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        if image.width() != self.width || image.height() != self.height {
            return Err("Screenshot dimensions changed".into());
        }
        let mut canvas = image.to_rgba8();
        for mark in &self.marks {
            paint_mark(&mut canvas, mark);
        }
        let mut output = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(canvas)
            .write_to(&mut output, ImageFormat::Png)
            .map_err(|error| error.to_string())?;
        Ok(Shot {
            id: uuid::Uuid::new_v4().to_string(),
            png_data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(output.into_inner())
            ),
            width: self.width,
            height: self.height,
        })
    }
}

fn decode_png(data_url: &str) -> Result<Vec<u8>, String> {
    let encoded = data_url
        .strip_prefix("data:image/png;base64,")
        .ok_or_else(|| "Screenshot is not a PNG data URL".to_owned())?;
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|error| error.to_string())
}

fn paint_mark(image: &mut RgbaImage, mark: &Mark) {
    let radius = (mark.width * image.width().min(image.height()) as f32 / 2.)
        .ceil()
        .max(1.) as i32;
    let color = Rgba(mark.color.0);
    let content = ImageContentRect {
        x: 0.,
        y: 0.,
        // Raster coordinates name pixel centers. A 1×1 image therefore has
        // a zero-span coordinate system, rather than an imaginary x/y=1
        // pixel which clipping would discard.
        width: image.width().saturating_sub(1) as f32,
        height: image.height().saturating_sub(1) as f32,
    };
    for path in mark.canvas_paths(content) {
        let mut points = path
            .into_iter()
            .map(|(x, y)| (x.round() as i32, y.round() as i32));
        let Some(first) = points.next() else { continue };
        let mut previous = first;
        let mut drew_segment = false;
        for next in points {
            draw_line(image, previous, next, radius, color);
            previous = next;
            drew_segment = true;
        }
        if !drew_segment {
            draw_disk(image, first.0, first.1, radius, color);
        }
    }
}

fn normalized_paths(mark: &Mark) -> Vec<Vec<Point>> {
    match mark.tool {
        Tool::Pen => vec![mark.points.clone()],
        Tool::Rectangle => {
            let a = mark.points[0];
            let b = mark.points[1];
            let left = a.x.min(b.x);
            let right = a.x.max(b.x);
            let top = a.y.min(b.y);
            let bottom = a.y.max(b.y);
            vec![vec![
                Point { x: left, y: top },
                Point { x: right, y: top },
                Point {
                    x: right,
                    y: bottom,
                },
                Point { x: left, y: bottom },
                Point { x: left, y: top },
            ]]
        }
        Tool::Ellipse => {
            let a = mark.points[0];
            let b = mark.points[1];
            let center = Point {
                x: (a.x + b.x) / 2.,
                y: (a.y + b.y) / 2.,
            };
            let rx = (a.x - b.x).abs().max(0.001) / 2.;
            let ry = (a.y - b.y).abs().max(0.001) / 2.;
            let segments = 48;
            vec![
                (0..=segments)
                    .map(|step| {
                        let theta = std::f32::consts::TAU * step as f32 / segments as f32;
                        Point {
                            x: center.x + rx * theta.cos(),
                            y: center.y + ry * theta.sin(),
                        }
                    })
                    .collect(),
            ]
        }
        Tool::Arrow => {
            let start = mark.points[0];
            let end = mark.points[1];
            let dx = end.x - start.x;
            let dy = end.y - start.y;
            let length = (dx * dx + dy * dy).sqrt().max(0.001);
            let size = (mark.width * 4.).max(0.03);
            let ux = dx / length;
            let uy = dy / length;
            let left = Point {
                x: end.x - ux * size + uy * size * 0.55,
                y: end.y - uy * size - ux * size * 0.55,
            }
            .bounded()
            .expect("finite arrow geometry");
            let right = Point {
                x: end.x - ux * size - uy * size * 0.55,
                y: end.y - uy * size + ux * size * 0.55,
            }
            .bounded()
            .expect("finite arrow geometry");
            vec![vec![start, end], vec![end, left], vec![end, right]]
        }
    }
}

fn draw_line(
    image: &mut RgbaImage,
    (mut x0, mut y0): (i32, i32),
    (x1, y1): (i32, i32),
    radius: i32,
    color: Rgba<u8>,
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error = dx + dy;
    loop {
        draw_disk(image, x0, y0, radius, color);
        if x0 == x1 && y0 == y1 {
            break;
        }
        let twice = error * 2;
        if twice >= dy {
            error += dy;
            x0 += sx;
        }
        if twice <= dx {
            error += dx;
            y0 += sy;
        }
    }
}

fn draw_disk(image: &mut RgbaImage, x: i32, y: i32, radius: i32, color: Rgba<u8>) {
    for py in y - radius..=y + radius {
        for px in x - radius..=x + radius {
            if (px - x).pow(2) + (py - y).pow(2) <= radius.pow(2)
                && px >= 0
                && py >= 0
                && (px as u32) < image.width()
                && (py as u32) < image.height()
            {
                image.put_pixel(px as u32, py as u32, color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(width: u32, height: u32) -> Shot {
        let image = RgbaImage::from_pixel(width, height, Rgba([240, 240, 240, 255]));
        let mut encoded = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        Shot {
            id: "source".into(),
            png_data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(encoded.into_inner())
            ),
            width,
            height,
        }
    }
    fn mark(tool: Tool, points: Vec<Point>) -> Mark {
        Mark::new(tool, points, Color([224, 68, 68, 255]), 0.04).unwrap()
    }
    fn pixels(shot: &Shot) -> RgbaImage {
        image::load_from_memory(&decode_png(&shot.png_data_url).unwrap())
            .unwrap()
            .to_rgba8()
    }

    #[test]
    fn normalizes_against_content_rect_and_excludes_letterbox() {
        let rect = ImageContentRect {
            x: 100.,
            y: 20.,
            width: 400.,
            height: 200.,
        };
        assert_eq!(rect.normalize(300., 120.), Some(Point { x: 0.5, y: 0.5 }));
        assert_eq!(rect.normalize(0., 999.), Some(Point { x: 0., y: 1. }));
        assert!(rect.contains(100., 20.));
        assert!(!rect.contains(99., 20.));
        assert_eq!(rect.denormalize(Point { x: 0.5, y: 0.5 }), (300., 120.));
    }

    #[test]
    fn every_tool_renders_forward_and_reverse_drags() {
        for tool in [Tool::Pen, Tool::Rectangle, Tool::Ellipse, Tool::Arrow] {
            let source = shot(80, 40);
            let start = Point { x: 0.1, y: 0.2 };
            let end = Point { x: 0.9, y: 0.8 };
            for (from, to) in [(start, end), (end, start)] {
                let mut markup = Markup::from_shot(&source);
                markup.push(mark(tool, vec![from, to]));
                let copy = markup.render_copy(&source).unwrap();
                assert_ne!(pixels(&copy), pixels(&source), "{tool:?}");
                assert_eq!((copy.width, copy.height), (80, 40));
            }
        }
    }

    #[test]
    fn undo_removes_one_completed_stroke() {
        let source = shot(20, 20);
        let mut markup = Markup::from_shot(&source);
        markup.push(mark(
            Tool::Pen,
            vec![Point { x: 0., y: 0. }, Point { x: 1., y: 1. }],
        ));
        markup.push(mark(
            Tool::Arrow,
            vec![Point { x: 0., y: 1. }, Point { x: 1., y: 0. }],
        ));
        assert_eq!(markup.marks.len(), 2);
        markup.undo();
        assert_eq!(markup.marks.len(), 1);
        assert!(markup.undo().is_some());
        assert!(markup.undo().is_none());
        assert_eq!(
            pixels(&markup.render_copy(&source).unwrap()),
            pixels(&source)
        );
    }

    #[test]
    fn shapes_reject_extra_sampled_points_and_arrow_paths_stay_in_bounds() {
        assert!(
            Mark::new(
                Tool::Rectangle,
                vec![
                    Point::default(),
                    Point { x: 1., y: 1. },
                    Point { x: 0.5, y: 0.5 }
                ],
                Color([0, 0, 0, 255]),
                0.02,
            )
            .is_none()
        );
        let arrow = mark(
            Tool::Arrow,
            vec![Point { x: 0., y: 0. }, Point { x: 1., y: 0. }],
        );
        for point in normalized_paths(&arrow).into_iter().flatten() {
            assert!((0. ..=1.).contains(&point.x));
            assert!((0. ..=1.).contains(&point.y));
        }
    }

    #[test]
    fn a_one_pixel_screenshot_can_be_marked_at_its_only_pixel() {
        let source = shot(1, 1);
        let mut markup = Markup::from_shot(&source);
        markup.push(mark(Tool::Pen, vec![Point { x: 1., y: 1. }]));
        let copy = markup.render_copy(&source).unwrap();
        assert_ne!(pixels(&copy), pixels(&source));
    }

    #[test]
    fn saved_copy_keeps_original_and_rejects_stale_source() {
        let source = shot(32, 48);
        let mut markup = Markup::from_shot(&source);
        markup.push(mark(
            Tool::Rectangle,
            vec![Point { x: 0.1, y: 0.1 }, Point { x: 0.9, y: 0.9 }],
        ));
        let copy = markup.render_copy(&source).unwrap();
        assert_ne!(copy.png_data_url, source.png_data_url);
        assert_eq!(pixels(&source).get_pixel(0, 0), &Rgba([240, 240, 240, 255]));
        let changed = Shot {
            id: "other".into(),
            ..source
        };
        assert!(markup.render_copy(&changed).is_err());
    }
}
