//! Recognize Safari's native beforeunload sheet, never a web page's controls.

use tokio::sync::oneshot;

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

/// Keep the original native handles on one thread. A dropped close signal
/// means a dead worker, which cannot identify when a sheet appeared.
#[derive(Default)]
pub(super) struct Recovery(std::sync::Mutex<Option<oneshot::Sender<oneshot::Sender<()>>>>);

impl Recovery {
    pub(super) async fn track<W: 'static, S: 'static>(
        &self,
        find: impl FnOnce() -> Option<W> + Send + 'static,
        snapshot: fn(&W) -> Option<S>,
        press: fn(&W, &S),
    ) -> Option<oneshot::Sender<()>> {
        let (found, ready) = oneshot::channel();
        let (end, ended) = oneshot::channel();
        let (retry, next) = oneshot::channel::<oneshot::Sender<()>>();
        std::thread::Builder::new()
            .spawn(move || {
                let Some(window) = find() else { return };
                if found.send(()).is_err() || ended.blocking_recv().is_err() {
                    return;
                }
                if let Some(sheet) = snapshot(&window)
                    && let Ok(done) = next.blocking_recv()
                {
                    press(&window, &sheet);
                    let _ = done.send(());
                }
            })
            .ok()?;
        ready.await.ok()?;
        *self.0.lock().expect("Safari lock") = Some(retry);
        Some(end)
    }

    pub(super) async fn retry(&self) {
        let prior = self.0.lock().expect("Safari lock").take();
        if let Some(retry) = prior {
            let (done, finished) = oneshot::channel();
            if retry.send(done).is_ok() {
                let _ = finished.await;
            }
        }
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

    #[tokio::test]
    async fn only_a_confirmed_close_can_leave_a_sheet_to_retry() {
        let recovery = Recovery::default();
        for (closed, present) in [(false, true), (true, false), (true, true)] {
            let (notify, pressed) = std::sync::mpsc::channel();
            let end = recovery
                .track(
                    move || Some((notify, present)),
                    |(_, present)| present.then_some(7),
                    |(notify, _), sheet| notify.send(*sheet).unwrap(),
                )
                .await
                .unwrap();
            if closed {
                end.send(()).unwrap();
            } else {
                drop(end);
            }
            recovery.retry().await;
            recovery.retry().await;
            assert_eq!(pressed.try_recv().ok(), (closed && present).then_some(7));
            assert!(pressed.try_recv().is_err());
        }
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
