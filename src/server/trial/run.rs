//! **試験の本体**（ADR-0074 §決定2・5 / 作業単位 A-19a = marukei/personacore#110）。
//!
//! 頼んだ接続とは切り離したタスクで走る（`super::start_trial` が `tokio::spawn` する）。
//! **書く先は [`Recorder`] だけ**（DB にも上流の状態にも触らない / §決定4・6）。
//!
//! # 会話の段（本文の面）
//!
//! * 依頼は**本番の本文と同じ組み立て**: プロンプトは `prompt::build_prompt_quiet`（本番の本文がバイト数の計画で組むのと
//!   同じ関数・何も数えていない表）、予算は本文の面の予算（`AppState::budget`）、返答の上限はその余白、
//!   サンプラは本文の面のクライアントが載せる値（写しをそのまま使う）。温度は送らない（本番の本文と同じ）。
//! * 思考の量だけを `none` と `low` に替える（§決定2）。**終わりのトークンの調整は掛けない**（§決定2）。
//! * **`stream` で送り、最初の文字までの時間を測る。** 空の返答は引き直さない（§決定2）。
//! * 往復ごとに前の返答を履歴に積む。**履歴は本番と同じ関数が組む**ので、本文が空の往復（思考だけの回を含む）は、
//!   本番の履歴と同じく往復ごと載らない（`prompt` の `history_turns`）。
//! * **1回の依頼が失敗したら、その回を失敗として数え、会話の段を打ち切る**（本文の面が答えない / §決定2）。
//! * **依頼を組めなかった回**（作り物の会話が本文の予算に収まらない）は、失敗と分けて
//!   [`TurnRecord::over_budget`] に残し、会話の段を打ち切る（上流には送っていない / §決定3 の表）。
//!
//! # 抽出の段（裏方の面）
//!
//! * 依頼は**本番の抽出と同じ関数**（`super::super::extract::extraction_prompt` → `extraction_request`）、
//!   応答の上限も同じ（`EXTRACTION_RESPONSE_TOKENS`）、分解も同じ（`parse_extraction` と `response_completeness`）。
//!   既知の記憶は渡さない（作り物の会話には無い）。
//! * **1回でも失敗したら、その回を失敗として数え、抽出の段をそこで終える**（§決定2）。理由は
//!   [`UntestedReason::Failed`]。**依頼が裏方の窓に収まらなければ、その回は送らずに終える**（[`UntestedReason::OverWindow`]）。
//!   どちらも、それまでに試せた回の結果は残す。裏方の面が始めから答えないときは1回も送らない
//!   （[`UntestedReason::Unavailable`] —— 記録は始めたときからそれ / `TrialRecord::new`）。
//!
//! # ログ
//!
//! **件数と時間だけを残し、返答は残さない**（§決定6）。返答は記録にだけ入り、画面が読む。
//!
//! # panic しない
//!
//! 失敗は全部 [`TurnRecord::failed`] / [`ExtractionRun::failed`] に落ちる。

use std::sync::Arc;
use std::time::Instant;

use futures_util::StreamExt as _;

use crate::domain::{
    Character, Message, ReplyBody, Role, Subject, reply_body, strip_leaked_thinking,
};
use crate::llm::{ChatRequest, FinishReason, LlmClient, ReasoningEffort};
use crate::parse::extraction::parse_extraction;
use crate::prompt::{CountedParts, PromptInput, TokenBudget, build_prompt_quiet};

use super::super::extract::{
    character_message_of, extraction_prompt, extraction_request, response_completeness,
};
use super::gate::{Recorder, Started};
use super::record::{
    ARMS, ExtractionRun, ExtractionState, RUNS_PER_EXCHANGE, Stage, TrialRecord, TurnRecord,
    UntestedReason,
};
use super::script::{EXCHANGES, Exchange, UTTERANCES, history_message};

/// **試験に要るもの**（`super::start_trial` が `AppState` から1回だけ読む）。
pub(in crate::server) struct Setup {
    /// 本文の面の写し（本番の本文と同じ口 / `AppState::llm_for_turn`）。
    pub(in crate::server) main: Arc<dyn LlmClient>,
    /// 裏方の面の写し。**`None` は「裏方の面が答えられる状態ではない」**（抽出の段は試せなかった）。
    pub(in crate::server) sub: Option<Arc<dyn LlmClient>>,
    /// 本文の予算（返答の上限はその余白）。
    pub(in crate::server) budget: TokenBudget,
    /// 抽出の依頼の上限（`SubContext::prompt_limit`）。
    pub(in crate::server) extraction_limit: u32,
    /// 試験の人物（`super::script::character`）。
    pub(in crate::server) character: Character,
}

/// **試験を走らせる**（`super::start_trial` が spawn する future）。
pub(in crate::server) async fn run(setup: Setup, started: Started) {
    let Started { recorder, alive } = started;
    // **送り手はこの future が持つ**（落ちたら止まったことになる / `super::gate` の doc）。
    let _alive = alive;

    if !conversation(&setup, &recorder).await {
        return;
    }
    if !extraction(&setup, &recorder).await {
        return;
    }
    let mut summary = None;
    if !recorder.update(|record| {
        record.stage = Stage::Done;
        summary = Some(Summary::of(record));
    }) {
        return;
    }
    if let Some(summary) = summary {
        summary.log();
    }
    recorder.finish();
}

/// **会話の段。** 止められたら `false`。
async fn conversation(setup: &Setup, recorder: &Recorder) -> bool {
    for effort in ARMS {
        let mut history: Vec<Message> = Vec::new();
        for (at, user) in UTTERANCES.iter().copied().enumerate() {
            let turn = one_turn(setup, &history, user, effort).await;
            tracing::info!(
                reasoning_effort = effort.as_str(),
                turn = at + 1,
                failed = turn.failed,
                over_budget = turn.over_budget,
                empty = turn.empty,
                cut = turn.cut,
                leaked = turn.leaked,
                reply_chars = turn.reply.chars().count(),
                completion_tokens = ?turn.completion_tokens,
                first_char_ms = ?turn.first_char_ms,
                turn_ms = turn.turn_ms,
                "上流の短い試験: 会話の1往復を終えました"
            );
            let (failed, over_budget) = (turn.failed, turn.over_budget);
            history.push(history_message(Role::User, user));
            history.push(history_message(Role::Assistant, &turn.reply));
            if !recorder.update(|record| record.arm_mut(effort).turns.push(turn)) {
                return false;
            }
            if failed {
                // **本文の面が答えない** —— 残りの往復（もう一方の思考の量も）は送らない（§決定2）。
                tracing::warn!(
                    reasoning_effort = effort.as_str(),
                    turn = at + 1,
                    "上流の短い試験: 本文の上流が答えなかったので、会話の試験を打ち切ります"
                );
                return true;
            }
            if over_budget {
                // **依頼を組めなかった**（上流には送っていない）。履歴は伸びるだけで、もう一方の思考の量も同じ
                // 依頼を組む（思考の量はプロンプトに載らない）ので、残りは送らない。
                tracing::warn!(
                    reasoning_effort = effort.as_str(),
                    turn = at + 1,
                    "上流の短い試験: 会話の依頼が本文の予算に収まらないので、会話の試験を打ち切ります"
                );
                return true;
            }
        }
    }
    true
}

/// **会話の1往復**（本番の本文と同じ組み立て / モジュールの doc）。
async fn one_turn(
    setup: &Setup,
    history: &[Message],
    user: &'static str,
    effort: ReasoningEffort,
) -> TurnRecord {
    let mut turn = TurnRecord {
        user,
        reply: String::new(),
        failed: true,
        over_budget: false,
        empty: false,
        cut: false,
        leaked: false,
        completion_tokens: None,
        first_char_ms: None,
        turn_ms: 0,
    };
    let built = build_prompt_quiet(
        &PromptInput {
            character: &setup.character,
            stats: &[],
            attributes: &[],
            agreements: &[],
            memories: &[],
            history,
            history_turns_before: Some(0),
            user_message: user,
        },
        setup.budget,
        &CountedParts::default(),
    );
    let built = match built {
        Ok(built) => built,
        Err(err) => {
            // **上流のせいではない**（送っていない）。失敗とは分けて残す（§決定3 の表）。
            tracing::warn!(error = %err, "上流の短い試験: 本文の依頼を組めませんでした");
            turn.failed = false;
            turn.over_budget = true;
            return turn;
        }
    };
    let request = ChatRequest {
        messages: built.messages,
        // **本番の本文と同じく送らない**（ADR-0074 §背景 —— 上流の既定）。
        temperature: None,
        max_tokens: Some(setup.budget.response_tokens()),
        reasoning_effort: Some(effort),
        // **終わりのトークンの調整は掛けない**（§決定2）。
        end_token_bias: None,
    };

    let started = Instant::now();
    let elapsed_ms = || u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut chunks = match setup.main.stream(&request).await {
        Ok(chunks) => chunks,
        Err(err) => {
            tracing::warn!(error = %err, "上流の短い試験: 本文の上流へ送れませんでした");
            turn.turn_ms = elapsed_ms();
            return turn;
        }
    };
    let mut finish = None;
    let mut broken = false;
    while let Some(chunk) = chunks.next().await {
        match chunk {
            Ok(chunk) => {
                if turn.first_char_ms.is_none() && !chunk.delta.is_empty() {
                    turn.first_char_ms = Some(elapsed_ms());
                }
                turn.reply.push_str(&chunk.delta);
                if chunk.finish_reason.is_some() {
                    finish = chunk.finish_reason;
                }
                if let Some(usage) = chunk.usage {
                    turn.completion_tokens = usage.completion_tokens;
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "上流の短い試験: 本文の上流の応答が途中で壊れました");
                broken = true;
                break;
            }
        }
    }
    turn.turn_ms = elapsed_ms();
    turn.failed = broken;
    observe(&mut turn, finish);
    turn
}

/// **空・切れ・漏れ**（§決定2 の「見るもの」）。判定は本番の部品（`domain::reply_body` / `strip_leaked_thinking`）。
fn observe(turn: &mut TurnRecord, finish: Option<FinishReason>) {
    turn.empty = matches!(reply_body(&turn.reply), ReplyBody::Blank { .. });
    turn.cut = finish == Some(FinishReason::Length);
    let stripped = strip_leaked_thinking(&turn.reply);
    turn.leaked = stripped.blocks > 0 || stripped.unclosed;
}

/// **抽出の段。** 止められたら `false`。
async fn extraction(setup: &Setup, recorder: &Recorder) -> bool {
    let Some(sub) = setup.sub.as_deref() else {
        // **試せなかった**（記録は始めたときから `Untested` / `TrialRecord::new`）。
        tracing::info!(
            "上流の短い試験: 裏方の上流が答えられる状態ではないので、記憶の抽出は試しません"
        );
        return true;
    };
    if !recorder.update(|record| {
        record.stage = Stage::Extraction;
        record.extraction = ExtractionState::Running;
    }) {
        return false;
    }
    for (at, exchange) in EXCHANGES.iter().enumerate() {
        for _ in 0..RUNS_PER_EXCHANGE {
            let Some(run) = one_extraction(sub, setup, exchange, at + 1).await else {
                // **窓に収まらない**（送っていない）。それまでに試せた回は残す。
                tracing::warn!(
                    exchange = at + 1,
                    "上流の短い試験: 抽出の依頼が裏方の窓に収まらないので、記憶の抽出の試験を打ち切ります"
                );
                return recorder.update(|record| {
                    record.extraction = ExtractionState::Untested(UntestedReason::OverWindow);
                });
            };
            tracing::info!(
                exchange = run.exchange,
                failed = run.failed,
                cut = run.cut,
                found = run.found,
                reply_chars = run.reply.chars().count(),
                "上流の短い試験: 記憶の抽出を1回終えました"
            );
            let failed = run.failed;
            if !recorder.update(|record| {
                record.runs.push(run);
                if failed {
                    record.extraction = ExtractionState::Untested(UntestedReason::Failed);
                }
            }) {
                return false;
            }
            if failed {
                tracing::warn!(
                    "上流の短い試験: 裏方の上流が答えなかったので、記憶の抽出の試験を打ち切ります"
                );
                return true;
            }
        }
    }
    recorder.update(|record| record.extraction = ExtractionState::Tested)
}

/// **抽出の1回**（本番の抽出と同じ関数 / モジュールの doc）。**依頼が裏方の窓に収まらなければ `None`**（送っていない）。
async fn one_extraction(
    sub: &dyn LlmClient,
    setup: &Setup,
    exchange: &Exchange,
    number: usize,
) -> Option<ExtractionRun> {
    let mut run = ExtractionRun {
        exchange: number,
        reply: String::new(),
        failed: true,
        cut: false,
        found: false,
    };
    let prompt = extraction_prompt(
        &setup.character.display_name,
        exchange.user,
        &character_message_of(exchange.reply),
        &[],
        setup.extraction_limit,
    );
    let request = match extraction_request(prompt.into_messages(), setup.extraction_limit) {
        Ok(request) => request,
        Err(tokens) => {
            tracing::warn!(tokens, "上流の短い試験: 抽出の依頼が裏方の窓に収まりません");
            return None;
        }
    };
    match sub.complete(&request).await {
        Ok(completion) => {
            let extracted = parse_extraction(
                &completion.content,
                response_completeness(completion.finish_reason),
            );
            run.found = extracted.memories().iter().any(|memory| {
                memory.subject == Subject::User && memory.content.as_str().contains(exchange.fact)
            });
            run.cut = completion.finish_reason == Some(FinishReason::Length);
            run.failed = false;
            run.reply = completion.content;
        }
        Err(err) => {
            tracing::warn!(error = %err, "上流の短い試験: 裏方の上流へ送れませんでした");
        }
    }
    Some(run)
}

/// **終わったときにログへ残す数**（返答は残さない）。
struct Summary {
    turns: usize,
    failed: usize,
    empty: usize,
    cut: usize,
    leaked: usize,
    runs: usize,
    runs_cut: usize,
    runs_found: usize,
}

impl Summary {
    fn of(record: &TrialRecord) -> Self {
        let turns = || record.arms.iter().flat_map(|arm| arm.turns.iter());
        Self {
            turns: turns().count(),
            failed: turns().filter(|turn| turn.failed).count(),
            empty: turns().filter(|turn| turn.empty).count(),
            cut: turns().filter(|turn| turn.cut).count(),
            leaked: turns().filter(|turn| turn.leaked).count(),
            runs: record.runs.len(),
            runs_cut: record.runs.iter().filter(|run| run.cut).count(),
            runs_found: record.runs.iter().filter(|run| run.found).count(),
        }
    }

    fn log(&self) {
        tracing::info!(
            turns = self.turns,
            failed = self.failed,
            empty = self.empty,
            cut = self.cut,
            leaked = self.leaked,
            extraction_runs = self.runs,
            extraction_cut = self.runs_cut,
            extraction_found = self.runs_found,
            "上流の短い試験を終えました"
        );
    }
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::super::gate::TrialGate;
    use super::super::record::{TrialFacts, TrialState};
    use super::super::script;
    use super::*;
    use crate::llm::{ChatChunk, ChatStream, Completion, LlmError, LlmFuture, TokenUsage};

    /// **返答の綴り**（会話と抽出）。ログに出たら赤。
    const BODY_REPLY: &str = "「囮の返答・灯台の見える席へどうぞ」";
    const SUB_REPLY: &str = "- 利用者: 囮の記憶・パン屋で働く";

    /// 本文の面: 中継で答え、`fail_from` 回目（1 から）からは失敗する。
    struct Main {
        calls: std::sync::Mutex<usize>,
        fail_from: Option<usize>,
    }

    impl LlmClient for Main {
        fn pinned(&self) -> Option<Arc<dyn LlmClient>> {
            None
        }

        fn complete<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, Completion> {
            Box::pin(async { Err(LlmError::MissingContent) })
        }

        fn stream<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, ChatStream> {
            Box::pin(async move {
                let call = {
                    let mut calls = self
                        .calls
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    *calls += 1;
                    *calls
                };
                if self.fail_from.is_some_and(|from| call >= from) {
                    return Err(LlmError::MissingContent);
                }
                Ok(Box::pin(stream::iter(vec![
                    Ok(ChatChunk {
                        delta: BODY_REPLY.to_owned(),
                        finish_reason: None,
                        usage: None,
                    }),
                    Ok(ChatChunk {
                        delta: String::new(),
                        finish_reason: Some(FinishReason::Stop),
                        usage: Some(TokenUsage {
                            prompt_tokens: 10,
                            completion_tokens: Some(30),
                        }),
                    }),
                ])) as ChatStream)
            })
        }
    }

    /// 裏方の面: 非中継で答え、`fail_from` 回目（1 から）からは失敗する。
    struct Sub {
        calls: std::sync::atomic::AtomicUsize,
        fail_from: Option<usize>,
    }

    impl Sub {
        const fn failing_from(fail_from: Option<usize>) -> Self {
            Self {
                calls: std::sync::atomic::AtomicUsize::new(0),
                fail_from,
            }
        }
    }

    impl LlmClient for Sub {
        fn pinned(&self) -> Option<Arc<dyn LlmClient>> {
            None
        }

        fn complete<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, Completion> {
            Box::pin(async move {
                let call = self
                    .calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    .saturating_add(1);
                if self.fail_from.is_some_and(|from| call >= from) {
                    return Err(LlmError::MissingContent);
                }
                Ok(Completion {
                    content: SUB_REPLY.to_owned(),
                    finish_reason: Some(FinishReason::Stop),
                    usage: None,
                })
            })
        }

        fn stream<'a>(&'a self, _request: &'a ChatRequest) -> LlmFuture<'a, ChatStream> {
            Box::pin(async { Err(LlmError::MissingContent) })
        }
    }

    fn facts() -> TrialFacts {
        TrialFacts {
            main_model: "main".to_owned(),
            sub_model: "sub".to_owned(),
            written_effort: None,
            response_tokens: 1024,
            window: None,
            extraction_response_tokens: 320,
        }
    }

    /// 答える本文の面（`fail_from` 回目から失敗する）。
    fn main_failing_from(fail_from: Option<usize>) -> Main {
        Main {
            calls: std::sync::Mutex::new(0),
            fail_from,
        }
    }

    /// 普段の試験に要るもの（本文の予算は既定・抽出の上限は 4096・裏方は答える）。
    fn setup_with(main: Main) -> Setup {
        Setup {
            main: Arc::new(main),
            sub: Some(Arc::new(Sub::failing_from(None))),
            budget: TokenBudget::default(),
            extraction_limit: 4096,
            character: script::character().expect("試験の人物"),
        }
    }

    /// **試験を1回、最後まで（か打ち切りまで）走らせ、記録を返す。**
    async fn run_once(main: Main) -> TrialRecord {
        run_setup(setup_with(main)).await
    }

    /// [`run_once`] の、要るものを替えた形。
    async fn run_setup(setup: Setup) -> TrialRecord {
        let gate = Arc::new(TrialGate::default());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sub_answers = setup.sub.is_some();
        gate.try_start(
            || Ok(()),
            |id, ()| TrialRecord::new(id, facts(), sub_answers),
            move |(), started| {
                let _ = tx.send(started);
                // **走らせるのはこのテスト**（下の `run`）。ここでは止める口だけ作る。
                tokio::spawn(std::future::pending::<()>()).abort_handle()
            },
        )
        .expect("始められること");
        let started = rx.await.expect("渡す物を受け取れること");
        run(setup, started).await;
        let record = gate.snapshot().expect("記録が残ること");
        gate.shutdown().await;
        record
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("ランタイムを作れること")
    }

    /// **ログに返答の本文が出ない**（ADR-0074 §決定6 —— 数だけを残す）。**対照**: 往復と抽出の行は出ている。
    #[test]
    fn the_log_carries_counts_but_never_a_reply() {
        let rt = runtime();
        let mut record = None;
        let output = crate::testlog::captured_under_default_filter(|| {
            record = Some(rt.block_on(run_once(Main {
                calls: std::sync::Mutex::new(0),
                fail_from: None,
            })));
        });
        let record = record.expect("記録");
        assert_eq!(record.state, TrialState::Finished);
        assert_eq!(record.done(), TrialRecord::total());
        assert_eq!(
            record.arms[0].turns[0].reply, BODY_REPLY,
            "前提: 返答は記録に入る"
        );
        assert_eq!(record.runs[0].reply, SUB_REPLY);
        assert_eq!(
            output.matches("会話の1往復を終えました").count(),
            8,
            "{output}"
        );
        assert_eq!(output.matches("記憶の抽出を1回終えました").count(), 6);
        assert!(output.contains("上流の短い試験を終えました"));
        for reply in [BODY_REPLY, SUB_REPLY, "囮の", "灯台"] {
            assert!(
                !output.contains(reply),
                "ログに返答が出た（{reply}）: {output}"
            );
        }
    }

    /// **本文の面が答えなくなったら、その回を失敗として数え、会話の段を打ち切る**（panic しない）。抽出の段は続ける。
    #[test]
    fn a_body_failure_ends_the_conversation_stage_and_moves_on() {
        let rt = runtime();
        let record = rt.block_on(run_once(Main {
            calls: std::sync::Mutex::new(0),
            fail_from: Some(3),
        }));
        assert_eq!(record.state, TrialState::Finished);
        assert_eq!(record.arms.len(), 1, "打ち切った後に low を送った");
        let failed: Vec<bool> = record.arms[0]
            .turns
            .iter()
            .map(|turn| turn.failed)
            .collect();
        assert_eq!(failed, vec![false, false, true]);
        assert!(
            record.arms[0].turns.iter().all(|turn| !turn.over_budget),
            "上流の失敗を、組めなかった回と取り違えた"
        );
        assert_eq!(record.runs.len(), 6, "抽出の段は続ける");
    }

    /// **本文の依頼を組めなかった回は、上流の失敗とは分けて残す**（ADR-0074 §決定3 の表 —— 上流のせいとは言わない）。
    ///
    /// 本文の予算を、作り物の人物と最初の発言すら入らない大きさにする。**上流には1つも送らない。**
    /// 会話の段はそこで打ち切り、抽出の段へ進む。
    #[test]
    fn a_request_over_the_body_budget_is_not_an_upstream_failure() {
        let rt = runtime();
        let main = Arc::new(main_failing_from(None));
        let mut setup = setup_with(main_failing_from(None));
        setup.main = Arc::clone(&main) as Arc<dyn LlmClient>;
        setup.budget = TokenBudget::new(64, 16).expect("小さい予算");
        let record = rt.block_on(run_setup(setup));
        assert_eq!(record.state, TrialState::Finished);
        assert_eq!(record.arms.len(), 1, "打ち切った後に low を組んだ");
        let turns: Vec<(bool, bool)> = record.arms[0]
            .turns
            .iter()
            .map(|turn| (turn.failed, turn.over_budget))
            .collect();
        assert_eq!(turns, vec![(false, true)]);
        assert_eq!(
            *main
                .calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            0,
            "組めなかった依頼を上流へ送った"
        );
        assert_eq!(record.runs.len(), 6, "抽出の段は続ける");
    }

    /// **抽出の段を最後まで試せなかった理由を分ける**（§決定3 の表 —— 始めから・窓に収まらない・途中の失敗）。
    /// 途中まで試せた回の結果は残す。
    #[test]
    fn an_untested_extraction_says_why_and_keeps_what_was_tried() {
        let rt = runtime();

        // 途中の失敗: 3回目で答えなくなる。2回分は残り、失敗した回も残る（送った）。
        let mut failing = setup_with(main_failing_from(None));
        failing.sub = Some(Arc::new(Sub::failing_from(Some(3))));
        let record = rt.block_on(run_setup(failing));
        assert_eq!(
            record.extraction,
            ExtractionState::Untested(UntestedReason::Failed)
        );
        let runs: Vec<(bool, bool)> = record
            .runs
            .iter()
            .map(|run| (run.failed, run.found))
            .collect();
        assert_eq!(runs, vec![(false, true), (false, true), (true, false)]);

        // 窓に収まらない: 1回も送らない（送っていない回は残さない）。
        let mut tiny = setup_with(main_failing_from(None));
        let sub = Arc::new(Sub::failing_from(None));
        tiny.sub = Some(Arc::clone(&sub) as Arc<dyn LlmClient>);
        tiny.extraction_limit = 8;
        let record = rt.block_on(run_setup(tiny));
        assert_eq!(
            record.extraction,
            ExtractionState::Untested(UntestedReason::OverWindow)
        );
        assert!(record.runs.is_empty(), "{:?}", record.runs);
        assert_eq!(sub.calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        // 始めから答えない: 1回も送らない。
        let mut absent = setup_with(main_failing_from(None));
        absent.sub = None;
        let record = rt.block_on(run_setup(absent));
        assert_eq!(
            record.extraction,
            ExtractionState::Untested(UntestedReason::Unavailable)
        );
        assert!(record.runs.is_empty());
        assert_eq!(record.state, TrialState::Finished);
    }
}
