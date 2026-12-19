//! Geometría del encuadre: rectángulo de recorte, arrastre de tiradores y tamaño de salida.
//! Todo en píxeles del video original (ya rotado), sin depender de la interfaz.

pub const MIN_SIDE: f32 = 16.0;

/// Rectángulo de recorte en píxeles del original.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl CropRect {
    pub fn full(bw: f32, bh: f32) -> Self {
        Self { x: 0.0, y: 0.0, w: bw, h: bh }
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// Valores enteros y pares (H.264 con yuv420p exige lados pares), dentro de los límites.
    pub fn to_even(&self, bw: u32, bh: u32) -> (u32, u32, u32, u32) {
        let even = |v: f32| (v.max(0.0).round() as u32) & !1;
        let w = even(self.w).clamp(2, bw & !1);
        let h = even(self.h).clamp(2, bh & !1);
        let x = even(self.x).min(bw.saturating_sub(w) & !1);
        let y = even(self.y).min(bh.saturating_sub(h) & !1);
        (x, y, w, h)
    }

    pub fn covers(&self, bw: u32, bh: u32) -> bool {
        let (x, y, w, h) = self.to_even(bw, bh);
        x == 0 && y == 0 && w >= (bw & !1) && h >= (bh & !1)
    }
}

/// Qué parte del rectángulo se arrastra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Move,
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    fn west(self) -> bool {
        matches!(self, Handle::W | Handle::NW | Handle::SW)
    }
    fn east(self) -> bool {
        matches!(self, Handle::E | Handle::NE | Handle::SE)
    }
    fn north(self) -> bool {
        matches!(self, Handle::N | Handle::NE | Handle::NW)
    }
    fn south(self) -> bool {
        matches!(self, Handle::S | Handle::SE | Handle::SW)
    }
    fn is_corner(self) -> bool {
        matches!(self, Handle::NE | Handle::NW | Handle::SE | Handle::SW)
    }
}

/// Proporciones que ofrece la interfaz.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Aspect {
    Free,
    Original,
    R16x9,
    R9x16,
    R1x1,
    R4x3,
    R4x5,
    /// Banner de perfil de Discord (680×240).
    DiscordBanner,
}

impl Aspect {
    pub const ALL: [Aspect; 8] = [
        Self::Free,
        Self::Original,
        Self::R16x9,
        Self::R9x16,
        Self::R1x1,
        Self::R4x3,
        Self::R4x5,
        Self::DiscordBanner,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Free => tr!("aspect.free"),
            Self::Original => tr!("frame.original"),
            Self::R16x9 => "16:9",
            Self::R9x16 => "9:16",
            Self::R1x1 => "1:1",
            Self::R4x3 => "4:3",
            Self::R4x5 => "4:5",
            Self::DiscordBanner => tr!("aspect.discord_banner"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Free => tr!("aspect.free_hint"),
            Self::Original => tr!("aspect.original_hint"),
            Self::R16x9 => tr!("aspect.16x9_hint"),
            Self::R9x16 => tr!("aspect.9x16_hint"),
            Self::R1x1 => tr!("aspect.1x1_hint"),
            Self::R4x3 => tr!("aspect.4x3_hint"),
            Self::R4x5 => tr!("aspect.4x5_hint"),
            Self::DiscordBanner => tr!("aspect.discord_banner_hint"),
        }
    }

    /// Ancho / alto, o `None` si es libre.
    pub fn ratio(self, bw: f32, bh: f32) -> Option<f32> {
        match self {
            Self::Free => None,
            Self::Original => Some(bw / bh),
            Self::R16x9 => Some(16.0 / 9.0),
            Self::R9x16 => Some(9.0 / 16.0),
            Self::R1x1 => Some(1.0),
            Self::R4x3 => Some(4.0 / 3.0),
            Self::R4x5 => Some(4.0 / 5.0),
            Self::DiscordBanner => Some(680.0 / 240.0),
        }
    }
}

/// El mayor rectángulo con proporción `ratio` que cabe en el original, centrado lo más cerca posible de `center`.
pub fn largest_with_ratio(bw: f32, bh: f32, ratio: f32, center: (f32, f32)) -> CropRect {
    let (w, h) = if bw / bh > ratio { (bh * ratio, bh) } else { (bw, bw / ratio) };
    let x = (center.0 - w / 2.0).clamp(0.0, bw - w);
    let y = (center.1 - h / 2.0).clamp(0.0, bh - h);
    CropRect { x, y, w, h }
}

/// Nuevo rectángulo tras arrastrar `handle` un desplazamiento (dx, dy) desde `start`.
/// Con `from_center` el redimensionado se hace alrededor del centro (Ctrl) en vez del lado opuesto.
#[allow(clippy::too_many_arguments)]
pub fn drag(handle: Handle, start: CropRect, dx: f32, dy: f32, ratio: Option<f32>, bw: f32, bh: f32, from_center: bool) -> CropRect {
    if from_center && handle != Handle::Move {
        return drag_centered(handle, start, dx, dy, ratio, bw, bh);
    }
    if handle == Handle::Move {
        return CropRect {
            x: (start.x + dx).clamp(0.0, bw - start.w),
            y: (start.y + dy).clamp(0.0, bh - start.h),
            ..start
        };
    }

    let (mut left, mut top) = (start.x, start.y);
    let (mut right, mut bottom) = (start.x + start.w, start.y + start.h);
    if handle.west() {
        left = (left + dx).clamp(0.0, right - MIN_SIDE);
    }
    if handle.east() {
        right = (right + dx).clamp(left + MIN_SIDE, bw);
    }
    if handle.north() {
        top = (top + dy).clamp(0.0, bottom - MIN_SIDE);
    }
    if handle.south() {
        bottom = (bottom + dy).clamp(top + MIN_SIDE, bh);
    }
    let free = CropRect { x: left, y: top, w: right - left, h: bottom - top };
    let Some(r) = ratio else { return free };

    if handle.is_corner() {
        // Se ajusta el lado que sobra; la esquina opuesta queda fija.
        let (mut w, mut h) = (free.w, free.h);
        if h * r < w {
            w = h * r;
        } else {
            h = w / r;
        }
        if w < MIN_SIDE || h < MIN_SIDE {
            return start;
        }
        let x = if handle.west() { right - w } else { left };
        let y = if handle.north() { bottom - h } else { top };
        return CropRect { x, y, w, h };
    }

    let (cx, cy) = start.center();
    if handle.west() || handle.east() {
        // Borde lateral: cambia el ancho y el alto acompaña, centrado.
        let mut w = free.w;
        let mut h = w / r;
        if h > bh {
            h = bh;
            w = h * r;
        }
        let x = if handle.west() { right - w } else { left };
        let y = (cy - h / 2.0).clamp(0.0, bh - h);
        CropRect { x, y, w, h }
    } else {
        let mut h = free.h;
        let mut w = h * r;
        if w > bw {
            w = bw;
            h = w / r;
        }
        let y = if handle.north() { bottom - h } else { top };
        let x = (cx - w / 2.0).clamp(0.0, bw - w);
        CropRect { x, y, w, h }
    }
}

/// Redimensiona dejando fijo el centro: cada lado se mueve lo mismo que el tirador, en sentido contrario.
fn drag_centered(handle: Handle, start: CropRect, dx: f32, dy: f32, ratio: Option<f32>, bw: f32, bh: f32) -> CropRect {
    let (cx, cy) = start.center();
    // Lo más grande que cabe sin mover el centro.
    let max_w = 2.0 * cx.min(bw - cx);
    let max_h = 2.0 * cy.min(bh - cy);
    let (mut w, mut h) = (start.w, start.h);
    if handle.west() {
        w -= 2.0 * dx;
    }
    if handle.east() {
        w += 2.0 * dx;
    }
    if handle.north() {
        h -= 2.0 * dy;
    }
    if handle.south() {
        h += 2.0 * dy;
    }
    w = w.max(MIN_SIDE).min(max_w);
    h = h.max(MIN_SIDE).min(max_h);

    if let Some(r) = ratio {
        if handle.is_corner() {
            if h * r < w {
                w = h * r;
            } else {
                h = w / r;
            }
        } else if handle.west() || handle.east() {
            h = w / r;
            if h > max_h {
                h = max_h;
                w = h * r;
            }
        } else {
            w = h * r;
            if w > max_w {
                w = max_w;
                h = w / r;
            }
        }
        if w < MIN_SIDE || h < MIN_SIDE {
            return start;
        }
    }
    CropRect { x: cx - w / 2.0, y: cy - h / 2.0, w, h }
}

/// Qué ejes quedaron pegados al centro de la imagen (para dibujar las guías).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapped {
    pub center_x: bool,
    pub center_y: bool,
}

/// Modo imán al mover: si el centro del recuadro pasa cerca del centro de la imagen se pega a él;
/// si no, los lados se pegan a los bordes. `tol` es la distancia de atracción en píxeles del original.
pub fn snap_move(r: CropRect, bw: f32, bh: f32, tol: f32) -> (CropRect, Snapped) {
    let mut out = r;
    let mut snapped = Snapped::default();
    let axis = |pos: f32, size: f32, bound: f32, center_hit: &mut bool| -> f32 {
        if (pos + size / 2.0 - bound / 2.0).abs() <= tol {
            *center_hit = true;
            bound / 2.0 - size / 2.0
        } else if pos <= tol {
            0.0
        } else if bound - (pos + size) <= tol {
            bound - size
        } else {
            pos
        }
    };
    out.x = axis(r.x, r.w, bw, &mut snapped.center_x);
    out.y = axis(r.y, r.h, bh, &mut snapped.center_y);
    (out, snapped)
}

/// Centra el recuadro en la imagen sin cambiar su tamaño.
pub fn centered(r: CropRect, bw: f32, bh: f32) -> CropRect {
    CropRect { x: (bw - r.w) / 2.0, y: (bh - r.h) / 2.0, ..r }
}

/// Tamaño de salida elegido.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Resolution {
    Original,
    /// Lado corto en píxeles (720 = "720p", también en videos verticales).
    Short(u32),
    /// Porcentaje del tamaño (para imágenes).
    Percent(u32),
    Custom(u32, u32),
}

pub const VIDEO_PRESETS: [u32; 6] = [2160, 1440, 1080, 720, 480, 360];
pub const IMAGE_PERCENTS: [u32; 3] = [75, 50, 25];

fn even(v: f64) -> u32 {
    ((v.round() as u32) & !1).max(2)
}

/// Tamaño final a partir del tamaño de entrada (ya recortado).
pub fn output_size(base_w: u32, base_h: u32, res: Resolution) -> (u32, u32) {
    let (bw, bh) = (base_w as f64, base_h as f64);
    match res {
        Resolution::Original => (even(bw), even(bh)),
        Resolution::Short(s) => {
            let s = s as f64;
            if bw >= bh { (even(bw * s / bh), even(s)) } else { (even(s), even(bh * s / bw)) }
        }
        Resolution::Percent(p) => {
            let f = p as f64 / 100.0;
            (even(bw * f), even(bh * f))
        }
        Resolution::Custom(w, h) => (even(w as f64), even(h as f64)),
    }
}

/// Cambios de encuadre que se aplican al exportar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transform {
    /// (x, y, ancho, alto)
    pub crop: Option<(u32, u32, u32, u32)>,
    /// Ancho y alto finales.
    pub scale: Option<(u32, u32)>,
}

impl Transform {
    pub fn is_identity(&self) -> bool {
        self.crop.is_none() && self.scale.is_none()
    }

    /// Cadena de filtros de FFmpeg (`crop=…,scale=…`), o `None` si no hay cambios.
    pub fn filter(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some((x, y, w, h)) = self.crop {
            parts.push(format!("crop={w}:{h}:{x}:{y}"));
        }
        if let Some((w, h)) = self.scale {
            parts.push(format!("scale={w}:{h}:flags=lanczos"));
        }
        (!parts.is_empty()).then(|| parts.join(","))
    }
}

/// Junta recorte y resolución en un `Transform` sin pasos innecesarios.
pub fn make_transform(src_w: u32, src_h: u32, crop: Option<CropRect>, res: Resolution) -> Transform {
    let crop = crop.filter(|c| !c.covers(src_w, src_h)).map(|c| c.to_even(src_w, src_h));
    let (base_w, base_h) = crop.map(|(_, _, w, h)| (w, h)).unwrap_or((src_w, src_h));
    let out = output_size(base_w, base_h, res);
    // Se escala solo si el tamaño cambia. "Original" sin recorte nunca escala
    // (así el modo rápido sigue disponible aunque el original tenga lados impares).
    let untouched = crop.is_none() && res == Resolution::Original;
    let scale = (out != (base_w, base_h) && !untouched).then_some(out);
    Transform { crop, scale }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BW: f32 = 1920.0;
    const BH: f32 = 1080.0;

    #[test]
    fn move_stays_inside() {
        let r = CropRect { x: 100.0, y: 100.0, w: 500.0, h: 400.0 };
        let m = drag(Handle::Move, r, 5000.0, -5000.0, None, BW, BH, false);
        assert_eq!((m.x, m.y, m.w, m.h), (1420.0, 0.0, 500.0, 400.0));
    }

    #[test]
    fn free_corner_resizes_and_respects_min() {
        let r = CropRect::full(BW, BH);
        let m = drag(Handle::SE, r, -400.0, -80.0, None, BW, BH, false);
        assert_eq!((m.w, m.h), (1520.0, 1000.0));
        let tiny = drag(Handle::NW, r, 5000.0, 5000.0, None, BW, BH, false);
        assert_eq!((tiny.w, tiny.h), (MIN_SIDE, MIN_SIDE));
    }

    #[test]
    fn locked_corner_keeps_ratio_and_opposite_corner() {
        let r = largest_with_ratio(BW, BH, 1.0, (960.0, 540.0)); // 1080×1080 centrado
        assert_eq!((r.x, r.w, r.h), (420.0, 1080.0, 1080.0));
        let m = drag(Handle::NW, r, 200.0, 50.0, Some(1.0), BW, BH, false);
        assert!((m.w - m.h).abs() < 0.01);
        assert_eq!(m.x + m.w, 1500.0);
        assert_eq!(m.y + m.h, 1080.0);
    }

    #[test]
    fn locked_edge_grows_other_side_but_not_outside() {
        let r = CropRect { x: 800.0, y: 400.0, w: 160.0, h: 90.0 };
        let m = drag(Handle::E, r, 5000.0, 0.0, Some(16.0 / 9.0), BW, BH, false);
        assert!(m.h <= BH && m.y >= 0.0 && m.x + m.w <= BW + 0.01);
        assert!((m.w / m.h - 16.0 / 9.0).abs() < 0.01);
    }

    #[test]
    fn ctrl_resize_keeps_center() {
        let r = CropRect { x: 800.0, y: 400.0, w: 200.0, h: 100.0 };
        let m = drag(Handle::SE, r, 50.0, 20.0, None, BW, BH, true);
        assert_eq!((m.w, m.h), (300.0, 140.0));
        assert_eq!(m.center(), r.center());
        let e = drag(Handle::W, r, 30.0, 0.0, None, BW, BH, true);
        assert_eq!((e.w, e.h), (140.0, 100.0));
        assert_eq!(e.center(), r.center());
    }

    #[test]
    fn ctrl_resize_with_ratio_stays_inside() {
        let r = CropRect { x: 100.0, y: 400.0, w: 160.0, h: 90.0 };
        let m = drag(Handle::E, r, 5000.0, 0.0, Some(16.0 / 9.0), BW, BH, true);
        assert_eq!(m.center(), r.center());
        assert!(m.x >= -0.01 && m.y >= -0.01 && m.x + m.w <= BW + 0.01 && m.y + m.h <= BH + 0.01);
        assert!((m.w / m.h - 16.0 / 9.0).abs() < 0.01);
    }

    #[test]
    fn discord_banner_ratio() {
        assert_eq!(Aspect::DiscordBanner.ratio(BW, BH), Some(680.0 / 240.0));
    }

    #[test]
    fn even_values_and_full_detection() {
        let c = CropRect { x: 11.4, y: 3.0, w: 641.0, h: 359.0 };
        assert_eq!(c.to_even(1920, 1080), (10, 2, 640, 358));
        assert!(CropRect::full(BW, BH).covers(1920, 1080));
    }

    #[test]
    fn snap_to_center_and_edges() {
        let r = CropRect { x: 1000.0, y: 300.0, w: 608.0, h: 400.0 };
        // Centro x = 1304: lejos del centro (960). Centro y = 500: a 40 px de 540.
        let (m, s) = snap_move(r, BW, BH, 50.0);
        assert_eq!((m.x, m.y), (1000.0, 340.0));
        assert_eq!(s, Snapped { center_x: false, center_y: true });
        // Cerca del borde derecho: se pega al borde, no al centro.
        let (m, s) = snap_move(CropRect { x: 1290.0, ..r }, BW, BH, 30.0);
        assert_eq!(m.x, 1312.0);
        assert!(!s.center_x);
        // Cerca del centro horizontal.
        let (m, s) = snap_move(CropRect { x: 660.0, ..r }, BW, BH, 10.0);
        assert_eq!(m.x, 656.0);
        assert!(s.center_x);
        assert_eq!(centered(r, BW, BH).x, 656.0);
    }

    #[test]
    fn output_sizes() {
        assert_eq!(output_size(1920, 1080, Resolution::Short(720)), (1280, 720));
        assert_eq!(output_size(1080, 1920, Resolution::Short(720)), (720, 1280));
        assert_eq!(output_size(800, 600, Resolution::Percent(50)), (400, 300));
        assert_eq!(output_size(1081, 1081, Resolution::Original), (1080, 1080));
    }

    #[test]
    fn transform_skips_needless_steps() {
        assert!(make_transform(1920, 1080, None, Resolution::Original).is_identity());
        assert!(make_transform(1920, 1080, Some(CropRect::full(BW, BH)), Resolution::Original).is_identity());
        let t = make_transform(1920, 1080, None, Resolution::Short(720));
        assert_eq!(t.filter().unwrap(), "scale=1280:720:flags=lanczos");
        let sq = largest_with_ratio(BW, BH, 1.0, (960.0, 540.0));
        let t = make_transform(1920, 1080, Some(sq), Resolution::Short(720));
        assert_eq!(t.filter().unwrap(), "crop=1080:1080:420:0,scale=720:720:flags=lanczos");
        let t = make_transform(1920, 1080, Some(sq), Resolution::Original);
        assert_eq!(t.filter().unwrap(), "crop=1080:1080:420:0");
    }
}
