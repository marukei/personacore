//! **返答ごとに、何で作ったかが残る**（[ADR-0070](../docs/adr/0070-each-reply-remembers-what-made-it.md) /
//! 作業単位 A-28 = marukei/personacore#98）ことの検証。**本番の入口（`App::run_with_upstreams`）を通す**
//! —— 選んだプロファイルの名前（`Startup::selecting`）は `main` と同じ口から入る。
//! **実際の上流には繋がない**（`wiremock` の偽物と、偽の `llama-server`）。
//!
//! # 何を見るか
//!
//! | 見張り番 | 観測すること |
//! |---|---|
//! | [`both_paths_put_the_origin_on_the_reply_row_and_leave_the_user_row_null`] | 非ストリーミングと中継の両方で、返答の行に出どころが入り、利用者の行は `NULL`。見せる口は同じ値を返す。ログの行に名前と数が載る |
//! | [`a_switch_during_a_turn_keeps_the_origin_of_the_upstream_it_was_sent_to`] | ターンの途中で差し替えても、送った相手の出どころが残る（§決定4） |
//! | [`a_switch_that_changes_only_the_name_renames_the_origin`] | 宛先も面の値も同じで名前だけが違う切り替え（触らない面）でも、次のターンの名前は切り替え先 |
//! | [`a_switch_that_changes_only_the_args_relaunches_and_records_the_new_args`] | `args` だけが違う切り替えは子を起こし直し、拾う引数も切り替え先のもの |
//! | [`a_launched_face_keeps_only_file_names_and_no_secrets`] | 起こした面の `args` の鍵・個人のパス、宛先の利用者名とパスワードが、DB・応答・ログのどれにも出ない（§決定3） |
//! | [`a_broken_origin_does_not_stop_the_conversation`] | 壊れた `origin` を直接書いても会話は続き、見せる口は `null` と `warn` 1行（§決定5） |
//! | [`the_sent_end_token_bias_follows_what_was_actually_sent`] | 終わりのトークンの調整を送った回と送らなかった回で `sent` が変わる（§決定2） |
//!
//! 既存の DB に移行を当てたときに既存の行が `NULL` のまま読めることは `tests/store_schema.rs` の
//! `the_origin_column_leaves_existing_messages_null` が見る。
//!
//! # 守っていないもの（先に書く）
//!
//! * **ストリーミングで起こした面**（偽の `llama-server` はストリーミングに答えない）。中継の腕は外の上流で見る。
//! * **差し替えと世代の読みの間の競走**は、ここでは挟めない（2つの読みの間に `await` が無い）。
//!   版の突き合わせは `server::context` の `a_switch_installs_the_origin_with_the_client_and_the_epoch` が見る。

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{fixture_scale, has_field, install_global_log};
use personacore::domain::{CharacterId, DisplayName, Handle, Persona, ResponseLength, SessionId};
use personacore::server::{
    App, AppConfig, ENV_LLM_ENDPOINT, ENV_MAIN_MODEL, ENV_PORT, ENV_SUB_MODEL, LaunchPlan,
    ServerError, Startup, Ui, overlay_profile, parse_profiles,
};
use personacore::store::{CharacterSettings, Store};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

/// **腕を1本ずつ走らせる**（ログはバイナリで1つ。腕ごとに印から後を読む）。
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 会話するキャラクター。
const HANDLE: &str = "tsubaki";
/// 利用者の発言。
const USER_MESSAGE: &str = "おかえり";
/// **偽の上流が返す本文**（16 字。目安の下限 17 を割る）。
const REPLY: &str = "- 利用者: 山あいの町で育った";

/// **本文の依頼だけに現れる見出し**（`prompt` の定数を呼ばない）。
const PERSONA_HEADING: &str = "# ペルソナ";

/// **見せる口が読めない出どころを `null` にしたと言う行**（`server::reply_origin::UNREADABLE_ORIGIN_LINE` の写し）。
const UNREADABLE_ORIGIN_LINE: &str = "返答の出どころを読めなかったので、null として返します";

/// **分解の行**（`server::turn::log_outcome` の綴りの写し）。
const OUTCOME_LINE: &str = "応答を分解しました";

/// 待つ上限。**超えたら落とす**（緑のまま何も測らない形にしない）。
const WAIT_LIMIT: Duration = Duration::from_secs(30);
/// 待ちの刻み。
const POLL_STEP: Duration = Duration::from_millis(20);

/// **空いているポートを1つ取る。**
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("ポートを取れること");
    let port = listener.local_addr().expect("宛先を読めること").port();
    drop(listener);
    port
}

/// 上流が返す本文（OpenAI 互換・ストリーミングでない形）。
fn completion(model: &str, content: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "created": 1,
            "model": model,
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop",
            }],
        })
        .to_string(),
        "application/json",
    )
}

/// 上流が返す本文（SSE）。
fn streamed(model: &str, content: &str) -> ResponseTemplate {
    let chunk = |delta: Value, finish: Option<&str>| {
        json!({
            "id": "chatcmpl-1",
            "object": "chat.completion.chunk",
            "created": 1,
            "model": model,
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        })
    };
    let text = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        chunk(json!({"role": "assistant", "content": content}), None),
        chunk(json!({}), Some("stop")),
    );
    ResponseTemplate::new(200).set_body_raw(text, "text/event-stream")
}

/// **外の上流の偽物**（`model` を名乗り、本文にも裏方にも [`REPLY`] を返す）。
///
/// `body_delay` を渡すと、**本文の依頼だけ**その時間だけ遅らせて答える（差し替えを挟む腕）。
async fn upstream(model: &str, body_delay: Option<Duration>) -> MockServer {
    let server = MockServer::start().await;
    if let Some(delay) = body_delay {
        Mock::given(matchers::method("POST"))
            .and(matchers::path("/v1/chat/completions"))
            .and(matchers::body_string_contains(PERSONA_HEADING))
            .respond_with(completion(model, REPLY).set_delay(delay))
            .with_priority(1)
            .mount(&server)
            .await;
    }
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .and(matchers::body_partial_json(json!({"stream": true})))
        .respond_with(streamed(model, REPLY))
        .with_priority(2)
        .mount(&server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .respond_with(completion(model, REPLY))
        .with_priority(3)
        .mount(&server)
        .await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/api/v0/models"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            format!(
                r#"{{"object":"list","data":[
                  {{"id":"{model}","object":"model","type":"llm","state":"loaded",
                    "max_context_length":262144,"loaded_context_length":16384}}]}}"#
            ),
            "application/json",
        ))
        .mount(&server)
        .await;
    server
}

/// その上流へ届いた本文の依頼（届いた順。JSON）。
async fn body_requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|request| request.url.path() == "/v1/chat/completions")
        .filter(|request| String::from_utf8_lossy(&request.body).contains(PERSONA_HEADING))
        .map(|request| serde_json::from_slice(&request.body).expect("JSON として読めること"))
        .collect()
}

/// **`main` と同じ段で設定を組む**（`overlay_profile` → `with_profile_context` → `with_profile_keys` →
/// `with_profile_sampling`）。**ポートは明示**（`run_with_upstreams` からは開いた番号を受け取れない）。
fn config_of(source: &Value, name: &str, dir: &Path, port: u16) -> AppConfig {
    let pairs: Vec<(String, String)> = vec![
        // **囮**: プロファイルが勝つので、ここへは何も届かない。
        (ENV_LLM_ENDPOINT.to_owned(), "http://127.0.0.1:9".to_owned()),
        (ENV_MAIN_MODEL.to_owned(), "decoy-main".to_owned()),
        (ENV_SUB_MODEL.to_owned(), "decoy-sub".to_owned()),
        (ENV_PORT.to_owned(), port.to_string()),
    ];
    let base = move |key: &str| {
        pairs
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.clone())
    };
    let profiles =
        parse_profiles(&source.to_string(), None).expect("植えたプロファイルが読めること");
    let settings = profiles.select(name).expect("在ること").settings();
    AppConfig::from_lookup_with_data_dir(overlay_profile(&settings, base), Some(dir.to_path_buf()))
        .expect("設定を組み立てられること")
        .with_profile_context(&settings)
        .expect("書いた値を載せられること")
        .with_profile_keys(&settings)
        .with_profile_sampling(&settings)
        .with_database_path(dir.join("personacore.sqlite"))
}

/// **走っているサーバ**（`App::run_with_upstreams`）と、同じ DB を読む手元の `Store`。
struct Running {
    port: u16,
    store: Store,
    character: CharacterId,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<Result<(), ServerError>>>,
}

impl Running {
    /// プロファイル `name` を選んで起こす。`profiles` は置いたプロファイルのファイル（差し替えに使う）。
    async fn start(
        source: &Value,
        name: &str,
        profiles: &Path,
        dir: &Path,
        length: Option<ResponseLength>,
    ) -> Self {
        let port = free_port();
        let config = config_of(source, name, dir, port);
        // **キャラクターは起こす前に入れる**（手元の `Store` は同じ DB を開いたまま、行を読むのに使う）。
        let store = Store::connect(dir.join("personacore.sqlite"))
            .await
            .expect("DB を開けること");
        let character = store
            .create_character_with_settings(
                &Handle::parse(HANDLE).expect("正当な名前であること"),
                &DisplayName::parse("椿").expect("正当な表示名であること"),
                &Persona::parse("落ち着いた口調で話す。").expect("正当なペルソナであること"),
                None,
                fixture_scale(),
                CharacterSettings {
                    response_length: length,
                    ..CharacterSettings::default()
                },
            )
            .await
            .expect("キャラクターを作成できること");
        let parsed = parse_profiles(&source.to_string(), None).expect("読めること");
        let startup = Startup::new(LaunchPlan::of(parsed.select(name).expect("在ること")))
            .selecting(name)
            .with_profiles_file(profiles.to_path_buf())
            .ui(Ui::Withhold);
        let (shutdown, rx) = oneshot::channel();
        let handle = tokio::spawn({
            let config = config.clone();
            async move {
                App::run_with_upstreams(&config, startup, async move {
                    let _ = rx.await;
                })
                .await
            }
        });
        let running = Self {
            port,
            store,
            character,
            shutdown: Some(shutdown),
            handle: Some(handle),
        };
        running.wait_until_listening().await;
        running
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// 待ち受けが始まるまで待つ（最初の何回かは繋がらない）。
    async fn wait_until_listening(&self) {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            let answered = reqwest::Client::new()
                .get(self.url("/admin/upstream"))
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success());
            if answered {
                return;
            }
            assert!(Instant::now() < deadline, "待ち受けが始まらない");
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    /// 起こした面が載るまで待つ。
    async fn wait_until_ready(&self) {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            let report: Value = reqwest::Client::new()
                .get(self.url("/admin/upstream"))
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("繋がること")
                .json()
                .await
                .expect("JSON であること");
            if report["main"]["launch"]["state"] == json!("ready") {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "起こした面が載らない: {}",
                report["main"]["launch"]
            );
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    async fn session(&self) -> SessionId {
        self.store
            .create_session(self.character)
            .await
            .expect("会話を作れること")
    }

    /// **1往復させる。** 成功でなければ落とす。ストリーミングなら本文を読み切る。
    async fn turn(&self, session: SessionId, stream: bool) -> String {
        let response = reqwest::Client::new()
            .post(self.url("/v1/chat/completions"))
            .json(&json!({
                "model": format!("{HANDLE}@{}", session.get()),
                "messages": [{"role": "user", "content": USER_MESSAGE}],
                "stream": stream,
                "temperature": 0.6,
            }))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .expect("サーバへ接続できること");
        let status = response.status();
        let text = response.text().await.expect("本文を読めること");
        assert!(status.is_success(), "{status}: {text}");
        text
    }

    /// **その会話の返答の行が `count` 件になるまで待つ**（中継は返し切った後に保存する）。
    async fn wait_for_replies(&self, session: SessionId, count: usize) {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            let replies = self
                .rows(session)
                .await
                .iter()
                .filter(|(role, _)| role == "assistant")
                .count();
            if replies >= count {
                assert_eq!(replies, count, "返答の行が多すぎる");
                return;
            }
            assert!(
                Instant::now() < deadline,
                "返答の行が {count} 件にならない（いま {replies} 件）"
            );
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    /// **その会話の行の、役割と `origin` の生の値**（古い順）。
    async fn rows(&self, session: SessionId) -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT role, origin FROM message WHERE session_id = ? ORDER BY id")
            .bind(session.get())
            .fetch_all(self.store.pool())
            .await
            .expect("行を読めること")
    }

    /// **返答の行の出どころ**（古い順。JSON に読んだもの）。
    async fn reply_origins(&self, session: SessionId) -> Vec<Value> {
        self.rows(session)
            .await
            .into_iter()
            .filter(|(role, _)| role == "assistant")
            .map(|(_, origin)| {
                serde_json::from_str(&origin.expect("返答の行に出どころがあること"))
                    .expect("JSON であること")
            })
            .collect()
    }

    /// **`GET .../messages`**（生の本文と JSON）。
    async fn messages(&self, session: SessionId) -> (String, Value) {
        let response = reqwest::Client::new()
            .get(self.url(&format!(
                "/admin/characters/{HANDLE}/sessions/{}/messages",
                session.get()
            )))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .expect("繋がること");
        let status = response.status();
        let text = response.text().await.expect("本文を読めること");
        assert!(status.is_success(), "{status}: {text}");
        let json = serde_json::from_str(&text).expect("JSON であること");
        (text, json)
    }

    /// **`POST /admin/upstream/profile`**。200 でなければ落とす。
    async fn switch_to(&self, name: &str) {
        let response = reqwest::Client::new()
            .post(self.url("/admin/upstream/profile"))
            .json(&json!({ "name": name }))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .expect("切り替えを依頼できること");
        let status = response.status().as_u16();
        let text = response.text().await.expect("本文を読めること");
        assert_eq!(status, 200, "{name} へ切り替えられること: {text}");
    }

    async fn stop(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.send(()).expect("停止シグナルを送れること");
        }
        self.handle
            .take()
            .expect("起動時のタスクがあること")
            .await
            .expect("サーバタスクが panic しないこと")
            .expect("正常に終了すること");
        self.store.close().await;
    }
}

impl Drop for Running {
    /// 落ちた経路でもサーバを止める（`stop` を通らなかったとき）。
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// プロファイルを置く（差し替えが読み直す）。
fn place_profiles(dir: &Path, source: &Value) -> PathBuf {
    let path = dir.join("upstreams.json");
    std::fs::write(&path, source.to_string()).expect("プロファイルを置けること");
    path
}

/// **外の上流1つを指す面**（`extra` の欄を足す）。
fn face(endpoint: &str, model: &str, extra: Value) -> Value {
    let mut face = json!({ "endpoint": endpoint, "model": model });
    if let (Some(face), Some(extra)) = (face.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            face.insert(key.clone(), value.clone());
        }
    }
    face
}

/// **腕1: 非ストリーミングと中継の両方で、返答の行に出どころが入り、利用者の行は `NULL`**（§決定1・2）。
///
/// 見せる口（`GET .../messages`）は、DB の値と同じものを返す（利用者の行は `null`）。
/// 分解の行には、プロファイルの名前と拾った引数の数が載る（§決定6）。
#[tokio::test]
async fn both_paths_put_the_origin_on_the_reply_row_and_leave_the_user_row_null() {
    let _serial = SERIAL.lock().await;
    let log = install_global_log("personacore=info");
    let mark = log.mark();
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let server = upstream("origin-main-model", None).await;
    let source = json!({
        "picked": { "main": face(&server.uri(), "origin-main-model", json!({})) },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "picked", &profiles, dir.path(), None).await;
    let session = running.session().await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;
    let streamed = running.turn(session, true).await;
    assert!(
        streamed.contains("[DONE]"),
        "前提: 中継で返った: {streamed}"
    );
    running.wait_for_replies(session, 2).await;

    let rows = running.rows(session).await;
    let roles: Vec<&str> = rows.iter().map(|(role, _)| role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
    for (role, origin) in &rows {
        assert_eq!(
            origin.is_some(),
            role == "assistant",
            "{role} の行の出どころ: {origin:?}"
        );
    }

    let origins = running.reply_origins(session).await;
    assert_eq!(origins.len(), 2);
    for (path, origin) in ["非ストリーミング", "中継"].iter().zip(&origins) {
        assert_eq!(origin["version"], 1, "{path}: {origin}");
        assert_eq!(
            origin["personacore"],
            personacore::server::VERSION_LINE,
            "{path}"
        );
        assert_eq!(origin["profile"], "picked", "{path}");
        assert_eq!(origin["model"], "origin-main-model", "{path}");
        assert_eq!(origin["answered_name"], "origin-main-model", "{path}");
        assert_eq!(origin["gguf"], Value::Null, "{path}: 起こしていない面");
        assert_eq!(origin["adapters"], json!([]), "{path}");
        let sent = &origin["sent"];
        assert_eq!(sent["temperature"], json!(0.6), "{path}: 送った温度");
        assert_eq!(sent["repeat_penalty"], json!(1.1), "{path}");
        assert_eq!(sent["presence_penalty"], json!(0.0), "{path}");
        assert_eq!(sent["reasoning_effort"], "none", "{path}");
        assert!(sent["max_tokens"].is_u64(), "{path}: 返答の上限: {sent}");
        assert_eq!(sent["end_token_bias"], Value::Null, "{path}");
        // **引き直さなかった回も 0 と書く**（ADR-0073 §決定2。1 以上の腕は `tests/server_empty_retry.rs`）。
        assert_eq!(origin["empty_retries"], json!(0), "{path}: {origin}");
    }
    // **送った値と突き合わせる**（残した値を、上流に届いた依頼の側から押さえる）。
    let sent_bodies = body_requests(&server).await;
    assert_eq!(sent_bodies.len(), 2, "前提: 本文の依頼は2件");
    for (origin, body) in origins.iter().zip(&sent_bodies) {
        assert_eq!(origin["sent"]["max_tokens"], body["max_tokens"]);
        assert_eq!(origin["sent"]["repeat_penalty"], body["repeat_penalty"]);
        assert_eq!(origin["sent"]["reasoning_effort"], body["reasoning_effort"]);
    }

    let (_, page) = running.messages(session).await;
    let shown: Vec<Value> = page["messages"]
        .as_array()
        .expect("配列であること")
        .iter()
        .map(|message| message["origin"].clone())
        .collect();
    assert_eq!(
        shown,
        vec![
            Value::Null,
            origins[0].clone(),
            Value::Null,
            origins[1].clone()
        ],
        "見せる口が DB の値と同じものを返していない"
    );

    let output = log.contents_since(mark);
    let outcome_lines: Vec<&str> = output
        .lines()
        .filter(|line| line.contains(OUTCOME_LINE))
        .collect();
    assert_eq!(outcome_lines.len(), 2, "{outcome_lines:?}");
    for line in outcome_lines {
        assert!(
            has_field(line, r#"upstream_profile=Some("picked")"#)
                && has_field(line, "upstream_adapters=0"),
            "分解の行にプロファイルの名前と引数の数が無い: {line}"
        );
    }
    running.stop().await;
}

/// **腕2: ターンの途中で差し替えても、送った相手の出どころが残る**（§決定4）。
///
/// 本文の依頼を `first` の上流が受けたのを見てから `second` へ切り替え、その後に `first` が答える。
/// **保存の時点で「いま選ばれている名前」を読む実装は、この行に `second` を書く。**
/// 次のターンは `second` の出どころになる（対照）。答えた名前は、前の上流の名前を付けない。
#[tokio::test]
async fn a_switch_during_a_turn_keeps_the_origin_of_the_upstream_it_was_sent_to() {
    let _serial = SERIAL.lock().await;
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let first = upstream("model-first", Some(Duration::from_millis(1500))).await;
    let second = upstream("model-second", None).await;
    let source = json!({
        "first": { "main": face(&first.uri(), "model-first", json!({})) },
        "second": { "main": face(&second.uri(), "model-second", json!({})) },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "first", &profiles, dir.path(), None).await;
    let session = running.session().await;

    let turn = {
        let url = running.url("/v1/chat/completions");
        tokio::spawn(async move {
            reqwest::Client::new()
                .post(url)
                .json(&json!({
                    "model": format!("{HANDLE}@{}", session.get()),
                    "messages": [{"role": "user", "content": USER_MESSAGE}],
                    "stream": false,
                }))
                .timeout(Duration::from_secs(60))
                .send()
                .await
                .expect("サーバへ接続できること")
                .status()
        })
    };
    let deadline = Instant::now() + WAIT_LIMIT;
    while body_requests(&first).await.is_empty() {
        assert!(Instant::now() < deadline, "本文の依頼が first に届かない");
        tokio::time::sleep(POLL_STEP).await;
    }
    running.switch_to("second").await;
    // **前提: 差し替えは、ターンの途中で起きた。** 先にターンが終わっていたら、この腕は「差し替えの後に
    // 保存した回」を見ていない（差し替えより前に保存したものを読むだけになり、競合を作れていない）。
    assert!(
        !turn.is_finished(),
        "前提: 差し替えた時点で、ターンはまだ終わっていない"
    );
    assert_eq!(
        running
            .rows(session)
            .await
            .iter()
            .filter(|(role, _)| role == "assistant")
            .count(),
        0,
        "前提: 差し替えた時点で、返答の行はまだ無い"
    );
    assert!(
        body_requests(&second).await.is_empty(),
        "前提: 差し替えた時点で、本文はまだ second へ行っていない"
    );
    let status = turn.await.expect("ターンのタスクが落ちないこと");
    assert!(status.is_success(), "{status}");
    running.wait_for_replies(session, 1).await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 2).await;
    let origins = running.reply_origins(session).await;
    assert_eq!(
        (&origins[0]["profile"], &origins[0]["model"]),
        (&json!("first"), &json!("model-first")),
        "差し替えを跨いだターンに、送った相手でない出どころが残った: {}",
        origins[0]
    );
    assert_eq!(origins[0]["answered_name"], "model-first", "{}", origins[0]);
    assert_eq!(
        (&origins[1]["profile"], &origins[1]["model"]),
        (&json!("second"), &json!("model-second")),
        "対照: 差し替えの後のターンは切り替え先の出どころ: {}",
        origins[1]
    );
    assert!(
        [Value::Null, json!("model-second")].contains(&origins[1]["answered_name"]),
        "差し替えの後のターンに、前の上流の名前を付けた: {}",
        origins[1]
    );
    running.stop().await;
}

/// **腕2の続き: 名前だけが違うプロファイルへの切り替えは、触らない面の名前だけを替える**（§決定4）。
///
/// 2つのプロファイルは宛先もモデルも面の値も同じなので、差し替えは本文の面を触らない（`main=Untouched` を
/// 切り替えの行で確かめる）。**クライアントは同じままでも、次のターンの出どころは切り替え先の名前になる。**
/// 版は動かないので、名乗った名前もそのまま付く。
#[tokio::test]
async fn a_switch_that_changes_only_the_name_renames_the_origin() {
    let _serial = SERIAL.lock().await;
    let log = install_global_log("personacore=info");
    let mark = log.mark();
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let server = upstream("shared-model", None).await;
    let source = json!({
        "same-a": { "main": face(&server.uri(), "shared-model", json!({})) },
        "same-b": { "main": face(&server.uri(), "shared-model", json!({})) },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "same-a", &profiles, dir.path(), None).await;
    let session = running.session().await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;
    running.switch_to("same-b").await;
    running.turn(session, false).await;
    running.wait_for_replies(session, 2).await;

    let switched: Vec<String> = log
        .contents_since(mark)
        .lines()
        .filter(|line| line.contains("上流を差し替えます"))
        .map(str::to_owned)
        .collect();
    assert!(
        switched.len() == 1 && has_field(&switched[0], "main=Untouched"),
        "前提: 本文の面を触らない切り替えだった: {switched:?}"
    );
    let origins = running.reply_origins(session).await;
    let named: Vec<(&Value, &Value)> = origins
        .iter()
        .map(|origin| (&origin["profile"], &origin["answered_name"]))
        .collect();
    assert_eq!(
        named,
        vec![
            (&json!("same-a"), &json!("shared-model")),
            (&json!("same-b"), &json!("shared-model")),
        ],
        "触らない面の出どころの名前が、切り替え先に替わっていない"
    );
    running.stop().await;
}

/// **腕2の続き: `args` だけが違うプロファイルへの切り替えは、子を起こし直し、拾う引数も切り替え先のものになる**（§決定4）。
///
/// gguf も宛先も同じで、`--lora` の値だけが違う。子の記述が違うので止めて起こし直し（`main=Launched`）、
/// 載った後のターンの `adapters` は切り替え先の値になる。
#[tokio::test]
async fn a_switch_that_changes_only_the_args_relaunches_and_records_the_new_args() {
    let _serial = SERIAL.lock().await;
    let log = install_global_log("personacore=info");
    let mark = log.mark();
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let gguf = dir.path().join("planted-args.gguf");
    std::fs::write(&gguf, b"not a real gguf").expect("置けること");
    let upstream_port = free_port();
    let launched = |lora: &str| {
        json!({
            "main": {
                "endpoint": format!("http://127.0.0.1:{upstream_port}"),
                "model": "args-model",
                "gguf": gguf,
                "command": fake_llama_server(),
                "args": ["--pc-chat", REPLY, "--lora", lora],
            },
        })
    };
    let source = json!({
        "args-a": launched("first-lora.gguf"),
        "args-b": launched("second-lora.gguf"),
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "args-a", &profiles, dir.path(), None).await;
    running.wait_until_ready().await;
    let session = running.session().await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;
    running.switch_to("args-b").await;
    running.wait_until_ready().await;
    running.turn(session, false).await;
    running.wait_for_replies(session, 2).await;

    let switched: Vec<String> = log
        .contents_since(mark)
        .lines()
        .filter(|line| line.contains("上流を差し替えます"))
        .map(str::to_owned)
        .collect();
    assert!(
        switched.len() == 1 && has_field(&switched[0], "main=Launched"),
        "前提: 子を起こし直す切り替えだった: {switched:?}"
    );
    let origins = running.reply_origins(session).await;
    let recorded: Vec<(&Value, &Value)> = origins
        .iter()
        .map(|origin| (&origin["profile"], &origin["adapters"]))
        .collect();
    assert_eq!(
        recorded,
        vec![
            (
                &json!("args-a"),
                &json!([{"arg": "--lora", "values": ["first-lora.gguf"]}])
            ),
            (
                &json!("args-b"),
                &json!([{"arg": "--lora", "values": ["second-lora.gguf"]}])
            ),
        ],
        "args だけを替えた切り替えの後に、拾う引数が切り替え先のものになっていない"
    );
    running.stop().await;
}

/// **腕3: 起こした面の鍵・個人のパス、宛先の利用者名とパスワードが、DB・応答・ログのどれにも出ない**（§決定3）。
///
/// 偽の `llama-server`（`--pc-chat` でチャットに答える腕）を `command` の絶対パスで起こす。`args` に
/// `--lora=<パス>`（`=` の形・Windows の区切り）、`--lora-scaled` の強さ付きのコンマ区切り（`/` と `\` の両方）、
/// 鍵らしい値、強さの位置の鍵（`--control-vector-scaled <パス>:<鍵>` —— 尾ごと捨てる）、
/// ファイルの位置の `-` で始まる値（`--lora --hf-token=<鍵>` —— 値なし）、値の無い末尾の `--control-vector` を入れる。
/// 残るのはファイル名と強さの数だけ。
///
/// **ログは、印から後の全部を見る**（personacore は DB の置き場所を言うので、一時ディレクトリそのものは
/// ログに出てよい。ここで見るのは `args` と宛先にしか書いていない綴り）。
#[tokio::test]
async fn a_launched_face_keeps_only_file_names_and_no_secrets() {
    const USER: &str = "pc-a28-user";
    const PASSWORD: &str = "pc-a28-password";
    const KEY: &str = "pc-a28-api-key";
    const PRIVATE: &str = "pc-a28-private-dir";
    const SCALE_KEY: &str = "pc-a28-scale-key";
    const DASH_KEY: &str = "pc-a28-dash-key";
    let _serial = SERIAL.lock().await;
    let log = install_global_log("personacore=info");
    let mark = log.mark();
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let private = dir.path().join(PRIVATE);
    std::fs::create_dir_all(&private).expect("作れること");
    let gguf = private.join("planted-a28.gguf");
    std::fs::write(&gguf, b"not a real gguf").expect("置けること");
    let private_text = private.to_string_lossy().into_owned();
    let forward = private_text.replace('\\', "/");

    let upstream_port = free_port();
    let source = json!({
        "launched": {
            "main": {
                "endpoint": format!("http://{USER}:{PASSWORD}@127.0.0.1:{upstream_port}"),
                "model": "launched-model",
                "gguf": gguf,
                "command": fake_llama_server(),
                "args": [
                    "--pc-chat", REPLY,
                    "--api-key", KEY,
                    format!(r"--lora={private_text}\x.gguf"),
                    "--lora-scaled",
                    format!(r"{forward}/y.gguf:0.5,{private_text}\z.gguf:1.25"),
                    // 強さの位置の鍵（数でないので尾ごと捨てる）と、ファイルの位置の `-` で始まる値（値なし）。
                    "--control-vector-scaled",
                    format!("{forward}/cv.gguf:{SCALE_KEY}"),
                    "--lora",
                    format!("--hf-token={DASH_KEY}"),
                    "--control-vector",
                ],
            },
        },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "launched", &profiles, dir.path(), None).await;
    running.wait_until_ready().await;
    let session = running.session().await;
    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;

    let origins = running.reply_origins(session).await;
    let origin = &origins[0];
    assert_eq!(origin["profile"], "launched", "{origin}");
    assert_eq!(origin["model"], "launched-model", "{origin}");
    assert_eq!(origin["gguf"], "planted-a28.gguf", "{origin}");
    assert_eq!(origin["answered_name"], "planted-a28.gguf", "{origin}");
    assert_eq!(
        origin["adapters"],
        json!([
            {"arg": "--lora", "values": ["x.gguf"]},
            {"arg": "--lora-scaled", "values": ["y.gguf:0.5", "z.gguf:1.25"]},
            {"arg": "--control-vector-scaled", "values": ["cv.gguf"]},
            {"arg": "--lora", "values": []},
            {"arg": "--control-vector", "values": []},
        ]),
        "{origin}"
    );

    let stored: Vec<String> = running
        .rows(session)
        .await
        .into_iter()
        .filter_map(|(_, origin)| origin)
        .collect();
    let (shown, _) = running.messages(session).await;
    let output = log.contents_since(mark);
    let dir_text = dir.path().to_string_lossy().into_owned();
    let dir_forward = dir_text.replace('\\', "/");
    for secret in [USER, PASSWORD, KEY, PRIVATE, SCALE_KEY, DASH_KEY] {
        for written in &stored {
            assert!(!written.contains(secret), "DB に {secret}: {written}");
        }
        assert!(!shown.contains(secret), "応答に {secret}: {shown}");
        let leaked: Vec<&str> = output
            .lines()
            .filter(|line| line.contains(secret))
            .collect();
        assert!(leaked.is_empty(), "ログに {secret}: {leaked:?}");
    }
    // **個人のパス**（一時ディレクトリは利用者のディレクトリの下にある）は、DB と応答に出ない。
    for path in [dir_text.as_str(), dir_forward.as_str()] {
        for written in &stored {
            assert!(!written.contains(path), "DB にパス: {written}");
        }
        assert!(
            !shown.contains(path) && !shown.contains(&path.replace('\\', "\\\\")),
            "応答にパス: {shown}"
        );
    }
    let outcome: Vec<&str> = output
        .lines()
        .filter(|line| line.contains(OUTCOME_LINE))
        .collect();
    assert!(
        outcome.len() == 1
            && has_field(outcome[0], r#"upstream_profile=Some("launched")"#)
            && has_field(outcome[0], "upstream_adapters=5"),
        "分解の行: {outcome:?}"
    );
    running.stop().await;
}

/// **腕4: 壊れた `origin` を直接書いた行があっても会話は続き、見せる口は `null` と `warn` 1行**（§決定5）。
#[tokio::test]
async fn a_broken_origin_does_not_stop_the_conversation() {
    let _serial = SERIAL.lock().await;
    let log = install_global_log("personacore=info");
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let server = upstream("origin-main-model", None).await;
    let source = json!({
        "picked": { "main": face(&server.uri(), "origin-main-model", json!({})) },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(&source, "picked", &profiles, dir.path(), None).await;
    let session = running.session().await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;
    sqlx::query(
        "UPDATE message SET origin = '{壊れた' WHERE session_id = ? AND role = 'assistant'",
    )
    .bind(session.get())
    .execute(running.store.pool())
    .await
    .expect("直接書けること");

    // **会話は続く**（履歴は列を読まない）。
    running.turn(session, false).await;
    running.wait_for_replies(session, 2).await;
    let history = body_requests(&server).await;
    assert_eq!(history.len(), 2, "前提: 2往復目の本文が上流へ届いた");
    assert!(
        history[1]["messages"].to_string().contains(REPLY),
        "2往復目の依頼に、壊れた行の返答が履歴として載っていない"
    );

    let mark = log.mark();
    let (_, page) = running.messages(session).await;
    let shown: Vec<bool> = page["messages"]
        .as_array()
        .expect("配列であること")
        .iter()
        .map(|message| message["origin"].is_null())
        .collect();
    assert_eq!(
        shown,
        [true, true, true, false],
        "壊れた行だけ null、新しい返答は読める"
    );
    let output = log.contents_since(mark);
    let warned: Vec<&str> = output
        .lines()
        .filter(|line| line.contains(UNREADABLE_ORIGIN_LINE))
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0].contains("WARN") && !warned[0].contains("壊れた"),
        "warn で、中身を載せない: {}",
        warned[0]
    );
    running.stop().await;
}

/// **腕5: 終わりのトークンの調整を送った回と送らなかった回で、`sent` が変わる**（§決定2 / ADR-0066）。
///
/// 目安の下限 17 に対して返答は 16 字。新しい会話の最初の往復には載らず、2往復目に載る。
/// **残した値は、上流に届いた依頼の `logit_bias` と突き合わせる**（プロファイルに書いた値を写す実装は、
/// 1往復目にも値を残すので赤になる）。
#[tokio::test]
async fn the_sent_end_token_bias_follows_what_was_actually_sent() {
    let _serial = SERIAL.lock().await;
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let server = upstream("origin-main-model", None).await;
    let source = json!({
        "lowered": {
            "main": face(&server.uri(), "origin-main-model", json!({
                "sampling": { "end_token_bias": { "token": 248_046, "bias": -3.0 } },
            })),
        },
    });
    let profiles = place_profiles(dir.path(), &source);
    let running = Running::start(
        &source,
        "lowered",
        &profiles,
        dir.path(),
        Some(ResponseLength::parse(17, 600).expect("範囲の中")),
    )
    .await;
    let session = running.session().await;

    running.turn(session, false).await;
    running.wait_for_replies(session, 1).await;
    running.turn(session, false).await;
    running.wait_for_replies(session, 2).await;

    let sent_bodies = body_requests(&server).await;
    assert_eq!(
        sent_bodies
            .iter()
            .map(|body| body.get("logit_bias").cloned())
            .collect::<Vec<_>>(),
        vec![None, Some(json!({"248046": -3.0}))],
        "前提: 1往復目は送らず、2往復目に送った"
    );
    let origins = running.reply_origins(session).await;
    assert_eq!(origins[0]["sent"]["end_token_bias"], Value::Null);
    assert_eq!(
        origins[1]["sent"]["end_token_bias"],
        json!({"token": 248_046, "bias": -3.0})
    );
    running.stop().await;
}

/// **偽の `llama-server` の絶対パス**（このバイナリ用に `CARGO_TARGET_TMPDIR` の下へ写す）。
///
/// 名前は `llama-server`（＋接尾辞）—— 偽物は置かれた名前で受ける形を変え、personacore は `serve` を付けない。
fn fake_llama_server() -> PathBuf {
    static PLACED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    PLACED
        .get_or_init(|| {
            let bin_dir =
                PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fake-llama-reply-origin");
            std::fs::create_dir_all(&bin_dir).expect("置き場所を作れること");
            let target = bin_dir.join(format!("llama-server{}", std::env::consts::EXE_SUFFIX));
            // **前の回の偽物がまだ生きていると、複製は「使用中」で失敗する**（`tests/upstream_launch.rs` と同じ）。
            if std::fs::copy(env!("CARGO_BIN_EXE_fake_llama"), &target).is_err() {
                assert!(
                    target.is_file(),
                    "偽の llama-server を置けず、前の写しも無い"
                );
            }
            target
        })
        .clone()
}
