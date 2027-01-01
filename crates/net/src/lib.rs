//! HTTP with user agent, throttling, time limits, proxy and cache. Knows no service by itself.

mod cache;
mod http;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use thiserror::Error;

pub use http::Http;

const PROGRAM: &str = concat!("CopyCraft/", env!("CARGO_PKG_VERSION"));

/// Public address of the project. MusicBrainz wants one and is not asked without it. There is none
/// yet, and private data never belong here.
pub const CONTACT: Option<&str> = None;

/// All that services learn about the program.
pub fn user_agent() -> String {
    match CONTACT {
        Some(contact) => format!("{PROGRAM} ( {contact} )"),
        None => PROGRAM.to_owned(),
    }
}

/// Refusals in a row after which a question is given up.
const MOST_ATTEMPTS: u32 = 4;

/// Stations between the question and its answer.
const MOST_STATIONS: u32 = 5;

/// What a service allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    pub host: &'static str,
    /// From the start of one question to the start of the next.
    pub pause: Duration,
    /// Larger answers are refused.
    pub max_bytes: usize,
    /// Answers older than this are asked for again.
    pub keep: Duration,
    /// Where the service may send on to, with all hosts below. Anything else is an error.
    pub leads_to: &'static [&'static str],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// Seconds from the header `Retry-After`.
    pub retry_after: Option<u64>,
    /// The header `Location`.
    pub location: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum NetError {
    #[error("no answer in time")]
    Timeout,
    #[error("the answer is too large")]
    TooLarge,
    #[error("the service answered with status {0}")]
    Status(u16),
    #[error("{0} is not an address of the service")]
    ForeignAddress(String),
    #[error("no connection: {0}")]
    Connection(String),
}

/// One question over the wire. Replaced in tests.
pub trait Transport: Send + Sync {
    fn get(&self, url: &str, time: Duration, max_bytes: usize) -> Result<Reply, NetError>;
}

/// Time as the client sees it. Replaced in tests.
pub trait Timer: Send + Sync {
    /// Since any fixed moment.
    fn now(&self) -> Duration;
    fn sleep(&self, time: Duration);
}

pub struct RealTimer(Instant);

impl Default for RealTimer {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Timer for RealTimer {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, time: Duration) {
        thread::sleep(time);
    }
}

/// Asks services politely. Share one client: only then do its pauses hold for the whole program.
pub struct Client {
    transport: Box<dyn Transport>,
    timer: Box<dyn Timer>,
    cache: Option<PathBuf>,
    /// When the next question to a host may start.
    next: Mutex<HashMap<&'static str, Duration>>,
}

impl Client {
    /// Without a folder for the cache every question goes out.
    pub fn new(
        transport: Box<dyn Transport>,
        timer: Box<dyn Timer>,
        cache: Option<PathBuf>,
    ) -> Self {
        Self {
            transport,
            timer,
            cache,
            next: Mutex::default(),
        }
    }

    /// `None`: the service answers that it knows nothing (404). Takes at most `time`, waiting
    /// included.
    pub fn get(
        &self,
        service: &Service,
        url: &str,
        time: Duration,
    ) -> Result<Option<Vec<u8>>, NetError> {
        if !belongs_to(url, service.host) {
            return Err(NetError::ForeignAddress(url.to_owned()));
        }
        if let Some(body) = self.cached(service, url) {
            return Ok(Some(body));
        }
        let end = self.timer.now() + time;
        for attempt in 0..MOST_ATTEMPTS {
            self.wait_for_turn(service, end)?;
            let left = end.saturating_sub(self.timer.now());
            if left.is_zero() {
                return Err(NetError::Timeout);
            }
            let reply = self.transport.get(url, left, service.max_bytes)?;
            let reply = self.follow(service, reply, end)?;
            match reply.status {
                200 if reply.body.len() > service.max_bytes => return Err(NetError::TooLarge),
                200 => {
                    if let Some(folder) = &self.cache {
                        // An answer that cannot be kept is still an answer.
                        let _ = cache::store(folder, url, &reply.body);
                    }
                    return Ok(Some(reply.body));
                }
                404 => return Ok(None),
                429 | 503 => {
                    let wait = reply.retry_after.unwrap_or(1 << attempt);
                    let until = self.timer.now() + Duration::from_secs(wait.clamp(1, 3600));
                    let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
                    let turn = next.entry(service.host).or_default();
                    *turn = until.max(*turn);
                }
                status => return Err(NetError::Status(status)),
            }
        }
        Err(NetError::Status(503))
    }

    /// Goes where the service points to, but only to hosts that are known to belong to it, and only
    /// encrypted.
    fn follow(&self, service: &Service, from: Reply, end: Duration) -> Result<Reply, NetError> {
        let mut reply = from;
        for _ in 0..MOST_STATIONS {
            let moved = matches!(reply.status, 301 | 302 | 303 | 307 | 308);
            let Some(next) = reply.location.take().filter(|_| moved) else {
                return Ok(reply);
            };
            if service.leads_to.is_empty() {
                return Ok(reply);
            }
            let next = match next.strip_prefix("http://") {
                Some(rest) => format!("https://{rest}"),
                None => next,
            };
            let known = service.leads_to.iter().any(|host| below(&next, host));
            if !known {
                return Err(NetError::ForeignAddress(next));
            }
            let left = end.saturating_sub(self.timer.now());
            if left.is_zero() {
                return Err(NetError::Timeout);
            }
            reply = self.transport.get(&next, left, service.max_bytes)?;
        }
        Ok(reply)
    }

    fn cached(&self, service: &Service, url: &str) -> Option<Vec<u8>> {
        cache::load(self.cache.as_ref()?, url, service.keep, service.max_bytes)
    }

    /// Takes the next free place in the queue of the host.
    fn wait_for_turn(&self, service: &Service, end: Duration) -> Result<(), NetError> {
        let wait = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let turn = next.entry(service.host).or_default();
            let start = self.timer.now().max(*turn);
            if start > end {
                return Err(NetError::Timeout);
            }
            *turn = start + service.pause;
            start.saturating_sub(self.timer.now())
        };
        if !wait.is_zero() {
            self.timer.sleep(wait);
        }
        Ok(())
    }
}

fn belongs_to(url: &str, host: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let rest = rest.and_then(|rest| rest.strip_prefix(host));
    rest.is_some_and(|rest| rest.starts_with('/'))
}

/// Whether the address is at this host or one below it.
fn below(url: &str, host: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let Some((found, _)) = rest.split_once('/') else {
        return false;
    };
    // Neither a user name nor a port can get in between.
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let above = found.strip_suffix(host);
    found.chars().all(plain) && above.is_some_and(|above| above.is_empty() || above.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    const SERVICE: Service = Service {
        host: "example.test",
        pause: Duration::from_secs(1),
        max_bytes: 10,
        keep: Duration::from_secs(3600),
        leads_to: &[],
    };
    const URL: &str = "https://example.test/a";

    /// Answers from a list and notes when it was asked.
    #[derive(Clone, Default)]
    struct Fake {
        now: Arc<Mutex<Duration>>,
        asked: Arc<Mutex<Vec<(u64, String)>>>,
        replies: Arc<Mutex<Vec<Reply>>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &str, _: Duration, _: usize) -> Result<Reply, NetError> {
            let now = self.now.lock().unwrap().as_millis() as u64;
            self.asked.lock().unwrap().push((now, url.to_owned()));
            let reply = self.replies.lock().unwrap().pop();
            Ok(reply.unwrap_or_else(|| answer(200, "yes")))
        }
    }

    impl Timer for Fake {
        fn now(&self) -> Duration {
            *self.now.lock().unwrap()
        }

        fn sleep(&self, time: Duration) {
            *self.now.lock().unwrap() += time;
        }
    }

    fn answer(status: u16, body: &str) -> Reply {
        Reply {
            status,
            retry_after: None,
            location: None,
            body: body.into(),
        }
    }

    fn moved(to: &str) -> Reply {
        Reply {
            location: Some(to.to_owned()),
            ..answer(307, "")
        }
    }

    #[test]
    fn a_service_leads_only_to_its_own_hosts() {
        let open = Service {
            leads_to: &["store.test"],
            ..SERVICE
        };
        let fake = Fake::default();
        let client = client(&fake, None);
        // The list is taken from its end.
        *fake.replies.lock().unwrap() = vec![
            moved("https://a1.store.test/y"),
            moved("http://store.test/x"),
        ];
        assert!(client.get(&open, URL, LONG).unwrap().is_some());
        let asked = || -> Vec<String> {
            let asked = fake.asked.lock().unwrap();
            asked.iter().map(|(_, url)| url.clone()).collect()
        };
        let way = [URL, "https://store.test/x", "https://a1.store.test/y"];
        assert_eq!(asked(), way);

        for (count, to) in [
            "https://evil.test/",
            "https://evilstore.test/",
            "https://store.test.evil.test/",
            "https://store.test@evil.test/",
            "https://evil.test\\.store.test/",
            "file:///store.test/",
            "/x",
        ]
        .into_iter()
        .enumerate()
        {
            fake.replies.lock().unwrap().push(moved(to));
            let refused = client.get(&open, URL, LONG);
            assert!(matches!(refused, Err(NetError::ForeignAddress(_))), "{to}");
            assert_eq!(asked().len(), 3 + count + 1);
        }
        // Around in circles, or from a service that should stay where it is.
        *fake.replies.lock().unwrap() = vec![moved("https://store.test/x"); 9];
        assert_eq!(client.get(&open, URL, LONG), Err(NetError::Status(307)));
        *fake.replies.lock().unwrap() = vec![moved("https://store.test/x")];
        assert_eq!(client.get(&SERVICE, URL, LONG), Err(NetError::Status(307)));
    }

    fn client(fake: &Fake, cache: Option<PathBuf>) -> Client {
        Client::new(Box::new(fake.clone()), Box::new(fake.clone()), cache)
    }

    const LONG: Duration = Duration::from_secs(60);

    #[test]
    fn a_host_is_asked_once_a_second_at_most() {
        let fake = Fake::default();
        let client = client(&fake, None);
        for _ in 0..5 {
            client.get(&SERVICE, URL, LONG).unwrap();
        }
        let times: Vec<_> = fake.asked.lock().unwrap().iter().map(|a| a.0).collect();
        assert_eq!(times, [0, 1000, 2000, 3000, 4000]);
        // Whoever cannot wait so long gets no answer and asks nothing.
        let short = client.get(&SERVICE, URL, Duration::from_millis(500));
        assert_eq!(short, Err(NetError::Timeout));
        assert_eq!(fake.asked.lock().unwrap().len(), 5);
    }

    #[test]
    fn threads_share_the_pauses() {
        let timer = RealTimer::default();
        let fake = Fake::default();
        let client = Client::new(Box::new(fake.clone()), Box::new(timer), None);
        let service = Service {
            pause: Duration::from_millis(50),
            ..SERVICE
        };
        let start = Instant::now();
        thread::scope(|scope| {
            for _ in 0..5 {
                scope.spawn(|| client.get(&service, URL, LONG).unwrap());
            }
        });
        assert!(start.elapsed() >= Duration::from_millis(200));
        assert_eq!(fake.asked.lock().unwrap().len(), 5);
    }

    #[test]
    fn a_busy_service_gets_the_time_it_asks_for() {
        let fake = Fake::default();
        let busy = Reply {
            retry_after: Some(7),
            ..answer(503, "")
        };
        *fake.replies.lock().unwrap() = vec![answer(503, ""), busy];
        let client = client(&fake, None);
        assert!(client.get(&SERVICE, URL, LONG).unwrap().is_some());
        let times: Vec<_> = fake.asked.lock().unwrap().iter().map(|a| a.0).collect();
        assert_eq!(times, [0, 7000, 9000]);

        *fake.replies.lock().unwrap() = vec![answer(503, ""); 9];
        let given_up = client.get(&SERVICE, URL, LONG);
        assert_eq!(given_up, Err(NetError::Status(503)));
        assert_eq!(fake.asked.lock().unwrap().len(), 3 + 4);
    }

    #[test]
    fn other_answers_are_told_apart() {
        let fake = Fake::default();
        let client = client(&fake, None);
        for (reply, expected) in [
            (answer(404, ""), Ok(None)),
            (answer(500, ""), Err(NetError::Status(500))),
            (answer(200, "12345678901"), Err(NetError::TooLarge)),
        ] {
            fake.replies.lock().unwrap().push(reply);
            assert_eq!(client.get(&SERVICE, URL, LONG), expected);
        }
        let asked = fake.asked.lock().unwrap().len();
        for url in [
            "https://example.test.evil.test/a",
            "https://user@evil.test/",
            "ftp://example.test/",
        ] {
            let refused = client.get(&SERVICE, url, LONG);
            assert!(matches!(refused, Err(NetError::ForeignAddress(_))), "{url}");
        }
        assert_eq!(fake.asked.lock().unwrap().len(), asked);
    }

    #[test]
    fn an_answer_is_kept_for_a_while() {
        let folder = tempfile::tempdir().unwrap();
        let fake = Fake::default();
        let client = client(&fake, Some(folder.path().join("cache")));
        for _ in 0..3 {
            let body = client.get(&SERVICE, URL, LONG).unwrap();
            assert_eq!(body.as_deref(), Some(&b"yes"[..]));
        }
        assert_eq!(fake.asked.lock().unwrap().len(), 1);
        let stale = Service {
            keep: Duration::ZERO,
            ..SERVICE
        };
        client.get(&stale, URL, LONG).unwrap();
        client
            .get(&SERVICE, "https://example.test/b", LONG)
            .unwrap();
        assert_eq!(fake.asked.lock().unwrap().len(), 3);
        // A damaged file is asked for again.
        for entry in std::fs::read_dir(folder.path().join("cache")).unwrap() {
            std::fs::write(entry.unwrap().path(), "x").unwrap();
        }
        client.get(&SERVICE, URL, LONG).unwrap();
        assert_eq!(fake.asked.lock().unwrap().len(), 4);
    }
}
