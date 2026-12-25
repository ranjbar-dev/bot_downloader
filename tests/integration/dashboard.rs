//! The dashboard's API, as the page in the browser uses it.

use igsave::web::auth;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::setup::{Bot, CHANNEL, eventually};
use crate::telegram::{BOT, TOKEN};

const PASSWORD: &str = "correct horse battery";
const ONE_VIDEO: &str = r#"cp "$CLIP" "$OUT/001-abc.mp4"; report "$OUT/001-abc.mp4" 'A clip'"#;

struct Admin {
    bot: Bot,
    cookie: String,
}

impl Admin {
    async fn start(script: &str) -> Self {
        let bot = Bot::start(script).await;
        let hash = auth::hash_password(PASSWORD.into()).await.unwrap();
        bot.app.db.set_admin("admin".into(), hash, 1).await.unwrap();
        let mut admin = Self { bot, cookie: String::new() };
        admin.cookie = admin.sign_in(PASSWORD).await.unwrap();
        admin
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.bot
            .http
            .request(method, format!("{}/api/admin{path}", self.bot.address))
            .header("cookie", &self.cookie)
            .header("x-requested-with", "igsave")
    }

    async fn sign_in(&self, password: &str) -> Result<String, StatusCode> {
        let answer = self
            .request(Method::POST, "/login")
            .json(&json!({"username": "Admin", "password": password}))
            .send()
            .await
            .unwrap();
        if !answer.status().is_success() {
            return Err(answer.status());
        }
        let cookie = answer.headers()["set-cookie"].to_str().unwrap().to_owned();
        for part in ["__Host-igsave=", "; Path=/;", "Secure", "HttpOnly", "SameSite=Strict"] {
            assert!(cookie.contains(part), "{part} is missing");
        }
        Ok(cookie.split(';').next().unwrap().to_owned())
    }

    async fn call(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        let mut request = self.request(method.clone(), path);
        if method != Method::GET {
            request = request.json(&body);
        }
        let answer = request.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap_or(Value::Null))
    }

    async fn get(&self, path: &str) -> Value {
        let (status, answer) = self.call(Method::GET, path, Value::Null).await;
        assert_eq!(status, 200, "{path}: {answer}");
        answer
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(Method::POST, path, body).await;
        assert_eq!(status, 200, "{path}: {answer}");
        answer
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_works_without_signing_in() {
    let admin = Admin::start("exit 1").await;
    let bot = &admin.bot;
    for (method, path) in [
        ("GET", "/me"),
        ("GET", "/overview"),
        ("GET", "/events"),
        ("GET", "/queue"),
        ("GET", "/jobs"),
        ("POST", "/jobs"),
        ("GET", "/jobs/1"),
        ("POST", "/jobs/1/cancel"),
        ("POST", "/jobs/1/retry"),
        ("POST", "/jobs/1/links"),
        ("POST", "/links/1/revoke"),
        ("GET", "/files"),
        ("DELETE", "/files"),
        ("DELETE", "/files/a"),
        ("GET", "/users"),
        ("GET", "/users/1"),
        ("POST", "/users/1/ban"),
        ("DELETE", "/users/1/ban"),
        ("POST", "/users/1/check"),
        ("POST", "/users/1/message"),
        ("GET", "/broadcasts"),
        ("POST", "/broadcasts"),
        ("POST", "/broadcasts/1/stop"),
        ("GET", "/settings"),
        ("PUT", "/settings"),
        ("PUT", "/bot-token"),
        ("PUT", "/sites/x/cookies"),
        ("DELETE", "/sites/x/cookies"),
        ("POST", "/ytdlp/update"),
        ("GET", "/logs"),
        ("POST", "/password"),
        ("POST", "/logout"),
    ] {
        let answer = bot
            .http
            .request(method.parse().unwrap(), format!("{}/api/admin{path}", bot.address))
            .header("x-requested-with", "igsave")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(answer.status(), 401, "{method} {path}");
    }

    // The page itself is public, but tells nothing.
    let page = bot.get(&bot.address).await;
    assert_eq!(page.status(), 200);
    let policy = page.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(policy.contains("default-src 'none'") && !policy.contains("unsafe"));
    assert_eq!(page.headers()["x-frame-options"], "DENY");
    assert!(!page.text().await.unwrap().contains(BOT));
    for path in
        ["/assets/app.js", "/assets/kit.css", "/assets/vendor/preact-htm.js", "/assets/pages/settings.js", "/healthz"]
    {
        assert_eq!(bot.get(&format!("{}{path}", bot.address)).await.status(), 200, "{path}");
    }
    for path in ["/assets/../Cargo.toml", "/assets/nope.js", "/downloads", "/admin"] {
        assert_eq!(bot.get(&format!("{}{path}", bot.address)).await.status(), 404, "{path}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_and_out() {
    let admin = Admin::start("exit 1").await;
    assert_eq!(admin.get("/me").await["username"], "admin");

    // Another site can neither fake the header nor the origin.
    let bot = &admin.bot;
    let forged =
        |request: reqwest::RequestBuilder| async { request.json(&json!({})).send().await.unwrap().status().as_u16() };
    let url = format!("{}/api/admin/ytdlp/update", bot.address);
    assert_eq!(forged(bot.http.post(&url).header("cookie", &admin.cookie)).await, 403);
    let request = admin.request(Method::POST, "/ytdlp/update").header("origin", "https://evil.example.com");
    assert_eq!(forged(request).await, 403);

    let (status, answer) =
        admin.call(Method::POST, "/password", json!({"current": "wrong", "password": "another good one"})).await;
    assert_eq!((status, answer["field"].as_str()), (422, Some("current")));
    let (status, answer) =
        admin.call(Method::POST, "/password", json!({"current": PASSWORD, "password": "short"})).await;
    assert_eq!((status, answer["field"].as_str()), (422, Some("password")));
    let second = admin.sign_in(PASSWORD).await.unwrap();
    admin.post("/password", json!({"current": PASSWORD, "password": "another good one"})).await;
    let first_after = admin.call(Method::GET, "/me", Value::Null).await.0;
    let second_after =
        bot.http.get(format!("{}/api/admin/me", bot.address)).header("cookie", second).send().await.unwrap();
    assert_eq!((first_after, second_after.status().as_u16()), (401, 401), "all sessions end with the old password");

    assert_eq!(admin.sign_in(PASSWORD).await, Err(StatusCode::UNAUTHORIZED));
    let cookie = admin.sign_in("another good one").await.unwrap();
    let admin = Admin { cookie, ..admin };
    admin.post("/logout", json!({})).await;
    assert_eq!(admin.call(Method::GET, "/me", Value::Null).await.0, 401);

    // Guessing gets slow.
    for _ in 0..5 {
        assert_eq!(admin.sign_in("guess").await, Err(StatusCode::UNAUTHORIZED));
    }
    assert_eq!(admin.sign_in("another good one").await, Err(StatusCode::TOO_MANY_REQUESTS));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_from_the_dashboard() {
    let admin = Admin::start(ONE_VIDEO).await;
    for url in ["", "x.com/a", "ftp://x.com/a", "https://127.0.0.1/a", "https://localhost/a", "https://x.com/a b"] {
        let (status, answer) = admin.call(Method::POST, "/jobs", json!({"url": url})).await;
        assert_eq!((status, answer["field"].as_str()), (422, Some("url")), "{url}: {answer}");
    }
    let id = admin.post("/jobs", json!({"url": "https://example.com/some/video"})).await["id"].as_i64().unwrap();
    eventually("the download is done", async || admin.get(&format!("/jobs/{id}")).await["job"]["state"] == "done")
        .await;
    let detail = admin.get(&format!("/jobs/{id}")).await;
    assert_eq!((detail["job"]["provider"].as_str(), detail["job"]["title"].as_str()), (Some("other"), Some("A clip")));
    assert_eq!(detail["on_disk"], true);
    let link = &detail["links"][0];
    assert_eq!(link["works"], true);
    let address = link["address"].as_str().unwrap();
    assert_eq!(admin.bot.get(address).await.status(), 200);
    assert!(admin.bot.telegram.calls("sendVideo").is_empty() && admin.bot.telegram.calls("sendMessage").is_empty());

    admin.post(&format!("/links/{}/revoke", link["id"]), json!({})).await;
    let revoked = admin.bot.get(address).await;
    assert_eq!(revoked.status(), 410);
    assert!(revoked.text().await.unwrap().contains("switched off"));
    admin.post(&format!("/jobs/{id}/links"), json!({})).await;
    let links = admin.get(&format!("/jobs/{id}")).await["links"].clone();
    assert_eq!((links[0]["works"].as_bool(), links[1]["works"].as_bool()), (Some(false), Some(true)));

    let files = admin.get("/files").await;
    assert_eq!(files.as_array().unwrap().len(), 1);
    let key = files[0]["key"].as_str().unwrap();
    assert_eq!(admin.call(Method::DELETE, &format!("/files/{key}"), json!({})).await.0, 200);
    assert_eq!(admin.call(Method::DELETE, &format!("/files/{key}"), json!({})).await.0, 404);
    assert!(admin.get("/files").await.as_array().unwrap().is_empty());
    assert_eq!(admin.bot.get(links[1]["address"].as_str().unwrap()).await.status(), 410);
    assert_eq!(admin.call(Method::POST, &format!("/jobs/{id}/links"), json!({})).await.0, 409);
    assert_eq!(admin.call(Method::GET, "/jobs/999", json!({})).await.0, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_history_and_overview() {
    let admin = Admin::start("sleep 60").await;
    admin.bot.without_gate().await;
    admin.bot.telegram.says(42, 1, "https://x.com/a/status/1");
    eventually("it runs", async || admin.get("/queue").await[0]["progress"]["phase"] == "downloading").await;
    let job = admin.get("/queue").await[0].clone();
    assert_eq!((job["user_name"].as_str(), job["state"].as_str()), (Some("Sara Test"), Some("running")));
    assert_eq!(admin.call(Method::POST, "/jobs/1/retry", json!({})).await.0, 409);
    admin.post("/jobs/1/cancel", json!({})).await;
    eventually("it's cancelled", async || admin.get("/jobs/1").await["job"]["state"] == "cancelled").await;
    assert_eq!(admin.call(Method::POST, "/jobs/1/cancel", json!({})).await.0, 409);
    admin.post("/jobs/1/retry", json!({})).await;
    eventually("it runs again", async || admin.get("/jobs/1").await["job"]["state"] == "running").await;
    assert_eq!(admin.bot.telegram.messages(42).len(), 2, "the user hears about the second try");
    admin.post("/jobs/1/cancel", json!({})).await;
    eventually("cancelled again", async || admin.get("/jobs/1").await["job"]["state"] == "cancelled").await;

    assert_eq!(admin.get("/jobs?search=sara&state=cancelled&page=1").await["total"], 1);
    assert_eq!(admin.get("/jobs?provider=tiktok").await["total"], 0);
    assert_eq!(admin.get("/jobs?user_id=42&page=2").await["rows"], json!([]));

    let overview = admin.get("/overview?days=7&offset=12600").await;
    assert_eq!(
        overview["health"]["bot"],
        json!({"state": "running", "username": BOT, "since": overview["health"]["bot"]["since"]})
    );
    assert_eq!(overview["health"]["server"]["up"], true);
    assert_eq!(overview["health"]["ytdlp"]["version"], "2026.01.01");
    assert_eq!(overview["users"], 1);
    assert!(overview["storage"]["free"].as_u64().unwrap() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn users_and_messages() {
    let admin = Admin::start("exit 1").await;
    let telegram = &admin.bot.telegram;
    telegram.says(42, 1, "hello");
    eventually("the user is known", async || admin.get("/users").await["total"] == 1).await;
    let user = admin.get("/users/42").await;
    assert_eq!((user["name"].as_str(), user["username"].as_str()), (Some("Sara Test"), Some("user42")));
    assert_eq!(admin.call(Method::GET, "/users/43", json!({})).await.0, 404);

    assert!(user["member"].is_null());
    telegram.set_member(42, "member");
    assert_eq!(admin.post("/users/42/check", json!({})).await["member"], "member");
    assert_eq!(admin.get("/users?filter=members&search=user42").await["total"], 1);

    let banned = admin.post("/users/42/ban", json!({"reason": " spam "})).await;
    assert_eq!(banned["ban_reason"], "spam");
    assert_eq!(admin.get("/users?filter=banned").await["total"], 1);
    assert_eq!(admin.call(Method::DELETE, "/users/42/ban", json!({})).await.1["banned_at"], Value::Null);

    assert_eq!(admin.call(Method::POST, "/users/42/message", json!({"text": "  "})).await.0, 422);
    admin.post("/users/42/message", json!({"text": "Hi from the admin"})).await;
    telegram.wait_for_text(42, "Hi from the admin").await;

    // A broadcast reaches everyone who can be reached.
    telegram.says(43, 2, "hello");
    telegram.says(44, 3, "hello");
    eventually("three users", async || admin.get("/users").await["total"] == 3).await;
    admin.bot.app.db.set_ban(44, Some((1, String::new()))).await.unwrap();
    assert_eq!(admin.get("/broadcasts").await["audience"], 2);
    telegram.fail_next("sendMessage", 403, "Forbidden: bot was blocked by the user", None);
    admin.post("/broadcasts", json!({"text": "News for <b>all</b>", "html": true})).await;
    eventually("it's finished", async || admin.get("/broadcasts").await["rows"][0]["state"] == "done").await;
    let row = admin.get("/broadcasts").await["rows"][0].clone();
    assert_eq!((row["total"].as_i64(), row["sent"].as_i64(), row["failed"].as_i64()), (Some(2), Some(1), Some(1)));
    let sent = telegram.wait_for("sendMessage", |body| body["chat_id"] == 43 && body["parse_mode"] == "HTML").await;
    assert_eq!(sent["text"], "News for <b>all</b>");
    assert_eq!(admin.get("/users?filter=unreachable").await["rows"][0]["id"], 42);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_token_and_cookies() {
    let admin = Admin::start("exit 1").await;
    let all = admin.get("/settings").await;
    assert_eq!(all["settings"]["gate_channel"], CHANNEL);
    assert_eq!(all["settings"]["gate_enabled"], true);
    assert_eq!(all["sites"].as_array().unwrap().len(), 16);
    assert_eq!(all["sites"][15]["access"], "youtube", "Spotify's songs come from YouTube");
    assert_eq!(all["bot_id"], "123456789");
    assert!(!all.to_string().contains(TOKEN), "the token stays secret");

    let (status, answer) = admin.call(Method::PUT, "/settings", json!({"workers": 99})).await;
    assert_eq!((status, answer["field"].as_str()), (422, Some("workers")));
    admin.bot.app.db.record_member(42, "member".into(), 1).await.unwrap();
    let (status, answer) = admin.call(Method::PUT, "/settings", json!({"workers": 3, "disabled_sites": ["x"]})).await;
    assert_eq!((status, answer["settings"]["workers"].as_i64()), (200, Some(3)));
    assert_eq!(answer["sites"][1]["enabled"], false);
    assert!(admin.bot.app.db.member_status(42).await.unwrap().is_some());
    admin.call(Method::PUT, "/settings", json!({"gate_channel": -1_009})).await;
    assert!(admin.bot.app.db.member_status(42).await.unwrap().is_none(), "another channel has other members");

    for token in ["nonsense", "123456789:AAwrong-token-with-enough-characters-0"] {
        let (status, answer) = admin.call(Method::PUT, "/bot-token", json!({"token": token})).await;
        assert_eq!((status, answer["field"].as_str()), (422, Some("token")), "{token}");
    }
    assert_eq!(admin.call(Method::PUT, "/bot-token", json!({"token": TOKEN})).await.1["username"], BOT);
    eventually("the bot is back", async || {
        admin.bot.telegram.calls("getMe").len() >= 3 && admin.bot.app.telegram.session().is_some()
    })
    .await;

    let cookies = ".x.com\tTRUE\t/\tTRUE\t1893456000\tauth_token\tsecret-value\n";
    assert_eq!(admin.call(Method::PUT, "/sites/x/cookies", json!({"text": "<html>"})).await.0, 400);
    assert_eq!(admin.call(Method::PUT, "/sites/..%2Fx/cookies", json!({"text": cookies})).await.0, 400);
    let (status, answer) = admin.call(Method::PUT, "/sites/x/cookies", json!({"text": cookies})).await;
    assert_eq!(status, 200);
    assert!(answer["sites"][1]["cookies_at"].is_i64() && !answer.to_string().contains("secret-value"));
    admin.call(Method::DELETE, "/sites/x/cookies", json!({})).await;
    admin.call(Method::PUT, "/settings", json!({"site_proxies": {"youtube": "socks5h://127.0.0.1:1"}})).await;
    assert_eq!(admin.get("/settings").await["sites"][15]["proxy"], "socks5h://127.0.0.1:1");
    assert!(admin.get("/settings").await["sites"][1]["cookies_at"].is_null());

    assert_eq!(
        admin.bot.get(&format!("{}/healthz", admin.bot.address)).await.json::<Value>().await.unwrap()["status"],
        "ok"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn live_updates_arrive() {
    let admin = Admin::start("sleep 60").await;
    let mut events = admin.request(Method::GET, "/events").send().await.unwrap();
    assert_eq!(events.headers()["content-type"], "text/event-stream");
    assert_eq!(events.headers()["x-accel-buffering"], "no");
    admin.post("/jobs", json!({"url": "https://x.com/a/status/77"})).await;
    let mut text = String::new();
    let seen = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !(text.contains("event: health")
            && text.contains("status/77")
            && text.contains("\"phase\":\"downloading\""))
        {
            text.push_str(&String::from_utf8_lossy(&events.chunk().await.unwrap().unwrap()));
        }
    })
    .await;
    assert!(seen.is_ok(), "{text}");
}
