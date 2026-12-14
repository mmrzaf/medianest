//! Where the cards of Home go. A trip is a large tile two cells wide and two
//! tall, a day out a wide one, every other moment a small one, so the size of
//! a card says how much it mattered. Cards are packed into a grid of equal
//! cells, each in the first free place from the top, and the grid has two to
//! four columns by the room there is.
//!
//! Layout is pure computation from the window's width. That is what lets the
//! page know, from the scroll offset alone, which cards are on screen and
//! which pictures to ask for, without building anything to find out.

use iced::Rectangle;

use crate::card::GAP;

/// Widest the river grows; wider windows get margins instead.
pub const MAX_WIDTH: f32 = 1180.0;
/// The line a year's number takes.
pub const YEAR_HEIGHT: f32 = 28.0;
/// Between a year's number and its cards.
pub const YEAR_GAP: f32 = 12.0;
/// Between the cover and the first year, and between years.
pub const SECTION_GAP: f32 = 32.0;
/// A cell is this much as tall as it is wide.
const CELL_RATIO: f32 = 0.7;

/// How large a card is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// A trip: two cells wide and two tall.
    Large,
    /// A day out: two wide, one tall.
    Wide,
    /// Any other moment.
    Small,
}

impl Size {
    /// Cells wide and tall.
    #[must_use]
    pub const fn span(self) -> (usize, usize) {
        match self {
            Self::Large => (2, 2),
            Self::Wide => (2, 1),
            Self::Small => (1, 1),
        }
    }
}

/// How many columns a river `width` wide has.
#[must_use]
pub fn columns(width: f32) -> usize {
    if width >= 760.0 {
        4
    } else if width >= 520.0 {
        3
    } else {
        2
    }
}

/// Places cards of the given `(width, height)` in cells in a grid `columns`
/// wide, each in the first free spot from the top, and returns their
/// `(column, row)`.
#[must_use]
pub fn pack(spans: &[(usize, usize)], columns: usize) -> Vec<(usize, usize)> {
    let mut taken: Vec<Vec<bool>> = Vec::new();
    // Rows above this one are full, so no card can land in them: searching
    // from here finds the same first free spot without rescanning a year's
    // worth of finished rows for every card.
    let mut open = 0;
    spans
        .iter()
        .map(|&(width, height)| {
            let width = width.clamp(1, columns);
            while taken.get(open).is_some_and(|line| line.iter().all(|&c| c)) {
                open += 1;
            }
            let mut row = open;
            loop {
                while taken.len() < row + height {
                    taken.push(vec![false; columns]);
                }
                let free = (0..=columns - width).find(|&column| {
                    (row..row + height).all(|r| (column..column + width).all(|c| !taken[r][c]))
                });
                if let Some(column) = free {
                    for line in &mut taken[row..row + height] {
                        line[column..column + width].fill(true);
                    }
                    return (column, row);
                }
                row += 1;
            }
        })
        .collect()
}

/// One card's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// Its index among all the cards.
    pub index: usize,
    /// Relative to the top left of its year's cards.
    pub area: Rectangle,
}

/// The cards of one year.
#[derive(Clone, Debug, PartialEq)]
pub struct Year {
    pub year: i32,
    /// The indices of its cards.
    pub cards: std::ops::Range<usize>,
    /// Where its number is, from the top of the river.
    pub top: f32,
    /// How tall its cards are together.
    pub body: f32,
    pub cells: Vec<Cell>,
}

impl Year {
    /// Where its cards start, from the top of the river.
    #[must_use]
    pub fn cards_top(&self) -> f32 {
        self.top + YEAR_HEIGHT + YEAR_GAP
    }
}

/// Every card's place, for a river of a given width.
#[derive(Clone, Debug, PartialEq)]
pub struct River {
    pub width: f32,
    pub years: Vec<Year>,
    /// Below the last year, from the top of the river.
    pub height: f32,
}

/// Lays out cards, newest year first as given, below `start`: the room the
/// cover takes.
#[must_use]
pub fn lay_out(cards: &[(i32, Size)], width: f32, start: f32) -> River {
    let columns = columns(width);
    #[allow(clippy::cast_precision_loss)]
    let gaps = (columns - 1) as f32 * GAP;
    #[allow(clippy::cast_precision_loss)]
    let cell_width = ((width - gaps) / columns as f32).floor();
    let cell_height = (cell_width * CELL_RATIO).round();
    let mut years = Vec::new();
    let mut top = start;
    let mut first = 0;
    while first < cards.len() {
        let year = cards[first].0;
        let end = first
            + cards[first..]
                .iter()
                .take_while(|card| card.0 == year)
                .count();
        let spans: Vec<(usize, usize)> =
            cards[first..end].iter().map(|card| card.1.span()).collect();
        let places = pack(&spans, columns);
        let rows = places
            .iter()
            .zip(&spans)
            .map(|(place, span)| place.1 + span.1)
            .max()
            .unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let body = rows as f32 * (cell_height + GAP) - GAP;
        let cells = places
            .iter()
            .zip(&spans)
            .enumerate()
            .map(|(offset, (place, span))| {
                #[allow(clippy::cast_precision_loss)]
                let (column, row, across, down) =
                    (place.0 as f32, place.1 as f32, span.0 as f32, span.1 as f32);
                Cell {
                    index: first + offset,
                    area: Rectangle {
                        x: column * (cell_width + GAP),
                        y: row * (cell_height + GAP),
                        width: across * cell_width + (across - 1.0) * GAP,
                        height: down * cell_height + (down - 1.0) * GAP,
                    },
                }
            })
            .collect();
        years.push(Year {
            year,
            cards: first..end,
            top,
            body,
            cells,
        });
        top += YEAR_HEIGHT + YEAR_GAP + body + SECTION_GAP;
        first = end;
    }
    River {
        width,
        years,
        height: (top - SECTION_GAP).max(start),
    }
}

impl River {
    /// Where card `index` lies, from the top of the river.
    #[must_use]
    pub fn area_of(&self, index: usize) -> Option<Rectangle> {
        let year = self.years.iter().find(|year| year.cards.contains(&index))?;
        let cell = year.cells.iter().find(|cell| cell.index == index)?;
        Some(Rectangle {
            y: year.cards_top() + cell.area.y,
            ..cell.area
        })
    }

    /// The first card, reading down, that reaches below `top`: the one a
    /// reader scrolled to `top` is looking at.
    #[must_use]
    pub fn first_below(&self, top: f32) -> Option<(usize, Rectangle)> {
        self.years
            .iter()
            .flat_map(|year| year.cells.iter().map(move |cell| (year, cell)))
            .map(|(year, cell)| {
                (
                    cell.index,
                    Rectangle {
                        y: year.cards_top() + cell.area.y,
                        ..cell.area
                    },
                )
            })
            .filter(|(_, area)| area.y + area.height > top)
            .min_by(|a, b| a.1.y.total_cmp(&b.1.y).then(a.1.x.total_cmp(&b.1.x)))
    }

    /// The cards that meet the span `from..to` of the river, those in view
    /// first and then by nearness to it, as `(index, area)`.
    #[must_use]
    pub fn meeting(&self, view: (f32, f32), reach: f32) -> Vec<(usize, Rectangle)> {
        let (from, to) = view;
        let middle = (from + to) / 2.0;
        let mut found: Vec<(f32, usize, Rectangle)> = Vec::new();
        for year in &self.years {
            let base = year.cards_top();
            if base > to + reach || base + year.body < from - reach {
                continue;
            }
            for cell in &year.cells {
                let area = Rectangle {
                    y: base + cell.area.y,
                    ..cell.area
                };
                if area.y > to + reach || area.y + area.height < from - reach {
                    continue;
                }
                let seen = area.y < to && area.y + area.height > from;
                let distance = (area.y + area.height / 2.0 - middle).abs();
                // Seen cards sort before every unseen one.
                found.push((
                    if seen {
                        distance
                    } else {
                        distance + self.height
                    },
                    cell.index,
                    area,
                ));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found
            .into_iter()
            .map(|(_, index, area)| (index, area))
            .collect()
    }
}

/// Where the arrow keys lead from one card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
    Above,
    Below,
}

impl River {
    /// The card an arrow key moves to from card `from`, among the first
    /// `count` cards: the neighbour in reading order for left and right, and
    /// for up and down the nearest card in the row above or below, the one
    /// whose centre is closest across.
    #[must_use]
    pub fn step(&self, from: usize, step: Step, count: usize) -> Option<usize> {
        match step {
            Step::Previous => from.checked_sub(1),
            Step::Next => Some(from + 1).filter(|next| *next < count),
            Step::Above | Step::Below => {
                let here = self.area_of(from)?;
                let centre = here.x + here.width / 2.0;
                let below = step == Step::Below;
                // Neighbours across a row are a few cards away at most.
                (from.saturating_sub(24)..(from + 24).min(count))
                    .filter_map(|index| Some((index, self.area_of(index)?)))
                    .filter(|(_, area)| {
                        if below {
                            area.y >= here.y + here.height - 0.5
                        } else {
                            area.y + area.height <= here.y + 0.5
                        }
                    })
                    // The nearest row first, then the nearest across.
                    .min_by(|(_, a), (_, b)| {
                        let row = |area: &Rectangle| {
                            if below {
                                area.y - here.y
                            } else {
                                here.y - area.y
                            }
                        };
                        let across = |area: &Rectangle| (area.x + area.width / 2.0 - centre).abs();
                        row(a)
                            .total_cmp(&row(b))
                            .then(across(a).total_cmp(&across(b)))
                    })
                    .map(|(index, _)| index)
            }
        }
    }
}

/// The top of the river's view after bringing `area` into it, `margin` from
/// the edge, or `None` when it is in view already.
#[must_use]
pub fn reveal(area: Rectangle, top: f32, screen: f32, margin: f32) -> Option<f32> {
    if area.y < top + margin {
        Some((area.y - margin).max(0.0))
    } else if area.y + area.height > top + screen - margin {
        Some(area.y + area.height - screen + margin)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_take_the_first_free_place_from_the_top() {
        // A trip, a day out, then small ones, in four columns.
        let spans = [(2, 2), (2, 1), (1, 1), (1, 1), (1, 1)];
        assert_eq!(pack(&spans, 4), [(0, 0), (2, 0), (2, 1), (3, 1), (0, 2)]);
    }

    #[test]
    fn a_card_never_wider_than_the_grid_is_narrowed() {
        assert_eq!(pack(&[(2, 1), (2, 1)], 1), [(0, 0), (0, 1)]);
    }

    #[test]
    fn the_columns_follow_the_room() {
        assert_eq!(columns(1180.0), 4);
        assert_eq!(columns(640.0), 3);
        assert_eq!(columns(360.0), 2);
    }

    #[test]
    fn years_stack_under_the_cover_and_hold_every_card_inside_the_width() {
        let cards = [
            (2024, Size::Large),
            (2024, Size::Small),
            (2024, Size::Small),
            (2023, Size::Wide),
        ];
        let river = lay_out(&cards, 1000.0, 380.0);
        assert_eq!(river.years.len(), 2);
        assert_eq!(river.years[0].top, 380.0);
        assert!(river.years[1].top > river.years[0].cards_top() + river.years[0].body);
        for year in &river.years {
            for cell in &year.cells {
                assert!(cell.area.x + cell.area.width <= 1000.0 + 0.01);
                assert!(cell.area.y + cell.area.height <= year.body + 0.01);
            }
        }
        let wide = river.years[1].cells[0].area;
        let small = river.years[0].cells[1].area;
        assert!((wide.width - (2.0 * small.width + GAP)).abs() < 0.01);
        assert!(river.height >= river.years[1].cards_top() + river.years[1].body);
    }

    #[test]
    fn the_card_at_an_offset_is_found_again_after_cards_arrive_above_it() {
        let before: Vec<_> = (0..30).map(|_| (2024, Size::Small)).collect();
        let river = lay_out(&before, 1000.0, 380.0);
        let top = river.area_of(14).expect("it is laid out").y + 10.0;
        // Cards 12 to 15 are one row; the first of a row is the anchor.
        let (index, area) = river.first_below(top).expect("a card is there");
        assert_eq!(index, 12);

        // A new year of cards comes in above: card 12 is now card 22.
        let mut after: Vec<_> = (0..10).map(|_| (2025, Size::Large)).collect();
        after.extend(before);
        let moved = lay_out(&after, 1000.0, 380.0);
        let now = moved.area_of(22).expect("it is still laid out");
        assert!(now.y > area.y, "the content moved down");
        assert_eq!(
            moved.first_below(now.y + 10.0).map(|found| found.0),
            Some(22)
        );
    }

    #[test]
    fn the_cards_in_view_come_first_then_the_nearest() {
        let cards: Vec<_> = (0..40).map(|_| (2024, Size::Small)).collect();
        let river = lay_out(&cards, 1000.0, 0.0);
        let found = river.meeting((0.0, 300.0), 300.0);
        let first_unseen = found
            .iter()
            .position(|(_, area)| area.y + river.years[0].cards_top() >= 300.0)
            .expect("some are only near");
        assert!(
            found[..first_unseen]
                .iter()
                .all(|(_, area)| river.years[0].cards_top() + area.y < 300.0)
        );
        assert!(found.len() < cards.len(), "far cards are left out");
        assert!(!found.is_empty());
    }

    /// The first version, which searched from the top for every card.
    fn pack_from_the_top(spans: &[(usize, usize)], columns: usize) -> Vec<(usize, usize)> {
        let mut taken: Vec<Vec<bool>> = Vec::new();
        spans
            .iter()
            .map(|&(width, height)| {
                let width = width.clamp(1, columns);
                let mut row = 0;
                loop {
                    while taken.len() < row + height {
                        taken.push(vec![false; columns]);
                    }
                    let free = (0..=columns - width).find(|&column| {
                        (row..row + height).all(|r| (column..column + width).all(|c| !taken[r][c]))
                    });
                    if let Some(column) = free {
                        for line in &mut taken[row..row + height] {
                            line[column..column + width].fill(true);
                        }
                        return (column, row);
                    }
                    row += 1;
                }
            })
            .collect()
    }

    #[test]
    fn packing_from_the_first_open_row_places_cards_exactly_as_searching_from_the_top() {
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for columns in 2..=4 {
            let spans: Vec<(usize, usize)> = (0..3_000)
                .map(|_| match next() % 10 {
                    0 => (2, 2),
                    1 | 2 => (2, 1),
                    _ => (1, 1),
                })
                .collect();
            assert_eq!(pack(&spans, columns), pack_from_the_top(&spans, columns));
        }
    }

    #[test]
    fn arrow_keys_move_between_neighbours_across_rows() {
        // Four columns: a large card, then smalls beside and under it.
        let cards = [
            (2024, Size::Large),
            (2024, Size::Small),
            (2024, Size::Small),
            (2024, Size::Small),
            (2024, Size::Small),
            (2024, Size::Small),
        ];
        let river = lay_out(&cards, 1000.0, 400.0);
        let count = cards.len();
        assert_eq!(river.step(0, Step::Previous, count), None);
        assert_eq!(river.step(0, Step::Next, count), Some(1));
        assert_eq!(river.step(5, Step::Next, count), None);
        // Below the first small card is the one in the row under it.
        let below = river.step(1, Step::Below, count).expect("a card below");
        assert!(river.area_of(below).unwrap().y > river.area_of(1).unwrap().y);
        assert_eq!(river.step(below, Step::Above, count), Some(1));
        assert_eq!(river.step(1, Step::Above, count), None);
    }

    #[test]
    fn a_card_out_of_view_is_brought_in_and_one_in_view_is_left_alone() {
        let area = |y| Rectangle::new(iced::Point::new(0.0, y), iced::Size::new(100.0, 200.0));
        assert_eq!(reveal(area(300.0), 0.0, 800.0, 16.0), None);
        assert_eq!(reveal(area(1000.0), 0.0, 800.0, 16.0), Some(416.0));
        assert_eq!(reveal(area(100.0), 500.0, 800.0, 16.0), Some(84.0));
        assert_eq!(reveal(area(5.0), 500.0, 800.0, 16.0), Some(0.0));
    }
}
