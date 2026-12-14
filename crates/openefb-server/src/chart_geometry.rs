//! The geometry of the pages of the charts.
//!
//! The original connector answers `POST /efbx/charts/pdf-geometry` with the
//! straight lines of a page of a chart. It reads the chart with PdfPig and
//! reports every segment of every stroked path of the page. The port reads
//! the chart with `lopdf` and reproduces the behaviour of PdfPig, including
//! the transformation matrix that PdfPig applies to the points of a path.
//!
//! The source is the decompiled `ChartPdfGeometry.cs` of `efbPro_Connector`
//! under `tools/work/decompiled/efbX/efbPro_Connector/`.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object};

use super::chart_pdf::{
    inherited, number, rectangle_values, resolve, resolve_dictionary, Matrix, Rect,
};

/// The largest number of segments the route reports.
pub(crate) const MAX_SEGMENTS: usize = 200_000;

/// The largest number of nested forms the route reads.
const MAX_FORM_DEPTH: usize = 16;

/// The largest number of bytes of the content of a page.
const MAX_CONTENT_BYTES: usize = 32 * 1024 * 1024;

/// The geometry of a page of a chart.
#[derive(Debug, Clone)]
pub(crate) struct Geometry {
    /// The width of the page.
    pub width: f64,
    /// The height of the page.
    pub height: f64,
    /// The straight lines of the page, in the order of the original.
    pub segments: Vec<[f64; 4]>,
}

/// The failures of the extraction of the geometry.
#[derive(Debug)]
pub(crate) enum GeometryError {
    /// The chart or the page could not be read.
    Invalid(String),
    /// The page holds more segments than the route reports.
    TooManySegments,
}

impl std::fmt::Display for GeometryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GeometryError::Invalid(detail) => write!(formatter, "{detail}"),
            GeometryError::TooManySegments => {
                write!(formatter, "The page holds too many segments.")
            }
        }
    }
}

/// A point of the user space of a page.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

/// A command of a subpath, reduced to what the geometry needs.
#[derive(Debug, Clone, Copy)]
enum Command {
    /// The command moves the pen.
    Move(Point),
    /// The command draws a straight line.
    Line { from: Point, to: Point },
    /// The command draws a curve. The geometry only reports its end point.
    Bezier { end: Point },
    /// The command closes the subpath.
    Close,
}

/// A subpath of a path.
#[derive(Debug, Default)]
struct Subpath {
    commands: Vec<Command>,
    current: Option<Point>,
}

/// A path of a page.
#[derive(Debug, Default)]
struct Path {
    subpaths: Vec<Subpath>,
    is_stroked: bool,
}

/// The state of the reader of a content stream.
struct Extractor<'a> {
    document: &'a Document,
    segments: Vec<[f64; 4]>,
    matrix: Matrix,
    matrix_stack: Vec<Matrix>,
    path: Option<Path>,
    subpath: Option<Subpath>,
}

impl<'a> Extractor<'a> {
    fn new(document: &'a Document, matrix: Matrix) -> Self {
        Self {
            document,
            segments: Vec::new(),
            matrix,
            matrix_stack: Vec::new(),
            path: None,
            subpath: None,
        }
    }

    /// Reads the operators of a content stream.
    fn process(
        &mut self,
        content: &[u8],
        resources: &Dictionary,
        depth: usize,
    ) -> Result<(), GeometryError> {
        let operations = Content::decode(content)
            .map_err(|error| GeometryError::Invalid(error.to_string()))?
            .operations;
        for operation in &operations {
            self.run(operation, resources, depth)?;
        }
        Ok(())
    }

    /// Runs one operator of a content stream.
    fn run(
        &mut self,
        operation: &Operation,
        resources: &Dictionary,
        depth: usize,
    ) -> Result<(), GeometryError> {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "q" => self.matrix_stack.push(self.matrix),
            "Q" => {
                if let Some(matrix) = self.matrix_stack.pop() {
                    self.matrix = matrix;
                }
            }
            "cm" => {
                let values = operands
                    .iter()
                    .map(number)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| GeometryError::Invalid("Invalid transform.".to_owned()))?;
                if values.len() != 6 {
                    return Err(GeometryError::Invalid("Invalid transform.".to_owned()));
                }
                self.matrix = Matrix::from_values([
                    values[0], values[1], values[2], values[3], values[4], values[5],
                ])
                .multiply(&self.matrix);
            }
            "m" => {
                let (x, y) = self.point(operands, 0)?;
                self.move_to(x, y);
            }
            "l" => {
                let (x, y) = self.point(operands, 0)?;
                self.line_to(x, y);
            }
            "c" => {
                let (x, y) = self.point(operands, 4)?;
                self.bezier_to(x, y);
            }
            "v" => {
                let (x, y) = self.point(operands, 2)?;
                self.bezier_to(x, y);
            }
            "y" => {
                let (x, y) = self.point(operands, 2)?;
                self.bezier_to(x, y);
            }
            "h" => self.close_subpath(),
            "re" => {
                let (x, y) = self.point(operands, 0)?;
                let width = operands
                    .get(2)
                    .and_then(number)
                    .ok_or_else(|| GeometryError::Invalid("Invalid rectangle.".to_owned()))?;
                let height = operands
                    .get(3)
                    .and_then(number)
                    .ok_or_else(|| GeometryError::Invalid("Invalid rectangle.".to_owned()))?;
                self.rectangle(x, y, width, height);
            }
            "S" => self.stroke_path(false)?,
            "s" => self.stroke_path(true)?,
            "f" | "F" | "f*" => self.fill_path()?,
            "B" | "B*" => self.fill_stroke_path(false)?,
            "b" | "b*" => self.fill_stroke_path(true)?,
            "n" => self.end_path()?,
            // The original keeps the paths that clip the page, so the flag of
            // the stroke stays as it is.
            "W" | "W*" => {}
            "Do" => self.invoke_xobject(operands, resources, depth)?,
            _ => {}
        }
        Ok(())
    }

    /// The transformed point of an operand.
    fn point(&self, operands: &[Object], index: usize) -> Result<(f64, f64), GeometryError> {
        let x = operands
            .get(index)
            .and_then(number)
            .ok_or_else(|| GeometryError::Invalid("Expected number.".to_owned()))?;
        let y = operands
            .get(index + 1)
            .and_then(number)
            .ok_or_else(|| GeometryError::Invalid("Expected number.".to_owned()))?;
        Ok(self.matrix.transform(x, y))
    }

    /// Starts a new subpath at the point.
    fn move_to(&mut self, x: f64, y: f64) {
        self.begin_subpath();
        let point = Point { x, y };
        if let Some(subpath) = self.subpath.as_mut() {
            subpath.commands.push(Command::Move(point));
            subpath.current = Some(point);
        }
    }

    /// Draws a straight line to the point.
    fn line_to(&mut self, x: f64, y: f64) {
        let Some(subpath) = self.subpath.as_mut() else {
            return;
        };
        let Some(from) = subpath.current else {
            return;
        };
        let to = Point { x, y };
        subpath.commands.push(Command::Line { from, to });
        subpath.current = Some(to);
    }

    /// Draws a curve that ends at the point.
    fn bezier_to(&mut self, x: f64, y: f64) {
        let Some(subpath) = self.subpath.as_mut() else {
            return;
        };
        let end = Point { x, y };
        subpath.commands.push(Command::Bezier { end });
        subpath.current = Some(end);
    }

    /// Closes the current subpath.
    fn close_subpath(&mut self) {
        let Some(mut subpath) = self.subpath.take() else {
            return;
        };
        let first = match subpath.commands.first() {
            Some(Command::Move(point)) => Some(*point),
            _ => None,
        };
        if first.is_some() {
            subpath.commands.push(Command::Close);
        }
        self.add_subpath(subpath);
    }

    /// Draws the rectangle of an operator `re`.
    ///
    /// The original turns the two opposite corners with the matrix of the page
    /// and draws the rectangle from the difference of the corners.
    fn rectangle(&mut self, x: f64, y: f64, width: f64, height: f64) {
        self.begin_subpath();
        let (left, bottom) = self.matrix.transform(x, y);
        let (right, top) = self.matrix.transform(x + width, y + height);
        let lower_left = Point { x: left, y: bottom };
        let lower_right = Point {
            x: right,
            y: bottom,
        };
        let upper_right = Point { x: right, y: top };
        let upper_left = Point { x: left, y: top };
        let mut subpath = Subpath::default();
        subpath.commands.push(Command::Move(lower_left));
        subpath.commands.push(Command::Line {
            from: lower_left,
            to: lower_right,
        });
        subpath.commands.push(Command::Line {
            from: lower_right,
            to: upper_right,
        });
        subpath.commands.push(Command::Line {
            from: upper_right,
            to: upper_left,
        });
        subpath.commands.push(Command::Close);
        subpath.current = Some(upper_left);
        self.add_subpath(subpath);
    }

    /// Starts a new subpath of the current path.
    fn begin_subpath(&mut self) {
        if self.path.is_none() {
            self.path = Some(Path::default());
        }
        if let Some(subpath) = self.subpath.take() {
            self.add_subpath(subpath);
        }
        self.subpath = Some(Subpath::default());
    }

    /// Adds the current subpath to the current path.
    fn add_subpath(&mut self, subpath: Subpath) {
        if let Some(path) = self.path.as_mut() {
            path.subpaths.push(subpath);
        }
    }

    /// Strokes the current path.
    fn stroke_path(&mut self, close: bool) -> Result<(), GeometryError> {
        if self.path.is_none() {
            return Ok(());
        }
        if let Some(path) = self.path.as_mut() {
            path.is_stroked = true;
        }
        if close {
            if let Some(subpath) = self.subpath.as_mut() {
                subpath.commands.push(Command::Close);
            }
        }
        self.close_path()
    }

    /// Fills the current path.
    fn fill_path(&mut self) -> Result<(), GeometryError> {
        if self.path.is_none() {
            return Ok(());
        }
        self.close_path()
    }

    /// Fills and strokes the current path.
    fn fill_stroke_path(&mut self, close: bool) -> Result<(), GeometryError> {
        if self.path.is_none() {
            return Ok(());
        }
        if let Some(path) = self.path.as_mut() {
            path.is_stroked = true;
        }
        if close {
            if let Some(subpath) = self.subpath.as_mut() {
                subpath.commands.push(Command::Close);
            }
        }
        self.close_path()
    }

    /// Ends the current path without painting it.
    fn end_path(&mut self) -> Result<(), GeometryError> {
        self.close_path()
    }

    /// Ends the current path and reports its segments.
    fn close_path(&mut self) -> Result<(), GeometryError> {
        if let Some(subpath) = self.subpath.take() {
            self.add_subpath(subpath);
        }
        let Some(path) = self.path.take() else {
            return Ok(());
        };
        if !path.is_stroked {
            return Ok(());
        }
        self.collect(&path)
    }

    /// Reports the segments of a stroked path.
    fn collect(&mut self, path: &Path) -> Result<(), GeometryError> {
        for subpath in &path.subpaths {
            let mut first: Option<Point> = None;
            let mut current: Option<Point> = None;
            for command in &subpath.commands {
                match *command {
                    Command::Move(point) => {
                        first = Some(point);
                        current = Some(point);
                    }
                    Command::Line { from, to } => {
                        self.add(from, to)?;
                        if first.is_none() {
                            first = Some(from);
                        }
                        current = Some(to);
                    }
                    Command::Bezier { end } => current = Some(end),
                    Command::Close => {
                        if let Some(start) = first {
                            if let Some(end) = current {
                                self.add(end, start)?;
                                // The original returns to the start of the
                                // subpath after the close.
                                current = Some(start);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Reports one segment of a path.
    fn add(&mut self, from: Point, to: Point) -> Result<(), GeometryError> {
        if self.segments.len() >= MAX_SEGMENTS {
            return Err(GeometryError::TooManySegments);
        }
        let finite = |value: f64| value.is_finite();
        if !finite(from.x) || !finite(from.y) || !finite(to.x) || !finite(to.y) {
            return Ok(());
        }
        if (from.x - to.x).abs() + (from.y - to.y).abs() < 0.01 {
            return Ok(());
        }
        self.segments.push([from.x, from.y, to.x, to.y]);
        Ok(())
    }

    /// Reads the form of an operator `Do`.
    fn invoke_xobject(
        &mut self,
        operands: &[Object],
        resources: &Dictionary,
        depth: usize,
    ) -> Result<(), GeometryError> {
        let Some(name) = operands.first().and_then(|operand| operand.as_name().ok()) else {
            return Ok(());
        };
        let Some(objects) = resources
            .get(b"XObject")
            .ok()
            .and_then(|entry| resolve_dictionary(self.document, entry))
        else {
            return Err(GeometryError::Invalid(
                "No XObject with the name of the chart.".to_owned(),
            ));
        };
        let Some(entry) = objects.get(name).ok() else {
            return Err(GeometryError::Invalid(
                "No XObject with the name of the chart.".to_owned(),
            ));
        };
        let Some(object_id) = entry.as_reference().ok() else {
            return Err(GeometryError::Invalid(
                "No XObject with the name of the chart.".to_owned(),
            ));
        };
        let Ok(Object::Stream(stream)) = self.document.get_object(object_id) else {
            return Err(GeometryError::Invalid(
                "No XObject with the name of the chart.".to_owned(),
            ));
        };
        let subtype = stream
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|value| value.as_name().ok());
        if subtype != Some(b"Form") {
            // The original does not draw the images of the chart.
            return Ok(());
        }
        if depth >= MAX_FORM_DEPTH {
            return Err(GeometryError::Invalid(
                "Nested form limit exceeded.".to_owned(),
            ));
        }
        let content = stream
            .decompressed_content()
            .map_err(|error| GeometryError::Invalid(error.to_string()))?;
        let form_resources = stream
            .dict
            .get(b"Resources")
            .ok()
            .and_then(|entry| resolve_dictionary(self.document, entry))
            .cloned()
            .unwrap_or_else(|| resources.clone());
        let matrix = stream
            .dict
            .get(b"Matrix")
            .ok()
            .and_then(|entry| resolve(self.document, entry))
            .and_then(|entry| entry.as_array().ok())
            .and_then(|array| {
                let values = array.iter().map(number).collect::<Option<Vec<_>>>()?;
                if values.len() == 6 {
                    Some(Matrix::from_values([
                        values[0], values[1], values[2], values[3], values[4], values[5],
                    ]))
                } else {
                    None
                }
            })
            .unwrap_or_else(Matrix::identity);
        let outer = self.matrix;
        self.matrix = matrix.multiply(&outer);
        let result = self.process(&content, &form_resources, depth + 1);
        self.matrix = outer;
        result
    }
}

/// The geometry of a page of a chart.
pub(crate) fn extract(pdf: &[u8], page_number: u32) -> Result<Geometry, GeometryError> {
    let document = Document::load_mem(pdf)
        .map_err(|error| GeometryError::Invalid(format!("The chart is not a PDF: {error}")))?;
    let pages = document.get_pages();
    let Some(page_id) = pages.get(&page_number).copied() else {
        return Err(GeometryError::Invalid(format!(
            "The chart has no page {page_number}."
        )));
    };
    let page = document
        .get_dictionary(page_id)
        .map_err(|error| GeometryError::Invalid(error.to_string()))?;

    let media = media_box(&document, page);
    let crop = crop_box(&document, page, media);
    let rotation = rotation(&document, page)?;
    let initial = initial_matrix(media, crop, rotation);
    let media = media.transform(&initial);
    let crop = crop.transform(&initial);
    let area = media.intersect(&crop).unwrap_or(crop);
    let width = area.width();
    let height = area.height();

    let resources = page
        .get(b"Resources")
        .ok()
        .and_then(|entry| resolve_dictionary(&document, entry))
        .cloned()
        .unwrap_or_default();
    let content = document
        .get_page_content_with_limit(page_id, MAX_CONTENT_BYTES)
        .map_err(|error| GeometryError::Invalid(error.to_string()))?;

    let mut extractor = Extractor::new(&document, initial);
    extractor.process(&content, &resources, 0)?;
    Ok(Geometry {
        width,
        height,
        segments: extractor.segments,
    })
}

/// The media box of the page, or the letter of the original.
fn media_box(document: &Document, page: &Dictionary) -> Rect {
    inherited(document, page, b"MediaBox")
        .and_then(|entry| resolve(document, entry))
        .and_then(rectangle_values)
        .map(Rect::from_values)
        .unwrap_or(Rect::from_values([0.0, 0.0, 612.0, 792.0]))
}

/// The crop box of the page, or the media box.
fn crop_box(document: &Document, page: &Dictionary, media: Rect) -> Rect {
    inherited(document, page, b"CropBox")
        .and_then(|entry| resolve(document, entry))
        .and_then(rectangle_values)
        .map(Rect::from_values)
        .unwrap_or(media)
}

/// The rotation of the page in degrees.
///
/// The original only knows the four turns of a quarter and gives up on every
/// other turn.
fn rotation(document: &Document, page: &Dictionary) -> Result<i32, GeometryError> {
    let value = inherited(document, page, b"Rotate")
        .and_then(|entry| resolve(document, entry))
        .and_then(number)
        .map(|value| value as i32)
        .unwrap_or(0);
    let value = if value < 0 { 360 + value } else { value } % 360;
    if !matches!(value, 0 | 90 | 180 | 270) {
        return Err(GeometryError::Invalid(format!(
            "The page turns by {value} degrees."
        )));
    }
    Ok(value)
}

/// The matrix that the page starts with.
///
/// The original moves the origin of the page to the lower left corner of the
/// box of the page and turns the page when it asks for a rotation.
fn initial_matrix(media: Rect, crop: Rect, rotation: i32) -> Matrix {
    let area = media.intersect(&crop).unwrap_or(crop);
    if rotation == 0 && area.left == 0.0 && area.bottom == 0.0 {
        return Matrix::identity();
    }
    let (x, y) = match rotation {
        90 => (0.0, area.width()),
        180 => (area.width(), area.height()),
        270 => (area.height(), 0.0),
        _ => (0.0, 0.0),
    };
    Matrix::translate(-area.left, -area.bottom)
        .multiply(&Matrix::rotation(-(rotation as f64)).multiply(&Matrix::translate(x, y)))
}

#[cfg(test)]
mod tests {
    use super::{extract, GeometryError};

    /// Builds a chart with one page that holds the given content.
    fn chart(content: &str) -> Vec<u8> {
        use lopdf::{Dictionary, Document, Object, Stream};

        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let page_id = document.new_object_id();
        let content_id = document.new_object_id();

        let mut page = Dictionary::new();
        page.set(b"Type", Object::Name(b"Page".to_vec()));
        page.set(b"Parent", Object::Reference(pages_id));
        page.set(
            b"MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(200),
                Object::Integer(100),
            ]),
        );
        page.set(b"Resources", Object::Dictionary(Dictionary::new()));
        page.set(b"Contents", Object::Reference(content_id));
        document.objects.insert(page_id, Object::Dictionary(page));

        let mut pages = Dictionary::new();
        pages.set(b"Type", Object::Name(b"Pages".to_vec()));
        pages.set(b"Kids", Object::Array(vec![Object::Reference(page_id)]));
        pages.set(b"Count", Object::Integer(1));
        document.objects.insert(pages_id, Object::Dictionary(pages));

        let mut catalog = Dictionary::new();
        catalog.set(b"Type", Object::Name(b"Catalog".to_vec()));
        catalog.set(b"Pages", Object::Reference(pages_id));
        let catalog_id = document.add_object(catalog);

        document.objects.insert(
            content_id,
            Object::Stream(Stream::new(Dictionary::new(), content.as_bytes().to_vec())),
        );
        document.trailer.set(b"Root", Object::Reference(catalog_id));

        let mut pdf = Vec::new();
        document
            .save_to(&mut pdf)
            .expect("write the chart of the test");
        pdf
    }

    #[test]
    fn reports_the_stroked_lines_of_the_page() {
        let pdf = chart("1 w 10 20 m 110 20 l S");
        let geometry = extract(&pdf, 1).expect("the geometry of the page");
        assert_eq!(geometry.width, 200.0);
        assert_eq!(geometry.height, 100.0);
        assert_eq!(geometry.segments, vec![[10.0, 20.0, 110.0, 20.0]]);
    }

    #[test]
    fn leaves_the_filled_paths_alone() {
        let pdf = chart("10 20 m 110 20 l f");
        let geometry = extract(&pdf, 1).expect("the geometry of the page");
        assert!(geometry.segments.is_empty());
    }

    #[test]
    fn applies_the_transformation_matrix_to_the_points() {
        let pdf = chart("2 0 0 2 5 5 cm 10 20 m 110 20 l S");
        let geometry = extract(&pdf, 1).expect("the geometry of the page");
        assert_eq!(geometry.segments, vec![[25.0, 45.0, 225.0, 45.0]]);
    }

    #[test]
    fn reports_the_edges_of_a_rectangle() {
        let pdf = chart("10 20 50 30 re S");
        let geometry = extract(&pdf, 1).expect("the geometry of the page");
        assert_eq!(
            geometry.segments,
            vec![
                [10.0, 20.0, 60.0, 20.0],
                [60.0, 20.0, 60.0, 50.0],
                [60.0, 50.0, 10.0, 50.0],
                [10.0, 50.0, 10.0, 20.0],
            ]
        );
    }

    #[test]
    fn closes_the_subpaths_that_end_with_a_line() {
        let pdf = chart("10 20 m 110 20 l h S");
        let geometry = extract(&pdf, 1).expect("the geometry of the page");
        assert_eq!(
            geometry.segments,
            vec![[10.0, 20.0, 110.0, 20.0], [110.0, 20.0, 10.0, 20.0]]
        );
    }

    #[test]
    fn refuses_a_page_that_the_chart_does_not_have() {
        let pdf = chart("10 20 m 110 20 l S");
        let error = extract(&pdf, 2).expect_err("the missing page");
        assert!(matches!(error, GeometryError::Invalid(_)));
    }
}
