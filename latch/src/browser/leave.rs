//! Recognize Safari's native beforeunload sheet, never a web page's controls.

pub(super) struct SessionTab<T>(Option<T>);

impl<T: PartialEq> SessionTab<T> {
    pub(super) fn bind(tab: T, current: Option<T>) -> Option<Self> {
        (current.as_ref() == Some(&tab)).then_some(Self(Some(tab)))
    }

    pub(super) fn handoff(&mut self) {
        self.0 = None;
    }

    pub(super) fn close_target(&self, current: Option<T>) -> Option<&T> {
        self.0.as_ref().filter(|tab| Some(*tab) == current.as_ref())
    }
}

pub(super) fn leave_button<'a, T>(title: &str, buttons: &'a [(String, T)]) -> Option<&'a T> {
    let [(a, first), (b, second)] = buttons else {
        return None;
    };
    if title != "Are you sure you want to leave this page?" {
        return None;
    }
    match (a.as_str(), b.as_str()) {
        ("Leave Page", "Stay on Page") => Some(first),
        ("Stay on Page", "Leave Page") => Some(second),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_requires_the_original_tab() {
        assert!(SessionTab::bind(1, Some(2)).is_none());
        let mut tab = SessionTab::bind(1, Some(1)).unwrap();
        assert_eq!(tab.close_target(Some(1)), Some(&1));
        assert_eq!(tab.close_target(Some(2)), None);
        assert_eq!(tab.close_target(None), None);
        tab.handoff();
        assert_eq!(tab.close_target(Some(1)), None);
    }

    #[test]
    fn only_the_leave_page_sheet_names_a_button_to_press() {
        let title = "Are you sure you want to leave this page?";
        let mut buttons = [("Stay on Page".into(), 0), ("Leave Page".into(), 1)];
        assert_eq!(leave_button(title, &buttons), Some(&1));
        buttons.reverse();
        assert_eq!(leave_button(title, &buttons), Some(&1));
        assert_eq!(leave_button("Discard changes?", &buttons), None);
        buttons[1].0 = "Cancel".into();
        assert_eq!(leave_button(title, &buttons), None);
        assert_eq!(leave_button(title, &buttons[..1]), None);
    }
}
