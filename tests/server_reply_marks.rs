//! **返答の印の口**（`POST /admin/characters/{handle}/sessions/{session_id}/marks` と、
//! `GET …/messages` の `marks` / ADR-0071 §決定3・4・5 / 作業単位 A-29a = marukei/personacore#100）の検証。
//!
//! **本番の入口（`App::bind`）から起動する。** 上流は `wiremock`（実機の上流には繋がない）。
//!
//! | 見るもの | テスト |
//! |---|---|
//! | 8種類（ADR-0073 で `empty_reply` を足した）を付け・外し、応答と会話を読む口の両方で、表の順に返る | `every_kind_is_put_on_and_taken_off_through_the_route` |
//! | 真ん中の返答に付けた印が、隣の返答に載らない | `a_mark_shows_on_the_reply_it_was_put_on_only` |
//! | 同じ依頼を2回送っても同じ答え | `the_same_request_twice_answers_the_same` |
//! | 断り方（404 / 400）と、確かめる順（パス → 本文 → キャラクター → 会話 → 返答） | `refusals_say_what_to_fix_in_the_documented_order` |
//! | しまったキャラクターの会話にも付けられる | `a_put_away_character_s_reply_can_be_marked` |
//! | 印を付けても会話の行・時刻・並びが変わらない | `marking_moves_no_conversation` |
//! | 知らない綴りの行があっても会話は読め、ほかの印は残る（`warn` に値を載せない） | `an_unknown_spelling_in_the_table_does_not_stop_the_page` |
//! | 成功のログに返答の本文を載せない | `the_success_log_does_not_carry_the_reply` |
//! | **印の有無で、上流へ出る依頼（本文・裏方）が1バイトも変わらない** | `marks_do_not_reach_any_request_to_the_upstream` |
//!
//! 口が `POST` だけであることは `tests/server_admin_sessions.rs` の
//! `only_post_is_exposed_for_the_marks_path` が見る（会話の口の見張り番の隣）。

mod common;

use std::time::{Duration, Instant};

use personacore::domain::{DisplayName, Handle, NewMessage, Persona, Role, SessionId};
use personacore::server::{
    App, AppConfig, BackgroundProbe, BindAddr, ENV_LLM_ENDPOINT, ENV_MAIN_MODEL, ENV_SUB_MODEL,
};
use personacore::store::Store;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use common::{fixture_scale, install_global_log};

const MAIN_MODEL: &str = "ministral-3-14b-reasoning-2512";
const SUB_MODEL: &str = "ministral-3-3b-reasoning-2512";

/// 本文の依頼だけに現れる見出し（`tests/server_agreement_proposals.rs` と同じ綴り）。
const PERSONA_HEADING: &str = "# ペルソナ";

/// 抽出の依頼だけに現れる綴り（`prompt::extraction` の冒頭の文）。
const EXTRACTION_MARKER: &str = "後の会話で役に立つ事実だけを";

/// 本文の上流が返す返答。
const REPLY: &str = "「おかえりなさい」 彼女は本を閉じた。";

/// 表の順の綴り（**直書き**。`ReplyMarkKind::ALL` から作らない）。
const TABLE_ORDER: [&str; 8] = [
    "refused",
    "too_long",
    "too_short",
    "out_of_voice",
    "unnatural_wording",
    "confused_identity",
    "good",
    // ADR-0073 §決定1（作業単位 A-30）。
    "empty_reply",
];

fn upstream_body(model: &str, content: &str) -> String {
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
    .to_string()
}

struct Harness {
    upstream: MockServer,
    store: Store,
    addr: std::net::SocketAddr,
    db_path: String,
    background: BackgroundProbe,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<tokio::task::JoinHandle<Result<(), personacore::server::ServerError>>>,
    _dir: tempfile::TempDir,
}

impl Harness {
    /// **本番の入口（`App::bind`）で起動する。** 裏方の依頼は空の答え、本文は [`REPLY`]。
    async fn start() -> Self {
        let upstream = MockServer::start().await;
        Mock::given(matchers::method("POST"))
            .and(matchers::path("/v1/chat/completions"))
            .and(matchers::body_string_contains(PERSONA_HEADING))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(upstream_body(MAIN_MODEL, REPLY), "application/json"),
            )
            .mount(&upstream)
            .await;
        // **それ以外（抽出・提案・変容）は空の答え**（記憶も提案も生まれない —— 2つの腕が同じ形で進む）。
        Mock::given(matchers::method("POST"))
            .and(matchers::path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(upstream_body(SUB_MODEL, ""), "application/json"),
            )
            .mount(&upstream)
            .await;

        let dir = tempfile::tempdir().expect("一時ディレクトリを作成できること");
        let db_path = dir.path().join("personacore.sqlite");
        let pairs: Vec<(String, String)> = vec![
            (ENV_LLM_ENDPOINT.to_owned(), upstream.uri()),
            (ENV_MAIN_MODEL.to_owned(), MAIN_MODEL.to_owned()),
            (ENV_SUB_MODEL.to_owned(), SUB_MODEL.to_owned()),
        ];
        let config = AppConfig::from_lookup(|key| {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        })
        .expect("設定を組み立てられること")
        .with_bind(BindAddr::loopback(0))
        .with_database_path(&db_path);

        let app = App::bind(&config).await.expect("待ち受けを開始できること");
        let addr = app.local_addr();
        let store = app.store().clone();
        let background = app.background_probe();

        let (shutdown, rx) = oneshot::channel();
        let serving = tokio::spawn(async move {
            app.serve(async move {
                let _ = rx.await;
            })
            .await
        });

        Self {
            upstream,
            store,
            addr,
            db_path: db_path.display().to_string(),
            background,
            shutdown: Some(shutdown),
            handle: Some(serving),
            _dir: dir,
        }
    }

    async fn send(&self, method: Method, path: &str, body: Option<&Value>) -> (StatusCode, Value) {
        let mut request =
            reqwest::Client::new().request(method, format!("http://{}{path}", self.addr));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.expect("サーバへ接続できること");
        let status = response.status();
        let text = response.text().await.expect("本文を読めること");
        let value = serde_json::from_str(&text)
            .unwrap_or_else(|err| panic!("応答が JSON であること: {text}: {err}"));
        (status, value)
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, None).await
    }

    /// **印の口へ本文をそのまま送る**（欄の不足・余分・型違いも送れるように `Value` で受ける）。
    async fn post_marks(&self, handle: &str, session: i64, body: &Value) -> (StatusCode, Value) {
        self.send(
            Method::POST,
            &format!("/admin/characters/{handle}/sessions/{session}/marks"),
            Some(body),
        )
        .await
    }

    async fn mark(
        &self,
        handle: &str,
        session: i64,
        message_id: i64,
        kind: &str,
        marked: bool,
    ) -> (StatusCode, Value) {
        self.post_marks(
            handle,
            session,
            &json!({"message_id": message_id, "kind": kind, "marked": marked}),
        )
        .await
    }

    async fn create_character(&self, handle: &str, display_name: &str) {
        self.store
            .create_character(
                &Handle::parse(handle).expect("正当な識別子"),
                &DisplayName::parse(display_name).expect("正当な表示名"),
                &Persona::parse("落ち着いた口調で話す。").expect("正当なペルソナ"),
                None,
                fixture_scale(),
            )
            .await
            .expect("キャラクターを作成できること");
    }

    async fn new_session(&self, handle: &str) -> SessionId {
        let character = self
            .store
            .find_character_by_handle(&Handle::parse(handle).expect("正当な識別子"))
            .await
            .expect("キャラクターを引けること")
            .expect("キャラクターが存在すること");
        self.store
            .create_session(character.id)
            .await
            .expect("セッションを作れること")
    }

    /// 往復を1つ書き（**本文処理が書くのと同じ `append_turn`**）、`(利用者, 返答)` の id を返す。
    async fn turn(&self, session: SessionId, user: &str, reply: &str) -> (i64, i64) {
        let appended = self
            .store
            .append_turn(
                session,
                &NewMessage {
                    role: Role::User,
                    dialogue: None,
                    narration: None,
                    raw_content: user.to_owned(),
                },
                &NewMessage {
                    role: Role::Assistant,
                    dialogue: None,
                    narration: None,
                    raw_content: reply.to_owned(),
                },
            )
            .await
            .expect("往復を書けること");
        (appended.user.get(), appended.reply.get())
    }

    /// 会話を読む口の `(id, marks)`。
    async fn page_marks(&self, handle: &str, session: i64) -> Vec<(i64, Value)> {
        let (status, body) = self
            .get(&format!(
                "/admin/characters/{handle}/sessions/{session}/messages"
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["messages"]
            .as_array()
            .unwrap_or_else(|| panic!("messages が配列であること: {body}"))
            .iter()
            .map(|message| {
                (
                    message["id"].as_i64().expect("id が数であること"),
                    message["marks"].clone(),
                )
            })
            .collect()
    }

    /// 1往復を本文の口に投げて**読み切り**、裏方が空くまで待つ（上限つき）。
    async fn chat_and_settle(&self, message: &str) {
        let extractions_before = self.requests_with(EXTRACTION_MARKER).await.len();
        let response = reqwest::Client::new()
            .post(format!("http://{}/v1/chat/completions", self.addr))
            .json(&json!({
                "model": "aoi",
                "messages": [{"role": "user", "content": message}],
            }))
            .send()
            .await
            .expect("サーバへ接続できること");
        assert!(response.status().is_success(), "{:?}", response.status());
        let _ = response.text().await.expect("本文を読めること");

        // **「A が B になる」を待つ形**: この往復の抽出の依頼が届いたことを押さえてから、枠が空くのを待つ。
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.requests_with(EXTRACTION_MARKER).await.len() <= extractions_before {
            assert!(
                Instant::now() < deadline,
                "抽出の依頼が 20 秒たっても届かない"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        while !self.background.is_idle() {
            assert!(
                Instant::now() < deadline,
                "裏方の枠が 20 秒たっても空かない"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn requests(&self) -> Vec<Value> {
        self.upstream
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|request| request.url.path() == "/v1/chat/completions")
            .map(|request| serde_json::from_slice(&request.body).expect("JSON として読めること"))
            .collect()
    }

    async fn requests_with(&self, marker: &str) -> Vec<Value> {
        self.requests()
            .await
            .into_iter()
            .filter(|request| request["messages"].to_string().contains(marker))
            .collect()
    }

    async fn stop(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            shutdown.send(()).expect("停止シグナルを送れること");
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.await;
        }
    }
}

fn marks_body(session: i64, message_id: i64, marks: &[&str]) -> Value {
    json!({
        "character": "aoi",
        "session_id": session,
        "message_id": message_id,
        "marks": marks,
    })
}

/// **8種類すべて**を、表の順を崩して付け、表の順で返る（付けた口の応答と、会話を読む口の両方）。
#[tokio::test]
async fn every_kind_is_put_on_and_taken_off_through_the_route() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let session = harness.new_session("aoi").await;
    let (user, reply) = harness.turn(session, "こんにちは", "「やあ」").await;
    let id = session.get();

    let shuffled = [
        "good",
        "empty_reply",
        "too_short",
        "confused_identity",
        "refused",
        "unnatural_wording",
        "out_of_voice",
        "too_long",
    ];
    let mut last = Value::Null;
    for kind in shuffled {
        let (status, body) = harness.mark("aoi", id, reply, kind, true).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body}");
        last = body;
    }
    assert_eq!(last, marks_body(id, reply, &TABLE_ORDER));
    assert_eq!(
        harness.page_marks("aoi", id).await,
        vec![(user, json!([])), (reply, json!(TABLE_ORDER))],
        "利用者の発言は空の配列、返答は表の順"
    );

    // **外す**（1つずつ。外したものだけが消える）。
    let mut remaining: Vec<&str> = TABLE_ORDER.to_vec();
    for kind in ["out_of_voice", "good", "refused"] {
        let (status, body) = harness.mark("aoi", id, reply, kind, false).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body}");
        remaining.retain(|label| *label != kind);
        assert_eq!(body, marks_body(id, reply, &remaining), "{kind} を外した後");
    }
    assert_eq!(
        harness.page_marks("aoi", id).await,
        vec![(user, json!([])), (reply, json!(remaining))]
    );

    harness.stop().await;
}

/// **3往復の真ん中の返答に付けた印は、その返答にだけ載る。**
#[tokio::test]
async fn a_mark_shows_on_the_reply_it_was_put_on_only() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let session = harness.new_session("aoi").await;
    let (u1, r1) = harness.turn(session, "一つ目", "「いち」").await;
    let (u2, r2) = harness.turn(session, "二つ目", "「に」").await;
    let (u3, r3) = harness.turn(session, "三つ目", "「さん」").await;
    let id = session.get();

    harness.mark("aoi", id, r2, "too_long", true).await;
    let (_, body) = harness.mark("aoi", id, r2, "refused", true).await;
    assert_eq!(body, marks_body(id, r2, &["refused", "too_long"]));
    let (_, body) = harness.mark("aoi", id, r3, "good", true).await;
    assert_eq!(
        body,
        marks_body(id, r3, &["good"]),
        "返すのは指した返答の印だけ"
    );

    assert_eq!(
        harness.page_marks("aoi", id).await,
        vec![
            (u1, json!([])),
            (r1, json!([])),
            (u2, json!([])),
            (r2, json!(["refused", "too_long"])),
            (u3, json!([])),
            (r3, json!(["good"])),
        ]
    );

    harness.stop().await;
}

/// **同じ依頼を2回送っても結果は同じ**（付け直し・付いていない印を外す、どちらも成功）。
#[tokio::test]
async fn the_same_request_twice_answers_the_same() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let session = harness.new_session("aoi").await;
    let (_, reply) = harness.turn(session, "こんにちは", "「やあ」").await;
    let id = session.get();

    for _ in 0..2 {
        let (status, body) = harness.mark("aoi", id, reply, "too_short", true).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, marks_body(id, reply, &["too_short"]));
    }
    for _ in 0..2 {
        let (status, body) = harness.mark("aoi", id, reply, "too_short", false).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, marks_body(id, reply, &[]));
    }

    harness.stop().await;
}

fn error(message: &str, code: &str) -> Value {
    json!({
        "error": {
            "message": message,
            "type": "invalid_request_error",
            "code": code,
        }
    })
}

/// **断り方と、確かめる順**（パス → 本文 → キャラクター → 会話 → 返答）。本文は完全一致で固定する。
///
/// * 持ち主違いと不在は同じ 404（`session_not_found` / `message_not_found`）。
/// * 利用者の発言は 400 `message_not_a_reply`。
/// * 知らない `kind` は 400 `mark_kind_unknown`。欄の不足・余分・型違いは 400 `invalid_body`。
/// * **順は、どちらの理由にも当たる依頼で見る**（正当な宛先だけでは順は見えない）。
#[tokio::test]
async fn refusals_say_what_to_fix_in_the_documented_order() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    harness.create_character("rin", "凛").await;
    let session = harness.new_session("aoi").await;
    let other = harness.new_session("aoi").await;
    let rins = harness.new_session("rin").await;
    let (user, reply) = harness.turn(session, "こんにちは", "「やあ」").await;
    let (_, elsewhere) = harness.turn(other, "別の話", "「なに」").await;
    let (_, foreign) = harness.turn(rins, "凛の話", "「内緒」").await;
    let id = session.get();

    let message_not_found = error(
        "指定されたメッセージはその会話にありません",
        "message_not_found",
    );
    let session_not_found = error("指定されたセッションが存在しません", "session_not_found");
    let character_not_found = error(
        "指定されたキャラクターが存在しません",
        "character_not_found",
    );
    let not_a_reply = error("印を付けられるのは返答だけです", "message_not_a_reply");
    let kind_unknown = error(
        "印の種類は refused / too_long / too_short / out_of_voice / unnatural_wording / confused_identity / good / empty_reply のどれかです",
        "mark_kind_unknown",
    );
    let invalid_body = error("リクエスト本文の形式が不正です", "invalid_body");

    // **その会話に無い番号は同じ 404**（ほかの会話・ほかのキャラクター・無い番号）。付けるのも外すのも。
    for marked in [true, false] {
        for message_id in [elsewhere, foreign, 999_999, 0, -3] {
            let (status, body) = harness.mark("aoi", id, message_id, "good", marked).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{message_id}: {body}");
            assert_eq!(body, message_not_found, "{message_id}");
        }
        let (status, body) = harness.mark("aoi", id, user, "good", marked).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body, not_a_reply);
    }

    // **ほかのキャラクターの会話は、そのキャラクターの側からは会話ごと見えない**（返答の番号が正しくても）。
    let (status, body) = harness.mark("aoi", rins.get(), foreign, "good", true).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, session_not_found);
    let (status, body) = harness.mark("aoi", 424_242, reply, "good", true).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, session_not_found);
    // **会話が先、返答が後**: 無い会話に利用者の発言の番号を送っても `session_not_found`。
    let (status, body) = harness.mark("aoi", rins.get(), user, "good", true).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, session_not_found);

    // **キャラクターが先、会話が後。**
    let (status, body) = harness.mark("ghost", id, reply, "good", true).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, character_not_found);

    // **本文が先、キャラクターが後**（知らない `kind` は無いキャラクターにも 400）。
    for handle in ["aoi", "ghost"] {
        for kind in ["praised", "Good", " good", "", "too-long"] {
            let (status, body) = harness.mark(handle, id, reply, kind, true).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{handle} {kind:?}: {body}");
            assert_eq!(body, kind_unknown, "{handle} {kind:?}");
        }
        for broken in [
            json!({"kind": "good", "marked": true}),
            json!({"message_id": reply, "marked": true}),
            json!({"message_id": reply, "kind": "good"}),
            json!({"message_id": reply, "kind": "good", "marked": true, "created_at": "x"}),
            json!({"message_id": reply, "kind": "good", "marked": "yes"}),
            json!({"message_id": "12", "kind": "good", "marked": true}),
            json!({"message_id": reply, "kind": "good", "marked": null}),
            json!([]),
        ] {
            let (status, body) = harness.post_marks(handle, id, &broken).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{handle} {broken}: {body}");
            assert_eq!(body, invalid_body, "{handle} {broken}");
        }
    }

    // **パスが先**（数でない会話の番号は、本文が壊れていても `invalid_path`）。識別子の理由は潰さない。
    let (status, body) = harness
        .send(
            Method::POST,
            "/admin/characters/aoi/sessions/abc/marks",
            Some(&json!({"kind": "praised"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!("invalid_path"));
    let (status, body) = harness
        .send(
            Method::POST,
            &format!("/admin/characters/A@B/sessions/{id}/marks"),
            Some(&json!({"kind": "praised"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!("character_handle_at_sign"));

    // **何も書かれていない。** エラーの本文に DB のパスを載せない。
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM message_mark")
        .fetch_one(harness.store.pool())
        .await
        .expect("数えられること");
    assert_eq!(count, 0);
    for body in [
        &message_not_found,
        &session_not_found,
        &not_a_reply,
        &kind_unknown,
    ] {
        let text = body.to_string();
        assert!(!text.contains(&harness.db_path), "{text}");
        assert!(!text.contains("sqlite"), "{text}");
    }

    harness.stop().await;
}

/// **しまったキャラクターの会話にも付けられる**（会話は読めるので、読んで気づいたことを残せる / §決定3）。
#[tokio::test]
async fn a_put_away_character_s_reply_can_be_marked() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let session = harness.new_session("aoi").await;
    let (_, reply) = harness.turn(session, "こんにちは", "「やあ」").await;
    let (status, body) = harness
        .send(
            Method::PATCH,
            "/admin/characters/aoi",
            Some(&json!({"archived": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "前提: しまえること: {body}");

    let (status, body) = harness
        .mark("aoi", session.get(), reply, "unnatural_wording", true)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        marks_body(session.get(), reply, &["unnatural_wording"])
    );

    harness.stop().await;
}

/// **印を付けても会話は動かない**: 会話の一覧の並びと時刻、ページの印以外の中身、`message` の全部の列。
///
/// 古い方の会話に付ける —— `updated_at` を押し上げる実装は、ここで一覧の先頭を入れ替える。
#[tokio::test]
async fn marking_moves_no_conversation() {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let older = harness.new_session("aoi").await;
    let (_, older_reply) = harness.turn(older, "昔の話", "「懐かしい」").await;
    let newer = harness.new_session("aoi").await;
    harness.turn(newer, "いまの話", "「そうだね」").await;

    let (_, sessions_before) = harness.get("/admin/characters/aoi/sessions").await;
    let page_path = format!("/admin/characters/aoi/sessions/{}/messages", older.get());
    let (_, page_before) = harness.get(&page_path).await;
    let rows_before: Vec<String> = sqlx::query_scalar(
        "SELECT quote(id) || quote(session_id) || quote(role) || quote(dialogue) || quote(narration) \
         || quote(raw_content) || quote(created_at) || quote(origin) FROM message ORDER BY id",
    )
    .fetch_all(harness.store.pool())
    .await
    .expect("読めること");
    tokio::time::sleep(Duration::from_millis(30)).await;

    for kind in TABLE_ORDER {
        let (status, body) = harness
            .mark("aoi", older.get(), older_reply, kind, true)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    let (_, sessions_after) = harness.get("/admin/characters/aoi/sessions").await;
    assert_eq!(
        sessions_after, sessions_before,
        "一覧（並び・時刻・件数）が変わらないこと"
    );
    assert_eq!(sessions_after["sessions"][0]["id"], json!(newer.get()));

    let (_, mut page_after) = harness.get(&page_path).await;
    for message in page_after["messages"]
        .as_array_mut()
        .expect("配列であること")
    {
        let object = message.as_object_mut().expect("オブジェクトであること");
        object.insert("marks".to_owned(), json!([]));
    }
    assert_eq!(page_after, page_before, "印のほかは1バイトも変わらないこと");
    let rows_after: Vec<String> = sqlx::query_scalar(
        "SELECT quote(id) || quote(session_id) || quote(role) || quote(dialogue) || quote(narration) \
         || quote(raw_content) || quote(created_at) || quote(origin) FROM message ORDER BY id",
    )
    .fetch_all(harness.store.pool())
    .await
    .expect("読めること");
    assert_eq!(rows_after, rows_before, "message の行の全部の列");

    harness.stop().await;
}

/// **知らない綴りの行が表にあっても、会話は 200 で読め、ほかの印は残る。**
///
/// `warn` は**同じ行に** message_id を持ち、**DB の値（綴り）を載せない**。
#[tokio::test]
async fn an_unknown_spelling_in_the_table_does_not_stop_the_page() {
    let log = install_global_log("personacore=info");
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    let session = harness.new_session("aoi").await;
    let (user, reply) = harness.turn(session, "こんにちは", "「やあ」").await;
    let id = session.get();
    harness.mark("aoi", id, reply, "too_long", true).await;
    sqlx::query(
        "INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, 'zz_praised_zz')",
    )
    .bind(reply)
    .bind(id)
    .execute(harness.store.pool())
    .await
    .expect("直接入れられること");

    let mark = log.mark();
    assert_eq!(
        harness.page_marks("aoi", id).await,
        vec![(user, json!([])), (reply, json!(["too_long"]))]
    );
    let output = log.contents_since(mark);
    let line = output
        .lines()
        .find(|line| line.contains("WARN") && line.contains(&format!("message_id={reply}")))
        .unwrap_or_else(|| {
            panic!("知らない綴りの warn が message_id と同じ行に出ること: {output}")
        });
    assert!(
        !line.contains("zz_praised_zz"),
        "DB の値を載せないこと: {line}"
    );
    assert!(
        !output.contains("zz_praised_zz"),
        "どの行にも DB の値を載せないこと: {output}"
    );

    harness.stop().await;
}

/// **成功のログに返答の本文を載せない**（載せるのは番号と種類）。
///
/// **キャラクターの名前は、このファイルのほかのテストが使わないものにする。** ログは同じバイナリの全部のテストが
/// 共有し、番号は DB ごとに 1 から始まるので、番号だけで探すと、並んで走る別のテストの行を拾う（CI で実際に落ちた）。
#[tokio::test]
async fn the_success_log_does_not_carry_the_reply() {
    const ONLY_HERE: &str = "kagari";
    let log = install_global_log("personacore=info");
    let harness = Harness::start().await;
    harness.create_character(ONLY_HERE, "篝").await;
    let session = harness.new_session(ONLY_HERE).await;
    let secret = "「zz_ないしょの返答_zz」";
    let (_, reply) = harness.turn(session, "こんにちは", secret).await;

    let mark = log.mark();
    let (status, _) = harness
        .mark(ONLY_HERE, session.get(), reply, "confused_identity", true)
        .await;
    assert_eq!(status, StatusCode::OK);
    let output = log.contents_since(mark);
    let line = output
        .lines()
        .find(|line| {
            line.contains("INFO")
                && line.contains(&format!("character={ONLY_HERE} "))
                && line.contains(&format!("message_id={reply} "))
        })
        .unwrap_or_else(|| panic!("成功の info がキャラクターと message_id を持つこと: {output}"));
    assert!(
        line.contains("confused_identity"),
        "種類を載せること: {line}"
    );
    assert!(!output.contains("zz_ないしょの返答_zz"), "{output}");

    harness.stop().await;
}

/// 2往復の会話を、本番の入口から走らせる。`marked` なら1往復目の返答に全種類（8種類）を付けてから2往復目を送る。
///
/// 返すのは**上流へ出た依頼の全部**（本文・抽出・提案・変容。届いた順）。
async fn run_two_turns(marked: bool) -> Vec<Value> {
    let harness = Harness::start().await;
    harness.create_character("aoi", "葵").await;
    harness.chat_and_settle("ただいま。").await;

    let (_, sessions) = harness.get("/admin/characters/aoi/sessions").await;
    let session = sessions["sessions"][0]["id"]
        .as_i64()
        .expect("会話ができていること");
    let (_, page) = harness
        .get(&format!(
            "/admin/characters/aoi/sessions/{session}/messages"
        ))
        .await;
    let reply = page["messages"][1]["id"].as_i64().expect("返答があること");
    assert_eq!(page["messages"][1]["role"], json!("assistant"));
    if marked {
        for kind in TABLE_ORDER {
            let (status, body) = harness.mark("aoi", session, reply, kind, true).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        assert_eq!(
            harness.page_marks("aoi", session).await[1].1,
            json!(TABLE_ORDER),
            "前提: 印が付いていること"
        );
    }

    harness.chat_and_settle("今日は雨だったね。").await;
    let requests = harness.requests().await;
    harness.stop().await;
    requests
}

/// **印は会話の組み立てに使わない**（ADR-0071 §決定5）。**印の有無で、上流へ出る依頼が1バイトも変わらない。**
///
/// 同じ台本を2つのサーバで走らせ、片方だけ1往復目の返答に全種類（8種類）を付ける。
/// 2往復目の本文の依頼と抽出の依頼（と、裏方の残りの依頼）を、全部そのまま突き合わせる。
#[tokio::test]
async fn marks_do_not_reach_any_request_to_the_upstream() {
    let plain = run_two_turns(false).await;
    let marked = run_two_turns(true).await;

    // 前提: 2往復目の本文と抽出の依頼が、どちらの腕にもある（1往復目の返答を読んでいる）。
    for (name, requests) in [("plain", &plain), ("marked", &marked)] {
        let second: Vec<&Value> = requests
            .iter()
            .filter(|request| {
                request["messages"]
                    .to_string()
                    .contains("今日は雨だったね。")
            })
            .collect();
        assert!(
            second.iter().any(
                |request| request["messages"].to_string().contains(PERSONA_HEADING)
                    && request["messages"].to_string().contains("おかえりなさい")
            ),
            "{name}: 2往復目の本文の依頼が1往復目の返答を読んでいること"
        );
        assert!(
            second
                .iter()
                .any(|request| request["messages"].to_string().contains(EXTRACTION_MARKER)),
            "{name}: 2往復目の抽出の依頼があること"
        );
    }
    assert_eq!(marked, plain, "印の有無で依頼が変わらないこと");
}
