// ============================================================================
// Module:       gui::errands
// Description:  Work for git and GitHub that a frame cannot wait for.
//
// Dependencies: egui, std::{sync::mpsc, thread}; crate::{forge, review}
// ============================================================================

//! Errands.
//!
//! Git takes a moment and GitHub takes longer, so both are asked on a
//! thread. What comes back is [`News`], taken in between frames.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::forge::{Issue, PullRequest, Standing};
use crate::review::Review;

/// What an errand found out, for a session where it is about one.
pub(crate) enum News {
    /// What its checkout has changed, and how it stands against the remote.
    /// Together, or a button would move as you reach for it.
    Checkout(Arc<str>, Result<Review, String>, Option<Standing>),
    /// Its pull request, as GitHub has it.
    Pull(Arc<str>, Option<PullRequest>),
    /// Something asked for was done, or was not, in words.
    Done(Arc<str>, Result<String, String>),
    /// The repository's open issues.
    Issues(Result<Vec<Issue>, String>),
}

/// The errands under way.
pub(crate) struct Errands {
    /// Where they report.
    send: Sender<News>,
    /// What they reported.
    receive: Receiver<News>,
}

impl Default for Errands {
    fn default() -> Self {
        let (send, receive) = channel();
        Self { send, receive }
    }
}

impl Errands {
    /// Runs `errand` on a thread. It may report any number of times.
    pub(crate) fn run(
        &self,
        ctx: &egui::Context,
        errand: impl FnOnce(&dyn Fn(News)) + Send + 'static,
    ) {
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            errand(&|news| {
                // Nobody listens once the window is gone.
                let _ = send.send(news);
                ctx.request_repaint();
            });
        });
    }

    /// What has come back since it was last asked.
    pub(crate) fn news(&self) -> Vec<News> {
        self.receive.try_iter().collect()
    }
}
