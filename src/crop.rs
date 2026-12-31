use image::RgbaImage;

const CARD_RATIO: f64 = 85.60 / 53.98;
const MAX_OUTPUT_PIXELS: f64 = 48_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    fn distance(self, other: Self) -> f64 {
        (other.x - self.x).hypot(other.y - self.y)
    }
}

pub type Corners = [Point; 4];

pub const DEFAULT_CORNERS: Corners = [
    Point::new(0.12, 0.12),
    Point::new(0.88, 0.12),
    Point::new(0.88, 0.88),
    Point::new(0.12, 0.88),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Aspect {
    Auto,
    IdLandscape,
    IdPortrait,
}

impl Aspect {
    pub const ALL: [Self; 3] = [Self::Auto, Self::IdLandscape, Self::IdPortrait];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::IdLandscape => "ID landscape",
            Self::IdPortrait => "ID portrait",
        }
    }

    fn ratio(self) -> Option<f64> {
        match self {
            Self::Auto => None,
            Self::IdLandscape => Some(CARD_RATIO),
            Self::IdPortrait => Some(1.0 / CARD_RATIO),
        }
    }
}

pub fn valid(corners: Corners) -> bool {
    corners
        .iter()
        .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y))
        && (0..4).all(|i| {
            let [a, b, c] = [corners[i], corners[(i + 1) % 4], corners[(i + 2) % 4]];
            let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
            cross > 1e-9
        })
}

pub fn output_size(input: (u32, u32), corners: Corners, aspect: Aspect) -> (u32, u32) {
    let [a, b, c, d] = pixel_corners(input, corners);
    let mut width = a.distance(b).max(d.distance(c)) + 1.0;
    let mut height = a.distance(d).max(b.distance(c)) + 1.0;

    if let Some(ratio) = aspect.ratio() {
        let area = width * height;
        width = (area * ratio).sqrt();
        height = (area / ratio).sqrt();
    }

    let scale = (MAX_OUTPUT_PIXELS / (width * height)).sqrt().min(1.0);
    (
        (width * scale).round().max(2.0) as u32,
        (height * scale).round().max(2.0) as u32,
    )
}

pub fn fit_size(size: (u32, u32), max_side: u32) -> (u32, u32) {
    let scale = (f64::from(max_side) / f64::from(size.0.max(size.1))).min(1.0);
    (
        (f64::from(size.0) * scale).round().max(1.0) as u32,
        (f64::from(size.1) * scale).round().max(1.0) as u32,
    )
}

pub fn rectify(source: &RgbaImage, corners: Corners, size: (u32, u32)) -> RgbaImage {
    let transform = Homography::from_corners(pixel_corners(source.dimensions(), corners));
    let mut result = RgbaImage::new(size.0, size.1);
    let stride = size.0 as usize * 4;
    let x_scale = f64::from(size.0.saturating_sub(1).max(1)).recip();
    let y_scale = f64::from(size.1.saturating_sub(1).max(1)).recip();

    for (y, row) in result.chunks_exact_mut(stride).enumerate() {
        let v = y as f64 * y_scale;
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let at = transform.map(x as f64 * x_scale, v);
            *pixel = sample(source, at);
        }
    }
    result
}

fn pixel_corners(size: (u32, u32), corners: Corners) -> Corners {
    let width = f64::from(size.0 - 1);
    let height = f64::from(size.1 - 1);
    corners.map(|p| Point::new(p.x * width, p.y * height))
}

struct Homography {
    origin: Point,
    u: Point,
    v: Point,
    denominator_u: f64,
    denominator_v: f64,
}

impl Homography {
    fn from_corners([a, b, c, d]: Corners) -> Self {
        let bc = Point::new(b.x - c.x, b.y - c.y);
        let dc = Point::new(d.x - c.x, d.y - c.y);
        let difference = Point::new(a.x - b.x + c.x - d.x, a.y - b.y + c.y - d.y);
        // Solve the two perspective terms with the far corner constrained to (1, 1).
        let determinant = bc.x * dc.y - dc.x * bc.y;
        let g = (difference.x * dc.y - dc.x * difference.y) / determinant;
        let h = (bc.x * difference.y - difference.x * bc.y) / determinant;

        Self {
            origin: a,
            u: Point::new(b.x * (1.0 + g) - a.x, b.y * (1.0 + g) - a.y),
            v: Point::new(d.x * (1.0 + h) - a.x, d.y * (1.0 + h) - a.y),
            denominator_u: g,
            denominator_v: h,
        }
    }

    fn map(&self, u: f64, v: f64) -> Point {
        let denominator = 1.0 + self.denominator_u * u + self.denominator_v * v;
        Point::new(
            (self.origin.x + self.u.x * u + self.v.x * v) / denominator,
            (self.origin.y + self.u.y * u + self.v.y * v) / denominator,
        )
    }
}

fn sample(source: &RgbaImage, at: Point) -> [u8; 4] {
    let (width, height) = source.dimensions();
    let x = at.x.clamp(0.0, f64::from(width - 1));
    let y = at.y.clamp(0.0, f64::from(height - 1));
    let x0 = x as u32;
    let y0 = y as u32;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let (dx, dy) = (x - f64::from(x0), y - f64::from(y0));

    let pixels = [
        source.get_pixel(x0, y0),
        source.get_pixel(x1, y0),
        source.get_pixel(x0, y1),
        source.get_pixel(x1, y1),
    ];
    let weights = [
        (1.0 - dx) * (1.0 - dy),
        dx * (1.0 - dy),
        (1.0 - dx) * dy,
        dx * dy,
    ];
    let mut alpha = 0.0;
    let mut premultiplied = [0.0; 3];
    for (pixel, weight) in pixels.into_iter().zip(weights) {
        let covered = f64::from(pixel[3]) * weight;
        alpha += covered;
        for channel in 0..3 {
            premultiplied[channel] += f64::from(pixel[channel]) * covered;
        }
    }

    if alpha < 0.5 {
        return [0; 4];
    }
    let [r, g, b] = premultiplied.map(|channel| (channel / alpha).round() as u8);
    [r, g, b, alpha.round() as u8]
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    const FULL: Corners = [
        Point::new(0.0, 0.0),
        Point::new(1.0, 0.0),
        Point::new(1.0, 1.0),
        Point::new(0.0, 1.0),
    ];

    #[test]
    fn a_full_crop_preserves_pixels_and_dimensions() {
        let source = RgbaImage::from_fn(25, 17, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let size = output_size(source.dimensions(), FULL, Aspect::Auto);
        assert_eq!(size, source.dimensions());
        assert_eq!(rectify(&source, FULL, size), source);
    }

    #[test]
    fn a_trapezoid_uses_projective_sampling() {
        let source = RgbaImage::from_fn(101, 101, |x, y| Rgba([x as u8, y as u8, 0, 255]));
        let corners = [
            Point::new(0.25, 0.0),
            Point::new(0.75, 0.0),
            FULL[2],
            FULL[3],
        ];
        let result = rectify(&source, corners, (3, 3));
        assert_eq!(result.get_pixel(0, 0).0, [25, 0, 0, 255]);
        assert_eq!(result.get_pixel(2, 0).0, [75, 0, 0, 255]);
        assert_eq!(result.get_pixel(2, 2).0, [100, 100, 0, 255]);
        assert_eq!(result.get_pixel(0, 2).0, [0, 100, 0, 255]);
        assert_eq!(result.get_pixel(1, 1).0, [50, 33, 0, 255]);
    }

    #[test]
    fn invalid_corner_orders_are_rejected() {
        assert!(valid(FULL));
        assert!(valid([FULL[1], FULL[2], FULL[3], FULL[0]]));
        assert!(!valid([FULL[0], FULL[2], FULL[1], FULL[3]]));
        assert!(!valid([FULL[0], FULL[1], FULL[1], FULL[3]]));
    }

    #[test]
    fn id_modes_keep_the_requested_orientation() {
        for aspect in [Aspect::IdLandscape, Aspect::IdPortrait] {
            let (width, height) = output_size((1600, 900), FULL, aspect);
            assert!((f64::from(width) / f64::from(height) - aspect.ratio().unwrap()).abs() < 0.002);
        }
    }
}
