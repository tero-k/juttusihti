//! One story of the relationship map: which of its cards fit, how tall it is, and how it is drawn.

use std::ops::Range;

use iced::Size;

use crate::style::SPACE;

/// Every part has a fixed height, so that a row's place on the page is known without drawing it.
pub const CARD: Size = Size::new(236.0, 92.0);
/// The line after a card, with its text.
pub const LINE_WIDTH: f32 = 96.0;
/// Between two lines of cards.
pub const CARD_GAP: f32 = SPACE[2];
const HEADING: f32 = 30.0;
/// A related story, or another link, under the cards.
pub const TEXT_LINE: f32 = 26.0;
/// Why two articles are linked.
pub const REASON: f32 = 140.0;
/// Above and below a row's content, and the rule between rows.
const EDGES: f32 = 2.0 * SPACE[2] + 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Card(usize),
    /// This many cards are folded away.
    More(usize),
}

/// How many cards, each with its line, fit beside each other: at least 1.
pub fn fit(width: f32) -> usize {
    ((width / (CARD.width + LINE_WIDTH)) as usize).max(1)
}

/// The cards of a folded row: the first, and as many of the last as fit.
pub fn fold(cards: usize, fit: usize) -> Vec<Slot> {
    let room = fit.max(2);
    if cards <= room {
        return (0..cards).map(Slot::Card).collect();
    }
    let last = room - 2;
    let mut slots = vec![Slot::Card(0), Slot::More(cards - 1 - last)];
    slots.extend((cards - last..cards).map(Slot::Card));
    slots
}

/// What a row shows, as far as its height goes.
#[derive(Debug, Clone, Copy)]
pub struct RowShape {
    pub cards: usize,
    pub open: bool,
    pub text_lines: usize,
    pub reason: bool,
}

pub fn height(shape: &RowShape, width: f32) -> f32 {
    let fit = fit(width);
    let slots = if shape.open { shape.cards } else { shape.cards.min(fit.max(2)) };
    let lines = slots.div_ceil(fit) as f32;
    let cards = lines * CARD.height + (lines - 1.0).max(0.0) * CARD_GAP;
    let reason = if shape.reason { REASON } else { 0.0 };
    EDGES + HEADING + cards + shape.text_lines as f32 * TEXT_LINE + reason
}

/// The rows that meet `view` pixels from `top` on, with one more on each side.
pub fn visible(heights: &[f32], top: f32, view: f32) -> Range<usize> {
    let (mut start, mut end, mut y) = (heights.len(), 0, 0.0);
    for (i, h) in heights.iter().enumerate() {
        if y + h > top {
            start = start.min(i);
            if y >= top + view {
                break;
            }
        }
        end = i + 1;
        y += h;
    }
    start.saturating_sub(1)..(end + 1).min(heights.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_cards_fit_with_their_lines() {
        assert_eq!([1000.0, 663.0, 236.0, 0.0].map(fit), [3, 1, 1, 1]);
    }

    #[test]
    fn long_stories_fold_in_the_middle() {
        use Slot::{Card, More};
        assert_eq!(fold(3, 3), [Card(0), Card(1), Card(2)]);
        assert_eq!(fold(14, 4), [Card(0), More(11), Card(12), Card(13)]);
        assert_eq!(fold(5, 2), [Card(0), More(4)]);
        assert_eq!(fold(5, 1), [Card(0), More(4)]);
        assert_eq!(fold(1, 1), [Card(0)]);
        assert_eq!(fold(2, 1), [Card(0), Card(1)]);
    }

    #[test]
    fn a_rows_height_follows_what_it_shows() {
        let shape = RowShape { cards: 7, open: false, text_lines: 0, reason: false };
        let folded = height(&shape, 1000.0);
        assert_eq!(height(&RowShape { cards: 2, ..shape }, 1000.0), folded, "one line of cards either way");
        let open = height(&RowShape { open: true, ..shape }, 1000.0);
        assert_eq!(open - folded, 2.0 * (CARD.height + CARD_GAP));
        assert_eq!(height(&RowShape { text_lines: 2, ..shape }, 1000.0) - folded, 2.0 * TEXT_LINE);
        assert_eq!(height(&RowShape { reason: true, ..shape }, 1000.0) - folded, REASON);
        assert_eq!(height(&shape, 100.0) - folded, CARD.height + CARD_GAP, "too narrow for two: they wrap");
    }

    #[test]
    fn only_rows_in_sight_are_built() {
        let rows = [100.0; 50];
        assert_eq!(visible(&rows, 1000.0, 300.0), 9..14);
        assert_eq!(visible(&rows, 0.0, 300.0), 0..4);
        assert_eq!(visible(&[], 0.0, 300.0), 0..0);
        let past = visible(&rows, 9_000.0, 300.0);
        assert!(past.end == 50 && past.start < 50, "{past:?}");
    }
}
