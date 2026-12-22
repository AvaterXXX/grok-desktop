use super::*;
use gpui::{Along, Axis};

#[derive(Clone, Eq, PartialEq)]
pub(super) enum ScrollArea {
    Sessions,
    Tabs,
    Thread,
    Workspace(&'static str, u32),
    Settings,
    SettingsNav,
    FilePreview,
    TurnFiles(SharedString),
}

pub(super) struct ScrollDrag {
    area: ScrollArea,
    handle: ScrollHandle,
    start_position: gpui::Pixels,
    start_offset: gpui::Pixels,
    ratio: f32,
}

impl Shell {
    pub(super) fn vertical_scrollbar(&self, area: ScrollArea, handle: &ScrollHandle, cx: &Context<Self>) -> AnyElement {
        self.scrollbar(area, handle, cx)
    }

    pub(super) fn scrollbar(&self, area: ScrollArea, handle: &ScrollHandle, cx: &Context<Self>) -> AnyElement {
        let handle = handle.clone();
        let entity = cx.entity();
        let inner = matches!(area, ScrollArea::TurnFiles(_) | ScrollArea::Workspace(..));
        let horizontal = area == ScrollArea::Tabs;
        let axis = if horizontal { Axis::Horizontal } else { Axis::Vertical };
        // A storyboard result may be dark even when its neighbours are light.
        let dark = match area {
            ScrollArea::Workspace(_, surface) => luminance(surface) < 0.179,
            _ => self.is_dark(),
        };
        let color = rgba(if matches!(area, ScrollArea::Workspace(..)) {
            if dark { 0xffffff82 } else { 0x15151c72 }
        } else if inner {
            if self.is_dark() { 0xd4d4d88c } else { 0x52525b80 }
        } else if self.is_dark() { 0xa1a1aa59 } else { 0x78716c59 });
        let active = rgba(if dark { 0xe4e4e7cc } else { 0x52525bcc });
        let drag_active = self.scroll_drag.as_ref().is_some_and(|drag| drag.area == area);
        let prepaint_handle = handle.clone();
        let width = if inner { 10. } else { 8. };
        let element = canvas(move |track, window, _| {
            let range = prepaint_handle.max_offset().along(axis);
            let viewport = prepaint_handle.bounds().size.along(axis);
            let length = f32::from(track.size.along(axis));
            if range <= px(0.) || viewport <= px(0.) || length <= 0. { return None; }
            let thumb_length = (length * f32::from(viewport) / f32::from(viewport + range)).clamp(24_f32.min(length), length);
            let travel = length - thumb_length;
            let ratio = f32::from(range) / travel.max(1.);
            let start = (-f32::from(prepaint_handle.offset().along(axis)) / f32::from(range)).clamp(0., 1.) * travel;
            let origin = track.origin.apply_along(axis, |origin| origin + px(start))
                .apply_along(axis.invert(), |origin| origin + px((width - 6.) / 2.));
            let size = gpui::size(px(6.), px(6.)).apply_along(axis, |_| px(thumb_length));
            let thumb = gpui::Bounds::new(origin, size);
            let hitbox = window.insert_hitbox(track, gpui::HitboxBehavior::Normal);
            Some((track, thumb, ratio, hitbox))
        }, move |_, geometry, window, _| {
            let Some((track, thumb, ratio, hitbox)) = geometry else { return; };
            if inner || horizontal {
                window.paint_quad(gpui::fill(track, rgba(0x7f7f7f14)).corner_radii(px(4.)));
            }
            window.paint_quad(gpui::fill(thumb, if drag_active { active } else { color }).corner_radii(px(3.)));
            window.on_mouse_event({
                let entity = entity.clone(); let handle = handle.clone(); let area = area.clone();
                move |event: &MouseDownEvent, phase, window, cx| {
                    if !phase.bubble() || event.button != MouseButton::Left || !hitbox.is_hovered(window) { return; }
                    entity.update(cx, |shell, cx| {
                        let position = event.position.along(axis);
                        let thumb_start = thumb.origin.along(axis);
                        if position < thumb_start || position > thumb_start + thumb.size.along(axis) {
                            let page = handle.bounds().size.along(axis);
                            let delta = if position < thumb_start { page } else { -page };
                            let offset = handle.offset().apply_along(axis, |offset| (offset + delta).clamp(-handle.max_offset().along(axis), px(0.)));
                            handle.set_offset(offset);
                        }
                        shell.scroll_drag = Some(ScrollDrag { area: area.clone(), handle: handle.clone(), start_position: position, start_offset: handle.offset().along(axis), ratio });
                        if area == ScrollArea::Thread { shell.thread_follow_bottom = false; }
                        cx.stop_propagation(); cx.notify();
                    });
                }
            });
            window.on_mouse_event({
                let entity = entity.clone(); let area = area.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() || entity.read(cx).scroll_drag.as_ref().is_none_or(|drag| drag.area != area) { return; }
                    entity.update(cx, |shell, cx| {
                        let Some(drag) = shell.scroll_drag.as_ref() else { return; };
                        let start = (drag.start_offset - (event.position.along(axis) - drag.start_position) * drag.ratio)
                            .clamp(-drag.handle.max_offset().along(axis), px(0.));
                        let offset = drag.handle.offset().apply_along(axis, |_| start);
                        drag.handle.set_offset(offset);
                        if area == ScrollArea::Thread { shell.thread_follow_bottom = drag.handle.max_offset().height + offset.y <= px(1.); }
                        cx.notify();
                    });
                }
            });
            window.on_mouse_event({
                let entity = entity.clone();
                move |event: &MouseUpEvent, phase, _, cx| {
                    if !phase.bubble() || event.button != MouseButton::Left
                        || entity.read(cx).scroll_drag.as_ref().is_none_or(|drag| drag.area != area) { return; }
                    entity.update(cx, |shell, cx| { shell.scroll_drag = None; cx.notify(); });
                }
            });
        }).absolute().right_0();
        if horizontal {
            element.left_0().bottom(px(-width)).h(px(width)).into_any_element()
        } else {
            element.top_0().bottom_0().w(px(width)).into_any_element()
        }
    }
}
