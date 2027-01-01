use std::{io::Read, time::Duration};

use reqwest::{
    blocking,
    header::{LOCATION, RETRY_AFTER},
    redirect::Policy,
};

use crate::{user_agent, NetError, Reply, Transport};

/// The real network, with the certificates and the proxy of Windows.
pub struct Http(blocking::Client);

impl Http {
    pub fn new() -> Result<Self, NetError> {
        let client = blocking::Client::builder()
            .user_agent(user_agent())
            // `Client` decides where a service may lead to.
            .redirect(Policy::none())
            .build();
        client.map(Self).map_err(problem)
    }
}

/// Without the address: it goes into logs, and what was asked is nobody's business there.
fn problem(error: reqwest::Error) -> NetError {
    if error.is_timeout() {
        NetError::Timeout
    } else {
        NetError::Connection(error.without_url().to_string())
    }
}

impl Transport for Http {
    fn get(&self, url: &str, time: Duration, max_bytes: usize) -> Result<Reply, NetError> {
        let answer = self.0.get(url).timeout(time).send().map_err(problem)?;
        let status = answer.status().as_u16();
        let retry_after = answer.headers().get(RETRY_AFTER);
        let retry_after = retry_after.and_then(|value| value.to_str().ok()?.trim().parse().ok());
        let location = answer.headers().get(LOCATION);
        let location = location.and_then(|value| Some(value.to_str().ok()?.to_owned()));
        let mut body = Vec::new();
        let read = answer.take(max_bytes as u64 + 1).read_to_end(&mut body);
        read.map_err(|error| match error.kind() {
            std::io::ErrorKind::TimedOut => NetError::Timeout,
            _ => NetError::Connection(error.to_string()),
        })?;
        if body.len() > max_bytes {
            return Err(NetError::TooLarge);
        }
        Ok(Reply {
            status,
            retry_after,
            location,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
        time::Instant,
    };

    use super::*;

    /// Answers one question on this computer and hands back what was sent.
    fn server(answer: &'static str, hold: Duration) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x?toc=1", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let sent = lines.map(Result::unwrap).take_while(|l| !l.is_empty());
            let sent = sent.collect();
            thread::sleep(hold);
            let _ = stream.write_all(answer.as_bytes());
            sent
        });
        (url, handle)
    }

    #[test]
    fn a_question_tells_only_the_name_of_the_program() {
        let (url, server) = server(
            "HTTP/1.1 503 Busy\r\nRetry-After: 5\r\nLocation: /y\r\nContent-Length: 2\r\n\r\nno",
            Duration::ZERO,
        );
        let http = Http::new().unwrap();
        let reply = http.get(&url, Duration::from_secs(20), 100).unwrap();
        assert_eq!((reply.status, reply.retry_after), (503, Some(5)));
        assert_eq!(reply.location.as_deref(), Some("/y"));
        assert_eq!(reply.body, b"no");
        let sent = server.join().unwrap();
        assert_eq!(sent[0], "GET /x?toc=1 HTTP/1.1");
        let mut names = Vec::new();
        for line in &sent[1..] {
            let (name, value) = line.split_once(": ").unwrap();
            names.push(name.to_lowercase());
            if name.eq_ignore_ascii_case("user-agent") {
                assert_eq!(value, user_agent());
            }
        }
        names.sort();
        assert_eq!(names, ["accept", "host", "user-agent"]);
    }

    #[test]
    fn slow_and_large_answers_are_cut_off() {
        let http = Http::new().unwrap();
        let (url, large) = server(
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n12345",
            Duration::ZERO,
        );
        let reply = http.get(&url, Duration::from_secs(20), 4);
        assert_eq!(reply, Err(NetError::TooLarge));
        large.join().unwrap();

        let (url, slow) = server("", Duration::from_secs(2));
        let start = Instant::now();
        let reply = http.get(&url, Duration::from_millis(300), 4);
        assert_eq!(reply, Err(NetError::Timeout));
        assert!(start.elapsed() < Duration::from_millis(1800));
        slow.join().unwrap();
    }
}
