//! The shapes a procedural sprite is drawn from.

use sb_js::number::round;

/// The silhouettes, in the order a name's hash picks from.
pub const SPRITE_SHAPES: [&str; 10] = [
    "square", "rounded", "circle", "diamond", "triangle", "star", "ring", "creature", "arrow",
    "capsule",
];

/// A mesh shape handed to the sprite tool, and what it means in flat pixels.
pub const MESH_SHAPE_ALIASES: [(&str, &str); 6] = [
    ("rounded-box", "rounded"),
    ("sphere", "circle"),
    ("capsule", "capsule"),
    ("cylinder", "rounded"),
    ("cone", "triangle"),
    ("organic", "creature"),
];

/// Members a plain object has from its prototype, which `MESH_SHAPE_ALIASES[shape]` finds too.
pub(crate) const OBJECT_PROTOTYPE_KEYS: [&str; 12] = [
    "constructor",
    "toString",
    "toLocaleString",
    "valueOf",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "__proto__",
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
];

/// Colour channels, at most 255 each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// Rows of pixels; nothing is transparent.
pub type Grid = Vec<Vec<Option<Rgb>>>;

/// `/^#?([0-9a-f]{6})$/i` of the trimmed text.
pub(super) fn parse_hex_color(input: &[u16]) -> Option<Rgb> {
    let trimmed = sb_js::trim_units(input);
    let text = String::from_utf16(trimmed).ok()?;
    let hex = text.strip_prefix('#').unwrap_or(&text);
    let digits = hex.as_bytes();
    if digits.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    let [_, r, g, b] = v.to_be_bytes();
    Some(Rgb { r, g, b })
}

fn channel(v: f64) -> u8 {
    round(v).min(255.0) as u8
}

fn shade(c: Rgb, factor: f64) -> Rgb {
    Rgb {
        r: channel(f64::from(c.r) * factor),
        g: channel(f64::from(c.g) * factor),
        b: channel(f64::from(c.b) * factor),
    }
}

/// `h = (h * factor + ch.charCodeAt(0)) >>> 0` over the code points of `name`.
pub(super) fn name_hash(name: &str, factor: u32) -> u32 {
    let mut h = 0_u32;
    for ch in name.chars() {
        let mut units = [0; 2];
        let first = ch.encode_utf16(&mut units)[0];
        h = h.wrapping_mul(factor).wrapping_add(u32::from(first));
    }
    h
}

/// Deterministic, pleasant-enough base colour from the element name.
pub(super) fn color_from_name(name: &str) -> Rgb {
    let hue = f64::from(name_hash(name, 31) % 360) / 360.0;
    // HSL→RGB with fixed saturation and lightness keeps a coherent palette.
    let s = 0.62;
    let l: f64 = 0.55;
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let conv = |t0: f64| -> f64 {
        let mut t = t0;
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            return p + (q - p) * 6.0 * t;
        }
        if t < 1.0 / 2.0 {
            return q;
        }
        if t < 2.0 / 3.0 {
            return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
        }
        p
    };
    Rgb {
        r: channel(conv(hue + 1.0 / 3.0) * 255.0),
        g: channel(conv(hue) * 255.0),
        b: channel(conv(hue - 1.0 / 3.0) * 255.0),
    }
}

/// A deterministic shape when the caller did not pick one.
pub(super) fn shape_from_name(name: &str) -> &'static str {
    SPRITE_SHAPES[name_hash(name, 17) as usize % SPRITE_SHAPES.len()]
}

fn make_grid(size: usize) -> Grid {
    vec![vec![None; size]; size]
}

/// Sets every pixel `inside` says yes to.
fn fill(grid: &mut Grid, color: Rgb, inside: impl Fn(f64, f64) -> bool) {
    for (y, row) in grid.iter_mut().enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            if inside(x as f64, y as f64) {
                *pixel = Some(color);
            }
        }
    }
}

fn fill_ellipse(grid: &mut Grid, cx: f64, cy: f64, rx: f64, ry: f64, color: Rgb) {
    fill(grid, color, |x, y| {
        let dx = (x - cx) / rx;
        let dy = (y - cy) / ry;
        dx * dx + dy * dy <= 1.0
    });
}

fn fill_rect(grid: &mut Grid, x0: f64, y0: f64, x1: f64, y1: f64, color: Rgb) {
    fill(grid, color, |x, y| x >= x0 && x <= x1 && y >= y0 && y <= y1);
}

fn point_in_triangle(px: f64, py: f64, size: f64) -> bool {
    // Upright triangle: apex top-center, base along the bottom margin.
    let margin = size * 0.12;
    let (apex_x, apex_y) = (size / 2.0, margin);
    let base_y = size - margin;
    if py < apex_y || py > base_y {
        return false;
    }
    let half_width = ((py - apex_y) / (base_y - apex_y)) * (size / 2.0 - margin);
    (px - apex_x).abs() <= half_width
}

fn star_arm(x: f64, y: f64, size: f64) -> bool {
    // 4-point star: diamond with concave sides via sum-of-axes metric.
    let c = size / 2.0;
    let dx = (x - c).abs();
    let dy = (y - c).abs();
    let r = size * 0.42;
    let core = r * 0.45;
    dx + dy <= r || dx * dx + dy * dy <= core * core
}

pub(super) fn render_shape(shape: &str, size: usize, base: Rgb, accent: Rgb) -> Grid {
    let mut grid = make_grid(size);
    let n = size as f64;
    let margin = round(n * 0.1);
    let c = (n - 1.0) / 2.0;
    let r = (n - 1.0) / 2.0 - margin;
    let far = n - 1.0 - margin;

    match shape {
        "square" | "rounded" => fill_rect(&mut grid, margin, margin, far, far, base),
        "capsule" => {
            fill_ellipse(&mut grid, c, c, r * 0.62, r, base);
            let (left, right) = (round(c - r * 0.62), round(c + r * 0.62));
            fill_rect(&mut grid, left, margin, right, far, base);
        }
        "circle" => fill_ellipse(&mut grid, c, c, r, r, base),
        "ring" => {
            fill_ellipse(&mut grid, c, c, r, r, base);
            fill_ellipse(&mut grid, c, c, r * 0.45, r * 0.45, accent);
        }
        "diamond" => fill(&mut grid, base, |x, y| (x - c).abs() + (y - c).abs() <= r),
        "triangle" => fill(&mut grid, base, |x, y| point_in_triangle(x, y, n)),
        "star" => fill(&mut grid, base, |x, y| star_arm(x, y, n)),
        "arrow" => fill(&mut grid, base, |x, y| {
            let in_shaft = (y - c).abs() <= r * 0.3 && x >= margin && x <= n * 0.62;
            let in_head = x > n * 0.5 && (y - c).abs() <= (n - margin - x) * 0.9;
            in_shaft || in_head
        }),
        "creature" => {
            fill_ellipse(&mut grid, c, c + n * 0.04, r * 0.95, r * 0.88, base);
            // Eyes: the cheapest way to read as a character.
            let eye_y = round(c - r * 0.25);
            let eye_dx = round(r * 0.38);
            let eye_r = round(n * 0.07).max(1.0);
            let white = Rgb {
                r: 255,
                g: 255,
                b: 255,
            };
            fill_ellipse(&mut grid, c - eye_dx, eye_y, eye_r, eye_r, white);
            fill_ellipse(&mut grid, c + eye_dx, eye_y, eye_r, eye_r, white);
            let pupil_r = round(n * 0.035).max(1.0);
            let dark = Rgb {
                r: 20,
                g: 20,
                b: 20,
            };
            fill_ellipse(&mut grid, c - eye_dx, eye_y, pupil_r, pupil_r, dark);
            fill_ellipse(&mut grid, c + eye_dx, eye_y, pupil_r, pupil_r, dark);
        }
        _ => {}
    }
    grid
}

/// The profile's say over how a shape is finished.
#[derive(Clone, Copy, Debug, Default)]
pub struct FinishOptions {
    pub outline_width: Option<f64>,
    pub outline_color: Option<Rgb>,
    pub gloss: Option<bool>,
}

/// Outline and top light-band so sprites read as objects, not stains. The project's own
/// profile decides whether an outline exists, its colour, and whether the gloss band is drawn;
/// the band is drawn only for a profile that asks for gloss.
#[allow(clippy::needless_range_loop)]
pub fn finish_grid(grid: &mut Grid, base: Rgb, style: Option<FinishOptions>) {
    let size = grid.len();
    let style = style.unwrap_or_default();
    let outline = style.outline_color.unwrap_or_else(|| shade(base, 0.5));
    let light = shade(base, 1.3);
    let draw_outline = style.outline_width.unwrap_or(1.0) > 0.0;
    let draw_gloss = style.gloss == Some(true);

    // Outline: any transparent pixel touching a filled one becomes outline.
    let copy = grid.clone();
    let filled = |x: usize, y: usize| {
        copy.get(y)
            .and_then(|row| row.get(x))
            .is_some_and(Option::is_some)
    };
    if draw_outline {
        for y in 0..size {
            for x in 0..size {
                if filled(x, y) {
                    continue;
                }
                let touches = (y > 0 && filled(x, y - 1))
                    || (y + 1 < size && filled(x, y + 1))
                    || (x > 0 && filled(x - 1, y))
                    || (x + 1 < size && filled(x + 1, y));
                if touches {
                    grid[y][x] = Some(outline);
                }
            }
        }
    }
    // Light band across the top quarter of filled pixels.
    if draw_gloss {
        for y in 0..size {
            for x in 0..size {
                let Some(px) = copy.get(y).and_then(|row| row.get(x)).copied().flatten() else {
                    continue;
                };
                if y as f64 >= size as f64 * 0.3 {
                    continue;
                }
                if px == base {
                    grid[y][x] = Some(light);
                }
            }
        }
    }
}

pub(super) fn grid_to_rgba(grid: &Grid) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(grid.len() * grid.len() * 4);
    for px in grid.iter().flatten() {
        match px {
            None => rgba.extend_from_slice(&[0; 4]),
            Some(c) => rgba.extend_from_slice(&[c.r, c.g, c.b, 255]),
        }
    }
    rgba
}
