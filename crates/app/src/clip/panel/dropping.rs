//! What letting go of a dragged card on the panel does: merge it into the card under the
//! pointer, or split one file or picture out of its bundle. Ported from Tinycast EdgeDrop
//! (owner's own project): `core.go` (`trackDrag`, `handleInternalDrop`).

/// Within this many logical pixels of the screen edge, a dragged part is taken out of its
/// bundle, whatever is under it.
pub(super) const SPLIT_ZONE: f32 = 100.;

/// A point of the panel.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spot {
    /// Logical pixels from the screen edge the panel sticks to.
    pub(super) from_edge: f32,
    /// The card there.
    pub(super) card: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LetGo {
    /// The drag changes nothing.
    Keep,
    /// The part becomes a card of its own.
    Split,
    /// The whole card goes into this one.
    Merge(String),
}

/// Letting go at `spot` of card `source`, or of one part of it (`part`).
pub(super) fn decide(source: &str, part: bool, spot: &Spot) -> LetGo {
    if part && spot.from_edge <= SPLIT_ZONE {
        return LetGo::Split;
    }
    match &spot.card {
        Some(card) if card != source => LetGo::Merge(card.clone()),
        // Back on its own card.
        Some(_) => LetGo::Keep,
        // Empty space of the panel: a part comes out there too.
        None if part => LetGo::Split,
        None => LetGo::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(from_edge: f32, card: Option<&str>) -> Spot {
        Spot { from_edge, card: card.map(str::to_owned) }
    }

    #[test]
    fn a_card_on_another_card_merges() {
        assert_eq!(decide("a", false, &at(200., Some("b"))), LetGo::Merge("b".into()));
        assert_eq!(decide("a", false, &at(20., Some("b"))), LetGo::Merge("b".into()), "no split zone for a whole card");
        assert_eq!(decide("a", false, &at(200., Some("a"))), LetGo::Keep);
        assert_eq!(decide("a", false, &at(200., None)), LetGo::Keep);
    }

    #[test]
    fn a_part_splits_at_the_edge_or_in_empty_space() {
        assert_eq!(decide("a", true, &at(SPLIT_ZONE, Some("a"))), LetGo::Split);
        assert_eq!(decide("a", true, &at(40., Some("b"))), LetGo::Split);
        assert_eq!(decide("a", true, &at(200., None)), LetGo::Split);
        assert_eq!(decide("a", true, &at(200., Some("a"))), LetGo::Keep);
        // On another card EdgeDrop merges the whole bundle the part came from.
        assert_eq!(decide("a", true, &at(200., Some("b"))), LetGo::Merge("b".into()));
    }
}
