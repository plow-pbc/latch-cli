//! Recognize Safari's native beforeunload sheet, never a web page's controls.

pub(super) fn owned_tab<T: PartialEq>(original: Option<&T>, current: Option<T>) -> Option<&T> {
    original.filter(|tab| Some(*tab) == current.as_ref())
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
        assert_eq!(owned_tab(Some(&1), Some(1)), Some(&1));
        assert_eq!(owned_tab(Some(&1), Some(2)), None);
        assert_eq!(owned_tab(Some(&1), None), None);
        assert_eq!(owned_tab(None, Some(1)), None);
        assert_eq!(owned_tab::<i32>(None, None), None);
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
