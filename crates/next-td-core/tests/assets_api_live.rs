//! Live smoke against a real API server (the asset/command import source).
//! Ignored by default so CI and `cargo test` never need a server; run with:
//!
//! ```text
//! OMNYSSH_API_URL=http://localhost:8088 \
//! OMNYSSH_API_TOKEN=ntpat_… \
//! cargo test -p omnyssh-core --test assets_api_live -- --ignored --nocapture
//! ```

use omnyssh_core::assets_api::ApiClient;

fn config() -> Option<(String, String)> {
    let url = std::env::var("OMNYSSH_API_URL").ok()?;
    let token = std::env::var("OMNYSSH_API_TOKEN").ok()?;
    if url.is_empty() || token.is_empty() {
        None
    } else {
        Some((url, token))
    }
}

#[tokio::test]
#[ignore = "needs a live API server via OMNYSSH_API_URL/OMNYSSH_API_TOKEN"]
async fn ping_fetch_assets_and_commands() {
    let Some((url, token)) = config() else {
        panic!("set OMNYSSH_API_URL and OMNYSSH_API_TOKEN to run the live smoke");
    };
    let client = ApiClient::new(&url, &token).expect("url");

    let who = client.ping().await.expect("ping");
    println!("ping: {who:?}");
    assert!(
        who.username.is_some() || who.nickname.is_some(),
        "ping identifies the token owner"
    );

    let assets = client.fetch_all_assets(None).await.expect("assets");
    println!(
        "assets: {} kept, {} skipped, total {:?}",
        assets.items.len(),
        assets.skipped,
        assets.total
    );
    for a in &assets.items {
        assert!(a.hostname.is_some(), "every kept asset has an address");
    }

    let commands = client.fetch_all_commands(None).await.expect("commands");
    println!(
        "commands: {} kept, {} skipped, total {:?}",
        commands.items.len(),
        commands.skipped,
        commands.total
    );
    for c in &commands.items {
        assert!(
            c.name.is_some() && c.content.is_some(),
            "every kept command has name and content"
        );
    }
}

#[tokio::test]
#[ignore = "needs a live API server via OMNYSSH_API_URL/OMNYSSH_API_TOKEN"]
async fn bad_token_is_an_auth_error() {
    let Some((url, _)) = config() else {
        panic!("set OMNYSSH_API_URL and OMNYSSH_API_TOKEN to run the live smoke");
    };
    let client = ApiClient::new(&url, "ntpat_definitely-wrong").expect("url");
    let err = client.ping().await.expect_err("wrong token must fail");
    assert!(err.to_string().contains("401"), "unexpected error: {err}");
}
