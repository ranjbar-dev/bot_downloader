//! Reddit. Its servers for videos and pictures are open to everyone, but posts
//! are only shown to visitors who are signed in, so posts need cookies.

use serde_json::Value;
use url::Url;

use super::web::cookie_header;
use super::{ErrorKind, FetchError, Fetched, Request, ytdlp};

const PICTURE_LIMIT: u64 = 64 << 20;

pub async fn fetch(request: &Request) -> Result<Vec<Fetched>, FetchError> {
    match file_link(&request.url) {
        Some(File::Video(id)) => {
            let address = format!("https://v.redd.it/{id}/HLSPlaylist.m3u8");
            return ytdlp::fetch_titled(request, &address, &[], Some(format!("Reddit video {id}"))).await;
        }
        Some(File::Picture(address)) => return save_pictures(request, &[address], None).await,
        None => {}
    }
    let Some(cookies) = &request.cookies else {
        return Err(FetchError::new(
            ErrorKind::Blocked,
            "Reddit shows posts only to visitors who are signed in. Add a cookies.txt for Reddit under Settings, Sites.",
        ));
    };
    match ytdlp::fetch(request, &request.url, &[]).await {
        // yt-dlp only knows Reddit's videos, not its pictures.
        Err(error) if error.detail.contains("No media found") || error.detail.contains("No video formats found") => {
            let text = tokio::fs::read_to_string(cookies).await.unwrap_or_default();
            let cookies = cookie_header(&text, "reddit.com");
            let Some(address) = data_address(&request.url) else { return Err(error) };
            let answer = request.web.get(&address).header("cookie", cookies).text().await?;
            let post = serde_json::from_str(&answer).ok().and_then(|answer| read_post(&answer)).ok_or(error)?;
            save_pictures(request, &post.pictures, post.title).await
        }
        other => other,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum File {
    Video(String),
    Picture(String),
}

/// Links that lead to a file itself: v.redd.it/id, reddit.com/video/id and
/// i.redd.it/name.jpg.
fn file_link(raw_url: &str) -> Option<File> {
    let url = Url::parse(raw_url).ok()?;
    let mut parts = url.path_segments()?.filter(|part| !part.is_empty());
    let first = parts.next()?;
    let id = match url.host_str()? {
        "v.redd.it" => first,
        "i.redd.it" => {
            return is_plain(&first.replace('.', "")).then(|| File::Picture(format!("https://i.redd.it/{first}")));
        }
        _ if first == "video" => parts.next()?,
        _ => return None,
    };
    is_plain(id).then(|| File::Video(id.to_owned()))
}

fn is_plain(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

/// Where Reddit describes a post for programs.
fn data_address(raw_url: &str) -> Option<String> {
    let url = Url::parse(raw_url).ok()?;
    let mut parts = url.path_segments()?.filter(|part| !part.is_empty());
    let id = if url.host_str()? == "redd.it" {
        parts.next()?
    } else {
        parts.by_ref().find(|part| matches!(*part, "comments" | "gallery"))?;
        parts.next()?
    };
    is_plain(id).then(|| format!("https://www.reddit.com/comments/{id}.json?raw_json=1&limit=1"))
}

#[derive(Debug, PartialEq, Eq)]
struct Post {
    title: Option<String>,
    pictures: Vec<String>,
}

fn read_post(answer: &Value) -> Option<Post> {
    let post = answer.pointer("/0/data/children/0/data")?;
    // A post that only passes on another one keeps the pictures in there.
    let source = post.pointer("/crosspost_parent_list/0").unwrap_or(post);
    let in_gallery =
        source.pointer("/gallery_data/items").and_then(Value::as_array).into_iter().flatten().filter_map(|item| {
            let details = source.get("media_metadata")?.get(item.get("media_id")?.as_str()?)?;
            details.pointer("/s/u").or_else(|| details.pointer("/s/gif"))?.as_str()
        });
    let mut pictures: Vec<String> = in_gallery.map(str::to_owned).collect();
    if pictures.is_empty() {
        let single = source.get("url_overridden_by_dest").or_else(|| source.get("url"))?.as_str()?;
        pictures.push(single.to_owned());
    }
    // The answer names addresses; only follow those of Reddit's own servers.
    pictures.retain(|address| {
        Url::parse(address).is_ok_and(|url| matches!(url.host_str(), Some("i.redd.it" | "preview.redd.it")))
    });
    let title = post.get("title").and_then(Value::as_str).map(str::to_owned);
    (!pictures.is_empty()).then_some(Post { title, pictures })
}

async fn save_pictures(
    request: &Request,
    addresses: &[String],
    title: Option<String>,
) -> Result<Vec<Fetched>, FetchError> {
    let mut files = Vec::new();
    for (index, address) in addresses.iter().take(request.items as usize).enumerate() {
        let path = Url::parse(address).map_err(|error| FetchError::from_text(error.to_string()))?.path().to_owned();
        let extension = match path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase() {
            known if ["jpg", "jpeg", "png", "webp", "gif"].contains(&known.as_str()) => known,
            _ => "jpg".to_owned(),
        };
        let target = request.dir.join(format!("{:03}-picture.{extension}", index + 1));
        request.web.get(address).save(&target, PICTURE_LIMIT.min(request.size_limit)).await?;
        files.push(Fetched { title: title.clone(), ..Fetched::at(target) });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn recognises_links_to_files() {
        let video = |id: &str| Some(File::Video(id.to_owned()));
        assert_eq!(file_link("https://v.redd.it/zv89llsvexdz"), video("zv89llsvexdz"));
        assert_eq!(file_link("https://v.redd.it/zv89llsvexdz/DASH_720.mp4"), video("zv89llsvexdz"));
        assert_eq!(file_link("https://www.reddit.com/video/abc1"), video("abc1"));
        assert_eq!(file_link("https://i.redd.it/a1.jpeg?x=1"), Some(File::Picture("https://i.redd.it/a1.jpeg".into())));
        assert_eq!(file_link("https://www.reddit.com/r/aww/comments/90bu6w/slug/"), None);
        assert_eq!(file_link("https://v.redd.it/..%2f..%2fx"), None);
        assert_eq!(file_link("https://v.redd.it/"), None);
    }

    #[test]
    fn finds_the_post_behind_a_link() {
        let expected = Some("https://www.reddit.com/comments/90bu6w.json?raw_json=1&limit=1".to_owned());
        for url in [
            "https://www.reddit.com/r/aww/comments/90bu6w/some_title/?share_id=1",
            "https://old.reddit.com/comments/90bu6w",
            "https://www.reddit.com/gallery/90bu6w",
            "https://redd.it/90bu6w",
        ] {
            assert_eq!(data_address(url), expected, "{url}");
        }
        assert_eq!(data_address("https://www.reddit.com/r/aww/"), None);
    }

    #[test]
    fn reads_pictures_and_galleries() {
        let answer = |post: Value| json!([{"data": {"children": [{"data": post}]}}, {}]);
        let single = answer(json!({"title": "Cat", "url_overridden_by_dest": "https://i.redd.it/cat.jpeg"}));
        assert_eq!(
            read_post(&single),
            Some(Post { title: Some("Cat".into()), pictures: vec!["https://i.redd.it/cat.jpeg".into()] })
        );
        let gallery = answer(json!({
            "title": "Two", "url": "https://www.reddit.com/gallery/x",
            "gallery_data": {"items": [{"media_id": "b"}, {"media_id": "a"}, {"media_id": "gone"}]},
            "media_metadata": {
                "a": {"s": {"u": "https://preview.redd.it/a.jpg?width=1&s=2"}},
                "b": {"s": {"gif": "https://i.redd.it/b.gif"}}
            }
        }));
        assert_eq!(
            read_post(&gallery).unwrap().pictures,
            ["https://i.redd.it/b.gif", "https://preview.redd.it/a.jpg?width=1&s=2"]
        );
        let crosspost = answer(json!({"title": "X", "crosspost_parent_list": [{"url": "https://i.redd.it/x.png"}]}));
        assert_eq!(read_post(&crosspost).unwrap().pictures, ["https://i.redd.it/x.png"]);
        let elsewhere = answer(json!({"title": "News", "url": "http://127.0.0.1/x.png"}));
        assert_eq!(read_post(&elsewhere), None);
        assert_eq!(read_post(&json!({})), None);
    }
}
