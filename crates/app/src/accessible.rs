//! The interface as a list of simple elements, for a page that is made of text.
//!
//! The canvas is a picture, which neither a screen reader nor a style of the reader can use. `egui`
//! describes each frame as a tree of [AccessKit](https://accesskit.dev) nodes. [`read`] turns that
//! tree into elements that a browser has too, and [`Mirror`] passes what the reader does with them
//! back to `egui`. So both versions of the page always have the same content and functions.
//!
//! # References
//!
//! - [WCAG 2.2: conforming alternate version](https://www.w3.org/TR/WCAG22/#dfn-conforming-alternate-versions)

use std::collections::{HashMap, HashSet};

use eframe::egui::accesskit::{
    Action, ActionData, ActionRequest, Node, NodeId, Role, Toggled, TreeId, TreeUpdate,
};
use eframe::egui::{self, Context, FullOutput, RawInput};
use serde::Serialize;

use crate::language::tr;

/// Something to read or to use.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Element {
    /// The same in all frames, as text because JavaScript cannot count so far.
    pub key: String,
    /// What it is.
    #[serde(flatten)]
    pub kind: Kind,
    /// Its text or its name.
    pub text: String,
    /// What it is for.
    pub description: String,
    /// Whether it can be used now.
    pub is_disabled: bool,
    /// What it contains.
    pub children: Vec<Element>,
    /// Its left upper corner and its middle, from top to bottom.
    #[serde(skip)]
    place: [f64; 2],
}

/// The kinds of elements.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// A part of the page.
    Region {
        /// Its role in ARIA.
        role: &'static str,
    },
    /// Content that starts with a heading.
    Section,
    /// Things that belong together, in a row.
    Group,
    /// The title of a part.
    Heading,
    /// Something to read.
    Text,
    /// A picture, which has a description.
    Image,
    /// Something to press.
    Button {
        /// Whether it is chosen, for one of several choices.
        is_chosen: Option<bool>,
    },
    /// Leads to another page.
    Link,
    /// Something that is on or off.
    CheckBox {
        /// Whether it is on.
        is_on: bool,
    },
    /// A number to change.
    Number {
        /// Its value.
        value: f64,
        /// The smallest one.
        min: Option<f64>,
        /// The largest one.
        max: Option<f64>,
        /// What it counts, such as `mm`.
        unit: String,
    },
    /// A text to write.
    Field {
        /// The text.
        value: String,
        /// Whether it may have several lines.
        is_long: bool,
        /// Whether nobody should read it.
        is_secret: bool,
    },
    /// A button that opens a list, which follows it while it is open.
    Choice {
        /// What is chosen.
        value: String,
        /// Whether the list is there.
        is_open: bool,
    },
    /// The list of a choice.
    List,
    /// How much is done.
    Progress {
        /// From 0 to 1.
        value: Option<f64>,
    },
    /// Something that appeared.
    Dialog {
        /// Whether nothing else can be used until it is closed.
        is_modal: bool,
    },
}

/// What the reader does.
#[derive(Debug, Clone, PartialEq)]
pub struct Act {
    /// The key of the element.
    pub key: u64,
    /// The new value, or nothing if it was pressed.
    pub value: Option<Entry>,
}

/// A new value.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    /// For [`Kind::Number`].
    Number(f64),
    /// For [`Kind::Field`].
    Text(String),
}

/// Connects a page of text with `egui`, as one of its plugins. It only works while AccessKit is
/// enabled in the [`Context`].
pub struct Mirror {
    /// Takes what the reader did since the last frame.
    pub take: fn() -> Vec<Act>,
    /// Shows the elements.
    pub draw: fn(&[Element]),
}

impl egui::Plugin for Mirror {
    fn debug_name(&self) -> &'static str {
        "accessible version"
    }

    fn input_hook(&mut self, _: &Context, input: &mut RawInput) {
        let events = (self.take)().into_iter().map(|act| {
            let (action, data) = match act.value {
                None => (Action::Click, None),
                Some(Entry::Number(value)) => {
                    (Action::SetValue, Some(ActionData::NumericValue(value)))
                }
                Some(Entry::Text(text)) => (Action::SetValue, Some(ActionData::Value(text.into()))),
            };
            egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: NodeId(act.key),
                data,
            })
        });
        input.events.extend(events);
    }

    fn output_hook(&mut self, _: &Context, output: &mut FullOutput) {
        if let Some(update) = &output.platform_output.accesskit_update {
            (self.draw)(&read(update));
        }
    }
}

/// The elements of a frame, in the order in which they are read.
pub fn read(update: &TreeUpdate) -> Vec<Element> {
    let nodes: HashMap<_, _> = update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    let names = update.nodes.iter();
    let names = names.flat_map(|(_, node)| node.labelled_by()).copied();
    let reader = Reader {
        nodes,
        names: names.collect(),
    };
    let Some(root) = update.tree.as_ref().map(|tree| tree.root) else {
        return Vec::new();
    };
    let mut elements = Vec::new();
    for child in reader
        .nodes
        .get(&root)
        .map_or(&[][..], |node| node.children())
    {
        for mut element in reader.walk(*child) {
            // A window of its own, not something that a button opened.
            if let Kind::Dialog { is_modal } = &mut element.kind {
                *is_modal = true;
            }
            elements.push(element);
        }
    }
    // The panels at the edges come first in the tree.
    elements.sort_by_key(|element| match element.kind {
        Kind::Region { role: "banner" } => 0,
        Kind::Region { role: "main" } => 2,
        Kind::Region { role: "region" } => 3,
        Kind::Region {
            role: "complementary",
        } => 4,
        Kind::Region { .. } => 5,
        Kind::Dialog { .. } => 6,
        _ => 1,
    });
    elements
}

struct Reader<'a> {
    nodes: HashMap<NodeId, &'a Node>,
    /// The labels that name something else, which are read with it.
    names: HashSet<NodeId>,
}

impl Reader<'_> {
    fn walk(&self, id: NodeId) -> Vec<Element> {
        let Some(node) = self.nodes.get(&id) else {
            return Vec::new();
        };
        let role = node.role();
        let own = |kind| vec![self.element(id, node, kind, Vec::new())];
        let with_children = |kind| vec![self.element(id, node, kind, self.children(node))];
        let region = |role| with_children(Kind::Region { role });
        match role {
            Role::Banner => region("banner"),
            Role::Navigation => region("navigation"),
            Role::Main => region("main"),
            Role::Region => region("region"),
            Role::Complementary => region("complementary"),
            Role::ContentInfo => region("contentinfo"),
            Role::Section => {
                let mut children = self.children(node);
                // Icons beside the title may come first.
                children.sort_by_key(|child| child.kind != Kind::Heading);
                vec![self.element(id, node, Kind::Section, children)]
            }
            Role::Dialog | Role::AlertDialog => with_children(Kind::Dialog { is_modal: false }),
            Role::ListBox => with_children(Kind::List),
            Role::Heading => own(Kind::Heading),
            Role::Label => {
                let is_name = self.names.contains(&id);
                let is_empty = node.value().is_none_or(|text| text.trim().is_empty());
                if is_name || is_empty {
                    return Vec::new();
                }
                own(Kind::Text)
            }
            Role::Paragraph => {
                let parts = self.children(node);
                let parts: Vec<_> = parts.into_iter().map(|part| part.text).collect();
                let mut element = self.element(id, node, Kind::Text, Vec::new());
                element.text = parts.join(": ");
                vec![element]
            }
            Role::Image if node.label().is_some() => own(Kind::Image),
            Role::Button | Role::DefaultButton | Role::DisclosureTriangle => own(Kind::Button {
                is_chosen: node.toggled().map(|toggled| toggled == Toggled::True),
            }),
            Role::RadioButton => own(Kind::Button {
                is_chosen: Some(node.toggled() == Some(Toggled::True)),
            }),
            Role::Link => own(Kind::Link),
            Role::CheckBox | Role::Switch => own(Kind::CheckBox {
                is_on: node.toggled() == Some(Toggled::True),
            }),
            Role::SpinButton | Role::Slider => {
                let value = node.numeric_value().unwrap_or_default();
                let written = node.value().unwrap_or_default();
                let is_number = |c: char| c.is_ascii_digit() || "+-.−, ".contains(c);
                own(Kind::Number {
                    value,
                    min: node.min_numeric_value(),
                    max: node.max_numeric_value(),
                    unit: written.trim_start_matches(is_number).to_owned(),
                })
            }
            Role::TextInput | Role::MultilineTextInput | Role::PasswordInput => own(Kind::Field {
                value: node.value().unwrap_or_default().to_owned(),
                is_long: role == Role::MultilineTextInput,
                is_secret: role == Role::PasswordInput,
            }),
            Role::ComboBox => {
                // Its list is inside it while it is open.
                let list = self.children(node);
                let choice = Kind::Choice {
                    value: node.value().unwrap_or_default().to_owned(),
                    is_open: list.iter().any(|element| element.kind == Kind::List),
                };
                let mut found = own(choice);
                found.extend(list);
                found
            }
            Role::ProgressIndicator => own(Kind::Progress {
                value: node.numeric_value(),
            }),
            Role::ScrollBar | Role::Splitter | Role::TextRun | Role::Image => Vec::new(),
            _ => {
                let children = self.children(node);
                if !is_row(&children) {
                    return children;
                }
                vec![self.element(id, node, Kind::Group, children)]
            }
        }
    }

    fn children(&self, node: &Node) -> Vec<Element> {
        let children = node.children().iter().flat_map(|child| self.walk(*child));
        let mut children: Vec<_> = children.collect();
        if is_row(&children) {
            // Some rows are filled from the right.
            children.sort_by(|a, b| a.place[0].total_cmp(&b.place[0]));
        }
        children
    }

    fn element(&self, id: NodeId, node: &Node, kind: Kind, children: Vec<Element>) -> Element {
        let own = match node.role() {
            Role::Label | Role::Heading => node.value().or(node.label()),
            _ => node.label(),
        };
        let from = node.labelled_by().first();
        let from = from.and_then(|name| self.nodes.get(name));
        let from = from.and_then(|name| name.value().or(name.label()));
        let bounds = node.bounds().unwrap_or_default();
        Element {
            key: id.0.to_string(),
            kind,
            text: own.or(from).unwrap_or_default().trim().to_owned(),
            description: node.description().unwrap_or_default().to_owned(),
            is_disabled: node.is_disabled(),
            children,
            place: [bounds.x0, (bounds.y0 + bounds.y1) / 2.0],
        }
    }
}

/// Whether these are small things next to each other.
fn is_row(elements: &[Element]) -> bool {
    /// Largest distance between the middles of things in a row, in points.
    const SAME_ROW: f64 = 16.0;
    let is_small = |element: &Element| {
        !matches!(
            element.kind,
            Kind::Region { .. }
                | Kind::Section
                | Kind::Group
                | Kind::Heading
                | Kind::Image
                | Kind::List
                | Kind::Dialog { .. }
        )
    };
    let [first, _, ..] = elements else {
        return false;
    };
    let is_level = |element: &Element| (element.place[1] - first.place[1]).abs() < SAME_ROW;
    elements
        .iter()
        .all(|element| is_small(element) && is_level(element))
}

/// The texts of the page around the elements, in the current language.
#[derive(Debug, Clone, Serialize)]
pub struct PageTexts {
    /// The texts by the name that `web/text-view.js` uses.
    pub texts: HashMap<&'static str, String>,
    /// Unusual words and abbreviations, with what they mean.
    pub glossary: Vec<[String; 2]>,
}

impl PageTexts {
    /// Translates them.
    pub fn new() -> Self {
        let texts = [
            ("drawn", tr("Version with graphics")),
            ("reading", tr("Colours of the page")),
            ("ink", tr("Colour of the text")),
            ("paper", tr("Colour of the background")),
            ("reset", tr("Reset the colours")),
            ("glossary", tr("What the words mean")),
            ("new_tab", tr("opens in a new tab")),
        ];
        let glossary = [
            (
                tr("3MF, STL and PLY"),
                tr("Kinds of files with the shape of a part. STL files have no units."),
            ),
            (
                tr("API key"),
                tr("A secret text that lets this page use Claude and charges your account."),
            ),
            (
                tr("Bed"),
                tr("The plate of the printer on which the part is printed."),
            ),
            (
                tr("Bridge"),
                tr("Lines that are printed in the air between two sides."),
            ),
            (
                tr("Brim"),
                tr("Extra lines around the first layer, which hold the part on the bed."),
            ),
            (
                tr("Extrusion"),
                tr("Pushing melted plastic out of the nozzle."),
            ),
            (
                tr("Filament"),
                tr("The thread of plastic that the printer melts."),
            ),
            (tr("Firmware"), tr("The program inside the printer.")),
            (
                tr("G-code"),
                tr("The list of movements that the printer follows. It is the file to print."),
            ),
            (
                tr("Infill"),
                tr("The pattern that fills the inside of a part."),
            ),
            (
                tr("JSON"),
                tr("A kind of text file. Slicerin uses it for settings and jobs."),
            ),
            (
                tr("Nozzle"),
                tr("The tip of the printer from which the plastic comes out."),
            ),
            (
                tr("Overhang"),
                tr("A wall that leans outwards, with little or nothing below it."),
            ),
            (
                tr("Prime line"),
                tr(
                    "Thick lines at a side of the bed that clean and fill the nozzle before the print.",
                ),
            ),
            (
                tr("Retraction"),
                tr(
                    "Pulling the filament back a little, so that nothing drips while the nozzle travels.",
                ),
            ),
            (
                tr("Seam"),
                tr("The mark where each round of a wall starts and ends."),
            ),
            (
                tr("Skirt"),
                tr("Lines around the part, without touching it, that get the plastic to flow."),
            ),
            (
                tr("Slice"),
                tr("To divide a part into layers and calculate the path of the nozzle."),
            ),
            (
                tr("Supports"),
                tr("Columns below what hangs in the air. You remove them after printing."),
            ),
            (
                tr("Token"),
                tr("A piece of a word. Claude counts and charges by them."),
            ),
        ];
        Self {
            texts: texts.into(),
            glossary: glossary
                .into_iter()
                .map(|(word, meaning)| [word, meaning])
                .collect(),
        }
    }
}

impl Default for PageTexts {
    fn default() -> Self {
        Self::new()
    }
}
