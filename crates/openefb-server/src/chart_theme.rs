//! The night theme of the charts.
//!
//! The original connector answers `POST /efbx/charts/theme` with the chart
//! that it reads in the colours of the night. It rewrites the content of the
//! chart with PdfSharp: it maps every colour of the chart to the colour of the
//! night, it draws the background of the night under the chart and it gives
//! the red lines of the chart their own transparency.
//!
//! The port rewrites the chart with the pure-Rust `lopdf` crate and follows
//! the rules of the original, including the ways in which the original gives
//! up on a chart that uses a feature it cannot map.
//!
//! The source is the decompiled `ChartPdfTheme.cs` of `efbPro_Connector`
//! under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId};
use sha2::{Digest, Sha256};

use super::chart_pdf::{inherited, number, Matrix};

/// The largest number of bytes of a chart that the route reads.
pub(crate) const MAX_INPUT_BYTES: usize = 16_777_216;

/// The largest number of bytes of a stream of a chart.
const MAX_STREAM_BYTES: usize = 33_554_432;

/// The largest number of pages of a chart.
const MAX_PAGES: usize = 16;

/// The largest number of operations of a conversion.
const MAX_OPERATIONS: usize = 250_000;

/// The largest number of nested resources of a chart.
const MAX_RESOURCE_DEPTH: usize = 16;

/// The version of the rules of the night theme.
pub(crate) const RULES_VERSION: &str = "night-vector-v25-nice-light-colours";

/// The background of the night theme.
const BACKGROUND: [f64; 3] = [41.0 / 255.0, 47.0 / 255.0, 55.0 / 255.0];

/// The white of the night theme.
const WHITE: [f64; 3] = [1.0, 1.0, 1.0];

/// The colours of the land in the day.
const TERRAIN_DAY: [[f64; 3]; 6] = [
    [255.0, 255.0, 255.0],
    [252.0, 244.0, 230.0],
    [251.0, 234.0, 205.0],
    [246.0, 220.0, 178.0],
    [243.0, 198.0, 132.0],
    [238.0, 177.0, 92.0],
];

/// The colours of the land in the night.
const TERRAIN_NIGHT: [[f64; 3]; 6] = [
    [41.0, 47.0, 55.0],
    [36.0, 41.0, 50.0],
    [31.0, 35.0, 44.0],
    [23.0, 27.0, 36.0],
    [11.0, 18.0, 26.0],
    [1.0, 2.0, 6.0],
];

/// The failures of the conversion.
#[derive(Debug)]
pub(crate) enum ThemeError {
    /// The chart could not be read.
    Invalid(String),
    /// The chart uses a feature that the night theme does not support.
    Unsupported(String),
}

impl ThemeError {
    /// The name of the failure, as the original reports it.
    pub fn exception_type(&self) -> &'static str {
        match self {
            ThemeError::Invalid(_) => "InvalidDataException",
            ThemeError::Unsupported(_) => "NotSupportedException",
        }
    }

    /// The message of the failure.
    pub fn detail(&self) -> &str {
        match self {
            ThemeError::Invalid(message) | ThemeError::Unsupported(message) => message,
        }
    }
}

/// The object of an entry of the resources.
enum Target {
    /// The entry names a stream of the document.
    Stream(ObjectId),
    /// The entry names a dictionary without a stream.
    Plain(Dictionary),
}

/// The state of the graphics of a chart.
#[derive(Clone)]
struct State {
    matrix: Matrix,
    terrain_fill: bool,
    terrain_border_stroke: bool,
    line_width: f64,
    red_fill: bool,
    red_stroke: bool,
    fill_alpha: f64,
    stroke_alpha: f64,
    current_fill_mapped: [f64; 3],
    current_fill_source_white: bool,
    current_stroke_source_white: bool,
    current_stroke_mapped: [f64; 3],
    current_font: String,
    source_blue_fill: bool,
    source_blue_stroke: bool,
}

impl State {
    /// The state that the original starts with.
    fn new(ground: bool) -> Self {
        let mapped = map_colour([0.0, 0.0, 0.0], ground);
        Self {
            matrix: Matrix::identity(),
            terrain_fill: false,
            terrain_border_stroke: false,
            line_width: 1.0,
            red_fill: false,
            red_stroke: false,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            current_fill_mapped: mapped,
            current_fill_source_white: false,
            current_stroke_source_white: false,
            current_stroke_mapped: mapped,
            current_font: String::new(),
            source_blue_fill: false,
            source_blue_stroke: false,
        }
    }
}

/// The converter of the night theme.
struct Converter<'a> {
    document: &'a mut Document,
    ground: bool,
    operations: usize,
    forms: HashSet<ObjectId>,
    patterns: HashSet<ObjectId>,
    clock: Instant,
}

impl<'a> Converter<'a> {
    /// Gives up when the conversion takes too long.
    fn check(&self) -> Result<(), ThemeError> {
        if self.clock.elapsed() > Duration::from_secs(15) {
            return Err(ThemeError::Unsupported(
                "Chart conversion time limit exceeded.".to_owned(),
            ));
        }
        Ok(())
    }

    /// The dictionary of a resource of the resources.
    fn resource_dictionary(&self, resources: ObjectId, key: &[u8]) -> Option<Dictionary> {
        let dictionary = self.document.get_dictionary(resources).ok()?;
        let value = dictionary.get(key).ok()?;
        self.resolve_dictionary(value)
    }

    /// The entries of a dictionary of the resources.
    fn resource_entries(&self, resources: ObjectId, key: &[u8]) -> Vec<(Vec<u8>, Object)> {
        match self.resource_dictionary(resources, key) {
            Some(dictionary) => dictionary
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect(),
            None => Vec::new(),
        }
    }

    /// The dictionary of an object, resolving a reference.
    fn resolve_dictionary(&self, value: &Object) -> Option<Dictionary> {
        match value {
            Object::Reference(id) => self.document.get_object(*id).ok()?.as_dict().ok().cloned(),
            Object::Dictionary(dictionary) => Some(dictionary.clone()),
            _ => None,
        }
    }

    /// The object of an entry of the resources.
    fn resource_target(&self, value: &Object) -> Option<Target> {
        match value {
            Object::Reference(id) => match self.document.get_object(*id).ok()? {
                Object::Stream(_) => Some(Target::Stream(*id)),
                Object::Dictionary(dictionary) => Some(Target::Plain(dictionary.clone())),
                _ => None,
            },
            Object::Dictionary(dictionary) => Some(Target::Plain(dictionary.clone())),
            _ => None,
        }
    }

    /// The dictionary of a stream of the document.
    fn stream_dictionary(&self, id: ObjectId) -> Result<Dictionary, ThemeError> {
        match self.document.get_object(id) {
            Ok(Object::Stream(stream)) => Ok(stream.dict.clone()),
            _ => Err(ThemeError::Invalid(
                "The chart holds an object that is not a stream.".to_owned(),
            )),
        }
    }

    /// The content of a stream of the document.
    fn stream_content(&self, id: ObjectId) -> Result<Vec<u8>, ThemeError> {
        match self.document.get_object(id) {
            Ok(Object::Stream(stream)) => stream
                .decompressed_content()
                .map_err(|error| ThemeError::Invalid(error.to_string())),
            _ => Err(ThemeError::Invalid(
                "The chart holds an object that is not a stream.".to_owned(),
            )),
        }
    }

    /// Writes the content of a stream of the document.
    fn write_stream(&mut self, id: ObjectId, operations: &[Operation]) -> Result<(), ThemeError> {
        let content = encode_operations(operations)?;
        if let Ok(Object::Stream(stream)) = self.document.get_object_mut(id) {
            stream.set_plain_content(content);
        }
        Ok(())
    }

    /// The resources of a stream, or the resources of the page.
    fn stream_resources(&mut self, id: ObjectId, fallback: ObjectId) -> ObjectId {
        let entry = match self.document.get_object(id) {
            Ok(Object::Stream(stream)) => stream.dict.get(b"Resources").ok().cloned(),
            _ => None,
        };
        match entry {
            Some(Object::Reference(reference)) => reference,
            Some(Object::Dictionary(dictionary)) => {
                let new_id = self.document.add_object(dictionary);
                if let Ok(Object::Stream(stream)) = self.document.get_object_mut(id) {
                    stream.dict.set(b"Resources", Object::Reference(new_id));
                }
                new_id
            }
            _ => fallback,
        }
    }

    /// The resources of a page.
    fn page_resources(&mut self, page: ObjectId) -> Option<ObjectId> {
        let entry = self
            .document
            .get_dictionary(page)
            .ok()?
            .get(b"Resources")
            .ok()?
            .clone();
        match entry {
            Object::Reference(reference) => self
                .document
                .get_dictionary(reference)
                .ok()
                .map(|_| reference),
            Object::Dictionary(dictionary) => {
                let new_id = self.document.add_object(dictionary);
                if let Ok(page) = self.document.get_dictionary_mut(page) {
                    page.set(b"Resources", Object::Reference(new_id));
                }
                Some(new_id)
            }
            _ => None,
        }
    }

    /// The annotations of a page.
    fn page_annotations(&self, page: ObjectId) -> Vec<Object> {
        let Some(dictionary) = self.document.get_dictionary(page).ok() else {
            return Vec::new();
        };
        let Some(value) = dictionary.get(b"Annots").ok() else {
            return Vec::new();
        };
        match value {
            Object::Reference(id) => match self.document.get_object(*id).ok() {
                Some(Object::Array(array)) => array.clone(),
                _ => Vec::new(),
            },
            Object::Array(array) => array.clone(),
            _ => Vec::new(),
        }
    }

    /// The dictionary of the extended graphics states of the resources.
    fn ext_gstate_id(&mut self, resources: ObjectId) -> ObjectId {
        let entry = self
            .document
            .get_dictionary(resources)
            .ok()
            .and_then(|dictionary| dictionary.get(b"ExtGState").ok().cloned());
        match entry {
            Some(Object::Reference(reference)) => reference,
            Some(Object::Dictionary(dictionary)) => {
                let new_id = self.document.add_object(dictionary);
                if let Ok(resources) = self.document.get_dictionary_mut(resources) {
                    resources.set(b"ExtGState", Object::Reference(new_id));
                }
                new_id
            }
            None => {
                let new_id = self.document.add_object(Dictionary::new());
                if let Ok(resources) = self.document.get_dictionary_mut(resources) {
                    resources.set(b"ExtGState", Object::Reference(new_id));
                }
                new_id
            }
            Some(_) => {
                let new_id = self.document.add_object(Dictionary::new());
                if let Ok(resources) = self.document.get_dictionary_mut(resources) {
                    resources.set(b"ExtGState", Object::Reference(new_id));
                }
                new_id
            }
        }
    }

    /// The state of the graphics that the name names.
    fn graphics_state(&self, resources: ObjectId, name: &[u8]) -> Option<Dictionary> {
        let states = self.resource_dictionary(resources, b"ExtGState")?;
        let value = states.get(name).ok()?;
        self.resolve_dictionary(value)
    }

    /// The name of the font that the name names.
    fn font_base_font(&self, resources: ObjectId, name: &[u8]) -> Option<String> {
        let fonts = self.resource_dictionary(resources, b"Font")?;
        let value = fonts.get(name).ok()?;
        let dictionary = self.resolve_dictionary(value)?;
        let base = dictionary_name(&dictionary, b"BaseFont")?;
        Some(String::from_utf8_lossy(&base).into_owned())
    }

    /// The kind of the object that the name names.
    fn xobject_subtype(&self, resources: ObjectId, name: &[u8]) -> Option<Vec<u8>> {
        let objects = self.resource_dictionary(resources, b"XObject")?;
        let value = objects.get(name).ok()?;
        match value {
            Object::Reference(id) => match self.document.get_object(*id).ok()? {
                Object::Stream(stream) => dictionary_name(&stream.dict, b"Subtype"),
                Object::Dictionary(dictionary) => dictionary_name(dictionary, b"Subtype"),
                _ => None,
            },
            Object::Dictionary(dictionary) => dictionary_name(dictionary, b"Subtype"),
            _ => None,
        }
    }

    /// The colour space of the resources that the name names.
    fn named_pattern_space(&self, resources: ObjectId, name: &[u8]) -> bool {
        let Some(spaces) = self.resource_dictionary(resources, b"ColorSpace") else {
            return false;
        };
        let Some(value) = spaces.get(name).ok() else {
            return false;
        };
        let array = match value {
            Object::Reference(id) => match self.document.get_object(*id).ok() {
                Some(Object::Array(array)) => array.clone(),
                _ => return false,
            },
            Object::Array(array) => array.clone(),
            _ => return false,
        };
        match array.first() {
            Some(Object::Name(name)) => name == b"Pattern",
            _ => false,
        }
    }

    /// The pattern of the resources that the name names.
    fn pattern_dictionary(&self, resources: ObjectId, name: &[u8]) -> Option<Dictionary> {
        let patterns = self.resource_dictionary(resources, b"Pattern")?;
        let value = patterns.get(name).ok()?;
        match value {
            Object::Reference(id) => match self.document.get_object(*id).ok()? {
                Object::Stream(stream) => Some(stream.dict.clone()),
                Object::Dictionary(dictionary) => Some(dictionary.clone()),
                _ => None,
            },
            Object::Dictionary(dictionary) => Some(dictionary.clone()),
            _ => None,
        }
    }

    /// Makes sure that the resources hold the state of the opaque colour.
    fn ensure_opaque_colour_state(&mut self, resources: ObjectId) {
        let states = self.ext_gstate_id(resources);
        if let Ok(dictionary) = self.document.get_dictionary_mut(states) {
            if !dictionary.has(b"EfbxNightOpaqueColour") {
                let mut opaque = Dictionary::new();
                opaque.set(b"ca", Object::Real(1.0));
                opaque.set(b"CA", Object::Real(1.0));
                dictionary.set(b"EfbxNightOpaqueColour", Object::Dictionary(opaque));
            }
        }
    }

    /// The operator that sets the transparency of the colours.
    fn alpha_operator(&mut self, resources: ObjectId, fill: f64, stroke: f64) -> Operation {
        let states = self.ext_gstate_id(resources);
        let key = format!(
            "EfbxNightAlpha{}",
            digest_hex(format!("{},{}", round_trip(fill), round_trip(stroke)).as_bytes(),)
        );
        if let Ok(dictionary) = self.document.get_dictionary_mut(states) {
            if !dictionary.has(key.as_bytes()) {
                let mut state = Dictionary::new();
                state.set(b"ca", Object::Real(fill));
                state.set(b"CA", Object::Real(stroke));
                dictionary.set(key.as_bytes(), Object::Dictionary(state));
            }
        }
        Operation {
            operator: "gs".to_owned(),
            operands: vec![Object::Name(key.into_bytes())],
        }
    }

    /// Reads the resources of a page, a form or a pattern.
    fn resources(&mut self, resources: ObjectId, depth: usize) -> Result<(), ThemeError> {
        self.check()?;
        if depth > MAX_RESOURCE_DEPTH {
            return Err(ThemeError::Unsupported(
                "Nested resource limit exceeded.".to_owned(),
            ));
        }

        if let Some(shading) = self.resource_dictionary(resources, b"Shading") {
            if !shading.is_empty() {
                return Err(ThemeError::Unsupported(
                    "Shading colours require the original viewer.".to_owned(),
                ));
            }
        }

        for (name, value) in self.resource_entries(resources, b"Pattern") {
            let Some(target) = self.resource_target(&value) else {
                continue;
            };
            let id = match target {
                Target::Stream(id) => id,
                Target::Plain(_) => {
                    return Err(ThemeError::Unsupported(format!(
                        "Unsupported PDF pattern: /{}",
                        String::from_utf8_lossy(&name)
                    )))
                }
            };
            if !self.patterns.insert(id) {
                continue;
            }
            let dictionary = self.stream_dictionary(id)?;
            if dictionary_integer(&dictionary, b"PatternType") != Some(1)
                || dictionary_integer(&dictionary, b"PaintType") != Some(1)
            {
                return Err(ThemeError::Unsupported(format!(
                    "Unsupported PDF pattern: /{}",
                    String::from_utf8_lossy(&name)
                )));
            }
            let local = self.stream_resources(id, resources);
            if local != resources {
                self.resources(local, depth + 1)?;
            }
            let content = self.stream_content(id)?;
            if content.len() > MAX_STREAM_BYTES {
                return Err(ThemeError::Unsupported(
                    "Pattern stream too large.".to_owned(),
                ));
            }
            let mut operations = parse_operations(&content)?;
            self.operations(&mut operations, local, 0.0, true)?;
            self.write_stream(id, &operations)?;
        }

        if let Some(spaces) = self.resource_dictionary(resources, b"ColorSpace") {
            for (name, _) in spaces.iter() {
                if matches!(
                    name.as_slice(),
                    b"DefaultRGB" | b"DefaultGray" | b"DefaultCMYK"
                ) {
                    return Err(ThemeError::Unsupported(
                        "Custom default colour space.".to_owned(),
                    ));
                }
            }
        }

        for (_, value) in self.resource_entries(resources, b"Font") {
            let Some(dictionary) = self.resolve_dictionary(&value) else {
                continue;
            };
            if dictionary_name(&dictionary, b"Subtype").as_deref() == Some(b"Type3") {
                return Err(ThemeError::Unsupported(
                    "Type 3 font colours require the original viewer.".to_owned(),
                ));
            }
        }

        for (_, value) in self.resource_entries(resources, b"ExtGState") {
            let Some(dictionary) = self.resolve_dictionary(&value) else {
                continue;
            };
            if let Some(blend) = dictionary_name(&dictionary, b"BM") {
                if blend != b"Normal" && blend != b"Compatible" {
                    return Err(ThemeError::Unsupported(
                        "Non-normal blending requires the original viewer.".to_owned(),
                    ));
                }
            }
            if dictionary.has(b"SMask")
                && dictionary_name(&dictionary, b"SMask").as_deref() != Some(b"None")
            {
                return Err(ThemeError::Unsupported(
                    "Soft masks require the original viewer.".to_owned(),
                ));
            }
            if dictionary.has(b"TR") || dictionary.has(b"TR2") {
                return Err(ThemeError::Unsupported(
                    "Transfer functions require the original viewer.".to_owned(),
                ));
            }
        }

        for (_, value) in self.resource_entries(resources, b"XObject") {
            let Some(target) = self.resource_target(&value) else {
                continue;
            };
            let id = match target {
                Target::Stream(id) => id,
                Target::Plain(dictionary) => {
                    if dictionary_name(&dictionary, b"Subtype").as_deref() == Some(b"Form") {
                        return Err(ThemeError::Unsupported("Invalid form stream.".to_owned()));
                    }
                    continue;
                }
            };
            let dictionary = self.stream_dictionary(id)?;
            if dictionary_name(&dictionary, b"Subtype").as_deref() != Some(b"Form") {
                continue;
            }
            if !self.forms.insert(id) {
                continue;
            }
            let local = self.stream_resources(id, resources);
            if local != resources {
                self.resources(local, depth + 1)?;
            }
            let content = self.stream_content(id)?;
            if content.len() > MAX_STREAM_BYTES {
                return Err(ThemeError::Unsupported("Form stream too large.".to_owned()));
            }
            let mut operations = parse_operations(&content)?;
            self.operations(&mut operations, local, 0.0, true)?;
            self.write_stream(id, &operations)?;
        }

        Ok(())
    }

    /// Reads the operators of a content stream.
    fn operations(
        &mut self,
        sequence: &mut Vec<Operation>,
        resources: ObjectId,
        page_area: f64,
        in_form: bool,
    ) -> Result<(), ThemeError> {
        let mut stack: Vec<State> = Vec::new();
        let mut state = State::new(self.ground);
        let mut index = 0usize;
        while index < sequence.len() {
            self.operations += 1;
            if self.operations > MAX_OPERATIONS {
                return Err(ThemeError::Unsupported(
                    "Chart operation limit exceeded.".to_owned(),
                ));
            }
            if self.operations & 0xFF == 0 {
                self.check()?;
            }
            let operator = sequence[index].clone();
            let name = operator.operator.clone();
            match name.as_str() {
                "q" => stack.push(state.clone()),
                "Q" => {
                    state = stack.pop().ok_or_else(|| {
                        ThemeError::Invalid("Unbalanced graphics state.".to_owned())
                    })?;
                }
                "w" => {
                    state.line_width = operand_number(&operator, 0)?;
                }
                "cm" => {
                    let mut values = Vec::with_capacity(operator.operands.len());
                    for operand in &operator.operands {
                        values.push(
                            number(operand).ok_or_else(|| {
                                ThemeError::Invalid("Expected number.".to_owned())
                            })?,
                        );
                    }
                    if values.len() != 6 {
                        return Err(ThemeError::Invalid("Invalid transform.".to_owned()));
                    }
                    state.matrix = Matrix::from_values([
                        values[0], values[1], values[2], values[3], values[4], values[5],
                    ])
                    .multiply(&state.matrix);
                }
                "gs" => {
                    let name = operand_name(&operator, 0);
                    let graphics = self.graphics_state(resources, &name);
                    if let Some(graphics) = &graphics {
                        if let Some(value) = graphics.get(b"ca").ok().and_then(number) {
                            state.fill_alpha = value;
                        }
                        if let Some(value) = graphics.get(b"CA").ok().and_then(number) {
                            state.stroke_alpha = value;
                        }
                    }
                    let transparent_fill = graphics
                        .as_ref()
                        .and_then(|graphics| graphics.get(b"ca").ok().and_then(number))
                        .map(|value| value < 0.999)
                        .unwrap_or(false);
                    let transparent_stroke = graphics
                        .as_ref()
                        .and_then(|graphics| graphics.get(b"CA").ok().and_then(number))
                        .map(|value| value < 0.999)
                        .unwrap_or(false);
                    if (state.source_blue_fill && transparent_fill)
                        || (state.source_blue_stroke && transparent_stroke)
                    {
                        state.fill_alpha = 1.0;
                        state.stroke_alpha = 1.0;
                        self.ensure_opaque_colour_state(resources);
                        sequence.insert(index + 1, opaque_colour_operator());
                        index += 1;
                    }
                    if state.red_fill || state.red_stroke {
                        if state.red_fill {
                            state.current_fill_mapped = map_colour([1.0, 0.0, 0.0], self.ground);
                            index += 1;
                            sequence.insert(index, rgb_operator("rg", state.current_fill_mapped));
                        }
                        if state.red_stroke {
                            state.current_stroke_mapped = map_colour([1.0, 0.0, 0.0], self.ground);
                            index += 1;
                            sequence.insert(index, rgb_operator("RG", state.current_stroke_mapped));
                        }
                        let fill = if state.red_fill {
                            0.4
                        } else {
                            state.fill_alpha
                        };
                        let stroke = if state.red_stroke {
                            0.4
                        } else {
                            state.stroke_alpha
                        };
                        let alpha = self.alpha_operator(resources, fill, stroke);
                        index += 1;
                        sequence.insert(index, alpha);
                    }
                }
                "Tf" => {
                    let name = operand_name(&operator, 0);
                    state.current_font = self.font_base_font(resources, &name).unwrap_or_default();
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    let mut base_font = state.current_font.trim_start_matches('/').to_owned();
                    if let Some(position) = base_font.find('+') {
                        base_font = base_font[position + 1..].to_owned();
                    }
                    let symbol = base_font.eq_ignore_ascii_case("LIDOSTD");
                    if self.ground
                        && !symbol
                        && (state.current_fill_source_white || state.current_stroke_source_white)
                    {
                        if state.current_fill_source_white {
                            sequence.insert(index, rgb_operator("rg", WHITE));
                            index += 1;
                        }
                        if state.current_stroke_source_white {
                            sequence.insert(index, rgb_operator("RG", WHITE));
                            index += 1;
                        }
                        if state.current_fill_source_white {
                            index += 1;
                            sequence.insert(index, rgb_operator("rg", state.current_fill_mapped));
                        }
                        if state.current_stroke_source_white {
                            index += 1;
                            sequence.insert(index, rgb_operator("RG", state.current_stroke_mapped));
                        }
                    }
                }
                "Do" => {
                    let name = operand_name(&operator, 0);
                    if self.xobject_subtype(resources, &name).as_deref() == Some(b"Image") {
                        let area = state.matrix.determinant().abs();
                        if in_form || page_area <= 0.0 || area > page_area * 0.72 {
                            return Err(ThemeError::Unsupported(
                                "Raster chart requires the original viewer.".to_owned(),
                            ));
                        }
                    }
                }
                "cs" | "CS" => {
                    let space = operand_name(&operator, 0);
                    let pattern = space == b"Pattern";
                    let named = self.named_pattern_space(resources, &space);
                    if !pattern && !named {
                        return Err(ThemeError::Unsupported(format!(
                            "Unsupported colour space: /{}",
                            String::from_utf8_lossy(&space)
                        )));
                    }
                }
                "scn" | "SCN" => {
                    let name = operand_name(&operator, 0);
                    let pattern = self.pattern_dictionary(resources, &name);
                    let supported = pattern
                        .as_ref()
                        .map(|pattern| {
                            dictionary_integer(pattern, b"PatternType") == Some(1)
                                && dictionary_integer(pattern, b"PaintType") == Some(1)
                        })
                        .unwrap_or(false);
                    if !supported {
                        return Err(ThemeError::Unsupported(format!(
                            "Unsupported pattern paint: /{}",
                            String::from_utf8_lossy(&name)
                        )));
                    }
                }
                "sc" | "SC" | "sh" | "BI" | "ID" | "EI" => {
                    return Err(ThemeError::Unsupported(format!(
                        "Advanced colour/image operator requires the original viewer: {name}"
                    )));
                }
                _ => {}
            }

            // The edge of the land of the chart.
            if !self.ground && state.terrain_fill && state.terrain_border_stroke {
                let fill_stroke = matches!(name.as_str(), "B" | "B*" | "b" | "b*");
                let thin_stroke = matches!(name.as_str(), "S" | "s")
                    && (state.line_width * state.matrix.determinant().abs().sqrt() - 0.18).abs()
                        < 0.001;
                if fill_stroke || thin_stroke {
                    let edge = [
                        state.current_fill_mapped[0] * 0.65 + BACKGROUND[0] * 0.35,
                        state.current_fill_mapped[1] * 0.65 + BACKGROUND[1] * 0.35,
                        state.current_fill_mapped[2] * 0.65 + BACKGROUND[2] * 0.35,
                    ];
                    sequence.insert(index, rgb_operator("RG", edge));
                    index += 1;
                    index += 1;
                    sequence.insert(index, rgb_operator("RG", state.current_stroke_mapped));
                }
            }

            // The colours of the chart.
            let values =
                match name.as_str() {
                    "rg" | "RG" | "g" | "G" | "k" | "K" => {
                        let mut values = Vec::with_capacity(operator.operands.len());
                        for operand in &operator.operands {
                            values.push(number(operand).ok_or_else(|| {
                                ThemeError::Invalid("Expected number.".to_owned())
                            })?);
                        }
                        values
                    }
                    _ => {
                        index += 1;
                        continue;
                    }
                };
            let rgb = match (name.as_str(), values.len()) {
                ("g", 1) | ("G", 1) => [values[0], values[0], values[0]],
                ("rg", 3) | ("RG", 3) => [values[0], values[1], values[2]],
                ("k", 4) | ("K", 4) => [
                    1.0 - (values[0] + values[3]).min(1.0),
                    1.0 - (values[1] + values[3]).min(1.0),
                    1.0 - (values[2] + values[3]).min(1.0),
                ],
                _ => return Err(ThemeError::Invalid("Invalid colour operands.".to_owned())),
            };
            let source_white = is_source_white(rgb);
            let mapped = map_colour(rgb, self.ground);
            let stroke = name
                .chars()
                .next()
                .map(|letter| letter.is_uppercase())
                .unwrap_or(false);
            if stroke {
                state.terrain_border_stroke = is_pdf_colour(rgb, 179.0, 179.0, 179.0);
            } else {
                state.terrain_fill = !self.ground && map_terrain(rgb).is_some();
            }
            let was_red = if stroke {
                state.red_stroke
            } else {
                state.red_fill
            };
            let is_red = is_pdf_colour(rgb, 255.0, 0.0, 0.0);
            if stroke {
                state.red_stroke = is_red;
                state.source_blue_stroke = is_pdf_colour(rgb, 10.0, 80.0, 161.0);
                state.current_stroke_source_white = source_white;
                state.current_stroke_mapped = mapped;
            } else {
                state.red_fill = is_red;
                state.source_blue_fill = is_pdf_colour(rgb, 10.0, 80.0, 161.0);
                state.current_fill_source_white = source_white;
                state.current_fill_mapped = mapped;
            }
            sequence[index] = rgb_operator(if stroke { "RG" } else { "rg" }, mapped);
            if was_red || is_red {
                let fill = if state.red_fill {
                    0.4
                } else {
                    state.fill_alpha
                };
                let stroke_alpha = if state.red_stroke {
                    0.4
                } else {
                    state.stroke_alpha
                };
                let alpha = self.alpha_operator(resources, fill, stroke_alpha);
                index += 1;
                sequence.insert(index, alpha);
            }
            index += 1;
        }
        if !stack.is_empty() {
            return Err(ThemeError::Invalid("Unbalanced graphics state.".to_owned()));
        }
        Ok(())
    }
}

/// The number of an operand.
fn operand_number(operator: &Operation, index: usize) -> Result<f64, ThemeError> {
    operator
        .operands
        .get(index)
        .and_then(number)
        .ok_or_else(|| ThemeError::Invalid("Expected number.".to_owned()))
}

/// The name of an operand, without the leading slash.
fn operand_name(operator: &Operation, index: usize) -> Vec<u8> {
    match operator.operands.get(index) {
        Some(Object::Name(name)) => name.clone(),
        _ => Vec::new(),
    }
}

/// The name of a key of a dictionary.
fn dictionary_name(dictionary: &Dictionary, key: &[u8]) -> Option<Vec<u8>> {
    match dictionary.get(key).ok()? {
        Object::Name(name) => Some(name.clone()),
        _ => None,
    }
}

/// The whole number of a key of a dictionary.
fn dictionary_integer(dictionary: &Dictionary, key: &[u8]) -> Option<i64> {
    match dictionary.get(key).ok()? {
        Object::Integer(value) => Some(*value),
        _ => None,
    }
}

/// The operator that sets a colour.
fn rgb_operator(name: &str, rgb: [f64; 3]) -> Operation {
    Operation {
        operator: name.to_owned(),
        operands: vec![
            Object::Real(rgb[0]),
            Object::Real(rgb[1]),
            Object::Real(rgb[2]),
        ],
    }
}

/// The operator that sets the opaque colour.
fn opaque_colour_operator() -> Operation {
    Operation {
        operator: "gs".to_owned(),
        operands: vec![Object::Name(b"EfbxNightOpaqueColour".to_vec())],
    }
}

/// The text of a number in the round trip format of the original.
fn round_trip(value: f64) -> String {
    if !value.is_finite() {
        return format!("{value}");
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }
    let scientific = format!("{value:e}");
    let Some((mantissa, exponent)) = scientific.split_once('e') else {
        return format!("{value}");
    };
    let Ok(exponent) = exponent.parse::<i32>() else {
        return format!("{value}");
    };
    if !(-4..15).contains(&exponent) {
        let sign = if exponent < 0 { "-" } else { "+" };
        format!("{mantissa}E{sign}{:02}", exponent.abs())
    } else {
        format!("{value}")
    }
}

/// The upper case hexadecimal text of the digest of the data.
fn digest_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02X}"));
    }
    text
}

/// Reads the operators of a content stream.
fn parse_operations(content: &[u8]) -> Result<Vec<Operation>, ThemeError> {
    Content::decode(content)
        .map(|content| content.operations)
        .map_err(|error| {
            ThemeError::Invalid(format!(
                "The chart holds content that cannot be read: {error}"
            ))
        })
}

/// Writes the operators of a content stream.
fn encode_operations(operations: &[Operation]) -> Result<Vec<u8>, ThemeError> {
    Content {
        operations: operations.to_vec(),
    }
    .encode()
    .map_err(|error| ThemeError::Invalid(error.to_string()))
}

/// The chart without the white that may stand before its head.
pub(crate) fn normalise_pdf_input(source: &[u8]) -> Result<Vec<u8>, ThemeError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(ThemeError::Invalid("Chart is too large.".to_owned()));
    }
    let mut offset = 0usize;
    while offset < source.len() && offset < 16 {
        if !matches!(source[offset], 9 | 10 | 13 | 32) {
            break;
        }
        offset += 1;
    }
    if source.len() - offset < 5 || &source[offset..offset + 5] != b"%PDF-" {
        return Err(ThemeError::Invalid("Expected a PDF chart.".to_owned()));
    }
    Ok(source[offset..].to_vec())
}

/// Maps a colour of the chart to the colour of the night theme.
pub(crate) fn map_colour(rgb: [f64; 3], ground: bool) -> [f64; 3] {
    let rgb = [
        rgb[0].clamp(0.0, 1.0),
        rgb[1].clamp(0.0, 1.0),
        rgb[2].clamp(0.0, 1.0),
    ];
    let red = rgb[0] * 255.0;
    let green = rgb[1] * 255.0;
    let blue = rgb[2] * 255.0;
    let near = |wanted: [f64; 3], tolerance: f64| {
        (red - wanted[0])
            .abs()
            .max((green - wanted[1]).abs())
            .max((blue - wanted[2]).abs())
            <= tolerance
    };
    if !ground && near([141.0, 100.0, 111.0], 0.5) {
        return rgb;
    }
    if near([201.0, 143.0, 193.0], 0.5) {
        return rgb;
    }
    if near([179.0, 50.0, 50.0], 0.5) {
        return [215.0 / 255.0, 97.0 / 255.0, 103.0 / 255.0];
    }
    if near([25.0, 26.0, 104.0], 0.5) {
        return [179.0 / 255.0, 182.0 / 255.0, 215.0 / 255.0];
    }
    if !ground && near([254.0, 127.0, 29.0], 0.5) {
        return [229.0 / 255.0, 120.0 / 255.0, 19.0 / 255.0];
    }
    if !ground && (near([248.0, 24.0, 13.0], 0.5) || near([248.0, 178.0, 12.0], 0.5)) {
        return rgb;
    }
    if !ground && near([251.0, 15.0, 12.0], 0.5) {
        return rgb;
    }
    if near([255.0, 26.0, 0.0], 0.5) {
        return [179.0 / 255.0, 0.2, 45.0 / 255.0];
    }
    if near([170.0, 194.0, 222.0], 0.5) {
        return [75.0 / 255.0, 99.0 / 255.0, 126.0 / 255.0];
    }
    if near([24.0, 96.0, 161.0], 0.5) {
        return [65.0 / 255.0, 155.0 / 255.0, 235.0 / 255.0];
    }
    if near([255.0, 153.0, 153.0], 0.5) {
        return [185.0 / 255.0, 100.0 / 255.0, 100.0 / 255.0];
    }
    if near([255.0, 0.0, 0.0], 0.5) {
        return [1.0, 127.0 / 255.0, 127.0 / 255.0];
    }
    if near([10.0, 80.0, 161.0], 0.5) {
        return [65.0 / 255.0, 155.0 / 255.0, 235.0 / 255.0];
    }
    if near([42.0, 0.0, 124.0], 0.5) {
        return [45.0 / 255.0, 0.0, 130.0 / 255.0];
    }
    if near([227.0, 123.0, 95.0], 0.5) {
        return [149.0 / 255.0, 80.0 / 255.0, 65.0 / 255.0];
    }
    if near([64.0, 64.0, 64.0], 0.5) {
        return [1.0 / 255.0, 1.0 / 51.0, 16.0 / 255.0];
    }
    if !ground {
        if let Some(terrain) = map_terrain(rgb) {
            return terrain;
        }
    }
    if near([199.0, 222.0, 223.0], 12.0) {
        return [9.0 / 255.0, 35.0 / 255.0, 50.0 / 255.0];
    }
    if green > red + 5.0
        && green > blue + 5.0
        && (red.abs() <= 65.0 || (green - (red + blue) / 2.0) / 125.5 < 0.98)
    {
        return rgb;
    }
    if ground && is_ground_symbol_colour(rgb) {
        return rgb;
    }
    let white = rgb[0].min(rgb[1]).min(rgb[2]);
    [
        (1.0 - rgb[0] + white * BACKGROUND[0]).clamp(0.0, 1.0),
        (1.0 - rgb[1] + white * BACKGROUND[1]).clamp(0.0, 1.0),
        (1.0 - rgb[2] + white * BACKGROUND[2]).clamp(0.0, 1.0),
    ]
}

/// Maps the colour of the land of the chart to the colour of the night.
pub(crate) fn map_terrain(rgb: [f64; 3]) -> Option<[f64; 3]> {
    if rgb[0] - rgb[2] < 1.0 / 255.0 {
        return None;
    }
    for index in 0..TERRAIN_DAY.len() - 1 {
        let day = TERRAIN_DAY[index];
        let next = TERRAIN_DAY[index + 1];
        let mut dot = 0.0;
        let mut length = 0.0;
        for channel in 0..3 {
            dot += (rgb[channel] * 255.0 - day[channel]) * (next[channel] - day[channel]);
            length += (next[channel] - day[channel]) * (next[channel] - day[channel]);
        }
        let position = (dot / length).clamp(0.0, 1.0);
        let mut error: f64 = 0.0;
        for channel in 0..3 {
            error = error.max(
                (rgb[channel] * 255.0 - (day[channel] + position * (next[channel] - day[channel])))
                    .abs(),
            );
        }
        if error <= 0.5 {
            let night = TERRAIN_NIGHT[index];
            let next_night = TERRAIN_NIGHT[index + 1];
            return Some([
                (night[0] + position * (next_night[0] - night[0])) / 255.0,
                (night[1] + position * (next_night[1] - night[1])) / 255.0,
                (night[2] + position * (next_night[2] - night[2])) / 255.0,
            ]);
        }
    }
    None
}

/// Tells whether the colour of the chart is the white of the source.
fn is_source_white(rgb: [f64; 3]) -> bool {
    rgb[0] >= 509.0 / 510.0 && rgb[1] >= 509.0 / 510.0 && rgb[2] >= 509.0 / 510.0
}

/// Tells whether the colour of the chart is the wanted colour of the source.
fn is_pdf_colour(rgb: [f64; 3], red: f64, green: f64, blue: f64) -> bool {
    (rgb[0] * 255.0 - red)
        .abs()
        .max((rgb[1] * 255.0 - green).abs())
        .max((rgb[2] * 255.0 - blue).abs())
        <= 0.5
}

/// Tells whether the colour of the chart is the colour of a symbol of the ground.
fn is_ground_symbol_colour(rgb: [f64; 3]) -> bool {
    let (red, green, blue) = (rgb[0], rgb[1], rgb[2]);
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let chroma = max - min;
    if max <= 0.0 || chroma < 1.0 / 255.0 {
        return false;
    }
    let mut hue = if max == red {
        60.0 * ((green - blue) / chroma)
    } else if max != green {
        60.0 * ((red - green) / chroma + 4.0)
    } else {
        60.0 * ((blue - red) / chroma + 2.0)
    };
    if hue < 0.0 {
        hue += 360.0;
    }
    if hue <= 65.0 || hue >= 345.0 {
        return true;
    }
    if hue >= 185.0 {
        return hue <= 260.0;
    }
    false
}

/// Converts a chart to the colours of the night.
pub(crate) fn convert_night(source: &[u8], ground: bool) -> Result<Vec<u8>, ThemeError> {
    let source = normalise_pdf_input(source)?;
    let mut document = Document::load_mem(&source)
        .map_err(|error| ThemeError::Invalid(format!("The chart is not a PDF: {error}")))?;
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    if pages.is_empty() || pages.len() > MAX_PAGES {
        return Err(ThemeError::Unsupported(
            "Chart page limit exceeded.".to_owned(),
        ));
    }
    let mut converter = Converter {
        document: &mut document,
        ground,
        operations: 0,
        forms: HashSet::new(),
        patterns: HashSet::new(),
        clock: Instant::now(),
    };
    for page in pages {
        converter.check()?;
        if !converter.page_annotations(page).is_empty() {
            return Err(ThemeError::Unsupported(
                "PDF annotations require the original viewer.".to_owned(),
            ));
        }
        let Some(resources) = converter.page_resources(page) else {
            return Err(ThemeError::Unsupported(
                "Missing page resources.".to_owned(),
            ));
        };
        converter.resources(resources, 0)?;
        let content = converter
            .document
            .get_page_content_with_limit(page, MAX_STREAM_BYTES)
            .map_err(|error| ThemeError::Invalid(error.to_string()))?;
        if content.len() > MAX_STREAM_BYTES {
            return Err(ThemeError::Unsupported(
                "Page content stream too large.".to_owned(),
            ));
        }
        let area = converter.page_area(page);
        let mut operations = parse_operations(&content)?;
        converter.operations(&mut operations, resources, area, false)?;
        let mut bytes = converter.background(page);
        bytes.extend_from_slice(&encode_operations(&operations)?);
        converter.write_page_content(page, bytes)?;
    }
    converter.check()?;
    let mut output = Vec::new();
    converter
        .document
        .save_to(&mut output)
        .map_err(|error| ThemeError::Invalid(error.to_string()))?;
    if output.len() > MAX_STREAM_BYTES {
        return Err(ThemeError::Unsupported(
            "Converted chart is too large.".to_owned(),
        ));
    }
    Ok(output)
}

impl<'a> Converter<'a> {
    /// The media box of the page of the chart.
    fn media_box(&self, page: ObjectId) -> [f64; 4] {
        let Some(dictionary) = self.document.get_dictionary(page).ok() else {
            return [0.0, 0.0, 612.0, 792.0];
        };
        let Some(values) = inherited(self.document, dictionary, b"MediaBox")
            .and_then(|value| match value {
                Object::Reference(id) => self.document.get_object(*id).ok(),
                other => Some(other),
            })
            .and_then(|value| value.as_array().ok().cloned())
        else {
            return [0.0, 0.0, 612.0, 792.0];
        };
        if values.len() != 4 {
            return [0.0, 0.0, 612.0, 792.0];
        }
        let mut numbers = [0.0; 4];
        for (index, value) in values.iter().enumerate() {
            match number(value) {
                Some(number) => numbers[index] = number,
                None => return [0.0, 0.0, 612.0, 792.0],
            }
        }
        // The original keeps the box in order, from the lower left corner.
        [
            numbers[0].min(numbers[2]),
            numbers[1].min(numbers[3]),
            numbers[0].max(numbers[2]),
            numbers[1].max(numbers[3]),
        ]
    }

    /// The area of the page of the chart.
    fn page_area(&self, page: ObjectId) -> f64 {
        let numbers = self.media_box(page);
        (numbers[2] - numbers[0]) * (numbers[3] - numbers[1])
    }

    /// The background of the night under the chart.
    fn background(&self, page: ObjectId) -> Vec<u8> {
        let box_values = self.media_box(page);
        let width = box_values[2] - box_values[0];
        let height = box_values[3] - box_values[1];
        format!(
            "q {} {} {} rg {} {} {} {} re f Q\n1 g 1 G\n",
            BACKGROUND[0],
            BACKGROUND[1],
            BACKGROUND[2],
            box_values[0],
            box_values[1],
            width,
            height
        )
        .into_bytes()
    }

    /// Writes the content of a page of the chart.
    fn write_page_content(&mut self, page: ObjectId, content: Vec<u8>) -> Result<(), ThemeError> {
        let has_content = self
            .document
            .get_dictionary(page)
            .map(|dictionary| dictionary.has(b"Contents"))
            .unwrap_or(false);
        if has_content {
            self.document
                .change_page_content(page, content)
                .map_err(|error| ThemeError::Invalid(error.to_string()))?;
            return Ok(());
        }
        let id = self
            .document
            .add_object(lopdf::Stream::new(Dictionary::new(), content));
        if let Ok(dictionary) = self.document.get_dictionary_mut(page) {
            dictionary.set(b"Contents", Object::Reference(id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        digest_hex, is_ground_symbol_colour, is_pdf_colour, is_source_white, map_colour,
        map_terrain, normalise_pdf_input, round_trip, ThemeError,
    };

    #[test]
    fn maps_the_colours_of_the_original() {
        let blue = map_colour([10.0 / 255.0, 80.0 / 255.0, 161.0 / 255.0], false);
        assert_eq!(blue, [65.0 / 255.0, 155.0 / 255.0, 235.0 / 255.0]);
        let red = map_colour([1.0, 0.0, 0.0], false);
        assert_eq!(red, [1.0, 127.0 / 255.0, 127.0 / 255.0]);
        let grey = map_colour([64.0 / 255.0, 64.0 / 255.0, 64.0 / 255.0], false);
        assert_eq!(grey, [1.0 / 255.0, 1.0 / 51.0, 16.0 / 255.0]);
    }

    #[test]
    fn keeps_the_colours_of_the_ground() {
        // The green of the chart keeps its colour in both themes.
        let green = [0.0, 0.5, 0.0];
        assert_eq!(map_colour(green, true), green);
        assert_eq!(map_colour(green, false), green);

        // The colour of a symbol of the ground keeps its colour only in the
        // theme of the ground.
        let symbol = [0.8, 0.2, 0.0];
        assert!(is_ground_symbol_colour(symbol));
        assert_eq!(map_colour(symbol, true), symbol);
        let night = map_colour(symbol, false);
        assert!((night[0] - 0.2).abs() < 1e-9);
        assert_eq!(night[1], 0.8);
        assert_eq!(night[2], 1.0);

        // The green is not a symbol of the ground, its hue is too high.
        assert!(!is_ground_symbol_colour(green));
    }

    #[test]
    fn maps_the_land_of_the_chart() {
        let land = map_terrain([252.0 / 255.0, 244.0 / 255.0, 230.0 / 255.0]);
        assert_eq!(land, Some([36.0 / 255.0, 41.0 / 255.0, 50.0 / 255.0]));
        assert_eq!(map_terrain([0.0, 0.0, 0.0]), None);
    }

    #[test]
    fn tells_the_colours_of_the_source() {
        assert!(is_source_white([1.0, 1.0, 1.0]));
        assert!(!is_source_white([0.9, 1.0, 1.0]));
        assert!(is_pdf_colour([255.0 / 255.0, 0.0, 0.0], 255.0, 0.0, 0.0));
        assert!(!is_pdf_colour([0.0, 1.0, 0.0], 255.0, 0.0, 0.0));
    }

    #[test]
    fn writes_the_numbers_as_the_original() {
        assert_eq!(round_trip(1.0), "1");
        assert_eq!(round_trip(0.4), "0.4");
        assert_eq!(round_trip(0.00001), "1E-05");
        assert_eq!(round_trip(0.0001), "0.0001");
    }

    #[test]
    fn writes_the_digest_as_the_original() {
        assert_eq!(
            digest_hex(b"abc"),
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn reads_the_head_of_the_chart() {
        assert_eq!(
            normalise_pdf_input(b"\n\n%PDF-1.4\n").expect("the chart"),
            b"%PDF-1.4\n".to_vec()
        );
        assert!(matches!(
            normalise_pdf_input(b"not a chart"),
            Err(ThemeError::Invalid(_))
        ));
    }
}
