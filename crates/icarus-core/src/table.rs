//! Looking a value up in a table the way an engine computer does: where an operating point sits between an axis's
//! breakpoints (which two it is between and how far along), and the value there by linear interpolation, along one axis
//! (a curve) or two (a map). The place on the axes is given by itself too, with each cell's weight: a histogram of a
//! drive on a map's own axes (`icarus-obd`'s `drivelog::onmap`) needs the cell in use, not the value. Only numbers are
//! worked on here: nothing is read from an image (`Definition::map` in `def` does that) or from a vehicle. Not
//! `icarus-obd`'s `lookup`, which is the look-up links for a trouble code.

use std::fmt;

/// What a lookup does past an axis's first or last breakpoint: hold the value at that end, or carry the last segment's
/// slope on. Engine computer families differ in this, and a definition file does not say, so `Definition::ends` carries
/// it. `Clamp` is the default, and it is an assumption: until a family's behavior is known from its own code or its
/// maker's documentation, a value looked up past an end is not known to be what that engine computer uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ends {
    #[default]
    Clamp,
    Extrapolate,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TableError {
    /// An axis with no breakpoint.
    NoBreakpoints,
    /// The breakpoint at this position is not a number.
    NotANumber(usize),
    /// The breakpoint at this position goes against the axis's direction (an axis rises or falls, never both).
    OutOfOrder(usize),
    /// The values are not one per pair of breakpoints: (rows, columns) wanted, (rows, columns) given (the columns of the
    /// first row that differs).
    Shape {
        wanted: (usize, usize),
        given: (usize, usize),
    },
}

impl fmt::Display for TableError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            TableError::NoBreakpoints => f.write_str("an axis has no breakpoints"),
            TableError::NotANumber(i) => write!(f, "breakpoint {i} (from 0) is not a number"),
            TableError::OutOfOrder(i) => write!(
                f,
                "breakpoint {i} (from 0) is out of order: an axis rises or falls, never both"
            ),
            TableError::Shape { wanted, given } => write!(
                f,
                "the axes are for {} rows of {} values; there are {} rows of {}",
                wanted.0, wanted.1, given.0, given.1
            ),
        }
    }
}

impl std::error::Error for TableError {}

/// An axis's breakpoints, checked once: one or more, all numbers, rising or falling (a breakpoint may repeat).
#[derive(Clone, Debug, PartialEq)]
pub struct Breakpoints {
    at: Vec<f64>,
    falling: bool,
}

/// Which part of an axis a point is on: before its first breakpoint, between its first and last (either included), or
/// after its last. On a falling axis "before" is above the first breakpoint's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    Within,
    After,
}

/// Where a point sits on an axis: between breakpoints `lo` and `hi` (their positions, `hi` the next after `lo`; both 0
/// on an axis of one breakpoint), `frac` of the way from `lo` to `hi`. `frac` is 0 to 1 within the axis; past an end it
/// is held at 0 or 1 with `Ends::Clamp`, and under 0 or over 1 with `Ends::Extrapolate`. `side` says whether the point
/// was past an end, whatever was done about it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub lo: usize,
    pub hi: usize,
    pub frac: f64,
    pub side: Side,
}

impl Place {
    /// The two breakpoints in use and the weight of each (they add up to 1).
    pub fn weights(&self) -> [(usize, f64); 2] {
        [(self.lo, 1.0 - self.frac), (self.hi, self.frac)]
    }

    /// The breakpoint the point is nearest to: the cell of a map a reading belongs to. Exactly halfway goes to the
    /// later one.
    pub fn nearest(&self) -> usize {
        if self.frac < 0.5 {
            self.lo
        } else {
            self.hi
        }
    }

    /// The last breakpoint at or before the point: the band the point is in, when each breakpoint is the start of a
    /// band that runs to the next.
    pub fn from(&self) -> usize {
        if self.frac >= 1.0 {
            self.hi
        } else {
            self.lo
        }
    }
}

impl Breakpoints {
    pub fn new(at: Vec<f64>) -> Result<Breakpoints, TableError> {
        if at.is_empty() {
            return Err(TableError::NoBreakpoints);
        }
        if let Some(i) = at.iter().position(|v| !v.is_finite()) {
            return Err(TableError::NotANumber(i));
        }
        // the first two that differ give the direction; every later pair keeps it or repeats
        let falling = at
            .windows(2)
            .find(|w| w[0] != w[1])
            .is_some_and(|w| w[1] < w[0]);
        let against = |w: &[f64]| if falling { w[1] > w[0] } else { w[1] < w[0] };
        if let Some(i) = at.windows(2).position(against) {
            return Err(TableError::OutOfOrder(i + 1));
        }
        Ok(Breakpoints { at, falling })
    }

    /// The breakpoints, in the axis's order.
    pub fn values(&self) -> &[f64] {
        &self.at
    }

    /// How many breakpoints: never 0.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.at.len()
    }

    /// Where `v` sits on the axis; None when `v` is not a number.
    ///
    /// A point exactly on a breakpoint is at that breakpoint (`frac` 0 from it, or 1 on the last). Where a breakpoint
    /// repeats (a step), a point on it is at the later of the two, and a point just before it is on the way to the
    /// earlier. An axis of one breakpoint holds its value everywhere, and so does an end whose last two breakpoints
    /// repeat: there is no slope there to carry on, whatever `ends` asks. Breakpoints as far apart as numbers go are
    /// worked on at half size, so their distance is still a number; a point carried so far past an end that its
    /// share is no longer one has no place (None).
    pub fn place(&self, v: f64, ends: Ends) -> Option<Place> {
        if !v.is_finite() {
            return None;
        }
        // a falling axis is a rising one with every sign turned
        let key = |x: f64| if self.falling { -x } else { x };
        let n = self.at.len();
        let k = key(v);
        let side = if k < key(self.at[0]) {
            Side::Before
        } else if k > key(self.at[n - 1]) {
            Side::After
        } else {
            Side::Within
        };
        if n == 1 {
            return Some(Place {
                lo: 0,
                hi: 0,
                frac: 0.0,
                side,
            });
        }
        // the last breakpoint at or before the point, the axis's last one left out (it ends a segment, it starts none)
        let lo = self.at[..n - 1]
            .partition_point(|x| key(*x) <= k)
            .saturating_sub(1);
        let hi = lo + 1;
        let (a, b) = (key(self.at[lo]), key(self.at[hi]));
        let along = if b > a && (b - a).is_finite() {
            (k - a) / (b - a)
        } else if b > a {
            (k / 2.0 - a / 2.0) / (b / 2.0 - a / 2.0)
        } else if k >= b {
            1.0
        } else {
            0.0
        };
        let frac = match (side, ends) {
            (Side::Before, Ends::Clamp) => 0.0,
            (Side::After, Ends::Clamp) => 1.0,
            _ => along,
        };
        frac.is_finite().then_some(Place { lo, hi, frac, side })
    }
}

/// The place of an operating point on a map: its place on each axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InUse {
    /// Across the top (columns).
    pub x: Place,
    /// Down the side (rows).
    pub y: Place,
}

impl InUse {
    /// The four cells around the point as (row, column, weight); the weights add up to 1. On a curve, or on a
    /// breakpoint, some of them are the same cell or weigh nothing.
    pub fn corners(&self) -> [(usize, usize, f64); 4] {
        let ([x0, x1], [y0, y1]) = (self.x.weights(), self.y.weights());
        [
            (y0.0, x0.0, y0.1 * x0.1),
            (y0.0, x1.0, y0.1 * x1.1),
            (y1.0, x0.0, y1.1 * x0.1),
            (y1.0, x1.0, y1.1 * x1.1),
        ]
    }

    /// The cell the point is nearest to, as (row, column).
    pub fn nearest(&self) -> (usize, usize) {
        (self.y.nearest(), self.x.nearest())
    }

    /// Whether the point is past an end of either axis.
    pub fn outside(&self) -> bool {
        self.x.side != Side::Within || self.y.side != Side::Within
    }
}

/// A table's numbers: the breakpoints across (`x`, columns) and down (`y`, rows), and a value for each pair. A curve is
/// a map of one row.
#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    x: Breakpoints,
    y: Breakpoints,
    z: Vec<Vec<f64>>,
}

impl Map {
    /// `z` is rows x columns: one row per `y` breakpoint, one value in it per `x` breakpoint.
    pub fn new(x: Breakpoints, y: Breakpoints, z: Vec<Vec<f64>>) -> Result<Map, TableError> {
        let wanted = (y.len(), x.len());
        let odd = z.iter().map(Vec::len).find(|n| *n != wanted.1);
        if z.len() != wanted.0 || odd.is_some() {
            return Err(TableError::Shape {
                wanted,
                given: (z.len(), odd.unwrap_or(wanted.1)),
            });
        }
        Ok(Map { x, y, z })
    }

    /// A curve: one value per breakpoint of `x`. Its other axis is one breakpoint, so any `y` reads the same.
    pub fn curve(x: Breakpoints, z: Vec<f64>) -> Result<Map, TableError> {
        Map::new(
            x,
            Breakpoints {
                at: vec![0.0],
                falling: false,
            },
            vec![z],
        )
    }

    pub fn x(&self) -> &Breakpoints {
        &self.x
    }

    /// The stored value of the cell at `row`, `column` (from 0); panics past the table, as indexing does.
    pub fn value(&self, row: usize, column: usize) -> f64 {
        self.z[row][column]
    }

    pub fn y(&self) -> &Breakpoints {
        &self.y
    }

    /// Which cells are in use at (`x`, `y`) and how much each weighs; None when either is not a number.
    pub fn in_use(&self, x: f64, y: f64, ends: Ends) -> Option<InUse> {
        Some(InUse {
            x: self.x.place(x, ends)?,
            y: self.y.place(y, ends)?,
        })
    }

    /// The value at (`x`, `y`): linear between the breakpoints on each axis; None when either is not a number.
    pub fn at(&self, x: f64, y: f64, ends: Ends) -> Option<f64> {
        let cells = self.in_use(x, y, ends)?.corners();
        // a cell that weighs nothing is left out rather than multiplied by 0: its value may not be a number
        Some(
            cells
                .iter()
                .filter(|c| c.2 != 0.0)
                .map(|(r, c, w)| w * self.z[*r][*c])
                .sum(),
        )
    }

    /// A curve's value at `v`, along whichever of its axes has more than one breakpoint (a curve may be stored as one
    /// row or as one column). On a map with two axes: along its first row.
    pub fn along(&self, v: f64, ends: Ends) -> Option<f64> {
        if self.x.len() == 1 && self.y.len() > 1 {
            self.at(self.x.at[0], v, ends)
        } else {
            self.at(v, self.y.at[0], ends)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(v: &[f64]) -> Breakpoints {
        Breakpoints::new(v.to_vec()).unwrap()
    }

    /// Every number here is made up and worked out by hand.
    #[test]
    fn a_curve_is_linear_between_its_breakpoints() {
        let c = Map::curve(axis(&[1000.0, 2000.0, 4000.0]), vec![10.0, 20.0, 60.0]).unwrap();
        // a quarter of the way from 1000 to 2000: 10 + 0.25 x 10
        assert_eq!(c.along(1250.0, Ends::Clamp), Some(12.5));
        // halfway from 2000 to 4000: 20 + 0.5 x 40
        assert_eq!(c.along(3000.0, Ends::Clamp), Some(40.0));
        // on a breakpoint: its own value, and no share of a neighbor's
        for (x, z) in [(1000.0, 10.0), (2000.0, 20.0), (4000.0, 60.0)] {
            assert_eq!(c.along(x, Ends::Clamp), Some(z), "at {x}");
        }
        let p = c.x().place(2000.0, Ends::Clamp).unwrap();
        assert_eq!((p.lo, p.hi, p.frac, p.side), (1, 2, 0.0, Side::Within));
        let p = c.x().place(4000.0, Ends::Clamp).unwrap();
        assert_eq!((p.lo, p.hi, p.frac, p.side), (1, 2, 1.0, Side::Within));
        assert_eq!(p.weights(), [(1, 0.0), (2, 1.0)]);
        assert_eq!(
            c.along(f64::NAN, Ends::Clamp),
            None,
            "not a number: no value"
        );
        assert_eq!(c.along(f64::INFINITY, Ends::Extrapolate), None);
    }

    #[test]
    fn a_map_is_linear_on_both_axes() {
        // columns at 1000 and 3000 rpm, rows at 20 and 60 % load
        let m = Map::new(
            axis(&[1000.0, 3000.0]),
            axis(&[20.0, 60.0]),
            vec![vec![10.0, 20.0], vec![30.0, 80.0]],
        )
        .unwrap();
        // a quarter along x, halfway down y: the top row gives 12.5, the bottom 42.5, halfway between is 27.5
        assert_eq!(m.at(1500.0, 40.0, Ends::Clamp), Some(27.5));
        let u = m.in_use(1500.0, 40.0, Ends::Clamp).unwrap();
        assert_eq!(
            u.corners(),
            [(0, 0, 0.375), (0, 1, 0.125), (1, 0, 0.375), (1, 1, 0.125)]
        );
        assert_eq!(u.corners().iter().map(|c| c.2).sum::<f64>(), 1.0);
        assert_eq!(u.nearest(), (1, 0), "halfway down goes to the later row");
        assert!(!u.outside());
        // on a corner: that cell alone
        assert_eq!(m.at(3000.0, 60.0, Ends::Clamp), Some(80.0));
        assert_eq!(
            m.in_use(3000.0, 60.0, Ends::Clamp).unwrap().nearest(),
            (1, 1)
        );
        // along an edge: 20 % load, three quarters along x
        assert_eq!(m.at(2500.0, 20.0, Ends::Clamp), Some(17.5));
        assert_eq!(m.at(1500.0, f64::NAN, Ends::Clamp), None);
    }

    #[test]
    fn past_an_end_the_value_is_held_or_the_slope_carried_on() {
        let c = Map::curve(axis(&[1000.0, 2000.0, 4000.0]), vec![10.0, 20.0, 60.0]).unwrap();
        assert_eq!(Ends::default(), Ends::Clamp);
        // held
        assert_eq!(c.along(500.0, Ends::Clamp), Some(10.0));
        assert_eq!(c.along(5000.0, Ends::Clamp), Some(60.0));
        // carried on: 10 per 1000 below (10 - 5), 40 per 2000 above (60 + 20)
        assert_eq!(c.along(500.0, Ends::Extrapolate), Some(5.0));
        assert_eq!(c.along(5000.0, Ends::Extrapolate), Some(80.0));
        // either way the place says the point was past the end
        let below = c.x().place(500.0, Ends::Clamp).unwrap();
        assert_eq!(
            (below.lo, below.hi, below.frac, below.side),
            (0, 1, 0.0, Side::Before)
        );
        let above = c.x().place(5000.0, Ends::Extrapolate).unwrap();
        assert_eq!(
            (above.lo, above.hi, above.frac, above.side),
            (1, 2, 1.5, Side::After)
        );
        assert_eq!((below.nearest(), above.nearest()), (0, 2));
        assert_eq!((below.from(), above.from()), (0, 2));
        // the two ends agree within the axis, its ends included
        for x in [1000.0, 1700.0, 4000.0] {
            assert_eq!(c.along(x, Ends::Clamp), c.along(x, Ends::Extrapolate));
        }
        // a map past a corner: held on both axes, or carried on along both
        let m = Map::new(
            axis(&[0.0, 10.0]),
            axis(&[0.0, 10.0]),
            vec![vec![0.0, 10.0], vec![20.0, 30.0]],
        )
        .unwrap();
        assert_eq!(m.at(20.0, 20.0, Ends::Clamp), Some(30.0));
        // z = x + 2y on this map: 20 + 40
        assert_eq!(m.at(20.0, 20.0, Ends::Extrapolate), Some(60.0));
        assert!(m.in_use(20.0, 5.0, Ends::Clamp).unwrap().outside());
    }

    #[test]
    fn one_breakpoint_holds_its_value_everywhere() {
        let c = Map::curve(axis(&[50.0]), vec![7.0]).unwrap();
        for (x, side) in [
            (0.0, Side::Before),
            (50.0, Side::Within),
            (90.0, Side::After),
        ] {
            for ends in [Ends::Clamp, Ends::Extrapolate] {
                assert_eq!(c.along(x, ends), Some(7.0));
                let p = c.x().place(x, ends).unwrap();
                assert_eq!((p.lo, p.hi, p.frac, p.side), (0, 0, 0.0, side));
                assert_eq!((p.nearest(), p.from()), (0, 0));
            }
        }
    }

    #[test]
    fn a_falling_axis_reads_as_a_rising_one_turned_around() {
        let down = Map::curve(axis(&[4000.0, 2000.0, 1000.0]), vec![60.0, 20.0, 10.0]).unwrap();
        let up = Map::curve(axis(&[1000.0, 2000.0, 4000.0]), vec![10.0, 20.0, 60.0]).unwrap();
        for x in [500.0, 1000.0, 1250.0, 2000.0, 3000.0, 4000.0, 5000.0] {
            for ends in [Ends::Clamp, Ends::Extrapolate] {
                assert_eq!(down.along(x, ends), up.along(x, ends), "at {x}, {ends:?}");
            }
        }
        // 3000 is halfway between the first two; 5000 is before the first, 500 after the last
        let p = down.x().place(3000.0, Ends::Clamp).unwrap();
        assert_eq!((p.lo, p.hi, p.frac, p.side), (0, 1, 0.5, Side::Within));
        assert_eq!(
            down.x().place(5000.0, Ends::Clamp).unwrap().side,
            Side::Before
        );
        assert_eq!(
            down.x().place(500.0, Ends::Clamp).unwrap().side,
            Side::After
        );
        assert_eq!(down.x().place(1000.0, Ends::Clamp).unwrap().nearest(), 2);
    }

    #[test]
    fn a_repeated_breakpoint_is_a_step() {
        // 10 up to 2000, then 50 from 2000 on
        let c = Map::curve(
            axis(&[1000.0, 2000.0, 2000.0, 3000.0]),
            vec![10.0, 10.0, 50.0, 70.0],
        )
        .unwrap();
        assert_eq!(c.along(1500.0, Ends::Clamp), Some(10.0));
        assert_eq!(
            c.along(2000.0, Ends::Clamp),
            Some(50.0),
            "on the step: the later value"
        );
        assert_eq!(c.along(2500.0, Ends::Clamp), Some(60.0));
        assert_eq!(c.x().place(1900.0, Ends::Clamp).unwrap().nearest(), 1);
        assert_eq!(c.x().place(2000.0, Ends::Clamp).unwrap().nearest(), 2);
        // repeated at the ends: nothing to divide by, and no slope to carry on
        let e = Map::curve(axis(&[0.0, 0.0, 10.0, 10.0]), vec![1.0, 2.0, 4.0, 8.0]).unwrap();
        assert_eq!(e.along(0.0, Ends::Clamp), Some(2.0));
        assert_eq!(e.along(5.0, Ends::Clamp), Some(3.0));
        assert_eq!(e.along(10.0, Ends::Clamp), Some(8.0));
        for ends in [Ends::Clamp, Ends::Extrapolate] {
            assert_eq!(e.along(-5.0, ends), Some(1.0));
            assert_eq!(e.along(15.0, ends), Some(8.0));
        }
        // every breakpoint the same
        let flat = Map::curve(axis(&[5.0, 5.0]), vec![1.0, 2.0]).unwrap();
        assert_eq!(flat.along(4.0, Ends::Extrapolate), Some(1.0));
        assert_eq!(flat.along(5.0, Ends::Extrapolate), Some(2.0));
        assert_eq!(flat.along(6.0, Ends::Extrapolate), Some(2.0));
    }

    #[test]
    fn a_curve_reads_the_same_stored_as_a_row_or_as_a_column() {
        let across = Map::curve(axis(&[1000.0, 3000.0]), vec![10.0, 30.0]).unwrap();
        let down = Map::new(
            axis(&[0.0]),
            axis(&[1000.0, 3000.0]),
            vec![vec![10.0], vec![30.0]],
        )
        .unwrap();
        for v in [500.0, 1000.0, 1500.0, 3000.0, 4000.0] {
            for ends in [Ends::Clamp, Ends::Extrapolate] {
                assert_eq!(across.along(v, ends), down.along(v, ends), "at {v}");
            }
        }
        assert_eq!(down.along(1500.0, Ends::Clamp), Some(15.0));
        assert_eq!(down.along(4000.0, Ends::Extrapolate), Some(40.0));
    }

    #[test]
    fn breakpoints_as_far_apart_as_numbers_go_still_give_a_place() {
        let wide = axis(&[-1e308, 1e308]);
        let p = wide.place(0.0, Ends::Clamp).unwrap();
        assert_eq!((p.lo, p.hi, p.frac, p.side), (0, 1, 0.5, Side::Within));
        assert_eq!(wide.place(1e308, Ends::Clamp).unwrap().frac, 1.0);
        assert_eq!(wide.place(-1e308, Ends::Extrapolate).unwrap().frac, 0.0);
        assert_eq!(wide.place(5e307, Ends::Clamp).unwrap().frac, 0.75);
        let c = Map::curve(wide, vec![10.0, 20.0]).unwrap();
        assert_eq!(c.along(0.0, Ends::Clamp), Some(15.0));
        // falling, the same
        let p = axis(&[1e308, -1e308]).place(5e307, Ends::Clamp).unwrap();
        assert_eq!((p.lo, p.hi, p.frac), (0, 1, 0.25));
        // carried on past an end until the share is no number: no place, and no value made of infinities
        let fine = Map::curve(axis(&[0.0, 1e-300]), vec![1.0, 2.0]).unwrap();
        assert_eq!(fine.x().place(1e300, Ends::Extrapolate), None);
        assert_eq!(fine.along(1e300, Ends::Extrapolate), None);
        assert_eq!(fine.along(1e300, Ends::Clamp), Some(2.0));
    }

    #[test]
    fn a_cell_that_weighs_nothing_is_not_read() {
        let c = Map::curve(axis(&[0.0, 10.0]), vec![5.0, f64::NAN]).unwrap();
        assert_eq!(c.along(0.0, Ends::Clamp), Some(5.0));
        assert!(c.along(5.0, Ends::Clamp).unwrap().is_nan());
    }

    #[test]
    fn axes_and_shapes_that_cannot_be_looked_up_on_are_refused() {
        assert_eq!(Breakpoints::new(vec![]), Err(TableError::NoBreakpoints));
        assert_eq!(
            Breakpoints::new(vec![0.0, f64::NAN]),
            Err(TableError::NotANumber(1))
        );
        assert_eq!(
            Breakpoints::new(vec![0.0, 10.0, 5.0]),
            Err(TableError::OutOfOrder(2))
        );
        assert_eq!(
            Breakpoints::new(vec![5.0, 5.0, 3.0, 4.0]),
            Err(TableError::OutOfOrder(3))
        );
        assert_eq!(axis(&[5.0, 5.0, 3.0]).values(), &[5.0, 5.0, 3.0]);
        assert_eq!(
            Map::new(
                axis(&[0.0, 1.0]),
                axis(&[0.0, 1.0]),
                vec![vec![1.0, 2.0], vec![3.0]]
            ),
            Err(TableError::Shape {
                wanted: (2, 2),
                given: (2, 1)
            })
        );
        assert_eq!(
            Map::curve(axis(&[0.0, 1.0]), vec![1.0])
                .unwrap_err()
                .to_string(),
            "the axes are for 1 rows of 2 values; there are 1 rows of 1"
        );
    }
}
