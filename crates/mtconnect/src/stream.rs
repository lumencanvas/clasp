//! A sample request the agent keeps answering: the documents of an HTTP
//! multipart response, one part each. The standard names
//! `multipart/x-mixed-replace`; the reference agent sends
//! `multipart/mixed`.

use std::time::Duration;
use tokio::time::Instant;

use crate::error::Error;
use crate::streams::{parse_streams, Streams};

/// The most one part, or one document, may hold before it is given up.
pub(crate) const MOST: usize = 64 << 20;
/// The most a part's headers may hold.
const MOST_HEAD: usize = 64 << 10;

/// The documents an agent sends on one streaming sample request, each as
/// it comes: what changed, at most every interval, and an empty one every
/// heartbeat when nothing does.
pub struct Stream {
    response: reqwest::Response,
    marker: Vec<u8>,
    buffer: Vec<u8>,
    /// How long the agent may say nothing: the heartbeat and the timeout.
    quiet: Duration,
    heard: Instant,
    ended: bool,
    /// How far the buffer was searched without finding what was looked
    /// for, so a part that comes in many chunks is not searched again
    /// from its start at each one.
    searched: usize,
}

/// What the buffer holds.
enum Part {
    Document(Vec<u8>),
    End,
    More,
    /// The part says it is larger than the most taken, or its headers
    /// never end.
    TooLarge,
}

impl Stream {
    /// The stream of `response`, or why it is not one: the agent's error
    /// document, or [`Error::NoStream`] when it answered with one document.
    pub(crate) async fn of(
        response: reqwest::Response,
        url: &str,
        quiet: Duration,
    ) -> Result<Stream, Error> {
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let Some(boundary) = boundary(&kind) else {
            let status = response.status();
            let body = crate::client::text(response, MOST).await?;
            if body.contains("MTConnectError") {
                parse_streams(&body)?;
            }
            if !status.is_success() {
                return Err(Error::Http(format!("{url}: HTTP {status}")));
            }
            return Err(Error::NoStream(url.to_string()));
        };
        Ok(Stream {
            response,
            marker: format!("--{boundary}").into_bytes(),
            buffer: Vec::new(),
            quiet,
            heard: Instant::now(),
            ended: false,
            searched: 0,
        })
    }

    /// The next document, or None when the agent ended the stream. An
    /// error document from the agent, such as `OUT_OF_RANGE`, is an
    /// error. Cancel safe: what arrived is kept for the next call.
    pub async fn next(&mut self) -> Result<Option<Streams>, Error> {
        loop {
            if self.ended {
                return Ok(None);
            }
            match part(&mut self.buffer, &self.marker, &mut self.searched) {
                Part::Document(body) => {
                    let text = String::from_utf8(body)
                        .map_err(|_| Error::Document("a part that is not UTF-8".into()))?;
                    return parse_streams(&text).map(Some);
                }
                Part::End => {
                    self.ended = true;
                    return Ok(None);
                }
                Part::More => {}
                Part::TooLarge => return Err(Error::Document("a part larger than 64 MiB".into())),
            }
            let until = self.heard + self.quiet;
            let chunk = match tokio::time::timeout_at(until, self.response.chunk()).await {
                Ok(chunk) => chunk?,
                Err(_) => {
                    return Err(Error::Http(format!(
                        "the agent sent nothing for {} s, not even a heartbeat",
                        self.quiet.as_secs()
                    )))
                }
            };
            self.heard = Instant::now();
            match chunk {
                Some(bytes) => self.buffer.extend_from_slice(&bytes),
                None => {
                    self.ended = true;
                    return Ok(None);
                }
            }
            if self.buffer.len() > MOST {
                return Err(Error::Document("a part larger than 64 MiB".into()));
            }
        }
    }
}

/// Take one part from `buffer`, if all of it is there. `searched` is how
/// far a search for the next boundary already went without finding one:
/// it is kept between calls and starts again with each part.
fn part(buffer: &mut Vec<u8>, marker: &[u8], searched: &mut usize) -> Part {
    let Some(start) = find(buffer, marker) else {
        // What comes before the first boundary is not a part: keep only
        // what could be the start of one.
        let keep = buffer.len().min(marker.len() - 1);
        buffer.drain(..buffer.len() - keep);
        return Part::More;
    };
    let after = start + marker.len();
    if buffer.len() < after + 2 {
        return Part::More;
    }
    if &buffer[after..after + 2] == b"--" {
        return Part::End;
    }
    let Some(head) = find(&buffer[after..], b"\r\n\r\n") else {
        if buffer.len() - after > MOST_HEAD {
            return Part::TooLarge;
        }
        return Part::More;
    };
    let body = after + head + 4;
    let end = match content_length(&buffer[after..after + head]) {
        Some(n) if n > MOST => return Part::TooLarge,
        Some(n) if buffer.len() >= body + n => body + n,
        Some(_) => return Part::More,
        // No length: up to the next boundary.
        None => {
            let from = (*searched).max(body);
            match find(&buffer[from..], marker) {
                Some(next) => from + next,
                None => {
                    *searched = buffer.len().saturating_sub(marker.len() - 1).max(body);
                    return Part::More;
                }
            }
        }
    };
    let document = trim(&buffer[body..end]).to_vec();
    buffer.drain(..end);
    *searched = 0;
    Part::Document(document)
}

/// The boundary of a multipart content type.
fn boundary(kind: &str) -> Option<String> {
    let mut parts = kind.split(';');
    let media = parts.next()?.trim().to_ascii_lowercase();
    if !media.starts_with("multipart/") {
        return None;
    }
    parts
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
        .filter(|b| !b.is_empty())
}

fn content_length(head: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(head).lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().ok())?
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn trim(body: &[u8]) -> &[u8] {
    let start = body
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(body.len());
    let end = body
        .iter()
        .rposition(|b| !b.is_ascii_whitespace())
        .map_or(start, |e| e + 1);
    &body[start..end.max(start)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boundary_is_read_quoted_or_not() {
        assert_eq!(
            boundary("multipart/x-mixed-replace;boundary=a8e12eced4fb871ac096a99bf9728425"),
            Some("a8e12eced4fb871ac096a99bf9728425".into())
        );
        assert_eq!(
            boundary("Multipart/X-Mixed-Replace; Boundary=\"b 1\""),
            Some("b 1".into())
        );
        // As the reference agent (2.8) sends it.
        assert_eq!(
            boundary("multipart/mixed;boundary=13d5a755-cadd-4b21-89af-8d97505918d5"),
            Some("13d5a755-cadd-4b21-89af-8d97505918d5".into())
        );
        assert_eq!(boundary("text/xml"), None);
        assert_eq!(boundary("application/xml;boundary=x"), None);
        assert_eq!(boundary("multipart/x-mixed-replace"), None);
    }

    #[test]
    fn a_length_is_read_from_any_case() {
        assert_eq!(
            content_length(b"Content-type: text/xml\r\ncontent-LENGTH: 42"),
            Some(42)
        );
        assert_eq!(content_length(b"Content-type: text/xml"), None);
    }

    /// The parts of `bytes` given a few bytes at a time.
    fn parts(bytes: &[u8], step: usize) -> Vec<String> {
        let mut buffer = Vec::new();
        let mut searched = 0;
        let mut out = Vec::new();
        for chunk in bytes.chunks(step) {
            buffer.extend_from_slice(chunk);
            loop {
                match part(&mut buffer, b"--B", &mut searched) {
                    Part::Document(d) => out.push(String::from_utf8(d).unwrap()),
                    Part::End => {
                        out.push("end".into());
                        return out;
                    }
                    Part::More => break,
                    Part::TooLarge => {
                        out.push("too large".into());
                        return out;
                    }
                }
            }
        }
        out
    }

    #[test]
    fn parts_come_whole_however_the_bytes_arrive() {
        let with_lengths = b"--B\r\nContent-Type: application/xml\r\nContent-Length: 4\r\n\r\n<a/>\r\n--B\r\nContent-length: 5\r\n\r\n<bc/>\r\n--B--\r\n";
        let without = b"--B\r\nContent-type: text/xml\r\n\r\n<a/>\r\n--B\r\nContent-type: text/xml\r\n\r\n<bc/>\r\n--B--";
        for step in [1, 2, 3, 7, 1000] {
            assert_eq!(
                parts(with_lengths, step),
                ["<a/>", "<bc/>", "end"],
                "{step}"
            );
            assert_eq!(parts(without, step), ["<a/>", "<bc/>", "end"], "{step}");
        }
        // A length that holds the boundary text is taken as the length.
        let tricky = b"--B\r\nContent-length: 7\r\n\r\n<--B-/>\r\n--B--";
        assert_eq!(parts(tricky, 1), ["<--B-/>", "end"]);
        // Text before the first boundary is not a part.
        let preamble = b"noise -- noise\r\n--B\r\n\r\n<a/>\r\n--B--";
        for step in [1, 2, 5, 1000] {
            assert_eq!(parts(preamble, step), ["<a/>", "end"], "{step}");
        }
    }

    #[test]
    fn a_part_too_large_is_refused_before_it_is_read() {
        let huge = b"--B\r\nContent-Length: 18446744073709551615\r\n\r\n<a/>";
        assert_eq!(parts(huge, 1000), ["too large"]);
        let over = format!("--B\r\nContent-Length: {}\r\n\r\n<a/>", MOST + 1);
        assert_eq!(parts(over.as_bytes(), 1000), ["too large"]);
        let mut endless_head = b"--B\r\n".to_vec();
        endless_head.extend(std::iter::repeat_n(b'x', MOST_HEAD + 10));
        assert_eq!(parts(&endless_head, 4096), ["too large"]);
    }

    #[test]
    fn a_body_loses_the_blank_lines_round_it() {
        assert_eq!(trim(b"\r\n<x/>\r\n\r\n"), b"<x/>");
        assert_eq!(trim(b"\r\n"), b"");
    }
}
