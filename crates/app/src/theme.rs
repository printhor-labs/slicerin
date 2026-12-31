//! Colours and shapes, shared with Printhor Studio.

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Vec2,
    Visuals,
};
use slicerin_engine::Severity;

/// Behind everything.
pub const BACKGROUND: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x16);
/// Behind the header and the footer.
pub const HEADER: Color32 = Color32::from_rgb(0x0e, 0x13, 0x1c);
/// Inside a card.
pub const SURFACE: Color32 = Color32::from_rgb(0x12, 0x19, 0x25);
/// The title of a card.
pub const SURFACE_2: Color32 = Color32::from_rgb(0x17, 0x20, 0x30);
/// Buttons.
pub const SURFACE_3: Color32 = Color32::from_rgb(0x1d, 0x27, 0x38);
/// Buttons under the pointer.
pub const HOVER: Color32 = Color32::from_rgb(0x24, 0x30, 0x48);
/// Fields to write in.
pub const INPUT: Color32 = Color32::from_rgb(0x0f, 0x16, 0x22);
/// Around cards.
pub const BORDER: Color32 = Color32::from_rgb(0x24, 0x30, 0x44);
/// Around buttons and fields.
pub const BORDER_STRONG: Color32 = Color32::from_rgb(0x33, 0x41, 0x5a);
/// Around buttons under the pointer.
pub const BORDER_HOVER: Color32 = Color32::from_rgb(0x46, 0x57, 0x7a);
/// Text.
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xeb, 0xf3);
/// Less important text.
pub const MUTED: Color32 = Color32::from_rgb(0xbb, 0xc2, 0xd0);
/// What is selected, and the main action.
pub const ACCENT: Color32 = Color32::from_rgb(0xf7, 0xb5, 0x4b);
/// Text that is selected.
pub const ACCENT_STRONG: Color32 = Color32::from_rgb(0xff, 0xc6, 0x6b);
/// What is selected of a part, in the scene.
pub const SELECTED: Color32 = Color32::from_rgb(0x5c, 0xc8, 0xf5);
/// What hangs in the air, in the scene.
pub const OVERHANG: Color32 = Color32::from_rgb(0xff, 0x4d, 0x4d);
/// What hangs in the air and gets supports.
pub const SUPPORTED: Color32 = Color32::from_rgb(0x4a, 0xd0, 0x7d);
/// What hangs in the air but is held at both ends, so it needs no supports.
pub const BRIDGE: Color32 = Color32::from_rgb(0xa9, 0x8b, 0xff);
/// Where a part is going to be cut.
pub const CUT: Color32 = Color32::from_rgb(0xff, 0x5d, 0x8f);
/// Behind what is selected.
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0x2a, 0x26, 0x25);
/// Text over the accent.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1b, 0x13, 0x05);
/// Something is ready.
pub const OK: Color32 = Color32::from_rgb(0x95, 0xe2, 0xbc);
/// Behind something that is ready.
pub const OK_SOFT: Color32 = Color32::from_rgb(0x19, 0x2f, 0x2f);
/// Something to look at.
pub const WARN: Color32 = Color32::from_rgb(0xf5, 0xb8, 0x4b);
/// Something is wrong.
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0xad, 0xa6);
/// The colours of the axes X, Y and Z.
pub const AXES: [Color32; 3] = [
    Color32::from_rgb(0xff, 0xab, 0xab),
    Color32::from_rgb(0x61, 0xd8, 0x8e),
    Color32::from_rgb(0x92, 0xc6, 0xff),
];
/// The kinds of movement, in the order of [`Preview`](slicerin_engine::Preview): the roles
/// and then the travels.
pub const KINDS: [Color32; 18] = [
    Color32::from_rgb(0xf7, 0xb5, 0x4b),
    Color32::from_rgb(0x9b, 0xc5, 0xff),
    Color32::from_rgb(0x61, 0xd8, 0x8e),
    Color32::from_rgb(0xd9, 0x8c, 0xf1),
    Color32::from_rgb(0x59, 0xd4, 0xc8),
    Color32::from_rgb(0xff, 0x8f, 0x8f),
    Color32::from_rgb(0xb8, 0xae, 0x8a),
    Color32::from_rgb(0x3f, 0x9e, 0xb5),
    Color32::from_rgb(0xc9, 0x7b, 0x52),
    OVERHANG,
    // Cuts, engravings and lines of a laser.
    Color32::from_rgb(0xff, 0x6b, 0x4a),
    Color32::from_rgb(0xa9, 0x8b, 0xff),
    Color32::from_rgb(0x4b, 0xb8, 0xf7),
    // Milling: rough, finish and drilling. Then the ways in and out, also of a laser.
    Color32::from_rgb(0xf7, 0xb5, 0x4b),
    Color32::from_rgb(0x61, 0xd8, 0x8e),
    Color32::from_rgb(0xd9, 0x8c, 0xf1),
    Color32::from_rgb(0x78, 0xd2, 0xdc),
    Color32::from_rgb(0x7f, 0x8b, 0xa3),
];
/// Material that is milled.
pub const MATERIAL: Color32 = Color32::from_rgb(0xb9, 0xa5, 0x86);
/// How the material differs from the part: right, a little too high, much too high, out of reach from
/// above, and too deep.
pub const DIFFERENCE: [Color32; 5] = [
    Color32::from_rgb(0x55, 0xb8, 0x7c),
    Color32::from_rgb(0xff, 0xd3, 0x5c),
    Color32::from_rgb(0xf2, 0x5c, 0x3d),
    Color32::from_rgb(0xb0, 0x7c, 0xf0),
    Color32::from_rgb(0x3f, 0x8d, 0xff),
];
/// The part of a tool that cuts.
pub const CUTTER: Color32 = Color32::from_rgb(0xe4, 0xea, 0xf2);
/// The shaft of a tool.
pub const SHAFT: Color32 = Color32::from_rgb(0x8d, 0x9a, 0xb0);
/// The holder of a tool.
pub const HOLDER: Color32 = Color32::from_rgb(0x4d, 0x5a, 0x72);
/// From the slowest to the fastest movement.
pub const SPEEDS: [Color32; 3] = [
    Color32::from_rgb(0x3f, 0x63, 0xc9),
    Color32::from_rgb(0x3f, 0xc1, 0xb0),
    Color32::from_rgb(0xff, 0xd3, 0x7a),
];

const RADIUS: CornerRadius = CornerRadius::same(8);
/// The corners of a card.
pub const CARD_RADIUS: u8 = 10;

/// Uses the theme everywhere.
pub fn apply(context: &egui::Context) {
    context.set_theme(egui::Theme::Dark);
    context.global_style_mut(|style| {
        style.visuals = visuals();
        let sizes = [
            (TextStyle::Small, 12.0),
            (TextStyle::Body, 14.5),
            (TextStyle::Button, 14.0),
            (TextStyle::Heading, 16.0),
        ];
        for (text_style, size) in sizes {
            let font = FontId::new(size, FontFamily::Proportional);
            style.text_styles.insert(text_style, font);
        }
        let spacing = &mut style.spacing;
        spacing.item_spacing = Vec2::new(8.0, 8.0);
        spacing.button_padding = Vec2::new(12.0, 6.0);
        spacing.interact_size = Vec2::new(32.0, 30.0);
        spacing.icon_width = 18.0;
        spacing.tooltip_width = 320.0;
        style.interaction.selectable_labels = false;
    });
}

/// Makes the controls large enough for fingers, or as large as a pointer needs.
///
/// # References
///
/// - [WCAG 2.2, target size](https://www.w3.org/WAI/WCAG22/Understanding/target-size-enhanced.html)
pub fn fit_fingers(context: &egui::Context, is_touched: bool) {
    context.global_style_mut(|style| {
        let (height, padding, icon, body, small) = if is_touched {
            (44.0, Vec2::new(14.0, 8.0), 24.0, 16.0, 13.5)
        } else {
            (30.0, Vec2::new(12.0, 6.0), 18.0, 14.5, 12.0)
        };
        style.spacing.interact_size.y = height;
        style.spacing.button_padding = padding;
        style.spacing.icon_width = icon;
        for (text_style, size) in [
            (TextStyle::Small, small),
            (TextStyle::Body, body),
            (TextStyle::Button, body - 0.5),
        ] {
            let font = FontId::new(size, FontFamily::Proportional);
            style.text_styles.insert(text_style, font);
        }
    });
}

/// Whether the controls have sizes for fingers.
pub fn is_touched(ui: &egui::Ui) -> bool {
    ui.ctx().global_style().spacing.interact_size.y > 40.0
}

/// Something longer than its space. A finger moves it from the first touch on: `egui` alone only
/// knows about the screen after that one.
pub fn scroll(ui: &egui::Ui) -> egui::ScrollArea {
    let area = egui::ScrollArea::vertical();
    if !is_touched(ui) {
        return area;
    }
    area.scroll_source(egui::scroll_area::ScrollSource {
        drag: egui::scroll_area::DragScroll::Always,
        ..Default::default()
    })
}

/// A field for a number. A finger that scrolls the page over it must not change the number, so there
/// it is only written, and the page follows the finger.
pub fn number(
    ui: &mut egui::Ui,
    width: f32,
    speed: f64,
    field: egui::DragValue<'_>,
) -> egui::Response {
    let size = [width, ui.spacing().interact_size.y];
    let is_touched = is_touched(ui);
    let speed = if is_touched { 0.0 } else { speed };
    let response = ui.add_sized(size, field.speed(speed));
    if response.clicked() {
        // `egui` only makes it a field for text the next time that it is drawn. Until then nothing asks for the keyboard
        // of a phone, and the browser closes it, so it is drawn again at once.
        ui.ctx()
            .request_discard("a number becomes a field for text");
    }
    if is_touched && response.dragged() {
        let along = egui::vec2(0.0, response.drag_delta().y);
        ui.scroll_with_delta_animation(along, egui::style::ScrollAnimation::none());
    }
    response
}

fn visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    visuals.menu_corner_radius = RADIUS;
    visuals.extreme_bg_color = INPUT;
    visuals.faint_bg_color = SURFACE_2;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = ERROR;
    visuals.hyperlink_color = ACCENT_STRONG;
    visuals.selection.bg_fill = Color32::from_rgb(0x4a, 0x36, 0x14);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    visuals.slider_trailing_fill = true;
    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    let states = [
        (&mut widgets.inactive, SURFACE_3, BORDER_STRONG),
        (&mut widgets.hovered, HOVER, BORDER_HOVER),
        (&mut widgets.active, HOVER, ACCENT),
        (&mut widgets.open, HOVER, ACCENT),
    ];
    for (widget, fill, border) in states {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, border);
        widget.fg_stroke = Stroke::new(1.5, TEXT);
        widget.corner_radius = RADIUS;
        widget.expansion = 0.0;
    }
    visuals
}

/// The frame of the header and the footer.
pub fn bar() -> egui::Frame {
    egui::Frame::new()
        .fill(HEADER)
        .inner_margin(Margin::symmetric(16, 10))
}

/// The same frame, thinner where there is little space.
pub fn bar_in(room: crate::ui::Room) -> egui::Frame {
    match room {
        crate::ui::Room::Wide => bar(),
        _ => bar().inner_margin(Margin::symmetric(12, 6)),
    }
}

/// The main action of the page.
pub fn primary(text: &str) -> egui::Button<'_> {
    let text = egui::RichText::new(text).color(ON_ACCENT).strong();
    egui::Button::new(text)
        .fill(ACCENT)
        .stroke(Stroke::new(1.0, ACCENT))
}

/// A short word in capitals beside a name, such as the state of a version. The colour ends close to
/// the letters.
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    /// Colour around the letters, on each side.
    const SPACE: egui::Vec2 = egui::vec2(4.0, 3.0);
    let format = egui::RichText::new(text)
        .size(11.0)
        .strong()
        .extra_letter_spacing(0.5)
        .color(BACKGROUND);
    let format = egui::WidgetText::from(format);
    let galley = format.into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Small,
    );
    // The letters themselves: a line of text has empty space above and below them.
    let letters = galley.mesh_bounds;
    let (rect, response) =
        ui.allocate_exact_size(letters.size() + 2.0 * SPACE, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    ui.painter().rect_filled(rect, 5.0, color);
    let corner = rect.min + SPACE - letters.min.to_vec2();
    ui.painter().galley(corner, galley, BACKGROUND);
    response
}

/// The colour of a diagnostic.
pub fn severity(severity: Severity) -> Color32 {
    match severity {
        Severity::Warning => WARN,
        Severity::Harmless => MUTED,
    }
}

/// One of several choices.
pub fn choice(text: &str, is_selected: bool) -> egui::Button<'_> {
    if !is_selected {
        return egui::Button::new(text);
    }
    let text = egui::RichText::new(text).color(ACCENT_STRONG);
    egui::Button::new(text)
        .fill(ACCENT_SOFT)
        .stroke(Stroke::new(1.0, ACCENT))
        .selected(true)
}

/// A card with something at the end of its title.
pub fn card_with<R>(
    ui: &mut egui::Ui,
    title: &str,
    beside: impl FnOnce(&mut egui::Ui),
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let frame = egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(CARD_RADIUS));
    let shown = frame.show(ui, |ui| {
        crate::ui::landmark(ui, egui::Role::Section, "");
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = CornerRadius {
            sw: 0,
            se: 0,
            ..CornerRadius::same(CARD_RADIUS)
        };
        let head = egui::Frame::new()
            .fill(SURFACE_2)
            .corner_radius(top)
            .inner_margin(Margin::symmetric(14, 5));
        head.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(layout, |ui| {
                    beside(ui);
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        crate::ui::heading(ui, title);
                    });
                });
            });
        });
        let body = egui::Frame::new().inner_margin(Margin::symmetric(14, 12));
        let body = body.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.set_width(ui.available_width());
            content(ui)
        });
        body.inner
    });
    ui.add_space(6.0);
    shown.inner
}
