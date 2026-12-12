//! Canvas sampling resolves document pixels through the same compositor as saved images.
use super::*;
use crate::style_inspector::{ColorRole, ColorTarget, rgb};
use runeshot_export::{PixelRect, PixelSurface, flatten_region_excluding};

#[derive(Debug, Default)]
pub(super) struct ColorSampler {
    pub(super) armed: Option<ColorTarget>,
    gesture: Option<ColorTarget>,
    ctrl: bool,
}

fn sample_region(crop: DocumentRect, point: DocumentPoint) -> Option<PixelRect> {
    if !crop.contains_point(point) {
        return None;
    }
    let left = crop.left().floor();
    let top = crop.top().floor();
    let right = crop.right().ceil();
    let bottom = crop.bottom().ceil();
    let width = (right - left).min(2.);
    let height = (bottom - top).min(2.);
    // Round to the nearest pixel boundary, which is the center of an even-sized sample.
    let x = (point.x() - width * 0.5).round().clamp(left, right - width);
    let y = (point.y() - height * 0.5)
        .round()
        .clamp(top, bottom - height);
    PixelRect::new(x as u32, y as u32, width as u32, height as u32).ok()
}

fn average_visible_rgb(pixels: &PixelSurface) -> Option<[u8; 3]> {
    let mut weighted = [0_u32; 3];
    let mut total_alpha = 0_u32;
    for y in 0..pixels.height() {
        for x in 0..pixels.width() {
            let pixel = pixels.pixel(x, y).ok()?;
            let alpha = u32::from(pixel.alpha);
            total_alpha += alpha;
            for (sum, channel) in weighted
                .iter_mut()
                .zip([pixel.red, pixel.green, pixel.blue])
            {
                *sum += u32::from(channel) * alpha;
            }
        }
    }
    (total_alpha > 0).then(|| weighted.map(|sum| ((sum + total_alpha / 2) / total_alpha) as u8))
}

impl State {
    pub(super) fn arm_color_sampling(&mut self, target: ColorTarget, tx: &mut Tx) {
        if !self.style_target_is_current(target.document, target.style) {
            return;
        }
        let was_armed = self.color_sampler.armed == Some(target);
        self.cancel_canvas_drafts();
        if was_armed {
            self.set_status("Color sampling cancelled");
        } else {
            self.color_sampler.armed = Some(target);
            self.dismiss_inspector_drawer();
            self.set_status("Click the canvas to sample a color");
        }
        tx.focus("capture-canvas", false);
        tx.instant();
    }

    pub(super) fn cancel_color_sampling(&mut self) -> bool {
        let armed = self.color_sampler.armed.take().is_some();
        let gesture = self.color_sampler.gesture.take().is_some();
        if armed {
            self.status_message = None;
        }
        armed || gesture
    }

    pub(super) fn update_color_sampler_modifier(&mut self, ctrl: bool) -> bool {
        let was_active = self.color_sampling_active();
        self.color_sampler.ctrl = ctrl;
        was_active != self.color_sampling_active()
    }

    pub(super) fn color_sampling_active(&self) -> bool {
        self.color_sampler.armed.is_some()
            || self.color_sampler.gesture.is_some()
            || (self.color_sampler.ctrl && self.active_editor_tool() == EditorTool::Redact)
    }

    pub(super) fn color_sample_region_at_pointer(&self) -> Option<PixelRect> {
        if !self.color_sampling_active()
            || self.canvas_space_pan_held
            || self.canvas_pan_drag.is_some()
        {
            return None;
        }
        let runtime = self.document_runtime()?;
        let canvas = runtime.view().canvas();
        let pointer = self.canvas_pointer_viewport?;
        if !canvas.viewport().contains_point(pointer) {
            return None;
        }
        sample_region(
            runtime.editor().document().crop(),
            canvas.viewport_to_document(pointer),
        )
    }

    pub(super) fn color_sample_reticle(&self) -> Option<El> {
        let region = self.color_sample_region_at_pointer()?;
        let rect = DocumentRect::from_xywh(
            f64::from(region.x),
            f64::from(region.y),
            f64::from(region.width),
            f64::from(region.height),
        )
        .ok()?;
        let canvas = self.document_runtime()?.view().canvas();
        let screen = canvas.document_rect_to_viewport(rect);
        let x = ui_scalar(screen.left() - canvas.viewport().left());
        let y = ui_scalar(screen.top() - canvas.viewport().top());
        let w = ui_scalar(screen.size().width());
        let h = ui_scalar(screen.size().height());
        Some(
            el().key("color-sample-reticle")
                .absolute(x - 2., y - 2.)
                .size(w + 4., h + 4.)
                .border(1., Color::BLACK)
                .a11y_hidden()
                .instant_changes()
                .child(
                    el().absolute(1., 1.)
                        .size(w + 2., h + 2.)
                        .border(1., Color::WHITE),
                ),
        )
    }

    pub(super) fn handle_color_sample_drag(&mut self, drag: &Drag, tx: &mut Tx) -> bool {
        if drag.phase == Phase::Down {
            let target = self.color_sampler.armed.or_else(|| {
                if self.active_editor_tool() != EditorTool::Redact || !tx.mods().ctrl {
                    return None;
                }
                let (document, style) = self.annotation_style_target()?;
                Some(ColorTarget {
                    document,
                    style,
                    role: ColorRole::Primary,
                })
            });
            let Some(target) = target else {
                return false;
            };
            self.color_sampler.gesture = Some(target);
            tx.focus("capture-canvas", false);
            tx.instant();
        } else if let Some(target) = self.color_sampler.gesture {
            if drag.phase == Phase::Up {
                self.color_sampler.gesture = None;
                if !drag.cancelled()
                    && (0. ..drag.w).contains(&drag.x)
                    && (0. ..drag.h).contains(&drag.y)
                    && let Some(point) = self.drag_document_point(drag)
                    && self.style_target_is_current(target.document, target.style)
                {
                    self.sample_canvas_color(target, point);
                }
                tx.instant();
            }
        } else {
            return false;
        }
        true
    }

    fn sample_canvas_color(&mut self, target: ColorTarget, point: DocumentPoint) {
        let Some(runtime) = self.document_runtime() else {
            return;
        };
        let document = runtime.editor().document();
        let Some(region) = sample_region(document.crop(), point) else {
            self.set_status("Click inside the image to sample a color");
            return;
        };
        let pixels = flatten_region_excluding(
            runtime.background().surface(),
            document,
            region,
            &Default::default(),
        );
        let pixels = match pixels {
            Ok(pixels) => pixels,
            Err(error) => {
                self.set_error(format!("Could not sample the image color: {error}"));
                return;
            }
        };
        let Some([r, g, b]) = average_visible_rgb(&pixels) else {
            self.set_status("No visible color at this point");
            return;
        };
        self.color_sampler.armed = None;
        self.change_app_setting(PreferenceChange::SetSampledColor([r, g, b]));
        self.choose_style_color(target, rgb([r, g, b]));
        self.set_status(format!("Sampled color #{r:02X}{g:02X}{b:02X}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runeshot_export::PixelFormat;

    #[test]
    fn sample_region_stays_within_crop_even_at_the_last_pixel() {
        let crop = DocumentRect::from_xywh(8., 10., 6., 5.).unwrap();
        let region = |x, y| sample_region(crop, DocumentPoint::new(x, y).unwrap());
        assert_eq!(region(8., 10.), PixelRect::new(8, 10, 2, 2).ok());
        assert_eq!(region(11., 13.), PixelRect::new(10, 12, 2, 2).ok());
        assert_eq!(region(13.9, 14.9), PixelRect::new(12, 13, 2, 2).ok());
        assert_eq!(region(14., 15.), None);
        let thin = DocumentRect::from_xywh(0., 1., 1., 3.).unwrap();
        assert_eq!(
            sample_region(thin, DocumentPoint::new(0.4, 2.9).unwrap()),
            PixelRect::new(0, 2, 1, 2).ok()
        );
    }

    #[test]
    fn averaging_uses_visible_color_instead_of_invisible_rgb() {
        let pixels = PixelSurface::from_bytes(
            2,
            2,
            8,
            PixelFormat::Rgba8,
            vec![
                240, 0, 0, 0, 0, 30, 60, 255, 0, 60, 90, 255, 0, 90, 120, 255,
            ],
        )
        .unwrap();
        assert_eq!(average_visible_rgb(&pixels), Some([0, 60, 90]));
    }
}
