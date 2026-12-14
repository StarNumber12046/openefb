//! The parts of the PDF handling that the charts of the connector share.
//!
//! The original connector reads the geometry of the charts with PdfPig and
//! writes the night theme of the charts with PdfSharp. The port uses the
//! pure-Rust `lopdf` crate for both, and this module holds the parts that the
//! two routes share.

use lopdf::{Dictionary, Document, Object};

/// A transformation matrix of a PDF.
///
/// The matrix uses the row-vector convention of the PDF: a point is a row
/// vector that is multiplied with the matrix on the right. The six numbers
/// are the operands of the operator `cm`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Matrix {
    /// The first number of the matrix.
    pub a: f64,
    /// The second number of the matrix.
    pub b: f64,
    /// The third number of the matrix.
    pub c: f64,
    /// The fourth number of the matrix.
    pub d: f64,
    /// The fifth number of the matrix.
    pub e: f64,
    /// The sixth number of the matrix.
    pub f: f64,
}

impl Matrix {
    /// The matrix that leaves every point where it is.
    pub fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    /// The matrix of the six numbers of an operator `cm`.
    pub fn from_values(values: [f64; 6]) -> Self {
        Self {
            a: values[0],
            b: values[1],
            c: values[2],
            d: values[3],
            e: values[4],
            f: values[5],
        }
    }

    /// The six numbers of the matrix.
    #[cfg(test)]
    pub fn to_values(self) -> [f64; 6] {
        [self.a, self.b, self.c, self.d, self.e, self.f]
    }

    /// The matrix that moves a point by `x` and `y`.
    pub fn translate(x: f64, y: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: x,
            f: y,
        }
    }

    /// The matrix that turns a point `degrees` counter-clockwise.
    ///
    /// The quadrants are exact, like the matrix of the original.
    pub fn rotation(degrees: f64) -> Self {
        let mut quadrant = degrees % 360.0;
        if quadrant < 0.0 {
            quadrant += 360.0;
        }
        let (cosine, sine) = if quadrant == 0.0 || quadrant == 360.0 {
            (1.0, 0.0)
        } else if quadrant == 90.0 {
            (0.0, 1.0)
        } else if quadrant == 180.0 {
            (-1.0, 0.0)
        } else if quadrant == 270.0 {
            (0.0, -1.0)
        } else {
            let radians = degrees.to_radians();
            (radians.cos(), radians.sin())
        };
        Self {
            a: cosine,
            b: sine,
            c: -sine,
            d: cosine,
            e: 0.0,
            f: 0.0,
        }
    }

    /// The product of the matrix with `other`.
    ///
    /// The product is the matrix that maps a point the way `other` maps it and
    /// then the way the matrix maps it.
    pub fn multiply(&self, other: &Matrix) -> Matrix {
        Matrix {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.e * other.a + self.f * other.c + other.e,
            f: self.e * other.b + self.f * other.d + other.f,
        }
    }

    /// The point that the matrix maps.
    pub fn transform(&self, x: f64, y: f64) -> (f64, f64) {
        (
            x * self.a + y * self.c + self.e,
            x * self.b + y * self.d + self.f,
        )
    }

    /// The determinant of the linear part of the matrix.
    pub fn determinant(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
}

/// A rectangle of the user space of a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    /// The left edge of the rectangle.
    pub left: f64,
    /// The bottom edge of the rectangle.
    pub bottom: f64,
    /// The right edge of the rectangle.
    pub right: f64,
    /// The top edge of the rectangle.
    pub top: f64,
}

impl Rect {
    /// The rectangle of the four numbers of a media or crop box.
    pub fn from_values(values: [f64; 4]) -> Self {
        let [x1, y1, x2, y2] = values;
        Self {
            left: x1.min(x2),
            bottom: y1.min(y2),
            right: x1.max(x2),
            top: y1.max(y2),
        }
    }

    /// The width of the rectangle.
    pub fn width(&self) -> f64 {
        self.right - self.left
    }

    /// The height of the rectangle.
    pub fn height(&self) -> f64 {
        self.top - self.bottom
    }

    /// The part that the rectangle shares with `other`.
    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        let left = self.left.max(other.left);
        let bottom = self.bottom.max(other.bottom);
        let right = self.right.min(other.right);
        let top = self.top.min(other.top);
        if left > right || top < bottom {
            return None;
        }
        Some(Rect {
            left,
            bottom,
            right,
            top,
        })
    }

    /// The rectangle that the matrix maps, normalised like the original.
    pub fn transform(&self, matrix: &Matrix) -> Rect {
        let corners = [
            matrix.transform(self.left, self.bottom),
            matrix.transform(self.right, self.bottom),
            matrix.transform(self.right, self.top),
            matrix.transform(self.left, self.top),
        ];
        let mut left = f64::INFINITY;
        let mut right = f64::NEG_INFINITY;
        let mut bottom = f64::INFINITY;
        let mut top = f64::NEG_INFINITY;
        for (x, y) in corners {
            left = left.min(x);
            right = right.max(x);
            bottom = bottom.min(y);
            top = top.max(y);
        }
        Rect {
            left,
            bottom,
            right,
            top,
        }
    }
}

/// Resolves a reference in the document.
pub(crate) fn resolve<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Object> {
    match object {
        Object::Reference(id) => document.get_object(*id).ok(),
        other => Some(other),
    }
}

/// The dictionary of an object, resolving a reference.
pub(crate) fn resolve_dictionary<'a>(
    document: &'a Document,
    object: &'a Object,
) -> Option<&'a Dictionary> {
    resolve(document, object).and_then(|object| object.as_dict().ok())
}

/// The number of an object.
pub(crate) fn number(object: &Object) -> Option<f64> {
    match object {
        Object::Integer(value) => Some(*value as f64),
        Object::Real(value) => Some(*value),
        _ => None,
    }
}

/// The four numbers of an array.
pub(crate) fn rectangle_values(object: &Object) -> Option<[f64; 4]> {
    let array = object.as_array().ok()?;
    if array.len() != 4 {
        return None;
    }
    let mut values = [0.0; 4];
    for (index, item) in array.iter().enumerate() {
        values[index] = number(item)?;
    }
    Some(values)
}

/// The value of a key of the page or of one of its parents.
pub(crate) fn inherited<'a>(
    document: &'a Document,
    page: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Object> {
    let mut current = page;
    for _ in 0..32 {
        if let Ok(value) = current.get(key) {
            return Some(value);
        }
        let parent = current.get(b"Parent").ok()?.as_reference().ok()?;
        current = document.get_dictionary(parent).ok()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{Matrix, Rect};

    #[test]
    fn multiplies_the_matrices_like_the_original() {
        let current = Matrix::from_values([2.0, 0.0, 0.0, 2.0, 10.0, 20.0]);
        let added = Matrix::from_values([0.0, 1.0, -1.0, 0.0, 5.0, 5.0]);
        let combined = added.multiply(&current);
        assert_eq!(combined.to_values(), [0.0, 2.0, -2.0, 0.0, 20.0, 30.0]);
        let (x, y) = combined.transform(1.0, 1.0);
        assert_eq!((x, y), (18.0, 32.0));
    }

    #[test]
    fn turns_the_quadrants_exactly() {
        let matrix = Matrix::rotation(90.0);
        assert_eq!(matrix.to_values(), [0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
        let (x, y) = matrix.transform(1.0, 0.0);
        assert_eq!((x, y), (0.0, 1.0));
    }

    #[test]
    fn intersects_the_rectangles_of_the_pages() {
        let media = Rect::from_values([0.0, 0.0, 612.0, 792.0]);
        let crop = Rect::from_values([10.0, 20.0, 500.0, 700.0]);
        let shared = media.intersect(&crop).expect("the shared area");
        assert_eq!(shared.width(), 490.0);
        assert_eq!(shared.height(), 680.0);
        assert!(Rect::from_values([0.0, 0.0, 1.0, 1.0])
            .intersect(&Rect::from_values([2.0, 2.0, 3.0, 3.0]))
            .is_none());
    }
}
