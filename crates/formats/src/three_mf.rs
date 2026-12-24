//! 3MF: a ZIP archive with meshes in XML and where they stand.
//!
//! The archive has at least one model part. It defines objects, which are a mesh or a group of
//! other objects, and the items to build: objects with a transform. With the production
//! extension, an object may be in another part of the archive. Materials, colours and other
//! extensions are ignored.
//!
//! # References
//!
//! - [3D Manufacturing Format](https://en.wikipedia.org/wiki/3D_Manufacturing_Format)
//! - [3MF Core Specification](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)
//! - [3MF Production Extension](https://github.com/3MFConsortium/spec_production/blob/master/3MF%20Production%20Extension.md)

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Cursor, Read, Write as _};

use quick_xml::Reader;
use quick_xml::escape::{escape, unescape};
use quick_xml::events::{BytesStart, Event};
use slicerin_kernel::{Affine3, Point3, Solid, Vec3};
use thiserror::Error;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, ZipArchive};

use crate::Limits;

/// The part that names the others.
const RELATIONSHIPS: &str = "_rels/.rels";
/// Where the model is if nothing says so.
const USUAL_MODEL: &str = "3D/3dmodel.model";
/// The end of the type of the relationship with the model.
const MODEL_TYPE: &str = "/3dmodel";
/// The largest size of all parts together after decompression: more than ten million triangles
/// need. A tiny archive could otherwise keep the reader busy for hours.
const MAX_SIZE: u64 = 1 << 30;
/// How deep groups may be inside other groups. A group inside itself also ends here.
const MAX_DEPTH: usize = 32;

/// Why a file is not a valid 3MF.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ThreeMfError {
    /// The archive cannot be read.
    #[error("the archive is damaged: {0}")]
    Archive(String),
    /// The text of a part is wrong.
    #[error("{part}: {problem}")]
    Syntax {
        /// The part of the archive.
        part: String,
        /// What is wrong.
        problem: String,
    },
    /// An object is needed that no part defines.
    #[error("{part}: there is no object {id}")]
    NoObject {
        /// The part where it should be.
        part: String,
        /// Its number.
        id: u32,
    },
    /// Groups contain each other, or there are too many levels.
    #[error("the groups of objects are more than {MAX_DEPTH} levels deep")]
    TooDeep,
    /// The parts are too large.
    #[error("the content is larger than {} MB, the maximum allowed", MAX_SIZE >> 20)]
    TooLarge,
    /// The file has more triangles than allowed.
    #[error("the file has more than {limit} triangles, the maximum allowed")]
    TooManyTriangles {
        /// The limit.
        limit: usize,
    },
    /// There is nothing to build.
    #[error("the file has no objects to build")]
    Nothing,
}

/// An object to build.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Its name. It may be empty.
    pub name: String,
    /// The corners of all triangles in millimetres, where the file places them,
    /// counter-clockwise when seen from outside.
    pub triangles: Vec<[Point3; 3]>,
}

/// A mesh or a group of other objects.
#[derive(Debug, Default)]
struct Object {
    name: String,
    /// Whether it is a part to print, and not a support or something else.
    is_model: bool,
    vertices: Vec<Point3>,
    triangles: Vec<[u32; 3]>,
    components: Vec<Reference>,
}

/// An object somewhere.
#[derive(Debug, Clone)]
struct Reference {
    /// The part that defines it, if it is another one.
    path: Option<String>,
    id: u32,
    transform: Affine3,
}

/// What a part of the archive defines.
#[derive(Debug, Default)]
struct Part {
    objects: BTreeMap<u32, Object>,
    items: Vec<Reference>,
}

/// Reads the items to build. Supports that the file brings are left out, because they are made
/// again.
///
/// # References
///
/// - [3MF Core Specification](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)
/// - [Zip bomb](https://en.wikipedia.org/wiki/Zip_bomb)
pub fn read(bytes: &[u8], limits: &Limits) -> Result<Vec<Item>, ThreeMfError> {
    let mut package = Package {
        archive: ZipArchive::new(Cursor::new(bytes)).map_err(damaged)?,
        rest: MAX_SIZE,
        triangles: limits.max_triangles,
    };
    let root = package.find_model()?;
    let mut parts = BTreeMap::from([(root.clone(), package.model(&root)?)]);
    // Parts that others refer to, until there are no new ones.
    loop {
        let all = parts.values().flat_map(|part: &Part| {
            let components = part.objects.values().flat_map(|object| &object.components);
            part.items.iter().chain(components)
        });
        let mut paths = all.filter_map(|reference| reference.path.as_ref());
        let Some(path) = paths.find(|path| !parts.contains_key(*path)).cloned() else {
            break;
        };
        let part = package.model(&path)?;
        parts.insert(path, part);
    }

    let mut budget = limits.max_triangles;
    let mut items = Vec::new();
    for reference in &parts[&root].items {
        let object = find(&parts, &root, reference)?.1;
        if !object.is_model {
            continue;
        }
        let mut triangles = Vec::new();
        let start = Affine3::IDENTITY;
        let within = expand(
            &parts,
            &root,
            reference,
            start,
            0,
            &mut budget,
            &mut triangles,
        )?;
        if !within {
            let limit = limits.max_triangles;
            return Err(ThreeMfError::TooManyTriangles { limit });
        }
        if !triangles.is_empty() {
            let name = object.name.clone();
            items.push(Item { name, triangles });
        }
    }
    if items.is_empty() {
        return Err(ThreeMfError::Nothing);
    }
    Ok(items)
}

fn damaged(error: impl ToString) -> ThreeMfError {
    ThreeMfError::Archive(error.to_string())
}

/// The object of a reference in a part, with the part that defines it.
fn find<'a>(
    parts: &'a BTreeMap<String, Part>,
    part: &'a str,
    reference: &'a Reference,
) -> Result<(&'a str, &'a Object), ThreeMfError> {
    let (part, id) = (reference.path.as_deref().unwrap_or(part), reference.id);
    let object = parts.get(part).and_then(|part| part.objects.get(&id));
    let part_name = part.to_owned();
    let object = object.ok_or(ThreeMfError::NoObject {
        part: part_name,
        id,
    })?;
    Ok((part, object))
}

/// Adds the triangles of an object and of those inside it. Returns `false` if there are more
/// than the budget allows. Each group costs one triangle, so that nested empty groups end too.
fn expand(
    parts: &BTreeMap<String, Part>,
    part: &str,
    reference: &Reference,
    outer: Affine3,
    depth: usize,
    budget: &mut usize,
    triangles: &mut Vec<[Point3; 3]>,
) -> Result<bool, ThreeMfError> {
    if depth > MAX_DEPTH {
        return Err(ThreeMfError::TooDeep);
    }
    let (part, object) = find(parts, part, reference)?;
    let cost = object.triangles.len().max(1);
    let Some(rest) = budget.checked_sub(cost) else {
        return Ok(false);
    };
    *budget = rest;
    let transform = outer * reference.transform;
    // A mirror turns the triangles inside out.
    let is_mirrored = transform.determinant() < 0.0;
    triangles.extend(object.triangles.iter().map(|corners| {
        let [a, b, c] = corners.map(|corner| transform * object.vertices[corner as usize]);
        if is_mirrored { [a, c, b] } else { [a, b, c] }
    }));
    for component in &object.components {
        if !expand(
            parts,
            part,
            component,
            transform,
            depth + 1,
            budget,
            triangles,
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The archive, with what may still be read from it.
struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    /// Bytes after decompression.
    rest: u64,
    /// Triangles, and also vertices of each kind of object.
    triangles: usize,
}

impl Package<'_> {
    /// Calls a function for the start of each element of a part, and for the end of each one.
    fn elements(
        &mut self,
        part: &str,
        mut visit: impl FnMut(Element) -> Result<(), String>,
    ) -> Result<(), ThreeMfError> {
        let file = self
            .archive
            .by_name(part)
            .map_err(|error| ThreeMfError::Archive(format!("{part}: {error}")))?;
        let mut limited = file.take(self.rest);
        let result = read_elements(BufReader::new(&mut limited), &mut visit);
        self.rest = limited.limit();
        if self.rest == 0 {
            return Err(ThreeMfError::TooLarge);
        }
        result.map_err(|problem| ThreeMfError::Syntax {
            part: part.to_owned(),
            problem,
        })
    }

    /// The name of the part with the model.
    fn find_model(&mut self) -> Result<String, ThreeMfError> {
        if self.archive.index_for_name(RELATIONSHIPS).is_none() {
            return Ok(USUAL_MODEL.to_owned());
        }
        let mut found = None;
        self.elements(RELATIONSHIPS, |element| {
            if let Element::Start(name, attributes) = element
                && name == "Relationship"
                && attributes
                    .text("Type")?
                    .is_some_and(|t| t.ends_with(MODEL_TYPE))
            {
                found = attributes.text("Target")?.map(|target| part_name(&target));
            }
            Ok(())
        })?;
        Ok(found.unwrap_or_else(|| USUAL_MODEL.to_owned()))
    }

    /// Reads a part with a model.
    fn model(&mut self, name: &str) -> Result<Part, ThreeMfError> {
        let limit = self.triangles;
        let mut part = Part::default();
        let mut unit = 1.0;
        // The object that is being defined.
        let mut current: Option<(u32, Object)> = None;
        let (mut triangles, mut vertices) = (0, 0);
        self.elements(name, |element| {
            let (tag, attributes) = match element {
                Element::Start(tag, attributes) => (tag, attributes),
                Element::End("object") => {
                    if let Some((id, object)) = current.take() {
                        let count = object.vertices.len();
                        let mut corners = object.triangles.iter().flatten();
                        if let Some(corner) = corners.find(|corner| **corner as usize >= count) {
                            return Err(format!("object {id} has no vertex {corner}"));
                        }
                        part.objects.insert(id, object);
                    }
                    return Ok(());
                }
                Element::End(_) => return Ok(()),
            };
            let object = current.as_mut().map(|(_, object)| object);
            match (tag, object) {
                ("model", _) => unit = millimetres(attributes.text("unit")?.as_deref())?,
                ("object", _) => {
                    let kind = attributes.text("type")?;
                    let object = Object {
                        name: attributes.text("name")?.unwrap_or_default().into_owned(),
                        is_model: kind.is_none_or(|kind| kind == "model"),
                        ..Object::default()
                    };
                    current = Some((attributes.need("id")?, object));
                }
                ("vertex", Some(object)) => {
                    let [x, y, z] = ["x", "y", "z"].map(|axis| attributes.need::<f64>(axis));
                    let point = Vec3::new(x?, y?, z?) * unit;
                    if ![point.x, point.y, point.z]
                        .iter()
                        .all(|value| value.is_finite())
                    {
                        return Err("a coordinate is not a finite number".to_owned());
                    }
                    vertices += 1;
                    // Without this, vertices that nothing uses could fill the memory.
                    if vertices > limit.saturating_mul(3) {
                        return Err(format!("there are more than {} vertices", 3 * limit));
                    }
                    object.vertices.push(Point3::ORIGIN + point);
                }
                ("triangle", Some(object)) => {
                    let [a, b, c] = ["v1", "v2", "v3"].map(|corner| attributes.need(corner));
                    triangles += 1;
                    if triangles > limit {
                        return Err(format!("there are more than {limit} triangles"));
                    }
                    object.triangles.push([a?, b?, c?]);
                }
                ("component", Some(object)) => {
                    object.components.push(attributes.reference(unit)?);
                }
                ("item", None) => part.items.push(attributes.reference(unit)?),
                _ => {}
            }
            Ok(())
        })?;
        Ok(part)
    }
}

/// The start or the end of an element, by its name without a prefix.
enum Element<'a> {
    Start(&'a str, &'a Attributes<'a>),
    End(&'a str),
}

fn read_elements(
    source: impl BufRead,
    visit: &mut impl FnMut(Element) -> Result<(), String>,
) -> Result<(), String> {
    let mut reader = Reader::from_reader(source);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let event = reader.read_event_into(&mut buffer);
        match event.map_err(|error| error.to_string())? {
            Event::Start(start) => {
                let name = start.local_name();
                visit(Element::Start(name.as_ref(), &Attributes(&start)))?;
            }
            Event::Empty(start) => {
                let name = start.local_name();
                visit(Element::Start(name.as_ref(), &Attributes(&start)))?;
                visit(Element::End(name.as_ref()))?;
            }
            Event::End(end) => visit(Element::End(end.local_name().as_ref()))?,
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// The attributes of an element.
struct Attributes<'a>(&'a BytesStart<'a>);

impl Attributes<'_> {
    /// The value of an attribute, whatever its prefix is.
    fn text(&self, name: &str) -> Result<Option<Cow<'_, str>>, String> {
        for attribute in self.0.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| error.to_string())?;
            if attribute.key.local_name().as_ref() == name {
                let value = match attribute.value {
                    Cow::Borrowed(value) => unescape(value),
                    Cow::Owned(value) => {
                        unescape(&value).map(|value| Cow::Owned(value.into_owned()))
                    }
                };
                let wrong = |_| format!("the attribute {name} is not valid text");
                return value.map(Some).map_err(wrong);
            }
        }
        Ok(None)
    }

    /// The value of an attribute that must exist.
    fn need<T: std::str::FromStr>(&self, name: &str) -> Result<T, String> {
        let tag = self.0.local_name();
        let tag = tag.as_ref();
        let text = self.text(name)?;
        let text = text.ok_or_else(|| format!("an element {tag} has no {name}"))?;
        let value = text.trim().parse();
        value.map_err(|_| format!("the {name} of an element {tag} is not a valid number"))
    }

    fn reference(&self, unit: f64) -> Result<Reference, String> {
        let transform = match self.text("transform")? {
            Some(text) => transform(&text, unit)?,
            None => Affine3::IDENTITY,
        };
        Ok(Reference {
            path: self.text("path")?.map(|path| part_name(&path)),
            id: self.need("objectid")?,
            transform,
        })
    }
}

/// Names in the archive have no slash at the start, but references to them do.
fn part_name(path: &str) -> String {
    path.trim_start_matches('/').to_owned()
}

/// The length of a unit, in mm.
fn millimetres(unit: Option<&str>) -> Result<f64, String> {
    Ok(match unit {
        None | Some("millimeter") => 1.0,
        Some("micron") => 1e-3,
        Some("centimeter") => 10.0,
        Some("inch") => 25.4,
        Some("foot") => 304.8,
        Some("meter") => 1000.0,
        Some(_) => return Err("the unit is not known".to_owned()),
    })
}

/// A transform from twelve numbers: where the three axes go, and then the origin.
fn transform(text: &str, unit: f64) -> Result<Affine3, String> {
    let wrong = || "a transform does not have twelve finite numbers".to_owned();
    let numbers = text.split_ascii_whitespace().map(str::parse::<f64>);
    let numbers: Vec<f64> = numbers.collect::<Result<_, _>>().map_err(|_| wrong())?;
    let is_valid = numbers.len() == 12 && numbers.iter().all(|number| number.is_finite());
    if !is_valid {
        return Err(wrong());
    }
    let axis = |i: usize| Vec3::new(numbers[i], numbers[i + 1], numbers[i + 2]);
    Ok(Affine3 {
        x_axis: axis(0),
        y_axis: axis(3),
        z_axis: axis(6),
        translation: axis(9) * unit,
    })
}

/// An object to write.
#[derive(Debug, Clone, Copy)]
pub struct Exported<'a> {
    /// Its name.
    pub name: &'a str,
    /// Its surface, in millimetres.
    pub solid: &'a Solid,
    /// How far it is moved to where it stands.
    pub shift: Vec3,
}

/// Writes objects as a 3MF file. The coordinates are not rounded, and triangles share their
/// corners, so that [`read`] gives the same surfaces.
///
/// # References
///
/// - [3MF Core Specification](https://github.com/3MFConsortium/spec_core/blob/master/3MF%20Core%20Specification.md)
/// - [Open Packaging Conventions](https://en.wikipedia.org/wiki/Open_Packaging_Conventions)
pub fn write(objects: &[Exported]) -> io::Result<Vec<u8>> {
    const START: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
    let content_types = format!(
        "{START}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" \
         ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"model\" \
         ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/></Types>\n"
    );
    let relationships = format!(
        "{START}<Relationships \
         xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rel0\" Target=\"/{USUAL_MODEL}\" \
         Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01{MODEL_TYPE}\"/>\
         </Relationships>\n"
    );
    let model = model_text(START, objects).map_err(io::Error::other)?;

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    // The default time is always the same, so the same objects give the same file.
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (part, text) in [
        ("[Content_Types].xml", content_types),
        (RELATIONSHIPS, relationships),
        (USUAL_MODEL, model),
    ] {
        writer.start_file(part, options)?;
        writer.write_all(text.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

fn model_text(start: &str, objects: &[Exported]) -> Result<String, std::fmt::Error> {
    let mut text = format!(
        "{start}<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n\
         <metadata name=\"Application\">Slicerin</metadata>\n<resources>\n"
    );
    for (id, object) in (1..).zip(objects) {
        // XML has no way to write other control characters.
        let name = object.name.replace(char::is_control, " ");
        let name = escape(&name);
        writeln!(
            text,
            "<object id=\"{id}\" type=\"model\" name=\"{name}\"><mesh><vertices>"
        )?;
        let mesh = object.solid.mesh();
        for Point3 { x, y, z } in mesh.vertices() {
            writeln!(text, "<vertex x=\"{x}\" y=\"{y}\" z=\"{z}\"/>")?;
        }
        text.push_str("</vertices><triangles>\n");
        for [a, b, c] in mesh.triangles() {
            writeln!(text, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>")?;
        }
        text.push_str("</triangles></mesh></object>\n");
    }
    text.push_str("</resources>\n<build>\n");
    for (id, object) in (1..).zip(objects) {
        let Vec3 { x, y, z } = object.shift;
        writeln!(
            text,
            "<item objectid=\"{id}\" transform=\"1 0 0 0 1 0 0 0 1 {x} {y} {z}\"/>"
        )?;
    }
    text.push_str("</build>\n</model>\n");
    Ok(text)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use slicerin_kernel::Tolerance;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;
    use zip::write::{SimpleFileOptions, ZipWriter};

    use super::*;

    const TETRAHEDRON: &str = r#"<mesh><vertices><vertex x="0" y="0" z="0"/>
        <vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/>
        </vertices><triangles><triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="1" v3="3"/>
        <triangle v1="1" v2="2" v3="3"/><triangle v1="2" v2="0" v3="3"/></triangles></mesh>"#;

    fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, content) in parts {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn model(attributes: &str, resources: &str, items: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><model {attributes}
            xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
            xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06">
            <resources>{resources}</resources><build>{items}</build></model>"#
        )
    }

    fn read_model(text: &str) -> Result<Vec<Item>, ThreeMfError> {
        read(&archive(&[(USUAL_MODEL, text)]), &Limits::default())
    }

    /// Six times the volume around the origin.
    fn volume(item: &Item) -> f64 {
        let corner = |point: Point3| point - Point3::ORIGIN;
        let volumes = item
            .triangles
            .iter()
            .map(|[a, b, c]| corner(*a).dot(corner(*b).cross(corner(*c))));
        volumes.sum()
    }

    #[test]
    fn items_stand_where_the_file_says() {
        let object =
            format!(r#"<object id="7" name="Tip &amp; top" type="model">{TETRAHEDRON}</object>"#);
        let items = r#"<item objectid="7"/>
            <item objectid="7" transform="0 2 0 -2 0 0 0 0 2 10 20 30"/>
            <item objectid="7" transform="-1 0 0 0 1 0 0 0 1 0 0 0"/>"#;
        let found = read_model(&model("unit=\"centimeter\"", &object, items)).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].name, "Tip & top");
        assert_eq!(found[0].triangles[0][2], Point3::new(10.0, 0.0, 0.0));
        // Twice as large, a quarter turn, and moved.
        assert_eq!(found[1].triangles[0][2], Point3::new(100.0, 220.0, 300.0));
        assert!((volume(&found[0]) - 1000.0).abs() < 1e-9);
        // Mirrored, but not inside out.
        assert!((volume(&found[2]) - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn what_is_written_is_read() {
        let object = format!(r#"<object id="1">{TETRAHEDRON}</object>"#);
        let item = &read_model(&model("", &object, r#"<item objectid="1"/>"#)).unwrap()[0];
        let third = item
            .triangles
            .iter()
            .map(|corners| corners.map(|corner| Point3::ORIGIN + (corner - Point3::ORIGIN) / 3.0));
        let third: Vec<_> = third.collect();
        let solid = Solid::from_triangles(&third, &Tolerance::default())
            .unwrap()
            .solid;
        let name = "a <\"b\"> & c\u{1}";
        let objects = [Vec3::ZERO, Vec3::new(10.0, 0.0, 0.5)].map(|shift| Exported {
            name,
            solid: &solid,
            shift,
        });
        let bytes = write(&objects).unwrap();
        assert_eq!(bytes, write(&objects).unwrap());
        let found = read(&bytes, &Limits::default()).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "a <\"b\"> & c ");
        let written: Vec<_> = solid.mesh().corners().collect();
        assert_eq!(found[0].triangles, written); // Not even rounded.
        assert_eq!(
            found[1].triangles[0][0],
            written[0][0] + Vec3::new(10.0, 0.0, 0.5)
        );
    }

    #[test]
    fn groups_and_other_parts_are_followed() {
        let relationships = r#"<Relationships><Relationship Id="a" Target="/3D/root.model"
            Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;
        let mesh = format!(r#"<object id="1">{TETRAHEDRON}</object>"#);
        let group = r#"<object id="1" name="pair"><components>
            <component objectid="1" p:path="/3D/Objects/a.model"/>
            <component objectid="1" p:path="/3D/Objects/a.model" transform="1 0 0 0 1 0 0 0 1 5 0 0"/>
            </components></object>
            <object id="2" type="support"><components><component objectid="1"/></components></object>"#;
        let items = r#"<item objectid="1"/><item objectid="2"/>"#;
        let bytes = archive(&[
            (RELATIONSHIPS, relationships),
            ("3D/root.model", &model("", group, items)),
            ("3D/Objects/a.model", &model("", &mesh, "")),
        ]);
        let found = read(&bytes, &Limits::default()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].name.as_str(), found[0].triangles.len()),
            ("pair", 8)
        );
        assert_eq!(found[0].triangles[4][0], Point3::new(5.0, 0.0, 0.0));
        let limits = Limits {
            max_triangles: 7,
            ..Limits::default()
        };
        let error = ThreeMfError::TooManyTriangles { limit: 7 };
        assert_eq!(read(&bytes, &limits), Err(error));
    }

    #[test]
    fn wrong_files_are_explained() {
        assert!(matches!(
            read(b"PK", &Limits::default()),
            Err(ThreeMfError::Archive(_))
        ));
        assert!(matches!(
            read(&archive(&[("other", "")]), &Limits::default()),
            Err(ThreeMfError::Archive(_))
        ));
        let mesh = |old: &str, new: &str| {
            format!(
                r#"<object id="1">{}</object>"#,
                TETRAHEDRON.replacen(old, new, 1)
            )
        };
        let item = r#"<item objectid="1"/>"#;
        for (resources, items, expected) in [
            (mesh("", ""), "", "no objects to build"),
            (mesh("", ""), r#"<item objectid="3"/>"#, "no object 3"),
            (mesh("v1=\"0\"", "v1=\"4\""), item, "no vertex 4"),
            (mesh("x=\"0\"", ""), item, "has no x"),
            (mesh("x=\"0\"", "x=\"inf\""), item, "not a finite number"),
            (mesh("x=\"0\"", "x=\"one\""), item, "not a valid number"),
            (
                mesh("", ""),
                r#"<item objectid="1" transform="1 2"/>"#,
                "twelve",
            ),
            (mesh("</mesh>", ""), item, "ill-formed"),
            (
                r#"<object id="1"><components><component objectid="1"/></components></object>"#
                    .to_owned(),
                item,
                "levels deep",
            ),
        ] {
            let error = read_model(&model("", &resources, items))
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        assert!(read_model(&model("unit=\"yard\"", "", "")).is_err());
    }

    #[test]
    fn groups_that_multiply_end_early() {
        // Thirty levels of two: a thousand million empty objects.
        let mut resources = r#"<object id="0"></object>"#.to_owned();
        for level in 1..=30 {
            let component = format!(r#"<component objectid="{}"/>"#, level - 1);
            resources += &format!(
                r#"<object id="{level}"><components>{component}{component}</components></object>"#
            );
        }
        let text = model("", &resources, r#"<item objectid="30"/>"#);
        let limits = Limits {
            max_triangles: 1000,
            ..Limits::default()
        };
        let error = ThreeMfError::TooManyTriangles { limit: 1000 };
        assert_eq!(read(&archive(&[(USUAL_MODEL, &text)]), &limits), Err(error));
    }

    proptest! {
        #[test]
        fn damaged_files_never_panic(changes in proptest::collection::vec((0.0..1.0_f64, any::<u8>()), 1..8)) {
            let object = format!(r#"<object id="1">{TETRAHEDRON}</object>"#);
            let text = model("", &object, r#"<item objectid="1"/>"#);
            let mut bytes = archive(&[(USUAL_MODEL, &text)]);
            let mut plain = text.into_bytes();
            for (place, value) in changes {
                for content in [&mut bytes, &mut plain] {
                    let index = (place * content.len() as f64) as usize;
                    content[index] = value;
                }
            }
            let _ = read(&bytes, &Limits::default());
            let _ = read_model(&String::from_utf8_lossy(&plain));
        }
    }
}
