//! **いま選んでいる上流を、画面から短く試す**（[ADR-0074](../docs/adr/0074-a-short-check-of-the-selected-upstream.md) /
//! 作業単位 A-19a = marukei/personacore#110）。
//!
//! **実際の上流には繋がない。** 前半は `LlmClient` のモックを注入し（`App::bind_with_clients`）、後半は本番の入口
//! （`App::bind` / `App::run_with_upstreams`）を `wiremock` の偽物へ向ける。
//!
//! # 何を見るか
//!
//! | 見張り番 | 決定 |
//! |---|---|
//! | [`a_trial_runs_to_the_end_without_touching_the_database_or_the_users_character`] | §決定2・6: 2つの思考の量で4往復ずつ・抽出3つを2回ずつ。前の返答を積み、空の往復は積まない。DB の全部の表が変わらない。利用者のキャラクターの文が混ざらない |
//! | [`refusals_while_a_trial_a_reply_or_the_background_runs_reach_no_upstream`] | §決定4: 試験中・返答中・裏方の 409 で、上流に1つも届かない |
//! | [`a_chat_stops_a_running_trial_and_answers_as_usual`] | §決定4: 会話が来たら試験を止め、**止まってから**上流へ送る。会話は普段どおり返り、理由が残る（中継と非中継） |
//! | [`the_reply_mark_is_released_after_a_disconnect_or_a_failure_and_a_refusal_leaves_the_trial_alone`] | §決定4: 中継の途中で切る・上流が失敗するの後に返答の印が残らない。入力の検証で断る依頼は試験を止めない |
//! | [`a_trial_cannot_slip_in_between_the_reply_and_the_background`] | §決定4: 返答の保存から裏方の始まりまでの間に試験が割り込めない |
//! | [`a_shutdown_stops_a_running_trial_and_waits_for_it`] | サーバの終了時にタスクが残らない |
//! | [`a_chat_during_a_delete_still_waits_for_the_trial_to_be_gone`] | §決定4: 止める側が重なっても、後から来た会話は止まり切るのを待つ |
//! | [`a_trial_through_the_real_bind_is_discarded_by_a_switch_that_touches_the_upstream`] | §決定1・6・7: 本番の入口で始められる。上流に触る差し替えの後は古い結果を出さず、触らない差し替えは残す。差し替えの最中は 409 で上流に届かない |
//! | [`an_upstream_that_does_not_tell_its_window_gets_no_room_candidate`] | §決定3: 本番の入口で、窓を申告しない上流には返答の上限の候補を出さず、窓も載せない |
//! | [`a_trial_is_refused_while_the_body_face_is_not_started`] | §決定1: 本文の面が答えられないときの 409 で、上流に届かない |
//!
//! ログに返答の本文が出ないことは、`server::trial::run` の単体テストが見る（ログはライブラリの中で捕まえる）。

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::StreamExt as _;
use futures_util::stream;
use personacore::domain::{DisplayName, Handle, Persona};
use personacore::llm::{
    ChatChunk, ChatRequest, ChatStream, Completion, FinishReason, LlmClient, LlmError, LlmFuture,
    ReasoningEffort, TokenUsage,
};
use personacore::server::{
    App, AppConfig, BackgroundProbe, BindAddr, ENV_LLM_ENDPOINT, ENV_MAIN_MODEL, ENV_PORT,
    ENV_SUB_MODEL, LaunchPlan, LaunchTiming, ServerError, Startup, overlay_profile, parse_profiles,
};
use personacore::store::Store;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::Row as _;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use common::fixture_scale;

/// 試験の口。
const TRIAL_PATH: &str = "/admin/upstream/trial";

/// **試験の依頼にだけ載る綴り**（`server::trial::script` の人物の呼び名の写し。依頼の帰属を決める）。
const TRIAL_MARK: &str = "ひより";
/// **試験の最初の発言**（`script::UTTERANCES[0]` の写し）。この往復の返答は思考だけにして、空の往復を作る。
const FIRST_UTTERANCE: &str = "こんばんは。まだ開いてる？ 雨がひどくてさ。";
/// 試験の2つ目の発言（`script::UTTERANCES[1]` の写し）。
const SECOND_UTTERANCE: &str = "ありがとう。タオルまで借りちゃって悪いね。";

/// 利用者のキャラクター。
const HANDLE: &str = "aoi";
const DISPLAY_NAME: &str = "葵";
/// **利用者のキャラクターの人物の文**（試験の依頼に混ざらないことを見る囮）。
const USER_PERSONA: &str = "灯台守の家で育ち、潮見表をそらで言える。落ち着いた口調で話す。";
/// **利用者の発言**（同じく囮）。
const USER_MESSAGE: &str = "今日は灯台の点検に行ってきたよ";
/// 会話の返答（本文）。
const CHAT_REPLY: &str = "「おかえりなさい」";

/// 試験の会話の返答（思考なしでも `low` でも同じ）。
const TRIAL_REPLY: &str = "「いらっしゃいませ。どうぞ奥の席へ」";
/// **思考だけの返答**（本文が空。漏れとして数える）。
const THINKING_ONLY: &str = "<think>どう答えようか考え中</think>";
/// 試験の抽出の返答（3つの事実を全部書く —— どの往復でも拾えた扱いになる）。
const TRIAL_EXTRACTION: &str =
    "- 利用者: 駅前のパン屋で働いている\n- 利用者: 自転車で走るのが好き\n- 利用者: 妹が結婚する";

/// 待つ上限。
const WAIT_LIMIT: Duration = Duration::from_secs(30);
/// 待ちの刻み。
const POLL_STEP: Duration = Duration::from_millis(10);
/// **止まった試験の上流のストリームが落ちるのを、放されるまで止めておく上限**（[`LiveTrial`] / [`DropGate`]）。
///
/// 落ちるのは、次のどちらかが先に来たとき:
///
/// - **本文の面へ会話の依頼が届いた**（[`Upstream::record`] が放す）。止まったことを待たずに会話を送る実装は、ここで
///   必ず「まだ生きている」ときに届く —— **機の速さに関わらず赤になる**（固定の時間で眠る形だと、遅い機では
///   眠り終えた後に届き、待たない実装が緑になりえた）。
/// - **この上限が過ぎた。** 正しい実装では、会話は落ち切るまで上流へ届かないので、会話の到着では放されない ——
///   **正しい実装は、この長さを毎回払う**（上限に達したら必ず落ちるので、詰まりはしない）。
///
/// **5 秒にした理由。** 待たない実装の会話が上流へ届くまでは普段は数ミリ秒で、機が飽和しても秒の桁に収まる
/// （CLAUDE.md の既知の揺れ）。それに十分な余裕を持たせつつ、正しい実装で払う腕（会話2・`DELETE` の後の会話1・終了1）が
/// 4本並んでも、このバイナリが [`WAIT_LIMIT`] の内側で終わる長さ。止めることを見ない腕（断る試験・入力の検証）は
/// [`Upstream::let_trial_go`] で先に放し、この長さを払わない。
const DROP_LIMIT: Duration = Duration::from_secs(5);

// ----------------------------------------------------------------------
// モックの上流
// ----------------------------------------------------------------------

/// どちらの面か。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Face {
    Main,
    Sub,
}

/// 届いた依頼の1件。
#[derive(Debug, Clone)]
struct Seen {
    face: Face,
    trial: bool,
    stream: bool,
    text: String,
    effort: Option<ReasoningEffort>,
    max_tokens: Option<u32>,
}

/// 会話の返答の振る舞い。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChatMode {
    /// すぐ答える。
    Answer,
    /// 上流が失敗する（開く前に `Err`）。
    Fail,
    /// 1件だけ流して黙る（中継の途中で切るため）。
    OneThenSilent,
    /// 放されるまで答えない（[`Upstream::release_chat`]）。
    Held,
}

/// 試験の会話の振る舞い。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrialMode {
    /// すぐ答える。
    Answer,
    /// 1件も流さずに黙る（止められるまで）。落ちるときは、放されるまで（上限 [`DROP_LIMIT`]）止まる。
    Hang,
}

struct Upstream {
    seen: Mutex<Vec<Seen>>,
    chat: Mutex<ChatMode>,
    trial: Mutex<TrialMode>,
    /// 会話の後の抽出（裏方）を、放されるまで止めるか。
    hold_extraction: Mutex<bool>,
    /// いま生きている、黙った試験のストリームの数。
    live_trial: Arc<AtomicUsize>,
    /// 本文の面へ会話の依頼が届いたときの [`Self::live_trial`]。
    live_at_chat: Mutex<Vec<usize>>,
    chat_released: Notify,
    extraction_released: Notify,
    /// 本文の面が会話の返答を返した数（非中継。返す直前に数える）。
    chat_answered: AtomicUsize,
    /// 黙った試験のストリームが落ちるのを止めておく門（[`DROP_LIMIT`]）。
    drop_gate: Arc<DropGate>,
}

impl Upstream {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Vec::new()),
            chat: Mutex::new(ChatMode::Answer),
            trial: Mutex::new(TrialMode::Answer),
            hold_extraction: Mutex::new(false),
            live_trial: Arc::new(AtomicUsize::new(0)),
            live_at_chat: Mutex::new(Vec::new()),
            chat_released: Notify::new(),
            extraction_released: Notify::new(),
            chat_answered: AtomicUsize::new(0),
            drop_gate: Arc::new(DropGate::default()),
        })
    }

    /// **黙った試験のストリームを、以後は止めずに落とす**（[`DROP_LIMIT`] を払わない）。一度放したら戻らない。
    fn let_trial_go(&self) {
        self.drop_gate.release();
    }

    fn set_chat(&self, mode: ChatMode) {
        *self.chat.lock().unwrap_or_else(PoisonError::into_inner) = mode;
    }

    fn set_trial(&self, mode: TrialMode) {
        *self.trial.lock().unwrap_or_else(PoisonError::into_inner) = mode;
    }

    fn hold_extraction(&self, hold: bool) {
        *self
            .hold_extraction
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = hold;
    }

    fn release_chat(&self) {
        self.chat_released.notify_one();
    }

    /// **裏方を放す**（以後は止めない。裏方は1往復で何件も送りうるので、止めていた全部を放す）。
    fn release_extraction(&self) {
        self.hold_extraction(false);
        self.extraction_released.notify_waiters();
        // 止める判断をした後、まだ待ち始めていない1件のために、許しを1つ残す。
        self.extraction_released.notify_one();
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn trial_requests(&self) -> Vec<Seen> {
        self.seen().into_iter().filter(|one| one.trial).collect()
    }

    fn chat_requests(&self, face: Face) -> Vec<Seen> {
        self.seen()
            .into_iter()
            .filter(|one| !one.trial && one.face == face)
            .collect()
    }

    fn live_at_chat(&self) -> Vec<usize> {
        self.live_at_chat
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn record(&self, face: Face, request: &ChatRequest, stream: bool) -> Seen {
        let text: String = request
            .messages
            .iter()
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let seen = Seen {
            face,
            trial: text.contains(TRIAL_MARK),
            stream,
            text,
            effort: request.reasoning_effort,
            max_tokens: request.max_tokens,
        };
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(seen.clone());
        // **本文の面の会話だけを数える** —— 裏方の面の抽出は会話が返った後に届くので、数えると
        // assert との先後で件数が揺れる（変異の回に `[0, 0]` が出た）。
        if !seen.trial && face == Face::Main {
            self.live_at_chat
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(self.live_trial.load(Ordering::SeqCst));
            // **数えた後に放す**（[`DROP_LIMIT`] —— 待たない実装は、生きている数を数えさせてから落ちる）。
            self.let_trial_go();
        }
        seen
    }
}

/// **落ちるのを止めておく門**（[`DROP_LIMIT`]）。一度放したら、以後の落ちるのも止めない。
#[derive(Default)]
struct DropGate {
    released: Mutex<bool>,
    changed: Condvar,
}

impl DropGate {
    fn release(&self) {
        *self.released.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    /// 放されるか、[`DROP_LIMIT`] が過ぎるまで待つ（**上限で必ず進む**）。
    fn wait(&self) {
        let released = self.released.lock().unwrap_or_else(PoisonError::into_inner);
        let _released = self
            .changed
            .wait_timeout_while(released, DROP_LIMIT, |released| !*released)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

/// **落ちたら数を減らす印**（落ちるときは、放されるまで止まる / [`DropGate`]）。
struct LiveTrial {
    live: Arc<AtomicUsize>,
    gate: Arc<DropGate>,
}

impl Drop for LiveTrial {
    fn drop(&mut self) {
        self.gate.wait();
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}

fn chunk(
    delta: &str,
    finish: Option<FinishReason>,
    tokens: Option<u32>,
) -> Result<ChatChunk, LlmError> {
    Ok(ChatChunk {
        delta: delta.to_owned(),
        finish_reason: finish,
        usage: tokens.map(|tokens| TokenUsage {
            prompt_tokens: 100,
            completion_tokens: Some(tokens),
        }),
    })
}

/// 最後の利用者の発言。
fn last_user(request: &ChatRequest) -> &str {
    request
        .messages
        .last()
        .map_or("", |message| message.content.as_str())
}

/// 本文の面のモック。
struct Main(Arc<Upstream>);
/// 裏方の面のモック。
struct Sub(Arc<Upstream>);

impl LlmClient for Main {
    fn pinned(&self) -> Option<Arc<dyn LlmClient>> {
        None
    }

    fn complete<'a>(&'a self, request: &'a ChatRequest) -> LlmFuture<'a, Completion> {
        Box::pin(async move {
            let seen = self.0.record(Face::Main, request, false);
            assert!(!seen.trial, "試験は本文の面へ非中継で送らない");
            let mode = *self.0.chat.lock().unwrap_or_else(PoisonError::into_inner);
            let answer = match mode {
                ChatMode::Fail => return Err(LlmError::MissingContent),
                ChatMode::Held => {
                    self.0.chat_released.notified().await;
                    Ok(completion(CHAT_REPLY))
                }
                ChatMode::Answer | ChatMode::OneThenSilent => Ok(completion(CHAT_REPLY)),
            };
            self.0.chat_answered.fetch_add(1, Ordering::SeqCst);
            answer
        })
    }

    fn stream<'a>(&'a self, request: &'a ChatRequest) -> LlmFuture<'a, ChatStream> {
        Box::pin(async move {
            let seen = self.0.record(Face::Main, request, true);
            if seen.trial {
                let mode = *self.0.trial.lock().unwrap_or_else(PoisonError::into_inner);
                return Ok(match mode {
                    TrialMode::Hang => {
                        self.0.live_trial.fetch_add(1, Ordering::SeqCst);
                        let live = LiveTrial {
                            live: Arc::clone(&self.0.live_trial),
                            gate: Arc::clone(&self.0.drop_gate),
                        };
                        Box::pin(stream::unfold(live, |live| async move {
                            std::future::pending::<()>().await;
                            Some((chunk("", None, None), live))
                        })) as ChatStream
                    }
                    TrialMode::Answer => {
                        let reply = if last_user(request) == FIRST_UTTERANCE {
                            THINKING_ONLY
                        } else {
                            TRIAL_REPLY
                        };
                        Box::pin(stream::iter(vec![
                            chunk(reply, None, None),
                            chunk("", Some(FinishReason::Stop), Some(50)),
                        ])) as ChatStream
                    }
                });
            }
            let mode = *self.0.chat.lock().unwrap_or_else(PoisonError::into_inner);
            match mode {
                ChatMode::Fail => Err(LlmError::MissingContent),
                ChatMode::OneThenSilent => Ok(Box::pin(
                    stream::iter(vec![chunk("「おかえり", None, None)]).chain(stream::pending()),
                ) as ChatStream),
                ChatMode::Held => {
                    self.0.chat_released.notified().await;
                    Ok(answered_stream())
                }
                ChatMode::Answer => Ok(answered_stream()),
            }
        })
    }
}

impl LlmClient for Sub {
    fn pinned(&self) -> Option<Arc<dyn LlmClient>> {
        None
    }

    fn complete<'a>(&'a self, request: &'a ChatRequest) -> LlmFuture<'a, Completion> {
        Box::pin(async move {
            let seen = self.0.record(Face::Sub, request, false);
            if seen.trial {
                return Ok(completion(TRIAL_EXTRACTION));
            }
            let hold = *self
                .0
                .hold_extraction
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if hold {
                self.0.extraction_released.notified().await;
            }
            Ok(completion(""))
        })
    }

    fn stream<'a>(&'a self, request: &'a ChatRequest) -> LlmFuture<'a, ChatStream> {
        Box::pin(async move {
            self.0.record(Face::Sub, request, true);
            Err(LlmError::MissingContent)
        })
    }
}

fn completion(content: &str) -> Completion {
    Completion {
        content: content.to_owned(),
        finish_reason: Some(FinishReason::Stop),
        usage: None,
    }
}

fn answered_stream() -> ChatStream {
    Box::pin(stream::iter(vec![
        chunk(CHAT_REPLY, None, None),
        chunk("", Some(FinishReason::Stop), Some(5)),
    ]))
}

// ----------------------------------------------------------------------
// サーバ
// ----------------------------------------------------------------------

struct Serving {
    addr: SocketAddr,
    client: reqwest::Client,
    store: Store,
    background: BackgroundProbe,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<Result<(), ServerError>>>,
    _dir: TempDir,
}

/// 利用者のキャラクターを作る。
async fn create_character(app: &App) {
    app.store()
        .create_character(
            &Handle::parse(HANDLE).expect("正当な名前であること"),
            &DisplayName::parse(DISPLAY_NAME).expect("正当な表示名であること"),
            &Persona::parse(USER_PERSONA).expect("正当なペルソナであること"),
            None,
            fixture_scale(),
        )
        .await
        .expect("キャラクターを作成できること");
}

fn serve(app: App, dir: TempDir) -> Serving {
    let addr = app.local_addr();
    let store = app.store().clone();
    let background = app.background_probe();
    let (shutdown, rx) = oneshot::channel();
    let handle = tokio::spawn(async move {
        app.serve(async move {
            let _ = rx.await;
        })
        .await
    });
    Serving {
        addr,
        client: reqwest::Client::new(),
        store,
        background,
        shutdown: Some(shutdown),
        handle: Some(handle),
        _dir: dir,
    }
}

/// **モックを注入して起動する**（本文と裏方を別のモックに）。
async fn with_mocks(upstream: &Arc<Upstream>) -> Serving {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作成できること");
    let config = AppConfig::from_lookup(|_| None)
        .expect("設定を組み立てられること")
        .with_bind(BindAddr::loopback(0))
        .with_database_path(dir.path().join("personacore.sqlite"));
    let app = App::bind_with_clients(
        &config,
        Arc::new(Main(Arc::clone(upstream))),
        Arc::new(Sub(Arc::clone(upstream))),
    )
    .await
    .expect("待ち受けを開始できること");
    create_character(&app).await;
    serve(app, dir)
}

impl Serving {
    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    async fn call(&self, method: reqwest::Method, path: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .request(method, self.url(path))
            .timeout(WAIT_LIMIT)
            .send()
            .await
            .expect("サーバへ届くこと");
        let status = response.status();
        let text = response.text().await.expect("本文を読めること");
        let body = serde_json::from_str(&text)
            .unwrap_or_else(|err| panic!("応答が JSON であること: {text}: {err}"));
        (status, body)
    }

    async fn start_trial(&self) -> (StatusCode, Value) {
        self.call(reqwest::Method::POST, TRIAL_PATH).await
    }

    async fn trial(&self) -> Value {
        let (status, body) = self.call(reqwest::Method::GET, TRIAL_PATH).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["trial"].clone()
    }

    async fn stop_trial(&self) -> Value {
        let (status, body) = self.call(reqwest::Method::DELETE, TRIAL_PATH).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["trial"].clone()
    }

    /// **試験が走り終わる（`running` でなくなる）まで待つ。**
    async fn wait_trial_settled(&self) -> Value {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            let trial = self.trial().await;
            if trial["state"] != json!("running") {
                return trial;
            }
            assert!(Instant::now() < deadline, "試験が終わらない: {trial:#}");
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    /// 会話を1往復送る。
    async fn chat(&self, model: &str, stream: bool) -> (StatusCode, String) {
        let response = self
            .client
            .post(self.url("/v1/chat/completions"))
            .json(&json!({
                "model": model,
                "messages": [{"role": "user", "content": USER_MESSAGE}],
                "stream": stream,
            }))
            .timeout(WAIT_LIMIT)
            .send()
            .await
            .expect("サーバへ届くこと");
        let status = response.status();
        (status, response.text().await.expect("本文を読めること"))
    }

    /// 裏方の枠が空くまで待つ。
    async fn wait_background_idle(&self) {
        let deadline = Instant::now() + WAIT_LIMIT;
        while !self.background.is_idle() {
            assert!(Instant::now() < deadline, "裏方の枠が空かない");
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    async fn stop(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(handle) = self.handle.take() {
            handle
                .await
                .expect("サーバのタスクが panic しないこと")
                .expect("正常に終了すること");
        }
    }
}

/// **条件が満たされるまで待つ**（満たされなければ落とす）。
async fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT_LIMIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what} にならなかった");
        tokio::time::sleep(POLL_STEP).await;
    }
}

/// **DB の全部の表の全部の行を写し取る**（`tests/store_character_copy.rs` の `dump` と同じ形）。
///
/// # ⚠ この関数だけは、SQL を文字列から組み立てる
///
/// 表と列の名前はバインドできない。組み立てに使う名前は**この DB の `sqlite_master` と `pragma_table_info` から
/// 読んだものだけ**（外からの入力は1つも入らない）。
async fn dump(store: &Store) -> Vec<(String, Vec<String>)> {
    let tables: Vec<String> = sqlx::query(
        "SELECT name FROM sqlite_master \
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name <> '_sqlx_migrations' \
         ORDER BY name",
    )
    .fetch_all(store.pool())
    .await
    .expect("表の一覧を取得できること")
    .iter()
    .map(|row| row.get::<String, _>("name"))
    .collect();
    assert!(tables.len() > 5, "前提: 表を読めていること: {tables:?}");
    let mut dumped = Vec::new();
    for table in tables {
        let columns: Vec<String> =
            sqlx::query_scalar("SELECT name FROM pragma_table_info(?) ORDER BY cid")
                .bind(&table)
                .fetch_all(store.pool())
                .await
                .expect("列の一覧を読めること");
        let quoted: Vec<String> = std::iter::once("quote(rowid)".to_owned())
            .chain(columns.iter().map(|column| format!("quote(\"{column}\")")))
            .collect();
        let sql = format!(
            "SELECT {} AS row FROM \"{table}\" ORDER BY rowid",
            quoted.join(" || '|' || ")
        );
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{table} を写し取れること: {err}"));
        dumped.push((table, rows));
    }
    dumped
}

fn error_code(body: &Value) -> &Value {
    &body["error"]["code"]
}

// ----------------------------------------------------------------------
// 前半: モックの上流
// ----------------------------------------------------------------------

/// **最後まで走る**（§決定2・6）。
///
/// * 思考の量は `none` → `low`、4往復ずつ。**前の返答を積む**（各腕の k 番目の依頼に、試験の返答が k−1 回載る）。
///   最初の往復は思考だけ（空）にしてあり、**本番の履歴と同じく往復ごと積まない**（2番目の依頼に最初の発言が無い）。
/// * 抽出は3つの往復を2回ずつ（6回）、裏方の面へ。拾えた。
/// * **DB の全部の表が、試験の前後で変わらない。** 利用者のキャラクターの文も発言も、試験の依頼に混ざらない
///   （会話を1往復してから試す —— DB に会話と人物がある状態で）。
/// * 応答に宛先・パスが載らない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_runs_to_the_end_without_touching_the_database_or_the_users_character() {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;
    let (status, body) = serving.chat(HANDLE, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serving.wait_background_idle().await;
    assert_eq!(serving.trial().await, Value::Null, "まだ試していない");

    let before = dump(&serving.store).await;
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body["trial"]["state"], json!("running"), "{body}");
    assert_eq!(body["trial"]["total"], json!(14), "{body}");
    let trial = serving.wait_trial_settled().await;
    let after = dump(&serving.store).await;
    assert_eq!(after, before, "試験が DB を書き換えた");

    assert_eq!(trial["state"], json!("finished"), "{trial:#}");
    assert_eq!(trial["stopped_by"], Value::Null);
    assert_eq!(trial["stage"], json!("done"));
    assert_eq!(trial["done"], json!(14));
    let efforts: Vec<&Value> = trial["conversation"]
        .as_array()
        .expect("会話の配列")
        .iter()
        .map(|arm| &arm["reasoning_effort"])
        .collect();
    assert_eq!(efforts, vec![&json!("none"), &json!("low")]);
    for arm in trial["conversation"].as_array().expect("会話の配列") {
        let turns = arm["turns"].as_array().expect("往復の配列");
        assert_eq!(turns.len(), 4, "{arm:#}");
        assert_eq!(turns[0]["user"], json!(FIRST_UTTERANCE));
        assert_eq!(turns[0]["reply"], json!(THINKING_ONLY));
        assert_eq!(
            (&turns[0]["empty"], &turns[0]["leaked"]),
            (&json!(true), &json!(true))
        );
        for turn in &turns[1..] {
            assert_eq!(turn["reply"], json!(TRIAL_REPLY), "{turn:#}");
            assert_eq!(
                [
                    &turn["failed"],
                    &turn["empty"],
                    &turn["cut"],
                    &turn["leaked"]
                ],
                [&json!(false); 4],
                "{turn:#}"
            );
            assert_eq!(turn["completion_tokens"], json!(50));
            assert!(turn["first_char_ms"].is_u64(), "{turn:#}");
        }
    }
    assert_eq!(trial["extraction"]["state"], json!("tested"));
    let runs = trial["extraction"]["runs"].as_array().expect("抽出の配列");
    let exchanges: Vec<&Value> = runs.iter().map(|run| &run["exchange"]).collect();
    assert_eq!(
        exchanges,
        vec![
            &json!(1),
            &json!(1),
            &json!(2),
            &json!(2),
            &json!(3),
            &json!(3)
        ]
    );
    assert!(
        runs.iter().all(|run| run["found"] == json!(true)),
        "{runs:?}"
    );
    // **両方の思考の量で空と漏れが起きた**ので、思考の量の候補は出さず、そのことを言う。
    let kinds: Vec<&Value> = trial["findings"]
        .as_array()
        .expect("分かったことの配列")
        .iter()
        .map(|finding| &finding["kind"])
        .collect();
    assert_eq!(kinds, vec![&json!("reply_trouble")], "{trial:#}");
    assert_eq!(trial["candidates"]["reasoning_effort"], Value::Null);

    // **依頼**: 本文 8 件（中継・思考の量の順）、裏方 6 件。
    let requests = upstream.trial_requests();
    let body_requests: Vec<&Seen> = requests
        .iter()
        .filter(|one| one.face == Face::Main)
        .collect();
    assert_eq!(body_requests.len(), 8);
    assert!(body_requests.iter().all(|one| one.stream));
    let sent: Vec<Option<ReasoningEffort>> = body_requests.iter().map(|one| one.effort).collect();
    assert_eq!(
        sent,
        [
            [Some(ReasoningEffort::Off); 4],
            [Some(ReasoningEffort::Low); 4]
        ]
        .concat()
    );
    let response_tokens = trial["main"]["response_tokens"].as_u64().expect("上限");
    assert!(
        body_requests
            .iter()
            .all(|one| one.max_tokens.map(u64::from) == Some(response_tokens))
    );
    for arm in body_requests.chunks(4) {
        // 1件目と2件目は履歴なし（最初の往復は空なので積まない）。3件目に1回、4件目に2回。
        let carried: Vec<usize> = arm
            .iter()
            .map(|one| one.text.matches(TRIAL_REPLY).count())
            .collect();
        assert_eq!(carried, vec![0, 0, 1, 2], "前の返答の積み方");
        assert!(
            !arm[1].text.contains(FIRST_UTTERANCE) && !arm[1].text.contains("考え中"),
            "空の往復を積んだ: {}",
            arm[1].text
        );
        assert!(arm[2].text.contains(SECOND_UTTERANCE));
    }
    assert_eq!(
        requests.iter().filter(|one| one.face == Face::Sub).count(),
        6
    );
    for one in &requests {
        assert!(
            !one.text.contains("灯台") && !one.text.contains(DISPLAY_NAME),
            "利用者のキャラクターの文が試験の依頼に混ざった: {}",
            one.text
        );
    }
    let text = trial.to_string();
    assert!(
        !text.contains("127.0.0.1") && !text.contains("sqlite"),
        "{text}"
    );
    serving.stop().await;
}

/// **試験中・返答中・裏方の 409 は、上流に1つも届かない**（§決定4）。
///
/// どの腕も、断った前後で上流へ届いた依頼の数が変わらないことを見る（試験の依頼は1件も増えない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_while_a_trial_a_reply_or_the_background_runs_reach_no_upstream() {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;

    // **試験中。**
    upstream.set_trial(TrialMode::Hang);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_until("試験が上流へ届く", || {
        upstream.live_trial.load(Ordering::SeqCst) == 1
    })
    .await;
    let count = upstream.seen().len();
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), &json!("upstream_trial_in_progress"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(upstream.seen().len(), count, "断った試験が上流へ届いた");
    // **この腕は止まるのを待つかを見ない**ので、落ちるのを止めない（[`DROP_LIMIT`] を払わない）。
    upstream.let_trial_go();
    let stopped = serving.stop_trial().await;
    assert_eq!(stopped["state"], json!("stopped"));
    assert_eq!(stopped["stopped_by"], json!("requested"));
    assert_eq!(
        upstream.live_trial.load(Ordering::SeqCst),
        0,
        "止めたのに上流が生きている"
    );
    // **走っていないときの DELETE は成功扱い**（結果はそのまま）。
    assert_eq!(serving.stop_trial().await["stopped_by"], json!("requested"));

    // **返答中。**
    upstream.set_chat(ChatMode::Held);
    let before_trials = upstream.trial_requests().len();
    let chat = {
        let client = serving.client.clone();
        let url = serving.url("/v1/chat/completions");
        tokio::spawn(async move {
            client
                .post(url)
                .json(&json!({"model": HANDLE, "messages": [{"role": "user", "content": USER_MESSAGE}]}))
                .timeout(WAIT_LIMIT)
                .send()
                .await
                .map(|response| response.status())
        })
    };
    wait_until("会話が上流へ届く", || {
        !upstream.chat_requests(Face::Main).is_empty()
    })
    .await;
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        error_code(&body),
        &json!("upstream_trial_reply_in_progress")
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("頼んでください")),
        "{body}"
    );

    // **裏方**（返答を放した後、抽出を止めておく）。
    upstream.hold_extraction(true);
    upstream.release_chat();
    let answered = chat.await.expect("会話のタスク").expect("会話が返ること");
    assert_eq!(answered, StatusCode::OK);
    wait_until("会話の抽出が裏方の上流へ届く", || {
        !upstream.chat_requests(Face::Sub).is_empty()
    })
    .await;
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), &json!("upstream_trial_background_busy"));
    assert_eq!(
        upstream.trial_requests().len(),
        before_trials,
        "断った試験が上流へ届いた"
    );

    // **対照: 裏方が終われば始められる。**
    upstream.release_extraction();
    serving.wait_background_idle().await;
    upstream.set_trial(TrialMode::Answer);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(
        serving.wait_trial_settled().await["state"],
        json!("finished")
    );
    serving.stop().await;
}

/// **会話が来たら試験を止め、止まってから上流へ送る**（§決定4）。会話は普段どおり返り、止めた理由が残る。
///
/// 黙った試験の上流のストリームは、落ちるときに、会話が本文の面に届くか [`DROP_LIMIT`] が過ぎるまで止まる。
/// 会話の依頼が届いた時点で、それが落ち切っている（生きている数が 0）ことを見る —— **止めたことを待たずに送る
/// 実装は、まだ生きているときに必ず届く**（届いたことが落ちる合図なので、機の速さに関わらない）。正しい実装では
/// 腕ごとに [`DROP_LIMIT`] を払う。中継と非中継の両方の腕。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_stops_a_running_trial_and_answers_as_usual() {
    for stream in [true, false] {
        let upstream = Upstream::new();
        let serving = with_mocks(&upstream).await;
        upstream.set_trial(TrialMode::Hang);
        let (status, body) = serving.start_trial().await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        wait_until("試験が上流へ届く", || {
            upstream.live_trial.load(Ordering::SeqCst) == 1
        })
        .await;

        let (status, text) = serving.chat(HANDLE, stream).await;
        assert_eq!(status, StatusCode::OK, "stream={stream}: {text}");
        assert!(text.contains("おかえりなさい"), "stream={stream}: {text}");
        assert_eq!(
            upstream.live_at_chat(),
            vec![0],
            "stream={stream}: 試験が止まり切る前に会話を上流へ送った"
        );
        let trial = serving.trial().await;
        assert_eq!(
            trial["state"],
            json!("stopped"),
            "stream={stream}: {trial:#}"
        );
        assert_eq!(trial["stopped_by"], json!("reply"), "stream={stream}");
        assert_eq!(trial["findings"], json!([]), "止めた試験は候補を出さない");
        serving.stop().await;
    }
}

/// **`DELETE` が止まるのを待っている間に会話が届いても、会話は試験が止まり切るのを待ってから上流へ送る**
/// （`trial::gate` の doc の「止める側が重なったとき」）。
///
/// `DELETE` が止めた時点で、走っている試験はもう無い。**止める試験が無いからといって待たずに送る実装は**、
/// 黙った試験の上流のストリームが落ち切る前に会話を届ける（落ちるのは、会話が本文の面に届くか [`DROP_LIMIT`] が
/// 過ぎたとき —— 待たない実装は機の速さに関わらず「まだ生きている」ときに届く）。`DELETE` も普段どおり返り、
/// 理由は「利用者」のまま（後から来た会話が書き換えない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_during_a_delete_still_waits_for_the_trial_to_be_gone() {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;
    upstream.set_trial(TrialMode::Hang);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_until("試験が上流へ届く", || {
        upstream.live_trial.load(Ordering::SeqCst) == 1
    })
    .await;

    let deleting = {
        let client = serving.client.clone();
        let url = serving.url(TRIAL_PATH);
        tokio::spawn(async move {
            let response = client
                .delete(url)
                .timeout(WAIT_LIMIT)
                .send()
                .await
                .expect("サーバへ届くこと");
            let status = response.status();
            let body: Value = response.json().await.expect("JSON であること");
            (status, body)
        })
    };
    // **止めた（記録は stopped）が、まだ落ち切っていない**間に会話を送る。
    let deadline = Instant::now() + WAIT_LIMIT;
    while serving.trial().await["state"] != json!("stopped") {
        assert!(Instant::now() < deadline, "DELETE が試験を止めない");
        tokio::time::sleep(POLL_STEP).await;
    }
    assert_eq!(
        upstream.live_trial.load(Ordering::SeqCst),
        1,
        "前提: 会話を送る時点で、試験の上流のストリームはまだ落ちていない"
    );
    let (status, text) = serving.chat(HANDLE, false).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(
        upstream.live_at_chat(),
        vec![0],
        "DELETE が待っている間の会話が、試験が止まり切る前に上流へ届いた"
    );

    let (status, body) = deleting.await.expect("DELETE のタスク");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["trial"]["state"], json!("stopped"), "{body}");
    assert_eq!(body["trial"]["stopped_by"], json!("requested"), "{body}");
    assert_eq!(upstream.live_trial.load(Ordering::SeqCst), 0);
    serving.stop().await;
}

/// **サーバの終了は、走っている試験を止め、止まるまで待つ**（タスクを残さない）。
///
/// 黙った試験の上流のストリームは落ちるときに [`DROP_LIMIT`] 止まる（会話が来ないので放されない）ので、
/// 止まるのを待たずに `serve` が返ると、返った時点ではまだ生きている。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_stops_a_running_trial_and_waits_for_it() {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;
    upstream.set_trial(TrialMode::Hang);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_until("試験が上流へ届く", || {
        upstream.live_trial.load(Ordering::SeqCst) == 1
    })
    .await;
    serving.stop().await;
    assert_eq!(
        upstream.live_trial.load(Ordering::SeqCst),
        0,
        "サーバが返った後も試験が上流を握っている"
    );
}

/// **生の TCP で中継の依頼を送り、最初の `data:` を読んだら切る。**
async fn open_and_drop_a_relay(addr: SocketAddr) {
    let mut socket = TcpStream::connect(addr).await.expect("接続できること");
    let body = json!({
        "model": HANDLE,
        "messages": [{"role": "user", "content": USER_MESSAGE}],
        "stream": true,
    })
    .to_string();
    let request = format!(
        "POST /v1/chat/completions HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    socket
        .write_all(request.as_bytes())
        .await
        .expect("書けること");
    let mut read = Vec::new();
    let mut buffer = [0_u8; 1024];
    let deadline = Instant::now() + WAIT_LIMIT;
    while !String::from_utf8_lossy(&read).contains("data:") {
        assert!(Instant::now() < deadline, "中継が始まらない");
        let n = tokio::time::timeout(WAIT_LIMIT, socket.read(&mut buffer))
            .await
            .expect("読めること")
            .expect("読めること");
        assert!(
            n > 0,
            "中継の前に閉じた: {}",
            String::from_utf8_lossy(&read)
        );
        read.extend_from_slice(&buffer[..n]);
    }
    drop(socket);
}

/// **返答の印が残らない**（§決定4）: 中継の途中で切った後・上流が失敗した後（中継と非中継）に、次の試験を始められる。
/// **入力の検証で断る依頼は試験を止めない**（知らないキャラクター・`max_tokens: 0`）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_reply_mark_is_released_after_a_disconnect_or_a_failure_and_a_refusal_leaves_the_trial_alone()
 {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;

    // **中継の途中で切る。** 切れた後は、上限つきで待てば始められる（axum が中継の本文を落とすまで）。
    upstream.set_chat(ChatMode::OneThenSilent);
    open_and_drop_a_relay(serving.addr).await;
    let deadline = Instant::now() + WAIT_LIMIT;
    loop {
        let (status, body) = serving.start_trial().await;
        if status == StatusCode::ACCEPTED {
            break;
        }
        assert_eq!(
            error_code(&body),
            &json!("upstream_trial_reply_in_progress")
        );
        assert!(Instant::now() < deadline, "切った中継の返答の印が外れない");
        tokio::time::sleep(POLL_STEP).await;
    }
    assert_eq!(
        serving.wait_trial_settled().await["state"],
        json!("finished")
    );

    // **上流が失敗する**（開く前に失敗する —— 中継でも 5xx で返る）。
    upstream.set_chat(ChatMode::Fail);
    for stream in [true, false] {
        let (status, text) = serving.chat(HANDLE, stream).await;
        assert!(status.is_server_error(), "stream={stream}: {status} {text}");
        let (status, body) = serving.start_trial().await;
        assert_eq!(status, StatusCode::ACCEPTED, "stream={stream}: {body}");
        assert_eq!(
            serving.wait_trial_settled().await["state"],
            json!("finished")
        );
    }

    // **入力の検証で断る依頼は、試験を止めない。**
    upstream.set_trial(TrialMode::Hang);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    wait_until("試験が上流へ届く", || {
        upstream.live_trial.load(Ordering::SeqCst) == 1
    })
    .await;
    let (status, text) = serving.chat("nobody", false).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{text}");
    let zero = serving
        .client
        .post(serving.url("/v1/chat/completions"))
        .json(&json!({
            "model": HANDLE,
            "messages": [{"role": "user", "content": USER_MESSAGE}],
            "max_tokens": 0,
        }))
        .send()
        .await
        .expect("届くこと");
    assert_eq!(zero.status(), StatusCode::BAD_REQUEST);
    let trial = serving.trial().await;
    assert_eq!(
        trial["state"],
        json!("running"),
        "断った依頼が試験を止めた: {trial:#}"
    );
    assert_eq!(upstream.live_trial.load(Ordering::SeqCst), 1);
    // 止まるのを待つかは見ない（[`DROP_LIMIT`] を払わない）。
    upstream.let_trial_go();
    serving.stop_trial().await;
    serving.stop().await;
}

/// **返答の保存から裏方の始まりまでの間に、試験は割り込めない**（§決定4）。
///
/// 返答を上流から受け取った後の保存を、DB の書き込みの錠で止める（`BEGIN IMMEDIATE` を別の接続で持つ）。
/// 保存が止まっている間に試験を頼むと、**返答中**で断る（返答の印は保存先が持つ）。錠を放すと保存が済み、
/// 裏方（会話の抽出）が始まる —— その間に頼むと**裏方**で断る。どちらの間にも始まる隙が無い。
///
/// **錠を持っている間の手順は `busy_timeout`（5秒）の内側で済ませる前提**（返答を放す → 返したことを見る → 試験を頼む）。
/// 機が飽和してこれが5秒を超えると、保存が `database is locked` で諦めて返答の印を外すので、試験が始まり
/// 「保存の最中に試験が始まった」（202 ≠ 409）で赤になる。その赤は揺れなので、単独で回し直して判断する。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_cannot_slip_in_between_the_reply_and_the_background() {
    let upstream = Upstream::new();
    let serving = with_mocks(&upstream).await;
    // **先に1往復して会話を作る**（2往復目は会話を作らない —— 返答を送るまでに書き込みが無い）。
    let (status, text) = serving.chat(HANDLE, false).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    serving.wait_background_idle().await;

    upstream.set_chat(ChatMode::Held);
    upstream.hold_extraction(true);
    let chat = {
        let client = serving.client.clone();
        let url = serving.url("/v1/chat/completions");
        tokio::spawn(async move {
            client
                .post(url)
                .json(&json!({"model": HANDLE, "messages": [{"role": "user", "content": USER_MESSAGE}]}))
                .timeout(WAIT_LIMIT)
                .send()
                .await
                .map(|response| response.status())
        })
    };
    wait_until("2往復目が上流へ届く", || {
        upstream.chat_requests(Face::Main).len() == 2
    })
    .await;

    // **書き込みの錠を取ってから返答を放す** —— 保存がここで止まる。
    let mut lock = serving
        .store
        .pool()
        .acquire()
        .await
        .expect("接続を取れること");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *lock)
        .await
        .expect("書き込みの錠を取れること");
    // **上流が返答を返したことを観測してから頼む**（時間で待たない）。返した後は同じ poll の中で保存へ進み、
    // 書き込みの錠で止まる —— 返答の印を保存より前に外す実装は、この時点で外している。
    let answered_before = upstream.chat_answered.load(Ordering::SeqCst);
    upstream.release_chat();
    wait_until("上流が2往復目の返答を返す", || {
        upstream.chat_answered.load(Ordering::SeqCst) == answered_before + 1
    })
    .await;
    let (status, body) = serving.start_trial().await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "保存の最中に試験が始まった: {body}"
    );
    assert_eq!(
        error_code(&body),
        &json!("upstream_trial_reply_in_progress")
    );
    sqlx::query("ROLLBACK")
        .execute(&mut *lock)
        .await
        .expect("錠を放せること");
    drop(lock);

    let answered = chat.await.expect("会話のタスク").expect("会話が返ること");
    assert_eq!(answered, StatusCode::OK);
    // **返答が返った直後**（保存が済み、裏方が始まった後）。抽出は放していないので、裏方で断る。
    let (status, body) = serving.start_trial().await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "返答と裏方の間に試験が始まった: {body}"
    );
    assert_eq!(error_code(&body), &json!("upstream_trial_background_busy"));
    assert!(upstream.trial_requests().is_empty());

    upstream.release_extraction();
    serving.wait_background_idle().await;
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    serving.wait_trial_settled().await;
    serving.stop().await;
}

// ----------------------------------------------------------------------
// 後半: 本番の入口
// ----------------------------------------------------------------------

const MAIN_MODEL: &str = "planted-a19a-main-model";
const SUB_MODEL: &str = "planted-a19a-sub-model";

/// 中継の答え（試験の会話）。生成トークン数は 40。
fn sse_answer() -> ResponseTemplate {
    sse_answer_with(40)
}

/// [`sse_answer`] の、生成トークン数を `completion_tokens` にする形。
fn sse_answer_with(completion_tokens: u32) -> ResponseTemplate {
    let delta = json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": MAIN_MODEL,
        "choices": [{"index": 0, "delta": {"content": TRIAL_REPLY}, "finish_reason": "stop"}],
    });
    let usage = json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": MAIN_MODEL,
        "choices": [],
        "usage": {"prompt_tokens": 100, "completion_tokens": completion_tokens,
                  "total_tokens": 100 + completion_tokens},
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {delta}\n\ndata: {usage}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

/// 非中継の答え（試験の抽出）。
fn json_answer() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        json!({
            "id": "chatcmpl-1", "object": "chat.completion", "created": 1, "model": SUB_MODEL,
            "choices": [{"index": 0, "message": {"role": "assistant", "content": TRIAL_EXTRACTION},
                         "finish_reason": "stop"}],
        })
        .to_string(),
        "application/json",
    )
}

/// **本文にも裏方にも答える偽の上流**（窓は 16384。一覧の答えは `listing_delay` だけ遅らせる）。
async fn wiremock_upstream(listing_delay: Duration) -> MockServer {
    wiremock_upstream_with(listing_delay, Duration::ZERO).await
}

/// [`wiremock_upstream`] の、中継の答えを `stream_delay` だけ遅らせる形。
async fn wiremock_upstream_with(listing_delay: Duration, stream_delay: Duration) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .and(matchers::body_partial_json(json!({"stream": true})))
        .respond_with(sse_answer().set_delay(stream_delay))
        .mount(&server)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .respond_with(json_answer())
        .mount(&server)
        .await;
    Mock::given(matchers::method("GET"))
        .and(matchers::path("/api/v0/models"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(
                    format!(
                        r#"{{"object":"list","data":[
                  {{"id":"{MAIN_MODEL}","object":"model","type":"llm","state":"loaded",
                    "max_context_length":262144,"loaded_context_length":16384}},
                  {{"id":"{SUB_MODEL}","object":"model","type":"llm","state":"loaded",
                    "max_context_length":262144,"loaded_context_length":16384}}]}}"#
                    ),
                    "application/json",
                )
                .set_delay(listing_delay),
        )
        .mount(&server)
        .await;
    server
}

/// その上流へ届いたチャットの依頼の数。
async fn chat_posts(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|request| request.url.path() == "/v1/chat/completions")
        .count()
}

/// **`main` と同じ段で設定を組む**（`tests/server_profile_thinking.rs` の `config_of` と同じ）。
fn config_of(source: &Value, name: &str, db_path: &Path) -> AppConfig {
    let pairs: Vec<(String, String)> = vec![
        // **囮**: プロファイルが勝つので、ここへは何も届かない。
        (ENV_LLM_ENDPOINT.to_owned(), "http://127.0.0.1:9".to_owned()),
        (ENV_MAIN_MODEL.to_owned(), "decoy-main".to_owned()),
        (ENV_SUB_MODEL.to_owned(), "decoy-sub".to_owned()),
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
    AppConfig::from_lookup(overlay_profile(&settings, base))
        .expect("設定を組み立てられること")
        .with_profile_context(&settings)
        .expect("書いた値を載せられること")
        .with_profile_keys(&settings)
        .with_profile_sampling(&settings)
        .with_bind(BindAddr::loopback(0))
        .with_database_path(db_path)
}

fn faces(uri: &str) -> Value {
    json!({
        "main": {"endpoint": uri, "model": MAIN_MODEL},
        "sub": {"endpoint": uri, "model": SUB_MODEL},
    })
}

async fn switch_to(serving: &Serving, name: &str) -> (StatusCode, Value) {
    let response = serving
        .client
        .post(serving.url("/admin/upstream/profile"))
        .json(&json!({ "name": name }))
        .timeout(WAIT_LIMIT)
        .send()
        .await
        .expect("差し替えの口へ届くこと");
    let status = response.status();
    let text = response.text().await.expect("本文を読めること");
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// **本番の入口（`App::bind`）で始められ、差し替えの扱いが決めたとおり**（§決定1・4・6・7）。
///
/// 1. `first` で試す → 最後まで走り、両方の上流（同じ偽物）へ届く。モデル名と窓が載る。
/// 2. **同じ中身の `first-again` へ差し替える**（上流に触らない）→ 結果は残る。
/// 3. **別の偽物を指す `second` へ差し替える**（上流に触る）→ 古い結果は出ない（`trial: null`）。
/// 4. 一覧の答えが遅い `slow` へ差し替えている最中に頼む → 409 `upstream_trial_switch_in_progress`、
///    どの偽物にもチャットの依頼が増えない。
/// 5. 中継の答えが遅い `laggy` で試している**最中に** `second` へ差し替える → 差し替えが試験を止め、
///    済んだ後は結果が無い（止めずに差し替えると、走ったままの記録が残る）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_through_the_real_bind_is_discarded_by_a_switch_that_touches_the_upstream() {
    let first = wiremock_upstream(Duration::ZERO).await;
    let second = wiremock_upstream(Duration::ZERO).await;
    let slow = wiremock_upstream(Duration::from_secs(2)).await;
    let laggy = wiremock_upstream_with(Duration::ZERO, Duration::from_secs(20)).await;
    let source = json!({
        "first": faces(&first.uri()),
        "first-again": faces(&first.uri()),
        "second": faces(&second.uri()),
        "slow": faces(&slow.uri()),
        "laggy": faces(&laggy.uri()),
    });
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let path = dir.path().join("upstreams.json");
    std::fs::write(&path, source.to_string()).expect("プロファイルを置けること");
    let config = config_of(&source, "first", &dir.path().join("trial.sqlite"));
    let app = App::bind(&config)
        .await
        .expect("待ち受けを開始できること")
        .with_profiles_file_for_tests(path);
    create_character(&app).await;
    let serving = serve(app, dir);

    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let trial = serving.wait_trial_settled().await;
    assert_eq!(trial["state"], json!("finished"), "{trial:#}");
    assert_eq!(trial["main"]["model"], json!(MAIN_MODEL));
    assert_eq!(trial["sub"]["model"], json!(SUB_MODEL));
    assert_eq!(trial["main"]["context_tokens"], json!(16_384), "{trial:#}");
    assert_eq!(trial["extraction"]["state"], json!("tested"));
    assert_eq!(chat_posts(&first).await, 14, "本文 8・抽出 6");
    assert!(!trial.to_string().contains(&first.uri()), "宛先が載った");

    let (status, body) = switch_to(&serving, "first-again").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serving.trial().await["state"],
        json!("finished"),
        "上流に触らない差し替えで結果を捨てた"
    );

    let (status, body) = switch_to(&serving, "second").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serving.trial().await,
        Value::Null,
        "差し替えの後に古い結果が出た"
    );

    // **差し替えの最中。**
    let switching = {
        let client = serving.client.clone();
        let url = serving.url("/admin/upstream/profile");
        tokio::spawn(async move {
            client
                .post(url)
                .json(&json!({ "name": "slow" }))
                .timeout(WAIT_LIMIT)
                .send()
                .await
                .map(|response| response.status())
        })
    };
    let deadline = Instant::now() + WAIT_LIMIT;
    while slow
        .received_requests()
        .await
        .unwrap_or_default()
        .is_empty()
    {
        assert!(Instant::now() < deadline, "差し替えが遅い上流へ照会しない");
        tokio::time::sleep(POLL_STEP).await;
    }
    let posts = (chat_posts(&second).await, chat_posts(&slow).await);
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        error_code(&body),
        &json!("upstream_trial_switch_in_progress")
    );
    assert_eq!(
        (chat_posts(&second).await, chat_posts(&slow).await),
        posts,
        "断った試験が上流へ届いた"
    );
    assert_eq!(
        switching
            .await
            .expect("差し替えのタスク")
            .expect("差し替えが返ること"),
        StatusCode::OK
    );

    // **試している最中の差し替え。**
    let (status, body) = switch_to(&serving, "laggy").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let deadline = Instant::now() + WAIT_LIMIT;
    while chat_posts(&laggy).await == 0 {
        assert!(Instant::now() < deadline, "試験が遅い上流へ届かない");
        tokio::time::sleep(POLL_STEP).await;
    }
    let (status, body) = switch_to(&serving, "second").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        serving.trial().await,
        Value::Null,
        "試験の最中の差し替えの後に、結果が残っている"
    );
    serving.stop().await;
}

/// 窓を申告しない上流の試験で、本文の上流が返す生成トークン数（3倍の 1200 が、落とし所の上限 1024 を超える）。
const LONG_COMPLETION: u32 = 400;

/// **窓を申告しない上流では、返答の上限の候補を出さない**（§決定3 —— 候補は窓の半分を見るので、窓が分からなければ
/// 決めない / `AppState::budget_with_window`）。
///
/// 本番の入口（`App::bind`）で、窓の照会が 404 の上流を選ぶ（`tests/server_profile_thinking.rs` の窓が分からない上流と
/// 同じ形）。本文の予算は落とし所の窓（8192・1024）で組まれ、生成トークン数 [`LONG_COMPLETION`] の3倍がいまの上限を
/// 超える。**落とし所の窓を「分かっている窓」と取り違えると**、`main.context_tokens` に 8192 が載り、
/// 2048（= 窓の半分以下）を候補に出す（A-19a の再レビューの変異 K1）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upstream_that_does_not_tell_its_window_gets_no_room_candidate() {
    let upstream = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .and(matchers::body_partial_json(json!({"stream": true})))
        .respond_with(sse_answer_with(LONG_COMPLETION))
        .mount(&upstream)
        .await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/chat/completions"))
        .respond_with(json_answer())
        .mount(&upstream)
        .await;
    // **窓の照会には何も載せない**（wiremock は 404 を返す）。
    let source = json!({ "blind": faces(&upstream.uri()) });
    let dir = tempfile::tempdir().expect("一時ディレクトリ");
    let config = config_of(&source, "blind", &dir.path().join("trial.sqlite"));
    let app = App::bind(&config).await.expect("待ち受けを開始できること");
    let serving = serve(app, dir);

    let (status, body) = serving.start_trial().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let trial = serving.wait_trial_settled().await;
    assert_eq!(trial["state"], json!("finished"), "{trial:#}");
    // 前提: 落とし所の上限で組み、上流は長い返答を返した。
    assert_eq!(trial["main"]["response_tokens"], json!(1024), "{trial:#}");
    let tokens: Vec<&Value> = trial["conversation"]
        .as_array()
        .expect("会話の列")
        .iter()
        .flat_map(|arm| arm["turns"].as_array().expect("往復の列"))
        .map(|turn| &turn["completion_tokens"])
        .collect();
    assert_eq!(tokens, vec![&json!(LONG_COMPLETION); 8], "{trial:#}");

    assert_eq!(
        trial["main"]["context_tokens"],
        Value::Null,
        "落とし所の窓を、分かっている窓として載せた"
    );
    assert_eq!(
        trial["candidates"]["response_tokens"],
        Value::Null,
        "窓が分からないのに、返答の上限の候補を出した"
    );
    let room: Vec<&Value> = trial["findings"]
        .as_array()
        .expect("分かったことの列")
        .iter()
        .filter(|finding| finding["kind"] == json!("response_tokens"))
        .collect();
    assert_eq!(room.len(), 1, "{trial:#}");
    let message = room[0]["message"].as_str().expect("文");
    assert!(
        message.contains("コンテキスト長を知らせていないので、上限の候補は出せません"),
        "{message}"
    );
    serving.stop().await;
}

/// **本文の面が答えられない（起こすのを待っている）ときは 409、上流に届かない**（§決定1）。
///
/// gguf を名指しした面を、頼まれるまで起こさない起動（`LaunchTiming::WhenAsked`）で立てる。偽の `llama` は置かない
/// （起こさないので呼ばれない）。本文の宛先に偽物を立てておき、何も届かないことを見る。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trial_is_refused_while_the_body_face_is_not_started() {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作れること");
    let gguf = dir.path().join("planted-a19a.gguf");
    std::fs::write(&gguf, b"not a real gguf").expect("置けること");
    let upstream = wiremock_upstream(Duration::ZERO).await;
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("ポートを取れること");
        listener.local_addr().expect("宛先を読めること").port()
    };
    let source = json!({
        "waiting": {
            "main": {"endpoint": upstream.uri(), "model": MAIN_MODEL, "gguf": gguf},
            "sub": {"endpoint": upstream.uri(), "model": SUB_MODEL},
        }
    });
    let profiles_path: PathBuf = dir.path().join("upstreams.json");
    std::fs::write(&profiles_path, source.to_string()).expect("プロファイルを置けること");
    let profiles = parse_profiles(&source.to_string(), None).expect("読めること");
    let profile = profiles.select("waiting").expect("在ること");
    let settings = profile.settings();
    let port_text = port.to_string();
    let config = AppConfig::from_lookup_with_data_dir(
        overlay_profile(&settings, move |key| {
            (key == ENV_PORT).then(|| port_text.clone())
        }),
        Some(dir.path().to_path_buf()),
    )
    .expect("設定を組めること")
    .with_database_path(dir.path().join("db").join("personacore.sqlite"));
    let plan = LaunchPlan::of(profile);

    let (shutdown, wait) = oneshot::channel();
    let task = tokio::spawn(async move {
        App::run_with_upstreams(
            &config,
            Startup::new(plan)
                .with_profiles_file(profiles_path)
                .launch_timing(LaunchTiming::WhenAsked),
            async move {
                let _ = wait.await;
            },
        )
        .await
    });

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}{TRIAL_PATH}");
    let deadline = Instant::now() + WAIT_LIMIT;
    let (status, body) = loop {
        if let Ok(response) = client.post(&url).timeout(WAIT_LIMIT).send().await {
            let status = response.status();
            let body: Value = response.json().await.expect("JSON であること");
            break (status, body);
        }
        assert!(Instant::now() < deadline, "待ち受けが始まらない");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(error_code(&body), &json!("upstream_trial_body_unavailable"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(chat_posts(&upstream).await, 0, "断った試験が上流へ届いた");

    let _ = shutdown.send(());
    task.await
        .expect("サーバのタスクが落ちていないこと")
        .expect("サーバが正常に止まること");
}
