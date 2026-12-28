//! Map the session's web area to the native frame used for hit testing.

pub(super) fn frame<T, F>(
    area: &T,
    parent: impl FnOnce(&T) -> Option<(T, String)>,
    bounds: impl FnOnce(&T) -> Option<F>,
) -> Option<F> {
    // The reader returns viewport coordinates. AXWebArea spans the document
    // and moves with scrolling, while its AXScrollArea stays on screen.
    let (view, role) = parent(area)?;
    if role != "AXScrollArea" {
        return None;
    }
    bounds(&view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scrolled_wide_document_uses_the_visible_frame() {
        let document = (-200, -1800, 1600, 4000);
        let viewport = (100, 200, 800, 600);
        let parent = |_: &_| Some((viewport, "AXScrollArea".into()));
        assert_eq!(frame(&document, parent, |r| Some(*r)), Some(viewport));
    }

    #[test]
    fn a_missing_or_unexpected_parent_cannot_supply_a_frame() {
        for parent in [None, Some((2, "AXWindow".into()))] {
            assert_eq!(frame(&1, |_| parent, |r| Some(*r)), None);
        }
    }
}
