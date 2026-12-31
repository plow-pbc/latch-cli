//! Select the session's native viewport for hit testing.

pub(super) fn viewport<T>(area: &T, parent: impl FnOnce(&T) -> Option<(T, String)>) -> Option<T> {
    // The reader returns viewport coordinates. AXWebArea spans the document
    // and moves with scrolling, while its AXScrollArea stays on screen.
    let (view, role) = parent(area)?;
    (role == "AXScrollArea").then_some(view)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_scroll_area_supplies_the_visible_frame() {
        let document = (-200, -1800, 1600, 4000);
        let visible = (100, 200, 800, 600);
        for (parent, expected) in [
            (Some((visible, "AXScrollArea".into())), Some(visible)),
            (None, None),
            (Some((visible, "AXWindow".into())), None),
        ] {
            assert_eq!(super::viewport(&document, |_| parent), expected);
        }
    }
}
