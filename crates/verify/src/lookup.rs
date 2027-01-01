use std::{
    sync::{
        mpsc::{channel, Receiver},
        Arc,
    },
    thread,
    time::Duration,
};

/// Gets the answer to an address within a time, or nothing.
pub type Ask = Arc<dyn Fn(&str, Duration) -> Option<Vec<u8>> + Send + Sync>;

/// The question may take longer than anyone waits at once: it runs while the disc is read.
const LONGEST: Duration = Duration::from_secs(60);

/// One question that runs beside the rip. Asked once for each address, however often the engine
/// wants to verify.
pub(crate) struct Lookup<T> {
    ask: Ask,
    parse: fn(&[u8]) -> Option<T>,
    url: Option<String>,
    pending: Option<Receiver<Option<Vec<u8>>>>,
    answer: Option<T>,
}

impl<T> Lookup<T> {
    pub fn new(ask: Ask, parse: fn(&[u8]) -> Option<T>) -> Self {
        Self {
            ask,
            parse,
            url: None,
            pending: None,
            answer: None,
        }
    }

    pub fn start(&mut self, url: Option<String>) {
        if self.url == url {
            return;
        }
        self.answer = None;
        self.pending = url.clone().map(|url| {
            let (send, receive) = channel();
            let ask = self.ask.clone();
            thread::spawn(move || {
                // Nobody may listen any more.
                let _ = send.send(ask(&url, LONGEST));
            });
            receive
        });
        self.url = url;
    }

    /// `None`: no answer yet, or nothing that makes sense.
    pub fn wait(&mut self, time: Duration) -> Option<&T> {
        if let Some(pending) = &self.pending {
            if let Ok(body) = pending.recv_timeout(time) {
                self.pending = None;
                self.answer = body.and_then(|body| (self.parse)(&body));
            }
        }
        self.answer.as_ref()
    }
}
