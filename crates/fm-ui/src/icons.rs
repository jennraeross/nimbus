//! Small vector icons drawn with egui's painter, centered in the rect they are given.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, epaint::PathStroke};

use fm_core::Entry;
use fm_core::EntryKind;

use crate::palette::Palette;

fn at(rect: Rect, x: f32, y: f32) -> Pos2 {
    let unit = rect.width().min(rect.height()) / 16.0;
    Pos2::new(
        rect.center().x + (x - 8.0) * unit,
        rect.center().y + (y - 8.0) * unit,
    )
}

fn scale(rect: Rect) -> f32 {
    rect.width().min(rect.height()) / 16.0
}

fn poly(painter: &Painter, rect: Rect, color: Color32, weight: f32, points: &[(f32, f32)]) {
    let pts: Vec<Pos2> = points.iter().map(|&(x, y)| at(rect, x, y)).collect();
    painter.add(Shape::line(pts, Stroke::new(weight, color)));
}

fn circle(painter: &Painter, rect: Rect, color: Color32, weight: f32, x: f32, y: f32, r: f32) {
    painter.circle_stroke(at(rect, x, y), r * scale(rect), Stroke::new(weight, color));
}

fn dot(painter: &Painter, rect: Rect, color: Color32, x: f32, y: f32, r: f32) {
    painter.circle_filled(at(rect, x, y), r * scale(rect), color);
}

fn cubic(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2) -> Vec<Pos2> {
    let mut out = Vec::with_capacity(12);
    for step in 0..=10 {
        let t = step as f32 / 10.0;
        let u = 1.0 - t;
        let x =
            u * u * u * p0.x + 3.0 * u * u * t * p1.x + 3.0 * u * t * t * p2.x + t * t * t * p3.x;
        let y =
            u * u * u * p0.y + 3.0 * u * u * t * p1.y + 3.0 * u * t * t * p2.y + t * t * t * p3.y;
        out.push(Pos2::new(x, y));
    }
    out
}

/// A filled folder icon.
pub fn folder(painter: &Painter, rect: Rect, color: Color32) {
    let unit = scale(rect);
    let min = Pos2::new(rect.center().x - 8.0 * unit, rect.center().y - 8.0 * unit);
    let body = Rect::from_min_max(
        Pos2::new(min.x + unit, min.y + 4.2 * unit),
        Pos2::new(min.x + 15.0 * unit, min.y + 13.8 * unit),
    );
    painter.rect_filled(body, 2.0, color);
    let tab = Rect::from_min_max(
        Pos2::new(min.x + unit, min.y + 2.2 * unit),
        Pos2::new(min.x + 6.2 * unit, min.y + 5.2 * unit),
    );
    painter.rect_filled(tab, 1.0, color);
}

/// A file page icon with a coloured accent bar.
pub fn file(painter: &Painter, rect: Rect, accent: Color32, paper: Color32, edge: Color32) {
    let unit = scale(rect);
    let min = Pos2::new(rect.center().x - 7.0 * unit, rect.center().y - 8.0 * unit);
    let page = Rect::from_min_max(
        Pos2::new(min.x + 1.0 * unit, min.y + 0.5 * unit),
        Pos2::new(min.x + 12.0 * unit, min.y + 15.5 * unit),
    );
    painter.rect_filled(page, 2.0, paper);
    painter.rect_stroke(page, 2.0, Stroke::new(1.1, edge), StrokeKind::Inside);
    let bar = Rect::from_min_max(
        Pos2::new(page.left() + 3.2 * unit, page.top() + 9.5 * unit),
        Pos2::new(page.left() + 7.8 * unit, page.top() + 11.5 * unit),
    );
    painter.rect_filled(bar, 1.0, accent);
}

/// Draws the icon for one file or folder entry.
pub fn entry_icon(painter: &Painter, rect: Rect, entry: &Entry, color: Color32, palette: &Palette) {
    match entry.kind {
        EntryKind::Dir => folder(painter, rect, color),
        EntryKind::File => file(painter, rect, color, palette.icon_paper, palette.icon_edge),
        EntryKind::Symlink => {
            painter.rect_stroke(
                rect.shrink(1.0),
                2.0,
                Stroke::new(1.2, color),
                StrokeKind::Inside,
            );
            poly(painter, rect, color, 1.4, &[(4.0, 11.0), (10.0, 5.0)]);
            poly(
                painter,
                rect,
                color,
                1.4,
                &[(6.5, 5.0), (10.0, 5.0), (10.0, 8.5)],
            );
        }
        EntryKind::Special => {
            painter.circle_stroke(rect.center(), rect.width() * 0.36, Stroke::new(1.3, color));
        }
    }
}

pub fn chevron_right(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[(6.0, 3.8), (10.4, 8.0), (6.0, 12.2)],
    );
}

pub fn chevron_left(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[(10.0, 3.8), (5.6, 8.0), (10.0, 12.2)],
    );
}

pub fn chevron_down(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[(3.8, 6.0), (8.0, 10.4), (12.2, 6.0)],
    );
}

pub fn close(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(painter, rect, color, weight, &[(4.0, 4.0), (12.0, 12.0)]);
    poly(painter, rect, color, weight, &[(12.0, 4.0), (4.0, 12.0)]);
}

pub fn menu(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    for y in [4.5, 8.0, 11.5] {
        poly(painter, rect, color, weight, &[(3.0, y), (13.0, y)]);
    }
}

pub fn plus(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(painter, rect, color, weight, &[(8.0, 3.0), (8.0, 13.0)]);
    poly(painter, rect, color, weight, &[(3.0, 8.0), (13.0, 8.0)]);
}

pub fn search(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    circle(painter, rect, color, weight, 7.0, 7.0, 4.6);
    poly(painter, rect, color, weight, &[(10.6, 10.6), (14.5, 14.5)]);
}

pub fn sliders(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    for (y, knob) in [(4.2, 5.5), (8.0, 10.5), (11.8, 6.5)] {
        poly(painter, rect, color, weight, &[(2.2, y), (13.8, y)]);
        poly(
            painter,
            rect,
            color,
            weight,
            &[(knob, y - 2.0), (knob, y + 2.0)],
        );
    }
}

pub fn sidebar(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    let unit = scale(rect);
    let min = Pos2::new(rect.center().x - 8.0 * unit, rect.center().y - 8.0 * unit);
    let frame = Rect::from_min_max(
        Pos2::new(min.x + 1.5 * unit, min.y + 2.8 * unit),
        Pos2::new(min.x + 14.5 * unit, min.y + 13.2 * unit),
    );
    painter.rect_stroke(frame, 1.5, Stroke::new(weight, color), StrokeKind::Inside);
    poly(painter, rect, color, weight, &[(6.2, 2.8), (6.2, 13.2)]);
}

pub fn eye(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    let unit = scale(rect);
    let start = at(rect, 1.5, 8.0);
    let end = at(rect, 14.5, 8.0);
    let c1 = at(rect, 3.4, 4.6);
    let c2 = at(rect, 6.0, 3.2);
    let mid = at(rect, 8.0, 3.2);
    let c3 = at(rect, 10.0, 3.2);
    let c4 = at(rect, 12.6, 4.6);
    let low1 = at(rect, 12.6, 11.4);
    let low2 = at(rect, 10.0, 12.8);
    let low_mid = at(rect, 8.0, 12.8);
    let low3 = at(rect, 6.0, 12.8);
    let low4 = at(rect, 3.4, 11.4);
    let mut pts = cubic(start, c1, c2, mid);
    pts.extend(cubic(mid, c3, c4, end));
    pts.extend(cubic(end, low1, low2, low_mid));
    pts.extend(cubic(low_mid, low3, low4, start));
    painter.add(Shape::line(pts, Stroke::new(weight, color)));
    painter.circle_filled(at(rect, 8.0, 8.0), 2.0 * unit, color);
}

pub fn sort_arrow(painter: &Painter, rect: Rect, color: Color32, weight: f32, descending: bool) {
    if descending {
        poly(painter, rect, color, weight, &[(8.0, 4.0), (8.0, 12.0)]);
        poly(
            painter,
            rect,
            color,
            weight,
            &[(4.6, 8.5), (8.0, 12.0), (11.4, 8.5)],
        );
    } else {
        poly(painter, rect, color, weight, &[(8.0, 12.0), (8.0, 4.0)]);
        poly(
            painter,
            rect,
            color,
            weight,
            &[(4.6, 7.5), (8.0, 4.0), (11.4, 7.5)],
        );
    }
}

pub fn filter(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (2.0, 3.0),
            (14.0, 3.0),
            (9.5, 8.5),
            (9.5, 13.0),
            (6.5, 11.5),
            (6.5, 8.5),
            (2.0, 3.0),
        ],
    );
}

pub fn pin(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (5.0, 2.0),
            (11.0, 2.0),
            (10.0, 7.0),
            (12.0, 9.0),
            (4.0, 9.0),
            (6.0, 7.0),
            (5.0, 2.0),
        ],
    );
    poly(painter, rect, color, weight, &[(8.0, 9.0), (8.0, 14.0)]);
}

pub fn play(painter: &Painter, rect: Rect, color: Color32) {
    poly(
        painter,
        rect,
        color,
        1.0,
        &[(6.2, 4.2), (11.6, 8.0), (6.2, 11.8), (6.2, 4.2)],
    );
}

pub fn grid(painter: &Painter, rect: Rect, color: Color32) {
    for (x, y) in [(3.0, 3.0), (9.0, 3.0), (3.0, 9.0), (9.0, 9.0)] {
        let tl = at(rect, x, y);
        let br = at(rect, x + 4.0, y + 4.0);
        painter.rect_filled(Rect::from_min_max(tl, br), 1.0, color);
    }
}

pub fn list(painter: &Painter, rect: Rect, color: Color32) {
    for y in [4.5, 8.0, 11.5] {
        let dot = at(rect, 3.0, y);
        painter.rect_filled(
            Rect::from_center_size(dot, Vec2::splat(scale(rect) * 2.0)),
            0.5,
            color,
        );
        poly(painter, rect, color, 1.6, &[(6.0, y), (13.5, y)]);
    }
}

pub fn columns(painter: &Painter, rect: Rect, color: Color32) {
    for x in [3.2, 6.9, 10.6] {
        let tl = at(rect, x, 3.4);
        let br = at(rect, x + 2.2, 12.6);
        painter.rect_filled(Rect::from_min_max(tl, br), 1.0, color);
    }
}

pub fn home(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[(2.0, 7.6), (8.0, 2.2), (14.0, 7.6)],
    );
    poly(
        painter,
        rect,
        color,
        weight,
        &[(4.0, 6.4), (4.0, 13.0), (12.0, 13.0), (12.0, 6.4)],
    );
}

pub fn desktop(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (2.0, 3.0),
            (14.0, 3.0),
            (14.0, 11.0),
            (2.0, 11.0),
            (2.0, 3.0),
        ],
    );
    poly(painter, rect, color, weight, &[(5.5, 14.0), (10.5, 14.0)]);
    poly(painter, rect, color, weight, &[(8.0, 11.0), (8.0, 14.0)]);
}

pub fn document(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (4.0, 2.0),
            (10.0, 2.0),
            (13.0, 5.0),
            (13.0, 14.0),
            (4.0, 14.0),
            (4.0, 2.0),
        ],
    );
    poly(painter, rect, color, weight, &[(6.5, 8.5), (10.5, 8.5)]);
    poly(painter, rect, color, weight, &[(6.5, 11.2), (10.5, 11.2)]);
}

pub fn download(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(painter, rect, color, weight, &[(8.0, 2.0), (8.0, 10.0)]);
    poly(
        painter,
        rect,
        color,
        weight,
        &[(4.5, 6.5), (8.0, 10.0), (11.5, 6.5)],
    );
    poly(painter, rect, color, weight, &[(3.0, 13.0), (13.0, 13.0)]);
}

pub fn image(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (2.0, 3.0),
            (14.0, 3.0),
            (14.0, 13.0),
            (2.0, 13.0),
            (2.0, 3.0),
        ],
    );
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (2.5, 11.0),
            (6.0, 7.5),
            (8.5, 10.0),
            (11.0, 7.5),
            (13.8, 11.0),
        ],
    );
    dot(painter, rect, color, 5.0, 5.8, 0.9);
}

/// A play triangle in a circle.
pub fn circle_play(painter: &Painter, rect: Rect, color: Color32) {
    painter.circle_stroke(rect.center(), rect.width() * 0.46, Stroke::new(1.4, color));
    play(painter, rect.shrink(rect.width() * 0.18), color);
}

pub fn keyboard(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (2.2, 4.6),
            (13.8, 4.6),
            (13.8, 11.4),
            (2.2, 11.4),
            (2.2, 4.6),
        ],
    );
    for x in [5.0, 8.0, 11.0] {
        dot(painter, rect, color, x, 7.0, 0.9);
    }
    poly(painter, rect, color, weight, &[(4.4, 10.0), (11.6, 10.0)]);
}

pub fn gear(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[
            (8.0, 2.0),
            (9.5, 4.5),
            (12.5, 4.8),
            (10.5, 7.2),
            (11.2, 10.0),
            (8.0, 8.7),
            (4.8, 10.0),
            (5.5, 7.2),
            (3.5, 4.8),
            (6.5, 4.5),
            (8.0, 2.0),
        ],
    );
    circle(painter, rect, color, weight, 8.0, 6.8, 1.7);
}

pub fn check(painter: &Painter, rect: Rect, color: Color32, weight: f32) {
    poly(
        painter,
        rect,
        color,
        weight,
        &[(3.2, 8.2), (6.5, 11.5), (12.8, 4.8)],
    );
}

/// The path stroke helper kept for callers that need a custom stroke.
pub fn stroke(color: Color32, weight: f32) -> PathStroke {
    Stroke::new(weight, color).into()
}
