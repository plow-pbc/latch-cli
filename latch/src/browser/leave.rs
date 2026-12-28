//! Recognize Safari's native beforeunload sheet, never a web page's controls.

use tokio::sync::oneshot;

pub(super) fn leave_button(title: &str, buttons: &[String]) -> Option<usize> {
    if title != "Are you sure you want to leave this page?"
        || buttons.len() != 2
        || !buttons.iter().any(|label| label == "Stay on Page")
    {
        return None;
    }
    buttons.iter().position(|label| label == "Leave Page")
}

/// Only one Safari session holds the host's lease. Its native window
/// belongs to the tracking thread until the lease ends. Retry at most once,
/// only if a sheet was present then and is still attached at the next open.
#[derive(Default)]
pub(super) struct Recovery(std::sync::Mutex<Option<oneshot::Sender<oneshot::Sender<()>>>>);

impl Recovery {
    pub(super) async fn track<W, S>(
        &self,
        find: impl FnOnce() -> Option<W> + Send + 'static,
    ) -> Option<oneshot::Sender<()>>
    where
        W: FnOnce() -> Option<S>,
        S: FnOnce(),
    {
        let (found, ready) = oneshot::channel();
        let (end, ended) = oneshot::channel();
        let (retry, next) = oneshot::channel::<oneshot::Sender<()>>();
        std::thread::Builder::new()
            .spawn(move || {
                let Some(window) = find() else { return };
                if found.send(()).is_err() || ended.blocking_recv().is_err() {
                    return;
                }
                if let Some(sheet) = window()
                    && let Ok(done) = next.blocking_recv()
                {
                    sheet();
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

    #[tokio::test]
    async fn the_next_open_retries_only_a_sheet_present_at_close() {
        let recovery = Recovery::default();
        for present in [false, true] {
            let (notify, mut pressed) = oneshot::channel();
            let end = recovery
                .track(move || {
                    Some(move || {
                        present.then_some(move || {
                            notify.send(()).unwrap();
                        })
                    })
                })
                .await
                .unwrap();
            assert!(pressed.try_recv().is_err());
            end.send(()).unwrap();
            recovery.retry().await;
            assert_eq!(pressed.await.is_ok(), present);
            recovery.retry().await;
        }
    }

    #[test]
    fn only_the_leave_page_sheet_names_a_button_to_press() {
        let title = "Are you sure you want to leave this page?";
        let buttons = ["Stay on Page".into(), "Leave Page".into()];
        assert_eq!(leave_button(title, &buttons), Some(1));
        assert_eq!(leave_button("Discard changes?", &buttons), None);
        assert_eq!(
            leave_button(title, &["Leave Page".into(), "Cancel".into()]),
            None
        );
        assert_eq!(leave_button(title, &buttons[..1]), None);
    }
}
