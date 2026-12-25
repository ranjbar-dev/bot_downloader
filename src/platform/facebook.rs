//! Facebook videos and reels. yt-dlp finds them, but the titles it reads are
//! full of numbers that change every minute.

use std::sync::LazyLock;

use regex::Regex;

use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};
use crate::util::pattern;

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    let mut files = match ytdlp::fetch(request, &request.url, &[]).await {
        // Facebook sends visitors of these short links to its login page.
        Err(error) if error.detail.contains("redirect loop") => {
            return Err(FetchError::new(
                ErrorKind::Blocked,
                "Facebook opens fb.watch links only for visitors who are signed in. The full facebook.com address of \
                 the video works, or add cookies for Facebook under Settings, Sites.",
            ));
        }
        other => other?,
    };
    for file in &mut files {
        file.title = file.title.take().map(|title| tidy(&title));
    }
    Ok(files)
}

/// "119K views · 1.5K reactions | Real title" becomes "Real title".
fn tidy(title: &str) -> String {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"^(?:[\d.,]+\s?[KMB]? (?:views?|plays?|reactions?|likes?|comments?|shares?)(?: · )?)+\s*\|\s*")
    });
    let rest = NUMBERS.replace(title, "");
    if rest.trim().is_empty() { title.to_owned() } else { rest.trim().to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_lose_their_numbers() {
        for (title, expected) in [
            ("119K views · 1.5K reactions | Don’t ask questions", "Don’t ask questions"),
            ("9.9K views · 339 reactions | When your trying | Beast Camp", "When your trying | Beast Camp"),
            ("1 view | A", "A"),
            ("Holocaust survivor becomes US citizen", "Holocaust survivor becomes US citizen"),
            ("5 reactions | ", "5 reactions | "),
            ("100 views of Mount Fuji | Hokusai", "100 views of Mount Fuji | Hokusai"),
        ] {
            assert_eq!(tidy(title), expected);
        }
    }
}
