//! **いま選んでいる上流を、画面から短く試す**（[ADR-0074](../../../docs/adr/0074-a-short-check-of-the-selected-upstream.md) /
//! 作業単位 A-19a = marukei/personacore#110）。
//!
//! | 部品 | 中身 |
//! |---|---|
//! | [`gate`] | 会話の返答・差し替え・試験の順番の決まり（§決定4。1つの同期の錠） |
//! | [`run`] | 試験の本体（§決定2・5。接続と切り離したタスク） |
//! | [`suggest`] | 分かったことと値の候補（§決定3。純粋関数） |
//! | [`record`] / [`view`] | 途中経過と結果（§決定6。プロセスの中だけ）と、その応答の形 |
//! | [`script`] | 試験のために用意した作り物（利用者のキャラクター・会話・記憶は読まない） |
//!
//! # 口（§決定7）
//!
//! | 口 | すること |
//! |---|---|
//! | `POST /admin/upstream/trial` | 始める（202）。始められなければ 409 と理由（[`gate::Refusal`]） |
//! | `GET /admin/upstream/trial` | 途中経過か、最後の結果。まだ無ければ `trial: null` |
//! | `DELETE /admin/upstream/trial` | 止める（走っていなくても 200）。止まったことを待ってから返す |
//!
//! **要求の本文は受け取らない。** 宛先もモデルも選ばせない（`POST /admin/upstream/check` と同じ）。

pub(in crate::server) mod gate;
pub(in crate::server) mod record;
mod run;
mod script;
mod suggest;
mod view;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;

use crate::measured::ModelFace;

use super::AppState;
use super::error::{ApiError, ErrorBody};
use super::extract::EXTRACTION_RESPONSE_TOKENS;
use super::launch::FaceState;
use super::upstream::shown_name;
use gate::Refusal;
use record::{TrialFacts, TrialRecord};
pub(in crate::server) use view::TrialReport;

/// **その面が答えられる状態か**（§決定1）。外の上流と、起こして準備が済んだ面だけ。
///
/// 外の上流は、答えるかどうかを personacore が知らない（試してみて失敗したら、その回を失敗として数える）。
const fn answers(state: &FaceState) -> bool {
    matches!(state, FaceState::External | FaceState::Ready { .. })
}

/// 断った理由を、利用者が読める 409 にする。
const fn refusal_error(refusal: Refusal) -> ApiError {
    match refusal {
        Refusal::TrialRunning => ApiError::upstream_trial_in_progress(),
        Refusal::ReplyRunning => ApiError::upstream_trial_reply_in_progress(),
        Refusal::SwitchRunning => ApiError::upstream_trial_switch_in_progress(),
        Refusal::BackgroundBusy => ApiError::upstream_trial_background_busy(),
        Refusal::BodyUnavailable => ApiError::upstream_trial_body_unavailable(),
        Refusal::ShuttingDown => ApiError::upstream_trial_shutting_down(),
    }
}

/// **試験に要るもの**（[`prepare`] が順番の決まりの錠の中で読む）。
struct Prepared {
    facts: TrialFacts,
    sub_answers: bool,
    setup: run::Setup,
}

/// **残りの検査をして、試験に要るものを読む**（`gate::TrialGate::try_start` の錠の中で呼ばれる）。
///
/// 錠の順は `gate` の doc のとおり（この錠 → 裏方の枠の錠・各値の錠）。ここで読む値の錠はどれも短く、
/// 持ったまま順番の決まりの錠を取る経路は無い。
fn prepare(state: &AppState, character: crate::domain::Character) -> Result<Prepared, Refusal> {
    if !state.extractor().is_idle() {
        return Err(Refusal::BackgroundBusy);
    }
    let launch = state.launch_states();
    if !answers(launch.face(ModelFace::Main)) {
        return Err(Refusal::BodyUnavailable);
    }
    let sub_answers = answers(launch.face(ModelFace::Sub));
    // **本文の予算・面の値・窓は1回の読みで**（本番の本文と同じ器 / `AppState::budget_with_window`）。
    let (budget, body, window) = state.budget_with_window();
    let observed = state.upstream();
    let facts = TrialFacts {
        main_model: shown_name(observed.face(ModelFace::Main).model()).to_owned(),
        sub_model: shown_name(observed.face(ModelFace::Sub).model()).to_owned(),
        written_effort: body.reasoning_effort,
        response_tokens: budget.response_tokens(),
        window,
        extraction_response_tokens: EXTRACTION_RESPONSE_TOKENS,
    };
    let setup = run::Setup {
        main: state.llm_for_turn(),
        sub: sub_answers.then(|| state.extractor().sub_llm()),
        budget,
        extraction_limit: state.sub_context().prompt_limit(),
        character,
    };
    Ok(Prepared {
        facts,
        sub_answers,
        setup,
    })
}

/// いまの記録を応答にする。
fn report_now(state: &AppState) -> TrialReport {
    TrialReport::of(state.trial().snapshot().as_ref())
}

/// `POST /admin/upstream/trial` — **いま選んでいる上流を、短く試し始める**（ADR-0074 §決定1・4・7）。
///
/// | 応答 | いつ |
/// |---|---|
/// | 202 | 始めた（応答は始めた直後の記録） |
/// | 409 `upstream_trial_in_progress` | ほかの試験が走っている（か、止めた試験がまだ落ち切っていない） |
/// | 409 `upstream_trial_reply_in_progress` | 会話の返答を作っている |
/// | 409 `upstream_trial_switch_in_progress` | 上流を差し替えている |
/// | 409 `upstream_trial_background_busy` | 裏方（記憶の抽出など）が走っている |
/// | 409 `upstream_trial_body_unavailable` | 本文の面が答えられる状態ではない |
/// | 409 `upstream_trial_shutting_down` | サーバの終了処理に入った |
///
/// **列に並べない**（§決定4）。**409 のときは上流に1つも送らない。**
///
/// **試験に要るもの（面の写し・モデル名・予算・窓）は、順番の決まりの錠の中で読む**（`gate::TrialGate::try_start`）。
/// 錠の外で読むと、読んだ後に済んだ差し替えの、前の上流で試すことになる（差し替えは錠を取って印を立ててから触る）。
#[utoipa::path(
    post,
    path = "/admin/upstream/trial",
    summary = "Start a short check of the selected upstream inference servers",
    tag = "upstream",
    responses(
        (status = 202, body = TrialReport),
        (status = "default", body = ErrorBody),
    ),
)]
pub(super) async fn start_trial(
    State(state): State<AppState>,
) -> Result<(StatusCode, Json<TrialReport>), ApiError> {
    let character = script::character().map_err(|err| {
        tracing::error!(error = %err, field = err.field, "試験の人物を組み立てられませんでした");
        ApiError::internal()
    })?;
    state
        .trial()
        .try_start(
            || prepare(&state, character),
            |id, prepared| TrialRecord::new(id, prepared.facts.clone(), prepared.sub_answers),
            |prepared, started| tokio::spawn(run::run(prepared.setup, started)).abort_handle(),
        )
        .map_err(|refusal| {
            tracing::info!(refusal = ?refusal, "上流の短い試験を断りました");
            refusal_error(refusal)
        })?;
    tracing::info!("上流の短い試験を始めました");
    Ok((StatusCode::ACCEPTED, Json(report_now(&state))))
}

/// `GET /admin/upstream/trial` — **途中経過か、最後の結果**（ADR-0074 §決定5・6）。まだ無ければ `trial: null`。
#[utoipa::path(
    get,
    path = "/admin/upstream/trial",
    summary = "Report the running or last short check of the upstream",
    tag = "upstream",
    responses(
        (status = 200, body = TrialReport),
        (status = "default", body = ErrorBody),
    ),
)]
pub(super) async fn get_trial(State(state): State<AppState>) -> Json<TrialReport> {
    Json(report_now(&state))
}

/// `DELETE /admin/upstream/trial` — **走っている試験を止める**（ADR-0074 §決定5）。
///
/// **止まったことを待ってから返す。** 走っていなければ何もせずに 200（成功扱い）。そこまでの結果は残る。
#[utoipa::path(
    delete,
    path = "/admin/upstream/trial",
    summary = "Stop the running short check of the upstream",
    tag = "upstream",
    responses(
        (status = 200, body = TrialReport),
        (status = "default", body = ErrorBody),
    ),
)]
pub(super) async fn stop_trial(State(state): State<AppState>) -> Json<TrialReport> {
    if let Some(stopped) = state.trial().stop_requested() {
        stopped.wait().await;
    }
    Json(report_now(&state))
}
