//! Native dialogs can wait indefinitely for the user. Never wait on the event loop.
use eframe::egui::Context;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub enum Request {
    Choose,
    Open(PathBuf),
    Save,
    Close,
}

pub enum Next {
    Stay,
    Open(PathBuf),
    Close,
}

pub struct Decision {
    pub save_as: Option<PathBuf>,
    pub next: Next,
}

fn save_path(name: String) -> Option<PathBuf> {
    let mut path = FileDialog::new()
        .set_file_name(name)
        .add_filter("PDF", &["pdf"])
        .save_file()?;
    if !path
        .extension()
        .unwrap_or_default()
        .eq_ignore_ascii_case("pdf")
    {
        path.as_mut_os_string().push(".pdf");
        if path.exists()
            && MessageDialog::new()
                .set_title("Заменить файл?")
                .set_description(path.to_string_lossy())
                .set_buttons(MessageButtons::YesNo)
                .show()
                != MessageDialogResult::Yes
        {
            return None;
        }
    }
    Some(path)
}

pub fn ask(request: Request, dirty: bool, name: Option<String>) -> Option<Decision> {
    let next = match request {
        Request::Choose => Next::Open(
            FileDialog::new()
                .set_title("Лист — открыть документ")
                .add_filter(
                    "Документы",
                    &["md", "markdown", "pdf", "doc", "docx", "txt"],
                )
                .pick_file()?,
        ),
        Request::Open(path) => Next::Open(path),
        Request::Close => Next::Close,
        Request::Save => Next::Stay,
    };
    let save = if matches!(next, Next::Stay) {
        true
    } else if dirty {
        match MessageDialog::new()
            .set_title("Несохранённые пометки")
            .set_description("Сохранить изменения в PDF?")
            .set_buttons(MessageButtons::YesNoCancel)
            .show()
        {
            MessageDialogResult::Yes => true,
            MessageDialogResult::No => false,
            _ => return None,
        }
    } else {
        false
    };
    let save_as = if save { Some(save_path(name?)?) } else { None };
    Some(Decision { save_as, next })
}

#[derive(Default)]
pub struct Dialog {
    pending: Option<Receiver<Option<Decision>>>,
}

impl Dialog {
    pub fn active(&self) -> bool {
        self.pending.is_some()
    }

    pub fn start(
        &mut self,
        ctx: &Context,
        ask: impl FnOnce() -> Option<Decision> + Send + 'static,
    ) {
        if self.active() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(ask))
                .ok()
                .flatten();
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self) -> Option<Decision> {
        let result = match self.pending.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => None,
            Ok(result) => result,
        };
        self.pending = None;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn delayed_picker_keeps_ui_responsive_and_allows_reopening_after_cancel() {
        let ctx = Context::default();
        let mut dialog = Dialog::default();
        let (cancel, wait) = mpsc::channel();
        let ui_thread = std::thread::current().id();
        let (ready, started) = mpsc::channel();
        dialog.start(&ctx, move || {
            ready.send(std::thread::current().id()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            None
        });
        assert_ne!(
            started.recv_timeout(Duration::from_secs(2)).unwrap(),
            ui_thread
        );
        let (duplicate, result) = mpsc::channel();
        dialog.start(&ctx, move || {
            duplicate.send(()).unwrap();
            None
        });
        assert!(result.recv().is_err());
        for _ in 0..10 {
            let _ = ctx.run(Default::default(), |_| {
                assert!(dialog.poll().is_none());
                assert!(dialog.active());
            });
        }
        cancel.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while dialog.active() {
            assert!(dialog.poll().is_none());
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        dialog.start(&ctx, || ask(Request::Open("next.md".into()), false, None));
        let decision = loop {
            if let Some(result) = dialog.poll() {
                break result;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        };
        assert!(
            matches!(decision.next, Next::Open(path) if path == std::path::Path::new("next.md"))
        );
        assert!(!dialog.active());
    }
}
