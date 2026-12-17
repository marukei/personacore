//! **キャラクターを複製する口**（`POST /admin/characters/{handle}/copies`）の検証
//! （[ADR-0068](../docs/adr/0068-a-character-is-copied-to-start-over.md) §決定1 / 作業単位 A-25 / marukei/personacore#80）。
//!
//! **上流はモック**（実際の推論サーバには繋がない）。複製は上流を呼ばないので、呼ばれた回数が 0 であることも見る。
//!
//! ここで固定するのは主に次の点:
//!
//!   * 201 で新しいキャラクターを返す。**形は作成（`POST /admin/characters`）の応答と同じ**で、
//!     一覧に出る姿と一致する。表示名を省けば元と同じ、書けばその値。
//!   * 新しい識別子の誤りは作成と同じ（形の不正は 400、既にあれば 409 `character_already_exists`）。
//!     元が無ければ 404 `character_not_found`。**どの断りでも1件も増えない。**
//!   * しまわれた元からも複製でき、新しいキャラクターはしまわれていない。
//!   * 写した中身（性格値・属性）は、管理の読み取りの口からも同じに見える。
//!
//! 写すもの・写さないものを表ごとに数える検証と、途中で失敗したときの検証は `tests/store_character_copy.rs`。
//!
//! # ⚠ 選ぶ対象を端に置かない
//!
//! 3体（`akane` / `aoi` / `yuzu`）並べて、**真ん中の `aoi` を複製する。**

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use personacore::domain::{DisplayName, Handle, Persona};
use personacore::llm::{
    ChatRequest, ChatStream, Completion, FinishReason, LlmClient, LlmError, LlmFuture,
};
use personacore::server::{App, AppConfig, BindAddr, ServerError};
use personacore::store::Store;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

mod common;

use common::{
    fixture_scale, insert_character_attribute_ignoring_checks, insert_stat_alloc_directly,
    insert_stat_alloc_ignoring_checks,
};

/// 上流の代役。**呼ばれた回数だけを数える。**
struct MockLlm {
    calls: Mutex<usize>,
}

impl MockLlm {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(0),
        })
    }

    fn call_count(&self) -> usize {
        *self.calls.lock().expect("ロックを取れること")
    }
}

impl LlmClient for MockLlm {
    fn pinned(&self) -> Option<std::sync::Arc<dyn LlmClient>> {
        None
    }

    fn complete<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, Completion> {
        Box::pin(async move {
            *self.calls.lock().expect("ロックを取れること") += 1;
            Ok(Completion {
                content: "「はい」".to_owned(),
                finish_reason: Some(FinishReason::Stop),
                usage: None,
            })
        })
    }

    fn stream<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, ChatStream> {
        Box::pin(async move {
            *self.calls.lock().expect("ロックを取れること") += 1;
            Err(LlmError::MissingContent)
        })
    }
}

/// エフェメラルポートで起動した実サーバ。**上流はモック。**
struct TestServer {
    addr: SocketAddr,
    store: Store,
    llm: Arc<MockLlm>,
    client: reqwest::Client,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<Result<(), ServerError>>>,
    /// DB のパス（500 の本文に漏れていないかを見るため）。
    db_path: String,
    _dir: TempDir,
}

impl TestServer {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("一時ディレクトリを作成できること");
        let db_path = dir.path().join("personacore.sqlite");
        let config = AppConfig::from_lookup(|_| None)
            .expect("既定値だけで設定を組み立てられること")
            .with_bind(BindAddr::loopback(0))
            .with_database_path(&db_path);

        let llm = MockLlm::new();
        let app = App::bind_with_client(&config, llm.clone())
            .await
            .expect("待ち受けを開始できること");
        let addr = app.local_addr();
        let store = app.store().clone();

        let (shutdown, rx) = oneshot::channel();
        let handle = tokio::spawn(async move {
            app.serve(async move {
                let _ = rx.await;
            })
            .await
        });

        Self {
            addr,
            store,
            llm,
            client: reqwest::Client::new(),
            shutdown: Some(shutdown),
            handle: Some(handle),
            db_path: db_path.to_string_lossy().into_owned(),
            _dir: dir,
        }
    }

    async fn send(&self, method: Method, path: &str, body: Option<&Value>) -> (StatusCode, String) {
        let mut request = self
            .client
            .request(method, format!("http://{}{path}", self.addr));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.expect("サーバへ接続できること");
        let status = response.status();
        let text = response.text().await.expect("本文を読めること");
        (status, text)
    }

    async fn get_json(&self, path: &str) -> Value {
        let (status, body) = self.send(Method::GET, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        parse_json(&body)
    }

    async fn post_json(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        let (status, text) = self.send(Method::POST, path, Some(body)).await;
        (status, parse_json(&text))
    }

    async fn copy(&self, source: &str, body: &Value) -> (StatusCode, Value) {
        self.post_json(&format!("/admin/characters/{source}/copies"), body)
            .await
    }

    async fn seed(&self, handle: &str, display_name: &str) {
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

    /// 3体を作り、真ん中の `aoi` に**既定と違う値**を全部の欄に入れる（API を通す）。
    async fn arrange(&self) {
        self.seed("akane", "茜").await;
        let (status, created) = self
            .post_json(
                "/admin/characters",
                &json!({
                    "handle": "aoi",
                    "display_name": "葵",
                    "base_persona": "静かな図書館の司書。",
                    "output_format_instruction": "台詞は「」で囲む。",
                    "stat_scale": 7,
                    "stat_drift_mode": "shadow",
                    "response_length": {"min": 120, "max": 340},
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        self.seed("yuzu", "柚").await;

        let (status, body) = self
            .send(
                Method::PATCH,
                "/admin/characters/aoi",
                Some(&json!({"axis_discovery_slots": 3})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .send(
                Method::PUT,
                "/admin/characters/aoi/stats",
                Some(&json!({"stats": [
                    {"axis": "好奇心", "value": 5},
                    {"axis": "照れ屋", "value": 0},
                    {"axis": "慎重", "value": 2},
                ]})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .send(
                Method::PUT,
                "/admin/characters/aoi/attributes",
                Some(&json!({"attributes": [
                    {"subject": "user", "key": "呼び方", "value": "先輩"},
                    {"subject": "character", "key": "好物", "value": "紅茶"},
                ]})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn characters(&self) -> Vec<Value> {
        self.get_json("/admin/characters").await["characters"]
            .as_array()
            .expect("characters は配列であること")
            .clone()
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
    }
}

fn parse_json(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|err| panic!("JSON として読めること: {err} / {body}"))
}

/// 一覧の1件（`handle` で引く）。
fn listed(list: &[Value], handle: &str) -> Value {
    list.iter()
        .find(|character| character["handle"] == json!(handle))
        .unwrap_or_else(|| panic!("一覧に {handle} が出ること: {list:?}"))
        .clone()
}

/// 応答の1件から、**複製で変わる欄**（主キー・識別子・作成時刻・しまった時刻）を外したもの。
fn settings_of(character: &Value) -> Value {
    let mut settings = character.clone();
    let object = settings
        .as_object_mut()
        .expect("キャラクターはオブジェクトであること");
    for key in ["id", "handle", "created_at", "archived_at"] {
        assert!(object.remove(key).is_some(), "応答に {key} があること");
    }
    settings
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("error.code があること: {body}"))
}

// ======================================================================
// 成功
// ======================================================================

/// **201 で新しいキャラクターを返す。形は作成の応答と同じで、一覧の姿と一致する。**
/// 表示名を省くと元と同じ。元は変わらない。
#[tokio::test]
async fn a_copy_answers_201_with_the_new_character_and_the_same_settings() {
    let server = TestServer::start().await;
    server.arrange().await;
    let source_before = listed(&server.characters().await, "aoi");

    let (status, copied) = server.copy("aoi", &json!({"handle": "aoi-v2"})).await;
    assert_eq!(status, StatusCode::CREATED, "{copied}");

    let list = server.characters().await;
    assert_eq!(copied, listed(&list, "aoi-v2"), "応答は一覧の姿と同じ");
    assert_eq!(copied["handle"], json!("aoi-v2"));
    assert_eq!(copied["archived_at"], Value::Null);
    assert_ne!(copied["id"], source_before["id"], "新しい行");
    assert_eq!(
        settings_of(&copied),
        settings_of(&source_before),
        "設定の欄は全部元と同じ（表示名を省いたので表示名も）"
    );
    assert_eq!(
        listed(&list, "aoi"),
        source_before,
        "元のキャラクターは変わらない"
    );
    assert_eq!(list.len(), 4, "1件だけ増える");

    // **写した中身は、読み取りの口からも同じに見える**（持ち主の名前だけが違う）。
    for path in ["stats", "attributes"] {
        let mut source = server
            .get_json(&format!("/admin/characters/aoi/{path}"))
            .await;
        let mut copy = server
            .get_json(&format!("/admin/characters/aoi-v2/{path}"))
            .await;
        assert_eq!(copy["character"], json!("aoi-v2"), "{path} の持ち主");
        source["character"] = Value::Null;
        copy["character"] = Value::Null;
        assert_eq!(copy, source, "{path} の中身は元と同じ");
    }
    assert_eq!(server.llm.call_count(), 0, "上流は呼ばない");
    server.stop().await;
}

/// **表示名を書けばその値になる。** 他の欄は元のまま。
#[tokio::test]
async fn the_display_name_in_the_body_replaces_the_copied_one() {
    let server = TestServer::start().await;
    server.arrange().await;
    let source = listed(&server.characters().await, "aoi");

    let (status, copied) = server
        .copy("aoi", &json!({"handle": "aoi-v2", "display_name": "碧"}))
        .await;
    assert_eq!(status, StatusCode::CREATED, "{copied}");
    assert_eq!(copied["display_name"], json!("碧"));

    let mut expected = settings_of(&source);
    expected["display_name"] = json!("碧");
    assert_eq!(settings_of(&copied), expected, "表示名だけが違う");
    assert_eq!(
        listed(&server.characters().await, "aoi")["display_name"],
        json!("葵"),
        "元の表示名は変わらない"
    );
    server.stop().await;
}

/// **しまわれた元からも複製でき、新しいキャラクターはしまわれていない**（ADR-0068 §決定1）。
#[tokio::test]
async fn a_put_away_character_can_be_copied_into_one_that_is_not_put_away() {
    let server = TestServer::start().await;
    server.arrange().await;
    let (status, body) = server
        .send(
            Method::PATCH,
            "/admin/characters/aoi",
            Some(&json!({"archived": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, copied) = server.copy("aoi", &json!({"handle": "aoi-v2"})).await;
    assert_eq!(status, StatusCode::CREATED, "{copied}");
    assert_eq!(
        copied["archived_at"],
        Value::Null,
        "新しいキャラクターはしまわれていない"
    );

    let list = server.characters().await;
    assert!(
        listed(&list, "aoi")["archived_at"].is_string(),
        "元はしまわれたまま"
    );
    let models: Vec<String> = server.get_json("/v1/models").await["data"]
        .as_array()
        .expect("data は配列であること")
        .iter()
        .map(|entry| entry["id"].as_str().expect("id は文字列").to_owned())
        .collect();
    assert!(
        models.contains(&"aoi-v2".to_owned()) && !models.contains(&"aoi".to_owned()),
        "新しいキャラクターは話し相手の一覧に出て、元は出ない: {models:?}"
    );
    server.stop().await;
}

// ======================================================================
// 断る（どの断りでも1件も増えない）
// ======================================================================

/// **断りの理由は作成と同じ。** 形の不正は 400、既にある識別子は 409、元が無ければ 404。
///
/// どの断りの後も、一覧は1件も増えず、元は変わらない。
#[tokio::test]
async fn every_refusal_says_why_and_creates_nothing() {
    let server = TestServer::start().await;
    server.arrange().await;
    let before = server.characters().await;

    let cases: [(&str, Value, StatusCode, &str); 9] = [
        // 新しい識別子の形（作成と同じ理由の綴り）。
        (
            "aoi",
            json!({"handle": "Aoi"}),
            StatusCode::BAD_REQUEST,
            "character_handle_charset",
        ),
        (
            "aoi",
            json!({"handle": "aoi@2"}),
            StatusCode::BAD_REQUEST,
            "character_handle_at_sign",
        ),
        // 識別子は必須。知らない欄は断る（設定を本文で上書きする口は無い）。
        (
            "aoi",
            json!({"display_name": "碧"}),
            StatusCode::BAD_REQUEST,
            "invalid_body",
        ),
        (
            "aoi",
            json!({"handle": "aoi-v2", "stat_scale": 3}),
            StatusCode::BAD_REQUEST,
            "invalid_body",
        ),
        // 表示名の形。
        (
            "aoi",
            json!({"handle": "aoi-v2", "display_name": "   "}),
            StatusCode::BAD_REQUEST,
            "display_name_empty",
        ),
        // 既にある識別子（両隣と、元自身）。
        (
            "aoi",
            json!({"handle": "akane"}),
            StatusCode::CONFLICT,
            "character_already_exists",
        ),
        (
            "aoi",
            json!({"handle": "yuzu"}),
            StatusCode::CONFLICT,
            "character_already_exists",
        ),
        (
            "aoi",
            json!({"handle": "aoi"}),
            StatusCode::CONFLICT,
            "character_already_exists",
        ),
        // 元が無い。
        (
            "nobody",
            json!({"handle": "aoi-v2"}),
            StatusCode::NOT_FOUND,
            "character_not_found",
        ),
    ];

    for (source, body, expected_status, expected_code) in cases {
        let (status, answer) = server.copy(source, &body).await;
        assert_eq!(status, expected_status, "{source} / {body}: {answer}");
        assert_eq!(error_code(&answer), expected_code, "{source} / {body}");
        assert_eq!(server.characters().await, before, "1件も増えない（{body}）");
    }
    server.stop().await;
}

/// 元に置く**読めない値**（DB を直接編集して壊した形 / ADR-0068 §決定4）。
#[derive(Debug, Clone, Copy)]
enum Broken {
    /// 尺度（7）を超える性格値（素の INSERT で入る）。
    StatBeyondScale,
    /// 空白だけの軸名（CHECK を外して入れる）。
    StatBlankAxis,
    /// 上限を超える属性のキー（CHECK を外して入れる）。
    AttributeOverLongKey,
    /// 正規化すると既存の「好物」（character）と重なるキー（素の INSERT で入る）。
    /// **主キーの違反のまま返すと 409 `character_already_exists` に読み違える。**
    AttributeKeyCollidingAfterNormalising,
}

/// 壊れた行に置く値（応答の本文に漏れていないかを見る）。
const PLANTED_AXIS: &str = "大胆不敵";
const PLANTED_VALUE: &str = "珈琲豆焙煎";

impl Broken {
    const ALL: [Self; 4] = [
        Self::StatBeyondScale,
        Self::StatBlankAxis,
        Self::AttributeOverLongKey,
        Self::AttributeKeyCollidingAfterNormalising,
    ];

    async fn plant(self, store: &Store, id: i64) {
        match self {
            Self::StatBeyondScale => insert_stat_alloc_directly(store, id, PLANTED_AXIS, 99).await,
            Self::StatBlankAxis => insert_stat_alloc_ignoring_checks(store, id, "   ", 1).await,
            Self::AttributeOverLongKey => {
                insert_character_attribute_ignoring_checks(
                    store,
                    id,
                    "character",
                    &PLANTED_AXIS.repeat(4),
                    PLANTED_VALUE,
                )
                .await;
            }
            Self::AttributeKeyCollidingAfterNormalising => {
                sqlx::query(
                    "INSERT INTO character_attribute (character_id, subject, key, value) \
                     VALUES (?, 'character', ' 好物', ?)",
                )
                .bind(id)
                .bind(PLANTED_VALUE)
                .execute(store.pool())
                .await
                .expect("前提: 生の綴りが違えばスキーマは通すこと");
            }
        }
    }
}

/// **元が読めなければ 500。本文に詳細（パス・SQL・格納値）を出さず、1件も増えない**（ADR-0068 §決定4）。
///
/// 正規化すると重なる属性のキーも 500 であって、409 `character_already_exists` ではない
/// （新しい識別子 `aoi-v2` はどこにも無いので、409 は嘘になる）。
#[tokio::test]
async fn an_unreadable_source_answers_500_without_details_and_creates_nothing() {
    for broken in Broken::ALL {
        let server = TestServer::start().await;
        server.arrange().await;
        let source_id = listed(&server.characters().await, "aoi")["id"]
            .as_i64()
            .expect("id は整数であること");
        broken.plant(&server.store, source_id).await;
        let before = server.characters().await;

        let (status, text) = server
            .send(
                Method::POST,
                "/admin/characters/aoi/copies",
                Some(&json!({"handle": "aoi-v2"})),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{broken:?}: {text}"
        );
        assert_eq!(
            parse_json(&text),
            json!({"error": {"message": "内部エラーが発生しました", "type": "server_error"}}),
            "格納値も内部の詳細も載せない（{broken:?}）"
        );
        for leaked in [
            server.db_path.as_str(),
            PLANTED_AXIS,
            PLANTED_VALUE,
            "INSERT",
            "SELECT",
            "UNIQUE",
        ] {
            assert!(
                !text.contains(leaked),
                "本文に {leaked} を漏らさない（{broken:?}）: {text}"
            );
        }
        assert_eq!(
            server.characters().await,
            before,
            "1件も増えない（{broken:?}）"
        );
        server.stop().await;
    }
}

/// **複製の口は `POST` だけ**（読む・置き換える・消す口は生やさない）。
#[tokio::test]
async fn only_post_is_exposed_for_the_copies_path() {
    let server = TestServer::start().await;
    server.arrange().await;

    for method in [Method::GET, Method::PUT, Method::PATCH, Method::DELETE] {
        let (status, body) = server
            .send(method.clone(), "/admin/characters/aoi/copies", None)
            .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method}: {body}");
    }
    server.stop().await;
}
