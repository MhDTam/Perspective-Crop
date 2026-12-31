use image::{GrayImage, Luma, Pixel, Rgba, RgbaImage, imageops};
use imageproc::{
    contours::find_contours_with_threshold, contrast::otsu_level, distance_transform::Norm,
    edges::canny, geometry::convex_hull, morphology::close,
};

use crate::crop::{self, Corners, Point};

const DETECTION_SIZE: u32 = 800;
const EDGE_SAMPLES: usize = 24;

pub fn find_corners(photo: &RgbaImage) -> Option<Corners> {
    let (width, height) = crop::fit_size(photo.dimensions(), DETECTION_SIZE);
    if width.min(height) < 24 {
        return None;
    }
    let resized;
    let photo = if photo.dimensions() == (width, height) {
        photo
    } else {
        resized = imageops::resize(photo, width, height, imageops::FilterType::Triangle);
        &resized
    };

    let gray = GrayImage::from_fn(width, height, |x, y| photo.get_pixel(x, y).to_luma());
    let edges = canny(&gray, 12.0, 38.0);
    let closed_edges = close(&edges, Norm::LInf, 2);
    let level = otsu_level(&gray);
    let mut dark_regions = gray.clone();
    imageops::invert(&mut dark_regions);
    let background = border_color(photo);
    let color_regions = GrayImage::from_fn(width, height, |x, y| {
        Luma([color_distance(*photo.get_pixel(x, y), background)])
    });
    let color_level = u16::from(otsu_level(&color_regions));

    let mut best = None;
    for (mask, threshold) in [
        (&edges, 0),
        (&closed_edges, 0),
        (&gray, level),
        (&dark_regions, 254_u8.saturating_sub(level)),
        (&color_regions, color_level.max(5) as u8),
        (&color_regions, (color_level * 2 / 3).max(5) as u8),
    ] {
        rank_contours(photo, mask, threshold, &mut best);
    }

    best.map(|candidate: Candidate| candidate.corners)
}

struct Candidate {
    corners: Corners,
    score: f64,
}

fn rank_contours(photo: &RgbaImage, mask: &GrayImage, threshold: u8, best: &mut Option<Candidate>) {
    let width = f64::from(photo.width() - 1);
    let height = f64::from(photo.height() - 1);
    let frame_area = width * height;
    let shortest_edge = width.min(height) * 0.09;
    let min_contour_points = ((frame_area * 0.045).sqrt() * 2.0) as usize;
    let radius = (width.max(height) * 0.035).clamp(5.0, 28.0) as i32;

    for mut contour in find_contours_with_threshold::<i32>(mask, threshold) {
        if contour.points.len() < min_contour_points {
            continue;
        }
        // A border can visit the same pixel repeatedly at a junction.
        contour
            .points
            .sort_unstable_by_key(|point| (point.x, point.y));
        contour.points.dedup();
        let mut hull: Vec<_> = convex_hull(contour.points)
            .into_iter()
            .map(|p| Point::new(f64::from(p.x), f64::from(p.y)))
            .collect();
        let hull_area = signed_area(&hull);
        if hull_area < 0.0 {
            hull.reverse();
        }
        let hull_area = hull_area.abs();
        if hull.len() < 4 || !(frame_area * 0.045..frame_area * 0.992).contains(&hull_area) {
            continue;
        }
        let mut reduced = hull.clone();
        while reduced.len() > 4 {
            // Drop the vertex that changes the area the least. Rounded corners can then be
            // recovered by intersecting the straight sides of the resulting quadrilateral.
            let index = (0..reduced.len())
                .min_by(|&a, &b| {
                    let loss = |i| {
                        let before = reduced[(i + reduced.len() - 1) % reduced.len()];
                        let after = reduced[(i + 1) % reduced.len()];
                        cross(
                            difference(reduced[i], before),
                            difference(after, reduced[i]),
                        )
                        .abs()
                    };
                    loss(a).total_cmp(&loss(b))
                })
                .unwrap();
            reduced.remove(index);
        }
        let quad: Corners = reduced.try_into().unwrap();
        let area = signed_area(&quad);
        if area < 0.78 * hull_area {
            continue;
        }
        let sides = std::array::from_fn::<_, 4, _>(|i| Side::new(quad[i], quad[(i + 1) % 4]));
        let shortest = sides
            .iter()
            .map(|side| side.length)
            .fold(f64::INFINITY, f64::min);
        let longest = sides.iter().map(|side| side.length).fold(0.0, f64::max);
        if shortest < shortest_edge
            || shortest < longest * 0.19
            || (0..4).any(|i| cross(sides[i].direction, sides[(i + 1) % 4].direction) < 0.28)
        {
            continue;
        }

        let sides = sides.map(|side| align_to_hull(side, &hull, f64::from(radius)));
        let Some([a, b, c, d]) = fit_sides(photo, sides, radius) else {
            continue;
        };
        let [
            Some(top_left),
            Some(top_right),
            Some(bottom_right),
            Some(bottom_left),
        ] = [
            d.intersection(a),
            a.intersection(b),
            b.intersection(c),
            c.intersection(d),
        ]
        else {
            continue;
        };
        let mut refined = [top_left, top_right, bottom_right, bottom_left];
        if refined.iter().zip(quad).any(|(&point, initial)| {
            let change = difference(point, initial);
            change.x.hypot(change.y) > f64::from(radius) * 1.4
                || !(-2.0..=width + 2.0).contains(&point.x)
                || !(-2.0..=height + 2.0).contains(&point.y)
        }) {
            continue;
        }
        orient(&mut refined);
        let normalized = refined.map(|p| {
            Point::new(
                (p.x / width).clamp(0.0, 1.0),
                (p.y / height).clamp(0.0, 1.0),
            )
        });
        if !crop::valid(normalized) {
            continue;
        }

        let support = (a.score + b.score + c.score + d.score) / 4.0;
        let score = (signed_area(&refined) / frame_area).sqrt() * support;
        if best
            .as_ref()
            .is_none_or(|candidate| score > candidate.score)
        {
            *best = Some(Candidate {
                corners: normalized,
                score,
            });
        }
    }
}

fn align_to_hull(rough: Side, hull: &[Point], radius: f64) -> Side {
    // A long hull segment follows the straight edge more closely than a chord through
    // two rounded or beveled corners. Extend that segment over the full side.
    let segment = hull
        .iter()
        .zip(hull.iter().cycle().skip(1))
        .map(|(&start, &end)| Side::new(start, end))
        .filter(|edge| {
            let middle = difference(edge.at(0.5, 0.0), rough.start);
            edge.length > rough.length * 0.24
                && dot(edge.direction, rough.direction) > 0.97
                && dot(middle, rough.normal).abs() < radius
                && (0.0..=rough.length).contains(&dot(middle, rough.direction))
        })
        .max_by(|a, b| a.length.total_cmp(&b.length));
    let Some(edge) = segment else { return rough };
    let start = dot(difference(rough.start, edge.start), edge.direction);
    let end = dot(difference(rough.at(1.0, 0.0), edge.start), edge.direction);
    Side::new(
        edge.at(start / edge.length, 0.0),
        edge.at(end / edge.length, 0.0),
    )
}

#[derive(Clone, Copy)]
struct Side {
    start: Point,
    direction: Point,
    normal: Point,
    length: f64,
}

impl Side {
    fn new(start: Point, end: Point) -> Self {
        let delta = difference(end, start);
        let length = delta.x.hypot(delta.y);
        let direction = Point::new(delta.x / length, delta.y / length);
        Self {
            start,
            direction,
            normal: Point::new(-direction.y, direction.x),
            length,
        }
    }

    fn at(self, fraction: f64, offset: f64) -> Point {
        let along = fraction * self.length;
        Point::new(
            self.start.x + self.direction.x * along + self.normal.x * offset,
            self.start.y + self.direction.y * along + self.normal.y * offset,
        )
    }
}

#[derive(Clone, Copy)]
struct FittedSide {
    side: Side,
    score: f64,
}

impl FittedSide {
    fn intersection(self, other: Self) -> Option<Point> {
        let a = self.side;
        let b = other.side;
        let determinant = cross(a.direction, b.direction);
        if determinant.abs() < 0.2 {
            return None;
        }
        let along = cross(difference(b.start, a.start), b.direction) / determinant;
        Some(a.at(along / a.length, 0.0))
    }
}

#[derive(Clone, Copy)]
struct EdgeSample {
    fraction: f64,
    offset: f64,
    strength: f64,
}

fn fit_sides(photo: &RgbaImage, sides: [Side; 4], radius: i32) -> Option<[FittedSide; 4]> {
    let [a, b, c, d] = sides;
    Some([
        fit_side(photo, a, radius)?,
        fit_side(photo, b, radius)?,
        fit_side(photo, c, radius)?,
        fit_side(photo, d, radius)?,
    ])
}

fn fit_side(photo: &RgbaImage, side: Side, radius: i32) -> Option<FittedSide> {
    let mut samples = Vec::with_capacity(EDGE_SAMPLES);
    for i in 0..EDGE_SAMPLES {
        let fraction = 0.12 + 0.76 * i as f64 / (EDGE_SAMPLES - 1) as f64;
        let preferred = (-radius..=radius)
            .filter_map(|offset| {
                let offset = f64::from(offset);
                let inside = pixel_at(photo, side.at(fraction, offset + 1.5))?;
                let outside = pixel_at(photo, side.at(fraction, offset - 1.5))?;
                Some(EdgeSample {
                    fraction,
                    offset,
                    strength: f64::from(color_distance(inside, outside)),
                })
            })
            .max_by(|a, b| {
                // Saturate high contrast so a printed line inside the card does not pull in
                // a side that is already aligned to the physical boundary.
                let strength =
                    |s: &EdgeSample| s.strength.min(65.0) / (1.0 + 0.065 * s.offset.abs());
                strength(a).total_cmp(&strength(b))
            });
        if let Some(sample) = preferred.filter(|sample| sample.strength >= 8.0) {
            samples.push(sample);
        }
    }

    // Fit the small displacement along the side's normal, then remove isolated texture edges.
    if samples.len() < EDGE_SAMPLES * 3 / 5 {
        return None;
    }
    let (offset, slope) = fit_offsets(&samples);
    samples.retain(|s| (s.offset - offset - s.fraction * slope).abs() <= 1.8);
    if samples.len() < EDGE_SAMPLES * 3 / 5 {
        return None;
    }
    let (offset, slope) = fit_offsets(&samples);
    let contrast: f64 =
        samples.iter().map(|s| s.strength.min(65.0)).sum::<f64>() / samples.len() as f64;
    let coverage = samples.len() as f64 / EDGE_SAMPLES as f64;
    Some(FittedSide {
        side: Side::new(side.at(0.0, offset), side.at(1.0, offset + slope)),
        score: coverage * (0.65 + 0.35 * contrast / 65.0),
    })
}

fn fit_offsets(samples: &[EdgeSample]) -> (f64, f64) {
    let count = samples.len() as f64;
    let fraction_mean = samples.iter().map(|s| s.fraction).sum::<f64>() / count;
    let offset_mean = samples.iter().map(|s| s.offset).sum::<f64>() / count;
    let (covariance, variance) = samples
        .iter()
        .fold((0.0, 0.0), |(covariance, variance), s| {
            let x = s.fraction - fraction_mean;
            (covariance + x * (s.offset - offset_mean), variance + x * x)
        });
    let slope = covariance / variance;
    (offset_mean - slope * fraction_mean, slope)
}

fn orient(corners: &mut Corners) {
    let sides = std::array::from_fn::<_, 4, _>(|i| Side::new(corners[i], corners[(i + 1) % 4]));
    // Use the more horizontal pair of sides for the top and bottom of the preview.
    let horizontal_pair = usize::from(
        sides[0].direction.x.abs() + sides[2].direction.x.abs()
            < sides[1].direction.x.abs() + sides[3].direction.x.abs(),
    );
    let opposite = horizontal_pair + 2;
    let top = if sides[horizontal_pair].at(0.5, 0.0).y < sides[opposite].at(0.5, 0.0).y {
        horizontal_pair
    } else {
        opposite
    };
    corners.rotate_left(top);
}

fn border_color(photo: &RgbaImage) -> Rgba<u8> {
    let last_x = photo.width() - 1;
    let last_y = photo.height() - 1;
    let border = (0..=last_x)
        .flat_map(|x| [(x, 0), (x, last_y)])
        .chain((1..last_y).flat_map(|y| [(0, y), (last_x, y)]));
    let mut channels: [Vec<u8>; 4] = Default::default();
    for (x, y) in border {
        for (channel, &value) in channels.iter_mut().zip(photo.get_pixel(x, y).channels()) {
            channel.push(value);
        }
    }
    Rgba(channels.map(|mut channel| {
        let mid = channel.len() / 2;
        *channel.select_nth_unstable(mid).1
    }))
}

fn pixel_at(photo: &RgbaImage, point: Point) -> Option<Rgba<u8>> {
    if !(0.0..=f64::from(photo.width() - 1)).contains(&point.x)
        || !(0.0..=f64::from(photo.height() - 1)).contains(&point.y)
    {
        return None;
    }
    Some(*photo.get_pixel(point.x.round() as u32, point.y.round() as u32))
}

fn color_distance(a: Rgba<u8>, b: Rgba<u8>) -> u8 {
    a.0.into_iter()
        .zip(b.0)
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap()
}

fn signed_area(points: &[Point]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(&a, &b)| cross(a, b))
        .sum::<f64>()
        / 2.0
}

fn difference(a: Point, b: Point) -> Point {
    Point::new(a.x - b.x, a.y - b.y)
}

fn cross(a: Point, b: Point) -> f64 {
    a.x * b.y - a.y * b.x
}

fn dot(a: Point, b: Point) -> f64 {
    a.x * b.x + a.y * b.y
}

#[cfg(test)]
mod tests {
    use imageproc::{
        drawing::{draw_filled_ellipse_mut, draw_polygon_mut},
        point::Point as PixelPoint,
    };

    use super::*;

    fn photo_with_card(
        size: (u32, u32),
        corners: [(i32, i32); 4],
        card: [u8; 3],
        background: [u8; 3],
        texture: bool,
        bevel: f64,
    ) -> RgbaImage {
        let outline = (0..4)
            .flat_map(|i| {
                let (x, y) = corners[i];
                [(i + 3) % 4, (i + 1) % 4].map(|j| {
                    let (other_x, other_y) = corners[j];
                    PixelPoint::new(
                        x + (f64::from(other_x - x) * bevel).round() as i32,
                        y + (f64::from(other_y - y) * bevel).round() as i32,
                    )
                })
            })
            .collect::<Vec<_>>();
        let mut mask = GrayImage::new(size.0, size.1);
        draw_polygon_mut(&mut mask, &outline, Luma([255]));

        RgbaImage::from_fn(size.0, size.1, |x, y| {
            let inside = mask.get_pixel(x, y)[0] > 0;
            let mut color = if inside { card } else { background };
            if texture {
                let grain = ((x.wrapping_mul(1337) ^ y.wrapping_mul(3151)) % 23) as i16 - 11;
                let light = (x * 34 / size.0) as i16 - 17;
                color =
                    color.map(|channel| (i16::from(channel) + grain + light).clamp(0, 255) as u8);
            }
            Rgba([color[0], color[1], color[2], 255])
        })
    }

    fn assert_corners(photo: &RgbaImage, expected: [(i32, i32); 4], tolerance: f64) {
        let actual = find_corners(photo).expect("expected to detect the card");
        for (point, (x, y)) in actual.into_iter().zip(expected) {
            let dx = point.x * f64::from(photo.width() - 1) - f64::from(x);
            let dy = point.y * f64::from(photo.height() - 1) - f64::from(y);
            assert!(
                dx.hypot(dy) <= tolerance,
                "expected ({x}, {y}) but got ({}, {})",
                f64::from(x) + dx,
                f64::from(y) + dy
            );
        }
    }

    #[test]
    fn finds_a_light_card_in_perspective_on_a_textured_surface() {
        let expected = [(235, 201), (839, 95), (929, 502), (163, 571)];
        let photo = photo_with_card(
            (1050, 660),
            expected,
            [215, 235, 220],
            [115, 130, 110],
            true,
            0.029,
        );
        assert_corners(&photo, expected, 8.0);
    }

    #[test]
    fn finds_a_dark_portrait_card() {
        let expected = [(192, 142), (449, 108), (460, 485), (132, 506)];
        let photo = photo_with_card(
            (645, 610),
            expected,
            [48, 52, 59],
            [204, 190, 175],
            true,
            0.023,
        );
        assert_corners(&photo, expected, 6.0);
    }

    #[test]
    fn uses_color_when_brightness_is_similar() {
        let expected = [(151, 111), (464, 162), (504, 355), (132, 315)];
        let photo = photo_with_card(
            (640, 480),
            expected,
            [210, 105, 65],
            [65, 145, 92],
            false,
            0.018,
        );
        assert_corners(&photo, expected, 5.0);
    }

    #[test]
    fn keeps_a_low_contrast_but_consistent_outline() {
        let expected = [(92, 138), (535, 109), (502, 343), (144, 392)];
        let photo = photo_with_card(
            (640, 480),
            expected,
            [177, 177, 177],
            [162, 162, 162],
            false,
            0.025,
        );
        assert_corners(&photo, expected, 5.0);
    }

    #[test]
    fn preserves_a_printed_border_inside_the_physical_outline() {
        let expected = [(156, 118), (609, 69), (665, 376), (106, 427)];
        let mut photo = photo_with_card(
            (760, 500),
            expected,
            [22, 93, 81],
            [139, 154, 143],
            false,
            0.0,
        );
        let inner =
            [(166, 126), (602, 79), (654, 369), (118, 417)].map(|(x, y)| PixelPoint::new(x, y));
        draw_polygon_mut(&mut photo, &inner, Rgba([237, 248, 238, 255]));
        assert_corners(&photo, expected, 5.0);
    }

    #[test]
    fn leaves_unstructured_images_and_round_objects_for_manual_selection() {
        let mut photo = RgbaImage::from_pixel(580, 380, Rgba([54, 83, 87, 255]));
        assert!(find_corners(&photo).is_none());
        draw_filled_ellipse_mut(&mut photo, (276, 186), 165, 115, Rgba([218, 233, 227, 255]));
        assert!(find_corners(&photo).is_none());
    }
}
