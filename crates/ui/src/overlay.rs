use cpui::{
    App, AppControl, Color, ColorStop, Font, GradientShape, LineCap, Locale, Motion, Options, Path,
    Rect, Sizing, Spring, StrokeStyle, Ui, Waker, Window,
};
use doubao_voice_audio::PeakMeter;
use std::f32::consts::{PI, TAU};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const OVERLAY_CANVAS_W: f32 = 560.0;
pub const OVERLAY_CANVAS_H: f32 = 76.0;

const CAPSULE_H: f32 = 32.0;
const DONE_HOLD_MS: u64 = 650;
const ERROR_HOLD_MS: u64 = 1_350;
const BAR_COUNT: usize = 5;
const BAR_WEIGHTS: [f32; BAR_COUNT] = [0.52, 0.84, 1.0, 0.80, 0.56];
const PREVIEW_FONT_SIZE: f32 = 12.0;
const PREVIEW_DIV_GAP: f32 = 10.0;
const PREVIEW_PAD_X: f32 = 16.0;
const CANVAS_SIDE_MARGIN: f32 = 12.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayPhase {
    Hidden,
    Recording { badge: Option<String> },
    Processing { polishing: bool },
    Done { label: Option<String> },
    Error { reason: String },
}

/// Collapses `\r`/`\n` and consecutive whitespace into single spaces and trims ends.
pub fn normalize_preview_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns `text` unchanged when it fits within `max_w`; otherwise returns the
/// longest trailing suffix prefixed with `"…"` that fits within `max_w`.
pub fn fit_tail_text(text: &str, max_w: f32, mut measure: impl FnMut(&str) -> f32) -> String {
    if text.is_empty() || max_w <= 0.0 {
        return String::new();
    }
    if measure(text) <= max_w {
        return text.to_string();
    }
    const ELLIPSIS: &str = "…";
    if measure(ELLIPSIS) > max_w {
        return String::new();
    }
    let char_starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let mut lo = 0usize;
    let mut hi = char_starts.len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let candidate = format!("{ELLIPSIS}{}", &text[char_starts[mid]..]);
        if measure(&candidate) <= max_w {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    if lo >= char_starts.len() {
        ELLIPSIS.to_string()
    } else {
        format!("{ELLIPSIS}{}", &text[char_starts[lo]..])
    }
}

fn estimate_text_width(s: &str, font_size: f32) -> f32 {
    s.chars()
        .map(|c| {
            if c.is_ascii() {
                font_size * 0.56
            } else {
                font_size
            }
        })
        .sum()
}

struct OverlayShared {
    phase: OverlayPhase,
    preview: String,
    entered_at: Instant,
    generation: u64,
    quit: bool,
    waker: Option<Waker>,
}

/// Thread-safe controller driving the CPUI floating status capsule.
#[derive(Clone)]
pub struct OverlayController {
    shared: Arc<Mutex<OverlayShared>>,
    meter: Arc<PeakMeter>,
}

impl OverlayController {
    pub fn new(meter: Arc<PeakMeter>) -> Self {
        Self {
            shared: Arc::new(Mutex::new(OverlayShared {
                phase: OverlayPhase::Hidden,
                preview: String::new(),
                entered_at: Instant::now(),
                generation: 0,
                quit: false,
                waker: None,
            })),
            meter,
        }
    }

    fn set_phase(&self, phase: OverlayPhase) {
        let waker = if let Ok(mut s) = self.shared.lock() {
            if !matches!(phase, OverlayPhase::Processing { .. }) {
                s.preview.clear();
            }
            s.phase = phase;
            s.entered_at = Instant::now();
            s.generation = s.generation.wrapping_add(1);
            s.waker.clone()
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn set_recording(&self, badge: Option<String>) {
        self.set_phase(OverlayPhase::Recording { badge });
    }

    pub fn set_processing(&self, polishing: bool) {
        self.set_phase(OverlayPhase::Processing { polishing });
    }

    pub fn set_done(&self, label: Option<String>) {
        self.set_phase(OverlayPhase::Done { label });
    }

    pub fn set_error(&self, reason: impl Into<String>) {
        self.set_phase(OverlayPhase::Error {
            reason: reason.into(),
        });
    }

    pub fn set_preview(&self, text: String) {
        let normalized = normalize_preview_line(&text);
        let waker = if let Ok(mut s) = self.shared.lock() {
            if !matches!(
                s.phase,
                OverlayPhase::Recording { .. } | OverlayPhase::Processing { .. }
            ) {
                return;
            }
            if s.preview == normalized {
                return;
            }
            s.preview = normalized;
            s.waker.clone()
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn clear_preview(&self) {
        let waker = if let Ok(mut s) = self.shared.lock() {
            if s.preview.is_empty() {
                return;
            }
            s.preview.clear();
            s.waker.clone()
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn preview(&self) -> String {
        self.shared
            .lock()
            .map(|s| s.preview.clone())
            .unwrap_or_default()
    }

    pub fn hide(&self) {
        self.set_phase(OverlayPhase::Hidden);
    }

    pub fn quit(&self) {
        let waker = if let Ok(mut s) = self.shared.lock() {
            s.quit = true;
            s.waker.clone()
        } else {
            None
        };
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn phase(&self) -> OverlayPhase {
        self.shared
            .lock()
            .map(|s| s.phase.clone())
            .unwrap_or(OverlayPhase::Hidden)
    }

    pub fn is_quitting(&self) -> bool {
        self.shared.lock().map(|s| s.quit).unwrap_or(false)
    }

    fn snapshot_and_tick(&self, now: Instant) -> (OverlayPhase, String, Duration) {
        if let Ok(mut s) = self.shared.lock() {
            if let Some(next) = tick_auto_dismiss(&s.phase, s.entered_at, now) {
                s.phase = next;
                s.preview.clear();
                s.entered_at = now;
                s.generation = s.generation.wrapping_add(1);
            }
            (
                s.phase.clone(),
                s.preview.clone(),
                now.saturating_duration_since(s.entered_at),
            )
        } else {
            (OverlayPhase::Hidden, String::new(), Duration::ZERO)
        }
    }
}

/// Returns the next phase when a transient state (`Done` or `Error`) has exceeded its hold time.
pub fn tick_auto_dismiss(
    phase: &OverlayPhase,
    entered_at: Instant,
    now: Instant,
) -> Option<OverlayPhase> {
    let elapsed = now.saturating_duration_since(entered_at);
    match phase {
        OverlayPhase::Done { .. } if elapsed >= Duration::from_millis(DONE_HOLD_MS) => {
            Some(OverlayPhase::Hidden)
        }
        OverlayPhase::Error { .. } if elapsed >= Duration::from_millis(ERROR_HOLD_MS) => {
            Some(OverlayPhase::Hidden)
        }
        _ => None,
    }
}

fn target_width_for(phase: &OverlayPhase) -> f32 {
    match phase {
        OverlayPhase::Hidden => 64.0,
        OverlayPhase::Recording { badge: None } => 84.0,
        OverlayPhase::Recording { badge: Some(_) } => 122.0,
        OverlayPhase::Processing { polishing: false } => 64.0,
        OverlayPhase::Processing { polishing: true } => 104.0,
        OverlayPhase::Done { label: None } => 44.0,
        OverlayPhase::Done { label: Some(s) } => {
            (48.0 + s.chars().count() as f32 * 12.5).clamp(76.0, 144.0)
        }
        OverlayPhase::Error { reason } => {
            (52.0 + reason.chars().count() as f32 * 12.5).clamp(112.0, 228.0)
        }
    }
}

fn rounded_rect_path(rect: Rect, radius: f32) -> Path {
    let r = radius.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0);
    let k = r * 0.552_284_8;
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.w;
    let y1 = rect.y + rect.h;

    let mut path = Path::new();
    path.move_to(x0 + r, y0)
        .line_to(x1 - r, y0)
        .cubic_to(x1 - r + k, y0, x1, y0 + r - k, x1, y0 + r)
        .line_to(x1, y1 - r)
        .cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1)
        .line_to(x0 + r, y1)
        .cubic_to(x0 + r - k, y1, x0, y1 - r + k, x0, y1 - r)
        .line_to(x0, y0 + r)
        .cubic_to(x0, y0 + r - k, x0 + r - k, y0, x0 + r, y0)
        .close();
    path
}

fn arc_path(center: (f32, f32), radius: f32, start_angle: f32, sweep: f32) -> Path {
    let steps = 20usize;
    let mut path = Path::new();
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_angle + sweep * t;
        let px = center.0 + radius * a.cos();
        let py = center.1 + radius * a.sin();
        if i == 0 {
            path.move_to(px, py);
        } else {
            path.line_to(px, py);
        }
    }
    path
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, PartialEq, Eq)]
enum PreviewChromeKey {
    Recording(Option<String>),
    Processing(bool),
}

impl PreviewChromeKey {
    fn from_phase(phase: &OverlayPhase) -> Option<Self> {
        match phase {
            OverlayPhase::Recording { badge } => Some(Self::Recording(badge.clone())),
            OverlayPhase::Processing { polishing } => Some(Self::Processing(*polishing)),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct PreviewCache {
    preview: String,
    chrome: PreviewChromeKey,
    max_w_bits: u32,
    scale_bits: u32,
    fitted: String,
    width: f32,
    chrome_w: f32,
}

impl PreviewCache {
    fn matches(
        &self,
        preview: &str,
        chrome: &PreviewChromeKey,
        max_w_bits: u32,
        scale_bits: u32,
    ) -> bool {
        self.preview == preview
            && self.chrome == *chrome
            && self.max_w_bits == max_w_bits
            && self.scale_bits == scale_bits
    }
}

fn estimate_chrome_width(chrome: &PreviewChromeKey, scale: f32) -> f32 {
    let prefix_w = match chrome {
        PreviewChromeKey::Recording(badge) => {
            let eq_w = BAR_COUNT as f32 * 2.4 + (BAR_COUNT - 1) as f32 * 3.4;
            let badge_w = badge
                .as_deref()
                .map(|s| estimate_text_width(s, 11.0) + 8.0)
                .unwrap_or(0.0);
            14.0 + 10.0 + eq_w + badge_w
        }
        PreviewChromeKey::Processing(polishing) => {
            let label_w = if *polishing {
                estimate_text_width("润色", 11.5) + 8.0
            } else {
                0.0
            };
            14.0 + label_w
        }
    };
    (PREVIEW_PAD_X + prefix_w + PREVIEW_DIV_GAP + 1.0 + PREVIEW_DIV_GAP + PREVIEW_PAD_X) * scale
}

/// Pure CPUI per-pixel transparent floating capsule overlay inspired by Hex/Typeless.
pub struct OverlayApp {
    ctrl: OverlayController,
    last_visible_phase: OverlayPhase,
    last_visible_preview: String,
    preview_cache: Arc<Mutex<Option<PreviewCache>>>,
    bars: [f32; BAR_COUNT],
    canvas_w: f32,
    placed_work_area: Option<Rect>,
    styled_hwnd: bool,
    cleared_when_hidden: bool,
}

impl OverlayApp {
    pub fn new(ctrl: OverlayController) -> Self {
        Self {
            ctrl,
            last_visible_phase: OverlayPhase::Recording { badge: None },
            last_visible_preview: String::new(),
            preview_cache: Arc::new(Mutex::new(None)),
            bars: [0.0; BAR_COUNT],
            canvas_w: OVERLAY_CANVAS_W,
            placed_work_area: None,
            styled_hwnd: false,
            cleared_when_hidden: false,
        }
    }

    fn update_bars(&mut self, active: bool, elapsed_s: f32) {
        if !active {
            for b in &mut self.bars {
                *b *= 0.72;
            }
            return;
        }
        let raw = self.ctrl.meter.get().clamp(0.0, 1.0);
        // Gentle boost so normal speech creates lively motion.
        let boosted = (raw * 2.4).powf(0.75).clamp(0.0, 1.0);
        for (i, bar) in self.bars.iter_mut().enumerate() {
            let phase = i as f32 * 0.95;
            let wave = (elapsed_s * 6.5 + phase).sin() * 0.5 + 0.5;
            let ripple = (elapsed_s * 11.0 - i as f32 * 1.15).sin() * 0.5 + 0.5;
            let target = if boosted > 0.04 {
                (boosted * BAR_WEIGHTS[i] * (0.72 + 0.28 * ripple)).clamp(0.08, 1.0)
            } else {
                0.08 + 0.14 * wave * BAR_WEIGHTS[i]
            };
            let rate = if target > *bar { 0.48 } else { 0.18 };
            *bar = lerp(*bar, target, rate);
        }
    }

    fn position_bottom_center(&mut self, ui: &mut Ui<'_>) {
        let Some(monitor) = ui.window_monitor() else {
            return;
        };
        let area = monitor.work_area;
        if self.placed_work_area == Some(area) {
            return;
        }
        let target_w = OVERLAY_CANVAS_W.min((area.w - 32.0).max(200.0));
        if (target_w - self.canvas_w).abs() > 0.5 {
            self.canvas_w = target_w;
            ui.set_window_size(target_w, OVERLAY_CANVAS_H);
        }
        let x = area.x + (area.w - self.canvas_w) / 2.0;
        let y = area.y + area.h - OVERLAY_CANVAS_H - 12.0;
        ui.set_window_position(x, y);
        self.placed_work_area = Some(area);
    }

    #[cfg(windows)]
    fn apply_win_styles(&mut self, ui: &Ui<'_>) {
        use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if self.styled_hwnd {
            return;
        }
        if let Ok(handle) = ui.window_handle() {
            if let RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = win32.hwnd.get();
                doubao_voice_win_platform::overlay::apply_overlay_ex_styles(hwnd);
                doubao_voice_win_platform::icon::apply_window_icon(hwnd);
                self.styled_hwnd = true;
            }
        }
    }

    #[cfg(not(windows))]
    fn apply_win_styles(&mut self, _ui: &Ui<'_>) {
        self.styled_hwnd = true;
    }
}

impl App for OverlayApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if let Ok(mut s) = self.ctrl.shared.lock() {
            s.waker = Some(app.waker());
        }
        if self.ctrl.is_quitting() {
            app.quit();
            return;
        }
        if app.windows().is_empty() {
            app.quit();
        }
    }

    fn close_requested(&mut self, _window: Window) -> bool {
        self.ctrl.is_quitting()
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.apply_win_styles(ui);
        self.position_bottom_center(ui);

        let now = Instant::now();
        let (phase, preview, phase_elapsed) = self.ctrl.snapshot_and_tick(now);
        let visible = !matches!(phase, OverlayPhase::Hidden);
        if visible {
            self.last_visible_phase = phase.clone();
            self.last_visible_preview = preview.clone();
        }
        let elapsed_s = ui.elapsed().as_secs_f32();
        let phase_s = phase_elapsed.as_secs_f32();
        self.update_bars(
            visible && matches!(phase, OverlayPhase::Recording { .. }),
            elapsed_s,
        );

        let display_phase = if visible {
            &phase
        } else {
            &self.last_visible_phase
        };
        let display_preview = if visible {
            &preview
        } else {
            &self.last_visible_preview
        };

        let alpha = ui.animate_with(
            "cap_alpha",
            if visible { 1.0 } else { 0.0 },
            Motion::new(if visible { 0.16 } else { 0.22 }).ease_out(),
        );
        let y_offset = ui.spring_with(
            "cap_y",
            if visible { 0.0 } else { 9.0 },
            Spring::critically_damped().frequency(22.0),
        );
        let scale = ui.spring_with(
            "cap_scale",
            if visible { 1.0 } else { 0.90 },
            Spring::critically_damped().frequency(24.0).damping(0.90),
        );

        let max_capsule_w = (self.canvas_w - CANVAS_SIDE_MARGIN * 2.0).max(160.0);
        let base_w = target_width_for(display_phase);
        let target_w = if !display_preview.is_empty() {
            if let Some(chrome) = PreviewChromeKey::from_phase(display_phase) {
                let max_w_bits = max_capsule_w.to_bits();
                let scale_bits = 1.0f32.to_bits();
                let cached_dims = self.preview_cache.lock().ok().and_then(|c| {
                    c.as_ref()
                        .filter(|entry| {
                            entry.matches(display_preview, &chrome, max_w_bits, scale_bits)
                        })
                        .map(|entry| (entry.chrome_w, entry.width))
                });
                let (chrome_w, text_w) = cached_dims.unwrap_or_else(|| {
                    let est_chrome = estimate_chrome_width(&chrome, 1.0);
                    let est_text = estimate_text_width(display_preview, PREVIEW_FONT_SIZE)
                        .min((max_capsule_w - est_chrome).max(0.0));
                    (est_chrome, est_text)
                });
                (chrome_w + text_w).clamp(base_w, max_capsule_w)
            } else {
                base_w
            }
        } else {
            base_w
        };

        let cap_w = ui.spring_with(
            "cap_w",
            target_w,
            Spring::critically_damped().frequency(24.0).damping(0.92),
        );

        let fully_hidden = !visible && alpha <= 0.005;
        if fully_hidden {
            if !self.cleared_when_hidden {
                self.cleared_when_hidden = true;
                ui.request_repaint();
            }
            ui.canvas(Sizing::FILL, Sizing::FILL).paint(|_p| {});
            return;
        }

        self.cleared_when_hidden = false;
        ui.request_repaint();

        let shake_x = if matches!(display_phase, OverlayPhase::Error { .. }) && phase_s < 0.38 {
            (phase_s * 44.0).sin() * (-phase_s * 9.5).exp() * 6.0
        } else {
            0.0
        };

        let bars = self.bars;
        let phase_draw = display_phase.clone();
        let preview_draw = display_preview.clone();
        let preview_cache = Arc::clone(&self.preview_cache);
        let fallback_cw = self.canvas_w;

        ui.canvas(Sizing::FILL, Sizing::FILL).paint(move |p| {
            let (canvas_w, canvas_h) = p.size();
            let cw = if canvas_w > 1.0 {
                canvas_w
            } else {
                fallback_cw
            };
            let ch = if canvas_h > 1.0 {
                canvas_h
            } else {
                OVERLAY_CANVAS_H
            };

            let w = (cap_w * scale).max(24.0);
            let h = (CAPSULE_H * scale).max(16.0);
            let cx = cw / 2.0 + shake_x;
            let cy = ch / 2.0 + y_offset;
            let rect = Rect::new(cx - w / 2.0, cy - h / 2.0, w, h);
            let radius = h / 2.0;

            // Soft 3-layer drop shadow
            for (dy, spread, sh_alpha) in [
                (2.0, 1.5, 0.16),
                (5.0, 4.0, 0.09),
                (9.0, 7.5, 0.04),
            ] {
                let srect = Rect::new(
                    rect.x - spread,
                    rect.y + dy - spread * 0.4,
                    rect.w + spread * 2.0,
                    rect.h + spread * 1.4,
                );
                p.rounded(
                    srect,
                    srect.h / 2.0,
                    Color::hex(0x000000).alpha(sh_alpha * alpha),
                );
            }

            // Obsidian pill body with subtle vertical gradient
            let bg_stops = [
                ColorStop::new(Color::hex(0x1D1F24).alpha(0.94 * alpha), 0.0),
                ColorStop::new(Color::hex(0x111216).alpha(0.95 * alpha), 1.0),
            ];
            p.fill_gradient(rect, radius, GradientShape::Linear(180.0), &bg_stops);

            // Processing shimmer sweep kept strictly inside capsule bounds
            if matches!(phase_draw, OverlayPhase::Processing { .. }) {
                let shimmer_t = (elapsed_s * 0.95) % 1.0;
                let inner_pad = 4.0 * scale;
                let band_w = (w * 0.34).min(w - inner_pad * 2.0).max(8.0);
                let travel = (w - inner_pad * 2.0 - band_w).max(0.0);
                let band_x = rect.x + inner_pad + travel * shimmer_t;
                let s_rect = Rect::new(band_x, rect.y + 1.0, band_w, (h - 2.0).max(2.0));
                let shimmer_alpha = ((shimmer_t * PI).sin() * 0.11 * alpha).max(0.0);
                let stops = [
                    ColorStop::new(Color::hex(0xFFFFFF).alpha(0.0), 0.0),
                    ColorStop::new(Color::hex(0xFFFFFF).alpha(shimmer_alpha), 0.5),
                    ColorStop::new(Color::hex(0xFFFFFF).alpha(0.0), 1.0),
                ];
                p.fill_gradient(
                    s_rect,
                    s_rect.h / 2.0,
                    GradientShape::Linear(90.0),
                    &stops,
                );
            }

            // Crisp hairline border
            let border = rounded_rect_path(rect, radius);
            p.stroke_path(
                &border,
                StrokeStyle::new(1.0),
                Color::hex(0xFFFFFF).alpha(0.13 * alpha),
            );

            let max_cap_w = (cw - CANVAS_SIDE_MARGIN * 2.0).max(160.0);
            let draw_preview = |p: &mut cpui::Painter<'_>,
                                chrome: PreviewChromeKey,
                                prefix_w: f32,
                                start_x: f32| {
                let preview_font = Font::ui(PREVIEW_FONT_SIZE * scale);
                let chrome_w = (PREVIEW_PAD_X + PREVIEW_DIV_GAP + 1.0 + PREVIEW_DIV_GAP + PREVIEW_PAD_X)
                    * scale
                    + prefix_w;
                let unscaled_chrome_w = chrome_w / scale.max(0.01);
                let max_preview_w = (max_cap_w - unscaled_chrome_w).max(0.0);
                let max_w_bits = max_cap_w.to_bits();
                let scale_bits = 1.0f32.to_bits();

                let (fitted, fitted_w) = {
                    let cached = preview_cache.lock().ok().and_then(|c| {
                        c.as_ref()
                            .filter(|entry| {
                                entry.matches(&preview_draw, &chrome, max_w_bits, scale_bits)
                            })
                            .map(|entry| (entry.fitted.clone(), entry.width))
                    });
                    if let Some(hit) = cached {
                        hit
                    } else {
                        let base_font = Font::ui(PREVIEW_FONT_SIZE);
                        let fitted =
                            fit_tail_text(&preview_draw, max_preview_w, |s| p.measure(base_font, s));
                        let width = p.measure(base_font, &fitted);
                        if let Ok(mut slot) = preview_cache.lock() {
                            *slot = Some(PreviewCache {
                                preview: preview_draw.clone(),
                                chrome,
                                max_w_bits,
                                scale_bits,
                                fitted: fitted.clone(),
                                width,
                                chrome_w: unscaled_chrome_w,
                            });
                        }
                        (fitted, width)
                    }
                };

                let div_x = start_x + prefix_w + PREVIEW_DIV_GAP * scale;
                let text_x = div_x + (1.0 + PREVIEW_DIV_GAP) * scale;
                let avail_w = (rect.x + rect.w - PREVIEW_PAD_X * scale) - text_x;
                if avail_w < 4.0 * scale {
                    return;
                }

                p.line(
                    (div_x, cy - 7.0 * scale),
                    (div_x, cy + 7.0 * scale),
                    1.0,
                    Color::hex(0xFFFFFF).alpha(0.18 * alpha),
                );

                let scaled_fitted_w = fitted_w * scale;
                let drawn = if scaled_fitted_w <= avail_w + 1.5 {
                    fitted
                } else if avail_w >= 14.0 * scale {
                    fit_tail_text(&preview_draw, avail_w, |s| p.measure(preview_font, s))
                } else {
                    return;
                };
                if !drawn.is_empty() {
                    let ty = cy - PREVIEW_FONT_SIZE * scale * 0.62;
                    p.text(
                        preview_font,
                        (text_x, ty),
                        &drawn,
                        Color::hex(0xE4E4E7).alpha(alpha),
                    );
                }
            };

            match &phase_draw {
                OverlayPhase::Hidden => {}
                OverlayPhase::Recording { badge } => {
                    let dot_r = 3.4 * scale;
                    let pulse = (elapsed_s * 3.8).sin() * 0.5 + 0.5;
                    let badge_font = Font::ui(11.0 * scale);
                    let badge_w = badge
                        .as_deref()
                        .map(|s| p.measure(badge_font, s) + 8.0 * scale)
                        .unwrap_or(0.0);

                    let eq_w =
                        (BAR_COUNT as f32 * 2.4 + (BAR_COUNT - 1) as f32 * 3.4) * scale;
                    let content_w = 14.0 * scale + 10.0 * scale + eq_w + badge_w;
                    let has_preview = !preview_draw.is_empty();
                    let start_x = if has_preview {
                        rect.x + PREVIEW_PAD_X * scale
                    } else {
                        cx - content_w / 2.0
                    };

                    let dot_cx = start_x + 7.0 * scale;
                    let halo_r = (5.8 + 2.1 * pulse) * scale;
                    p.rounded(
                        Rect::new(dot_cx - halo_r, cy - halo_r, halo_r * 2.0, halo_r * 2.0),
                        halo_r,
                        Color::hex(0xFF453A).alpha((0.18 + 0.16 * pulse) * alpha),
                    );
                    p.rounded(
                        Rect::new(dot_cx - dot_r, cy - dot_r, dot_r * 2.0, dot_r * 2.0),
                        dot_r,
                        Color::hex(0xFF453A).alpha(0.98 * alpha),
                    );

                    let eq_x = start_x + 24.0 * scale;
                    let bar_w = 2.4 * scale;
                    let bar_gap = 3.4 * scale;
                    for (i, &level) in bars.iter().enumerate() {
                        let bh = lerp(4.0, 16.5, level.clamp(0.0, 1.0)) * scale;
                        let bx = eq_x + i as f32 * (bar_w + bar_gap);
                        let by = cy - bh / 2.0;
                        let tint = if level > 0.72 {
                            Color::hex(0xFF8A80)
                        } else {
                            Color::hex(0xF4F4F6)
                        };
                        p.rounded(
                            Rect::new(bx, by, bar_w, bh),
                            bar_w / 2.0,
                            tint.alpha((0.78 + 0.22 * level) * alpha),
                        );
                    }

                    if let Some(tag) = badge.as_deref() {
                        let tx = eq_x + eq_w + 8.0 * scale;
                        let ty = cy - 11.0 * scale * 0.62;
                        p.text(
                            badge_font,
                            (tx, ty),
                            tag,
                            Color::hex(0xA1A1AA).alpha(alpha),
                        );
                    }

                    if has_preview {
                        draw_preview(p, PreviewChromeKey::Recording(badge.clone()), content_w, start_x);
                    }
                }
                OverlayPhase::Processing { polishing } => {
                    let accent = if *polishing {
                        Color::hex(0x93C5FD)
                    } else {
                        Color::hex(0x60A5FA)
                    };
                    let font = Font::ui(11.5 * scale);
                    let label_opt = polishing.then_some("润色");
                    let label_w = label_opt
                        .map(|s| p.measure(font, s) + 8.0 * scale)
                        .unwrap_or(0.0);
                    let ring_d = 14.0 * scale;
                    let content_w = ring_d + label_w;
                    let has_preview = !preview_draw.is_empty();
                    let start_x = if has_preview {
                        rect.x + PREVIEW_PAD_X * scale
                    } else {
                        cx - content_w / 2.0
                    };
                    let ring_cx = start_x + ring_d / 2.0;
                    let r = 5.5 * scale;

                    p.circle(
                        (ring_cx, cy),
                        r,
                        2.0 * scale,
                        Color::hex(0xFFFFFF).alpha(0.14 * alpha),
                    );
                    let angle = (elapsed_s * 5.2) % TAU;
                    let arc = arc_path((ring_cx, cy), r, angle, 4.35);
                    p.stroke_path(
                        &arc,
                        StrokeStyle::new(2.0 * scale).cap(LineCap::Round),
                        accent.alpha(0.95 * alpha),
                    );

                    if let Some(lbl) = label_opt {
                        let tx = start_x + ring_d + 8.0 * scale;
                        let ty = cy - 11.5 * scale * 0.62;
                        p.text(font, (tx, ty), lbl, accent.alpha(alpha));
                    }

                    if has_preview {
                        draw_preview(p, PreviewChromeKey::Processing(*polishing), content_w, start_x);
                    }
                }
                OverlayPhase::Done { label } => {
                    let font = Font::ui(11.5 * scale);
                    let label_w = label
                        .as_deref()
                        .map(|s| p.measure(font, s) + 8.0 * scale)
                        .unwrap_or(0.0);
                    let badge_d = 16.0 * scale;
                    let content_w = badge_d + label_w;
                    let start_x = cx - content_w / 2.0;
                    let icon_cx = start_x + badge_d / 2.0;

                    p.rounded(
                        Rect::new(
                            icon_cx - badge_d / 2.0,
                            cy - badge_d / 2.0,
                            badge_d,
                            badge_d,
                        ),
                        badge_d / 2.0,
                        Color::hex(0x10B981).alpha(0.20 * alpha),
                    );

                    // Progressive checkmark draw over first 180ms
                    let draw_t = (phase_s / 0.18).clamp(0.0, 1.0);
                    let eased = 1.0 - (1.0 - draw_t) * (1.0 - draw_t);
                    let p0 = (icon_cx - 3.6 * scale, cy + 0.2 * scale);
                    let p1 = (icon_cx - 1.1 * scale, cy + 2.8 * scale);
                    let p2 = (icon_cx + 3.9 * scale, cy - 2.6 * scale);
                    let mut check = Path::new();
                    check.move_to(p0.0, p0.1);
                    if eased < 0.42 {
                        let t1 = eased / 0.42;
                        check.line_to(lerp(p0.0, p1.0, t1), lerp(p0.1, p1.1, t1));
                    } else {
                        let t2 = (eased - 0.42) / 0.58;
                        check.line_to(p1.0, p1.1);
                        check.line_to(lerp(p1.0, p2.0, t2), lerp(p1.1, p2.1, t2));
                    }
                    p.stroke_path(
                        &check,
                        StrokeStyle::new(1.9 * scale).cap(LineCap::Round),
                        Color::hex(0x34D399).alpha(alpha),
                    );

                    if let Some(txt) = label.as_deref() {
                        let tx = start_x + badge_d + 8.0 * scale;
                        let ty = cy - 11.5 * scale * 0.62;
                        p.text(font, (tx, ty), txt, Color::hex(0xF4F4F6).alpha(alpha));
                    }
                }
                OverlayPhase::Error { reason } => {
                    let font = Font::ui(11.5 * scale);
                    let text_w = p.measure(font, reason);
                    let badge_d = 16.0 * scale;
                    let content_w = badge_d + 8.0 * scale + text_w;
                    let start_x = cx - content_w / 2.0;
                    let icon_cx = start_x + badge_d / 2.0;

                    p.rounded(
                        Rect::new(
                            icon_cx - badge_d / 2.0,
                            cy - badge_d / 2.0,
                            badge_d,
                            badge_d,
                        ),
                        badge_d / 2.0,
                        Color::hex(0xEF4444).alpha(0.22 * alpha),
                    );
                    p.line(
                        (icon_cx, cy - 3.6 * scale),
                        (icon_cx, cy + 0.8 * scale),
                        1.9 * scale,
                        Color::hex(0xF87171).alpha(alpha),
                    );
                    let dot_r = 1.05 * scale;
                    p.rounded(
                        Rect::new(
                            icon_cx - dot_r,
                            cy + 3.0 * scale - dot_r,
                            dot_r * 2.0,
                            dot_r * 2.0,
                        ),
                        dot_r,
                        Color::hex(0xF87171).alpha(alpha),
                    );

                    let tx = start_x + badge_d + 8.0 * scale;
                    let ty = cy - 11.5 * scale * 0.62;
                    p.text(font, (tx, ty), reason, Color::hex(0xFCA5A5).alpha(alpha));
                }
            }
        });
    }
}

/// Runs the sleek transparent CPUI floating capsule overlay event loop on the current thread.
/// On Windows, winit requires this to run on the main thread.
pub fn run_overlay(ctrl: OverlayController) -> Result<(), cpui::Error> {
    let mut options = Options::new("DouNaiTypelessOverlay")
        .app_id(doubao_voice_core::APP_NAME)
        .size(OVERLAY_CANVAS_W, OVERLAY_CANVAS_H)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .click_through(true)
        .focused(false)
        .skip_taskbar(true)
        .visible(true)
        .locale(Locale::zh_cn());
    if let Some(icon) = crate::app_window_icon() {
        options = options.icon(icon);
    }
    cpui::run(options, OverlayApp::new(ctrl))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_dismisses_done_and_error_states() {
        let t0 = Instant::now();
        let done = OverlayPhase::Done {
            label: Some("已输入".to_string()),
        };
        assert_eq!(
            tick_auto_dismiss(&done, t0, t0 + Duration::from_millis(DONE_HOLD_MS - 1)),
            None
        );
        assert_eq!(
            tick_auto_dismiss(&done, t0, t0 + Duration::from_millis(DONE_HOLD_MS)),
            Some(OverlayPhase::Hidden)
        );

        let err = OverlayPhase::Error {
            reason: "未检测到声音".to_string(),
        };
        assert_eq!(
            tick_auto_dismiss(&err, t0, t0 + Duration::from_millis(ERROR_HOLD_MS - 1)),
            None
        );
        assert_eq!(
            tick_auto_dismiss(&err, t0, t0 + Duration::from_millis(ERROR_HOLD_MS)),
            Some(OverlayPhase::Hidden)
        );

        assert_eq!(
            tick_auto_dismiss(
                &OverlayPhase::Recording { badge: None },
                t0,
                t0 + Duration::from_secs(60)
            ),
            None
        );
    }

    #[test]
    fn renders_all_four_overlay_states_and_clears_when_hidden() {
        let meter = Arc::new(PeakMeter::new());
        meter.set(0.65);
        let ctrl = OverlayController::new(meter);
        let mut app = OverlayApp::new(ctrl.clone());
        let mut target = cpui::Offscreen::new_transparent(OVERLAY_CANVAS_W, OVERLAY_CANVAS_H, 1.0)
            .unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());

        let states = [
            OverlayPhase::Recording { badge: None },
            OverlayPhase::Recording {
                badge: Some("免按".to_string()),
            },
            OverlayPhase::Processing { polishing: false },
            OverlayPhase::Processing { polishing: true },
            OverlayPhase::Done {
                label: Some("已输入".to_string()),
            },
            OverlayPhase::Error {
                reason: "未检测到声音".to_string(),
            },
        ];

        for st in states {
            ctrl.set_phase(st.clone());
            // Advance a few frames so fade-in and springs reveal the pill clearly.
            for _ in 0..8 {
                ctx.frame(&mut target, &mut app);
                std::thread::sleep(Duration::from_millis(16));
            }
            let snap = target.snapshot();
            let visible_px = snap.pixels.iter().filter(|&&p| (p >> 24) > 0).count();
            assert!(
                visible_px > 400,
                "overlay state {st:?} rendered too few visible pixels: {visible_px}"
            );
        }

        // Fade back to Hidden and verify all pixels clear to alpha == 0.
        ctrl.hide();
        for _ in 0..25 {
            ctx.frame(&mut target, &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        let snap = target.snapshot();
        let leftover = snap.pixels.iter().filter(|&&p| (p >> 24) > 0).count();
        assert_eq!(
            leftover, 0,
            "overlay left {leftover} non-transparent ghost pixels after hiding"
        );
    }

    #[test]
    fn normalizes_preview_line_whitespace() {
        assert_eq!(normalize_preview_line("  你好\r\n  世界\t\t！ "), "你好 世界 ！");
        assert_eq!(normalize_preview_line("   \r\n\t  "), "");
        assert_eq!(normalize_preview_line("hello   world"), "hello world");
    }

    #[test]
    fn fits_tail_text_for_short_and_long_inputs() {
        let mono = |s: &str| {
            s.chars()
                .map(|c| if c.is_ascii() { 6.0 } else { 12.0 })
                .sum::<f32>()
        };

        assert_eq!(fit_tail_text("", 100.0, mono), "");
        assert_eq!(fit_tail_text("你好世界", 0.0, mono), "");
        assert_eq!(fit_tail_text("你好", 100.0, mono), "你好");

        let long_cjk = "今天天气真不错我们一起去公园散步吧";
        let fitted_cjk = fit_tail_text(long_cjk, 84.0, mono);
        assert!(fitted_cjk.starts_with('…'));
        assert!(mono(&fitted_cjk) <= 84.0);
        assert!(fitted_cjk.ends_with("散步吧"));

        let long_ascii = "the quick brown fox jumps over the lazy dog";
        let fitted_ascii = fit_tail_text(long_ascii, 72.0, mono);
        assert!(fitted_ascii.starts_with('…'));
        assert!(mono(&fitted_ascii) <= 72.0);
        assert!(fitted_ascii.ends_with("dog"));
    }

    #[test]
    fn controller_preview_state_transitions() {
        let ctrl = OverlayController::new(Arc::new(PeakMeter::new()));

        // Ignored while hidden.
        ctrl.set_preview("不应该显示".to_string());
        assert_eq!(ctrl.preview(), "");

        // Updates & normalizes & deduplicates in Recording.
        ctrl.set_recording(None);
        assert_eq!(ctrl.preview(), "");
        ctrl.set_preview("  你好\n世界 ".to_string());
        assert_eq!(ctrl.preview(), "你好 世界");
        ctrl.set_preview("你好 世界".to_string());
        assert_eq!(ctrl.preview(), "你好 世界");

        // Preserved when moving to Processing.
        ctrl.set_processing(false);
        assert_eq!(ctrl.preview(), "你好 世界");
        ctrl.set_preview("你好 世界！".to_string());
        assert_eq!(ctrl.preview(), "你好 世界！");
        ctrl.set_processing(true);
        assert_eq!(ctrl.preview(), "你好 世界！");

        // Cleared on Done, Error, Recording, Hide, and explicit clear_preview.
        ctrl.set_done(Some("已输入".to_string()));
        assert_eq!(ctrl.preview(), "");
        ctrl.set_preview("ignored in done".to_string());
        assert_eq!(ctrl.preview(), "");

        ctrl.set_recording(None);
        ctrl.set_preview("abc".to_string());
        ctrl.set_error("出错");
        assert_eq!(ctrl.preview(), "");

        ctrl.set_recording(None);
        ctrl.set_preview("xyz".to_string());
        ctrl.set_recording(Some("免按".to_string()));
        assert_eq!(ctrl.preview(), "");

        ctrl.set_preview("keep".to_string());
        ctrl.clear_preview();
        assert_eq!(ctrl.preview(), "");

        ctrl.set_preview("bye".to_string());
        ctrl.hide();
        assert_eq!(ctrl.preview(), "");
    }

    #[test]
    fn renders_preview_text_and_clears_when_hidden() {
        let meter = Arc::new(PeakMeter::new());
        meter.set(0.5);
        let ctrl = OverlayController::new(meter);
        let mut app = OverlayApp::new(ctrl.clone());
        let mut target =
            cpui::Offscreen::new_transparent(OVERLAY_CANVAS_W, OVERLAY_CANVAS_H, 1.0).unwrap();
        let mut ctx = cpui::Context::new(cpui::Theme::dark());

        ctrl.set_recording(None);
        for _ in 0..10 {
            ctx.frame(&mut target, &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        let compact_px = target
            .snapshot()
            .pixels
            .iter()
            .filter(|&&p| (p >> 24) > 0)
            .count();

        ctrl.set_preview("你好世界".to_string());
        for _ in 0..15 {
            ctx.frame(&mut target, &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        let short_px = target
            .snapshot()
            .pixels
            .iter()
            .filter(|&&p| (p >> 24) > 0)
            .count();
        assert!(
            short_px > compact_px,
            "short preview should widen capsule (compact={compact_px}, short={short_px})"
        );

        ctrl.set_preview(
            "这是一段很长很长很长的实时语音识别预览文字用来测试尾部截断和胶囊宽度上限表现 abcdefghijklmnopqrstuvwxyz 1234567890"
                .to_string(),
        );
        for _ in 0..20 {
            ctx.frame(&mut target, &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        let long_px = target
            .snapshot()
            .pixels
            .iter()
            .filter(|&&p| (p >> 24) > 0)
            .count();
        assert!(
            long_px > short_px,
            "long preview should expand capsule further (short={short_px}, long={long_px})"
        );

        ctrl.hide();
        for _ in 0..25 {
            ctx.frame(&mut target, &mut app);
            std::thread::sleep(Duration::from_millis(16));
        }
        let leftover = target
            .snapshot()
            .pixels
            .iter()
            .filter(|&&p| (p >> 24) > 0)
            .count();
        assert_eq!(leftover, 0, "preview overlay left {leftover} ghost pixels");
    }
}
