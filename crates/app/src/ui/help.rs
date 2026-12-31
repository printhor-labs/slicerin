//! Cards with an icon that opens longer instructions.

use eframe::egui::{self, Popup, PopupCloseBehavior, Response, RichText, Sense, Ui, vec2};

use crate::language::tr;
use crate::theme;

/// The instructions of a card, by its title.
const HELP: [(&str, &str); 14] = [
    (
        "Kind of machine",
        "1. Choose what you have: a printer, a laser or a milling machine. The next pages then show its \
         settings. Those of the others are kept.\n\
         2. A laser follows the lines of an SVG or DXF drawing, or the outline of a flat part.\n\
         3. A milling machine with three axes only reaches a part from above. The space below \
         something that hangs over stays full.\n\
         The program is checked before you get it, and after milling you see what is left of the \
         material.",
    ),
    (
        "Choose a model",
        "1. Choose one or more 3MF, STL or PLY files, or SVG or DXF drawings, or drop them on the \
         window. STL files have no units, so they are read as millimetres.\n\
         2. Several files, or a 3MF file with several parts, are placed next to each other.\n\
         3. The points of a 3D scanner (PLY or XYZ) become a closed part. Open the scans from \
         several sides together, in the order in which they were taken and with at most 45° between \
         neighbours, and they are joined.\n\
         4. A job file (JSON) repeats an earlier print. Open it together with its models.\n\
         Nothing is sent to a server: the files stay on your computer.",
    ),
    (
        "Copy an object from photos",
        "1. Save the sheet and print it on white, matt A4 paper in actual size (100 %). Check that \
         its line is 100 mm long.\n\
         2. Lay it flat, put the object in the middle and do not move either of them any more.\n\
         3. Use the camera and go slowly around the object: the page says what to do, and takes each \
         photo by itself when it is a good one. Go around once from about 30° above the table and once \
         from about 60°. The object should fill a third to half of the picture, with many marks \
         around it.\n\
         4. Or add sharp JPEG photos that you took before: 20 to 40, with 10° to 20° between \
         neighbours and without zoom. Each one is checked at once.\n\
         5. Make the part. This takes from some seconds to minutes.\n\
         Even light without flash is best. A plain or shiny object gets its shape from its outlines, \
         which do not show hollows, and it must not be white or black like the sheet. Spots of a pen, \
         tape or chalk help, and transparent objects need a matt powder.",
    ),
    (
        "Make a part",
        "1. Press a shape to put it on the bed.\n\
         2. Change its dimensions in the card that appears.\n\
         For anything else, such as holes, threads, text or round edges, open the chat and tell \
         Claude what you need. Every change can be undone.",
    ),
    (
        "Photos of an object",
        "Each photo is checked at once: whether it is sharp, shows enough marks and fits to the \
         others. Green ones are good, yellow ones help little, and red ones cannot be used. Press \
         one to see why, and to discard it.\n\
         The circle shows the object from above, with a point for each photo. Photos are missing \
         where it is yellow.\n\
         Photos are kept here until you make the part. If it does not work, add others from the \
         sides that are missing and try again. To keep the photos, save them before you make the \
         part. A phone can put them into its gallery or send them to another device.",
    ),
    (
        "Position and size",
        "X and Y are the distance from the middle of the bed to the middle of the part. Drag a \
         number, or click on it to write another one.\n\
         The scale changes all sides alike: 200 % is twice as large in each direction.",
    ),
    (
        "Orientation",
        "The side that lies on the bed decides the strength, the time and the supports.\n\
         Drag one of the coloured rings around the part to turn it about its middle: red is X, green \
         is Y and blue is Z. A ring that is seen from its edge is hidden, so move the camera to reach \
         it. The buttons turn the part by the angle that you write.\n\
         “Lay on a face” waits for a click on the part, and puts that face on the bed. Choose a large \
         and flat one. Enter or Escape leave this tool.",
    ),
    (
        "Dimensions",
        "These are the measures with which the part was made, in millimetres. Change one, and the \
         part is made again with all its holes and details in place. Those with “=” are calculated \
         from others.",
    ),
    (
        "G-code",
        "1. Slice the parts. This calculates the path of the nozzle.\n\
         2. Look at the layers below the scene, and read the warnings if there are any.\n\
         3. Download the G-code and take it to the printer.\n\
         “Save job” keeps the parts, their places and the settings in a file, to repeat the print \
         another day.",
    ),
    (
        "Work by USB",
        "1. Connect the machine to this computer with a USB cable, and turn it on. Choose its controller \
         on the page “Machine”.\n\
         2. Connect, and move the tool by hand to where the G-code begins. Set the origin there. For a \
         mill, Z is zero when the tool touches the top of the material. With rotary axes, the origin of \
         X, Y and Z is where these axes meet, or on the table if the head tilts.\n\
         3. Start the work. Use “Step by step” for the first time, and stay near the emergency stop.\n\
         “Pause” holds the movement. The beam goes off, but a spindle keeps turning. “Cancel” slows the \
         machine down first, so that it still knows where it is. The emergency stop ends everything at \
         once, and the origin must be checked afterwards.\n\
         When the program needs another tool, it waits: change the tool, set the origin of Z again, and \
         go on.",
    ),
    (
        "Print by USB",
        "1. Connect the printer to this computer with a USB cable, and turn it on.\n\
         2. Try it first with “Dry run” and “Step by step”: the machine moves without filament and \
         without heat, one command at a time.\n\
         3. Connect, choose the port of the printer, and start. The connection stays open for the \
         next print until you disconnect.\n\
         4. Keep this page open and the computer awake until the end. If the connection is lost, the \
         print cannot go on, and the heaters may stay on.\n\
         “Pause” finishes the movements that the printer has already accepted, pulls the filament \
         back and raises the nozzle a little. The heaters stay on. “Cancel print” drops the movements \
         and turns off the heaters. The emergency stop puts the \
         printer in alarm. “Clear the alarm” ends that with Printhor; Marlin has to be turned off \
         and on again. The switch of the printer is always \
         the safest way.",
    ),
    (
        "Printer",
        "Write what the manual of your printer says. The size of the bed and the firmware matter \
         most: with wrong values the nozzle could hit something.\n\
         Click on the name of a setting to read what it does.",
    ),
    (
        "Filament",
        "The temperatures are on the label of the spool. If the lines do not stick to each other, \
         use a higher one; if there are threads between parts, a lower one.\n\
         Click on the name of a setting to read what it does.",
    ),
    (
        "Layers and lines",
        "Thin layers look better and take longer. More walls make a part stronger than more infill.\n\
         Turn the supports on if something hangs in the air.\n\
         Click on the name of a setting to read what it does.",
    ),
];

/// Something to read, with a title of the program, and an icon with instructions if there are any.
pub fn card<R>(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui) -> R) -> R {
    let help = HELP.iter().find(|(card, _)| *card == title);
    let name = tr(title);
    theme::card_with(
        ui,
        &name,
        |ui| {
            if let Some((_, text)) = help {
                show(ui, &name, &tr(text));
            }
        },
        content,
    )
}

/// The icon, and the instructions while it is open.
fn show(ui: &mut Ui, title: &str, text: &str) {
    let icon = icon(ui).on_hover_text(tr("Instructions"));
    icon.widget_info(|| {
        let name = format!("{}: {title}", tr("Instructions"));
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    let screen = ui.ctx().content_rect().size();
    let width = 340.0_f32.min(screen.x - 40.0);
    Popup::from_toggle_button_response(&icon)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .width(width)
        .show(|ui| {
            ui.set_max_width(width);
            let height = screen.y - 60.0;
            let area = theme::scroll(ui)
                .max_height(height)
                .min_scrolled_height(height);
            area.show(ui, |ui| {
                for paragraph in text.lines() {
                    ui.add(egui::Label::new(paragraph).wrap());
                }
            });
        });
}

/// An “i” in a circle.
fn icon(ui: &mut Ui) -> Response {
    let side = if theme::is_touched(ui) { 40.0 } else { 24.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let is_active = response.hovered() || response.has_focus();
    let color = if is_active {
        theme::ACCENT_STRONG
    } else {
        theme::MUTED
    };
    let painter = ui.painter();
    painter.circle_stroke(rect.center(), 9.0, egui::Stroke::new(1.5, color));
    let font = egui::FontId::proportional(13.0);
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, "i", font, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Less important text.
pub fn muted(ui: &mut Ui, text: &str) {
    let text = RichText::new(tr(text)).color(theme::MUTED);
    ui.add(egui::Label::new(text).wrap());
}

#[cfg(test)]
pub(crate) fn texts() -> impl Iterator<Item = &'static str> {
    HELP.into_iter().flat_map(|(title, text)| [title, text])
}
