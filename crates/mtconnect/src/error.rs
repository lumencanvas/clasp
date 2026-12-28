//! What goes wrong.

/// Why a request failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The agent could not be reached, or did not answer in time.
    #[error("{0}")]
    Http(String),
    /// The agent answered with an MTConnect error document.
    #[error("{}", agent(.code, .text))]
    Agent { code: String, text: String },
    /// The answer is not an MTConnect document of the kind asked for.
    #[error("the agent's answer is not MTConnect: {0}")]
    Document(String),
    /// A streaming request was answered with one document, not a stream:
    /// the agent does not stream, or something between holds the stream
    /// back.
    #[error("{0}: the agent answered with one document, not a stream")]
    NoStream(String),
}

impl Error {
    /// Whether a sample request asked for sequence numbers the agent no
    /// longer holds (or does not hold yet): read the current state again.
    pub fn out_of_range(&self) -> bool {
        matches!(self, Error::Agent { code, .. } if code == "OUT_OF_RANGE")
    }
}

fn agent(code: &str, text: &str) -> String {
    if text.is_empty() {
        format!("the agent refused the request ({code})")
    } else {
        format!("the agent refused the request ({code}): {text}")
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Error {
        let url = e.url().map(|u| u.to_string());
        let what = if e.is_timeout() {
            "no answer in time".to_string()
        } else if e.is_connect() {
            "cannot connect".to_string()
        } else {
            e.without_url().to_string()
        };
        Error::Http(match url {
            Some(url) => format!("{url}: {what}"),
            None => what,
        })
    }
}
