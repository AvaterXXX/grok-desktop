//! Electron 44's menu zoom roles change the level in half steps.

pub enum Change { In, Out, Reset }

const MIN: f32 = 0.25;
const MAX: f32 = 5.0;

pub fn from_setting(value: Option<f64>) -> f32 {
    value.filter(|value| value.is_finite())
        .map_or(1.0, |value| value.clamp(f64::from(MIN), f64::from(MAX)) as f32)
}

impl Change {
    pub fn apply(self, current: f32) -> f32 {
        let step = 1.2_f32.sqrt();
        match self {
            Self::In => (current * step).min(MAX),
            Self::Out => (current / step).max(MIN),
            Self::Reset => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels,
        Point, Render, Styled, TestAppContext, Window, div, point, px, size};

    #[test]
    fn half_steps_reset_and_keep_electron_limits() {
        let zoom = Change::In.apply(Change::In.apply(1.0));
        assert!((zoom - 1.2).abs() < 1e-6);
        let zoom = Change::Out.apply(Change::Out.apply(zoom));
        assert!((zoom - 1.0).abs() < 1e-6);
        assert_eq!(Change::In.apply(4.9), 5.0);
        assert_eq!(Change::Out.apply(0.26), 0.25);
        assert_eq!(Change::Reset.apply(0.25), 1.0);
        assert_eq!(from_setting(None), 1.0);
        assert_eq!(from_setting(Some(1.2)), 1.2);
        assert_eq!(from_setting(Some(20.0)), 5.0);
    }

    struct ClickTarget(Vec<Point<Pixels>>);

    impl Render for ClickTarget {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size(px(100.)).on_mouse_down(
                MouseButton::Left,
                cx.listener(|target, event: &MouseDownEvent, _, _| target.0.push(event.position)),
            )
        }
    }

    #[gpui::test]
    fn zoom_changes_window_layout_and_mouse_hit_testing(cx: &mut TestAppContext) {
        let (target, cx) = cx.add_window_view(|_, _| ClickTarget(Vec::new()));
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, app| {
            let frame = window.bounds();
            let dpi = window.scale_factor();
            window.set_content_zoom(2.0);
            assert_eq!(window.bounds(), frame);
            assert_eq!(window.scale_factor(), dpi * 2.0);
            assert_eq!(window.viewport_size(), size(px(600.), px(400.)));
            window.draw(app).clear();
        });
        cx.simulate_mouse_down(point(px(150.), px(120.)), MouseButton::Left, Default::default());
        cx.simulate_mouse_down(point(px(205.), px(120.)), MouseButton::Left, Default::default());
        cx.update(|_, app| assert_eq!(target.read(app).0, [point(px(75.), px(60.))]));

        cx.simulate_resize(size(px(1000.), px(600.)));
        cx.update(|window, _| {
            assert_eq!(window.viewport_size(), size(px(500.), px(300.)));
            window.set_content_zoom(1.0);
            assert_eq!(window.viewport_size(), size(px(1000.), px(600.)));
        });
    }

    #[gpui::test]
    fn zoom_keeps_wide_thumbnails_in_proportion(cx: &mut TestAppContext) {
        struct Preview(std::sync::Arc<gpui::RenderImage>);

        impl Render for Preview {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().flex().items_start().child(gpui::img(self.0.clone())
                    .debug_selector(|| "wide-preview".into()).max_w(px(340.)).max_h(px(260.)))
            }
        }

        let image = image::Frame::new(image::RgbaImage::from_pixel(1000, 200, image::Rgba([255, 255, 255, 255])));
        let (_, cx) = cx.add_window_view(|_, _| Preview(std::sync::Arc::new(gpui::RenderImage::new(vec![image]))));
        cx.update(|window, app| {
            window.set_content_zoom(1.2);
            window.draw(app).clear();
        });
        let scaled = cx.debug_bounds("wide-preview").unwrap().size;
        assert!((f32::from(scaled.width) - 340.).abs() <= 1.);
        assert!((f32::from(scaled.height) - 68.).abs() <= 1.);
    }
}
