//! **試験の応答の形**（`GET` / `POST` / `DELETE /admin/upstream/trial` / ADR-0074 §決定5・6・7）。
//!
//! **宛先・鍵・パスは載せない。** モデル名は `super::super::upstream::shown_name` を通した綴り（記録が持つ）。
//! **作り物の会話への返答は載せる**（数字だけでは文章が壊れていることに気づけない / §決定6）。

use serde::Serialize;
use utoipa::ToSchema;
use utoipa::openapi::schema::Object;

use crate::llm::ReasoningEffort;

use super::super::openapi;
use super::record::{
    ArmRecord, ExtractionRun, ExtractionState, Stage, StopReason, TrialRecord, TrialState,
    TurnRecord, UntestedReason,
};
use super::suggest::{Finding, RoomBlock, Suggestions, suggest};

/// **応答の本体。** `trial` が `null` なら、この起動でまだ試していない（か、差し替えで捨てた）。
#[derive(Debug, Serialize, ToSchema)]
pub(in crate::server) struct TrialReport {
    #[schema(required = true)]
    trial: Option<TrialView>,
}

impl TrialReport {
    pub(super) fn of(record: Option<&TrialRecord>) -> Self {
        Self {
            trial: record.map(TrialView::of),
        }
    }
}

/// 1回の試験。
#[derive(Debug, Serialize, ToSchema)]
struct TrialView {
    #[schema(schema_with = state_schema)]
    state: &'static str,
    /// 止めた理由（止めていなければ `null`）。
    #[schema(schema_with = stopped_by_schema, required = true)]
    stopped_by: Option<&'static str>,
    /// いまの段（止めた試験は止めたときの段）。
    #[schema(schema_with = stage_schema)]
    stage: &'static str,
    /// 終わった数（会話の往復と抽出の回の和）。
    done: usize,
    /// 全部の数。
    total: usize,
    main: TrialMainView,
    sub: TrialSubView,
    /// 思考の量ごとの会話（始めた分だけ。`none` → `low` の順）。
    conversation: Vec<TrialArmView>,
    extraction: TrialExtractionView,
    /// 分かったこと（最後まで走った試験だけ。走っている・止めた試験は空）。
    findings: Vec<TrialFindingView>,
    /// 値の候補（最後まで走った試験だけ）。
    candidates: TrialCandidatesView,
}

/// 本文の面について、何で測ったか。
#[derive(Debug, Serialize, ToSchema)]
struct TrialMainView {
    model: String,
    /// 面に書いた思考の量（書いていなければ `null` —— 送る値は `none`）。
    #[schema(schema_with = nullable_effort_schema, required = true)]
    reasoning_effort: Option<&'static str>,
    /// 会話の段で送った返答の上限。
    response_tokens: u32,
    /// 本文の窓（分からなければ `null`）。
    #[schema(required = true)]
    context_tokens: Option<u32>,
}

/// 裏方の面について、何で測ったか。
#[derive(Debug, Serialize, ToSchema)]
struct TrialSubView {
    model: String,
    /// 抽出の段で送った応答の上限。
    response_tokens: u32,
}

/// 1つの思考の量で送った会話。
#[derive(Debug, Serialize, ToSchema)]
struct TrialArmView {
    #[schema(schema_with = effort_schema)]
    reasoning_effort: &'static str,
    turns: Vec<TrialTurnView>,
}

/// 会話の1往復。
#[derive(Debug, Serialize, ToSchema)]
struct TrialTurnView {
    /// 送った発言（作り物）。
    user: &'static str,
    /// 上流が返した本文そのもの。
    reply: String,
    /// 上流への依頼が失敗した。
    failed: bool,
    /// 依頼を組めなかった（本文の予算に収まらない）。上流には送っていない。
    over_budget: bool,
    empty: bool,
    cut: bool,
    leaked: bool,
    #[schema(required = true)]
    completion_tokens: Option<u32>,
    #[schema(required = true)]
    first_char_ms: Option<u64>,
    turn_ms: u64,
}

/// 抽出の段。
#[derive(Debug, Serialize, ToSchema)]
struct TrialExtractionView {
    #[schema(schema_with = extraction_state_schema)]
    state: &'static str,
    /// 最後まで試せなかった理由（`state` が `untested` のときだけ。ほかは `null`）。
    #[schema(schema_with = untested_because_schema, required = true)]
    untested_because: Option<&'static str>,
    runs: Vec<TrialRunView>,
}

/// 抽出の1回。
#[derive(Debug, Serialize, ToSchema)]
struct TrialRunView {
    /// どの往復か（1 から）。
    exchange: usize,
    /// 試した往復の利用者の発言（作り物）。
    user: &'static str,
    /// 上流が返した本文そのもの。
    reply: String,
    failed: bool,
    cut: bool,
    found: bool,
}

/// 分かったこと。
#[derive(Debug, Serialize, ToSchema)]
struct TrialFindingView {
    #[schema(schema_with = finding_kind_schema)]
    kind: &'static str,
    /// 利用者がそのまま読める文。
    message: String,
}

/// 値の候補（**書くのは利用者** / §決定3）。
#[derive(Debug, Serialize, ToSchema)]
struct TrialCandidatesView {
    #[schema(required = true)]
    response_tokens: Option<u32>,
    #[schema(schema_with = nullable_effort_schema, required = true)]
    reasoning_effort: Option<&'static str>,
}

/// **分かったことの種類の綴り**（表の順）。
const FINDING_KINDS: [&str; 10] = [
    "body_failed",
    "request_over_budget",
    "response_tokens",
    "reasoning_effort",
    "reasoning_effort_kept",
    "reply_trouble",
    "memory_at_risk",
    "memory_missed",
    "memory_untested",
    "nothing_found",
];

fn finding_kind(finding: &Finding) -> &'static str {
    match finding {
        Finding::BodyFailed => FINDING_KINDS[0],
        Finding::OverBudget { .. } => FINDING_KINDS[1],
        Finding::ResponseRoom { .. } => FINDING_KINDS[2],
        Finding::ReasoningEffort { .. } => FINDING_KINDS[3],
        Finding::EffortKept { .. } => FINDING_KINDS[4],
        Finding::BothEffortsTroubled => FINDING_KINDS[5],
        Finding::MemoryAtRisk { .. } => FINDING_KINDS[6],
        Finding::MemoryMissed { .. } => FINDING_KINDS[7],
        Finding::MemoryUntested { .. } => FINDING_KINDS[8],
        Finding::NothingFound => FINDING_KINDS[9],
    }
}

/// **3つの起き方**（空・切れ・漏れ）を、利用者が読む言葉で。
const TROUBLES: &str = "空の返答・途中で切れる・返答に思考が混ざる、のどれか";

/// **利用者がそのまま読む文**（日本語）。候補の値は `candidates` にも載る。
///
/// **内輪の言葉（面・段・漏れ）を使わない。** プロファイルの欄は、利用者が書く綴り（`main` / `sub` /
/// `response_tokens` / `sampling` の `reasoning_effort`）で言う。
fn finding_message(finding: &Finding, record: &TrialRecord) -> String {
    let current = record.facts.response_tokens;
    match finding {
        Finding::BodyFailed => "会話の返答を作る上流（main）への依頼が途中で失敗したので、会話の試験をそこでやめました。\
             上流が動いているかを確かめてから、もう一度試してください。"
            .to_owned(),
        Finding::OverBudget { turn } => format!(
            "{turn} 往復目の会話の依頼が、いまのコンテキスト長と返答の上限に収まらなかったので、会話の試験をそこでやめました。\
             上流には送っていないので、上流の不具合ではありません。"
        ),
        Finding::ResponseRoom {
            cut,
            candidate,
            blocked,
        } => {
            let seen = if *cut {
                format!("返答が、いまの返答の上限（{current} トークン）で途中で切れました。")
            } else {
                format!(
                    "生成したトークン数の最大の3倍が、いまの返答の上限（{current} トークン）を超えます。\
                     長い会話では途中で切れる見込みです。"
                )
            };
            let next = match (candidate, blocked) {
                (Some(candidate), _) => format!(
                    "上流プロファイルの main に \"response_tokens\": {candidate} と書くと、切れにくくなる見込みです。"
                ),
                (None, Some(RoomBlock::NoTokenCounts)) => {
                    "上流が生成したトークン数を返さないので、上限の候補は出せません。".to_owned()
                }
                (None, Some(RoomBlock::NoWindow)) => {
                    "上流がコンテキスト長を知らせていないので、上限の候補は出せません。".to_owned()
                }
                (None, Some(RoomBlock::OverHalfWindow)) => {
                    "候補にあたる値がコンテキスト長の半分を超えるので、上限の候補は出しません。\
                     コンテキスト長を広げるか、返答の短いモデルを選んでください。"
                        .to_owned()
                }
                (None, None) => {
                    "上流が数えたトークン数からは、いまより大きい上限の候補を決められませんでした。"
                        .to_owned()
                }
            };
            seen + &next
        }
        Finding::ReasoningEffort {
            troubled,
            candidate,
        } => format!(
            "思考の量が {} のとき、{TROUBLES}が起きました。{} では起きませんでした。\
             上流プロファイルの main の sampling に \"reasoning_effort\": \"{}\" と書くと、避けられる見込みです。",
            troubled.as_str(),
            candidate.as_str(),
            candidate.as_str()
        ),
        Finding::EffortKept { troubled, kept } => format!(
            "思考の量を {} にすると、{TROUBLES}が起きました。いまの {} では起きなかったので、いまの値のままがよい見込みです。",
            troubled.as_str(),
            kept.as_str()
        ),
        Finding::BothEffortsTroubled => "思考の量が none でも low でも、空の返答か、返答に思考が混ざることが起きました。\
             思考の量を替えても避けられない見込みです。会話の返答を読んで、別のモデルも試してみてください。"
            .to_owned(),
        Finding::MemoryAtRisk { cut, runs } => format!(
            "記憶の抽出が {runs} 回のうち {cut} 回、上限で途中で切れました。記憶が残りにくい見込みです。\
             上流プロファイルの sub に別のモデルを書くと、よくなるかもしれません。"
        ),
        Finding::MemoryMissed { missed, runs } => format!(
            "記憶の抽出の {runs} 回のうち {missed} 回は、上限で切れなかったのに、話した事実を拾えませんでした。\
             記憶が残りにくい見込みです。抽出の返答を読んで、上流プロファイルの sub に別のモデルを書くことも考えてください。"
        ),
        Finding::MemoryUntested { reason, tried } => untested_message(*reason, *tried),
        Finding::NothingFound => "この試験では問題は見つかりませんでした。\
             4往復だけの試験なので、長い会話でも問題が無いとは言えません。"
            .to_owned(),
    }
}

/// **記憶の抽出を最後まで試せなかった文**（始めから試せなかったのか、途中でやめたのかを分ける / §決定3）。
fn untested_message(reason: UntestedReason, tried: usize) -> String {
    match reason {
        UntestedReason::Unavailable => {
            "記憶の抽出をする上流（sub）が答えられる状態ではなかったので、\
             記憶の抽出は試しませんでした。"
                .to_owned()
        }
        UntestedReason::OverWindow if tried == 0 => {
            "記憶の抽出の依頼が、記憶の抽出をする上流（sub）の\
             コンテキスト長に収まらなかったので、記憶の抽出は試せませんでした。"
                .to_owned()
        }
        UntestedReason::OverWindow => format!(
            "記憶の抽出の依頼が、記憶の抽出をする上流（sub）のコンテキスト長に収まらなかったので、\
             {tried} 回試したところでやめました。それまでの結果は残っています。"
        ),
        UntestedReason::Failed if tried <= 1 => {
            "記憶の抽出をする上流（sub）への最初の依頼が失敗したので、\
             記憶の抽出の試験をそこでやめました。"
                .to_owned()
        }
        UntestedReason::Failed => format!(
            "記憶の抽出をする上流（sub）への {tried} 回目の依頼が失敗したので、記憶の抽出の試験をそこでやめました。\
             それまでの結果は残っています。"
        ),
    }
}

impl TrialView {
    fn of(record: &TrialRecord) -> Self {
        let suggestions = suggest(record);
        let (findings, candidates) = match &suggestions {
            Some(Suggestions {
                findings,
                response_tokens,
                reasoning_effort,
            }) => (
                findings
                    .iter()
                    .map(|finding| TrialFindingView {
                        kind: finding_kind(finding),
                        message: finding_message(finding, record),
                    })
                    .collect(),
                TrialCandidatesView {
                    response_tokens: *response_tokens,
                    reasoning_effort: reasoning_effort.map(ReasoningEffort::as_str),
                },
            ),
            None => (
                Vec::new(),
                TrialCandidatesView {
                    response_tokens: None,
                    reasoning_effort: None,
                },
            ),
        };
        Self {
            state: record.state.label(),
            stopped_by: match record.state {
                TrialState::Stopped(reason) => Some(reason.label()),
                TrialState::Running | TrialState::Finished => None,
            },
            stage: record.stage.label(),
            done: record.done(),
            total: TrialRecord::total(),
            main: TrialMainView {
                model: record.facts.main_model.clone(),
                reasoning_effort: record.facts.written_effort.map(ReasoningEffort::as_str),
                response_tokens: record.facts.response_tokens,
                context_tokens: record.facts.window,
            },
            sub: TrialSubView {
                model: record.facts.sub_model.clone(),
                response_tokens: record.facts.extraction_response_tokens,
            },
            conversation: record.arms.iter().map(TrialArmView::of).collect(),
            extraction: TrialExtractionView {
                state: record.extraction.label(),
                untested_because: record
                    .extraction
                    .untested_because()
                    .map(UntestedReason::label),
                runs: record.runs.iter().map(TrialRunView::of).collect(),
            },
            findings,
            candidates,
        }
    }
}

impl TrialArmView {
    fn of(arm: &ArmRecord) -> Self {
        Self {
            reasoning_effort: arm.effort.as_str(),
            turns: arm.turns.iter().map(TrialTurnView::of).collect(),
        }
    }
}

impl TrialTurnView {
    fn of(turn: &TurnRecord) -> Self {
        Self {
            user: turn.user,
            reply: turn.reply.clone(),
            failed: turn.failed,
            over_budget: turn.over_budget,
            empty: turn.empty,
            cut: turn.cut,
            leaked: turn.leaked,
            completion_tokens: turn.completion_tokens,
            first_char_ms: turn.first_char_ms,
            turn_ms: turn.turn_ms,
        }
    }
}

impl TrialRunView {
    fn of(run: &ExtractionRun) -> Self {
        Self {
            exchange: run.exchange,
            user: super::script::EXCHANGES
                .get(run.exchange.saturating_sub(1))
                .map_or("", |exchange| exchange.user),
            reply: run.reply.clone(),
            failed: run.failed,
            cut: run.cut,
            found: run.found,
        }
    }
}

fn state_schema() -> Object {
    openapi::closed_string(TrialState::LABELS)
}

fn stopped_by_schema() -> Object {
    openapi::nullable_closed_string(StopReason::ALL.map(StopReason::label))
}

fn stage_schema() -> Object {
    openapi::closed_string(Stage::ALL.map(Stage::label))
}

fn effort_schema() -> Object {
    openapi::closed_string(ReasoningEffort::ALL.map(ReasoningEffort::as_str))
}

fn nullable_effort_schema() -> Object {
    openapi::nullable_closed_string(ReasoningEffort::ALL.map(ReasoningEffort::as_str))
}

fn extraction_state_schema() -> Object {
    openapi::closed_string(ExtractionState::LABELS)
}

fn untested_because_schema() -> Object {
    openapi::nullable_closed_string(UntestedReason::ALL.map(UntestedReason::label))
}

fn finding_kind_schema() -> Object {
    openapi::closed_string(FINDING_KINDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **分かったことの種類の綴りは、表の順に重ならない**（関数の外の値で押さえる）。
    #[test]
    fn finding_kinds_are_spelled_apart() {
        let all = [
            Finding::BodyFailed,
            Finding::OverBudget { turn: 1 },
            Finding::ResponseRoom {
                cut: false,
                candidate: None,
                blocked: None,
            },
            Finding::ReasoningEffort {
                troubled: ReasoningEffort::Low,
                candidate: ReasoningEffort::Off,
            },
            Finding::EffortKept {
                troubled: ReasoningEffort::Low,
                kept: ReasoningEffort::Off,
            },
            Finding::BothEffortsTroubled,
            Finding::MemoryAtRisk { cut: 1, runs: 6 },
            Finding::MemoryMissed { missed: 1, runs: 6 },
            Finding::MemoryUntested {
                reason: UntestedReason::Failed,
                tried: 3,
            },
            Finding::NothingFound,
        ];
        let spelled: Vec<&str> = all.iter().map(finding_kind).collect();
        assert_eq!(
            spelled,
            vec![
                "body_failed",
                "request_over_budget",
                "response_tokens",
                "reasoning_effort",
                "reasoning_effort_kept",
                "reply_trouble",
                "memory_at_risk",
                "memory_missed",
                "memory_untested",
                "nothing_found"
            ]
        );
    }

    /// **試せなかった文は、事実に合う**（始めから・窓に収まらない・途中の失敗で、言うことが違う）。
    /// 始めから試せなかったのに「答えなかった」「途中で」と言わない。途中でやめたなら、残った結果があると言う。
    #[test]
    fn an_untested_message_says_what_actually_happened() {
        let unavailable = untested_message(UntestedReason::Unavailable, 0);
        assert!(
            unavailable.contains("答えられる状態ではなかった"),
            "{unavailable}"
        );
        assert!(!unavailable.contains("失敗"), "{unavailable}");
        let over_none = untested_message(UntestedReason::OverWindow, 0);
        assert!(over_none.contains("収まらなかった"), "{over_none}");
        assert!(!over_none.contains("残っています"), "{over_none}");
        let over_some = untested_message(UntestedReason::OverWindow, 2);
        assert!(over_some.contains("2 回試した"), "{over_some}");
        assert!(over_some.contains("残っています"), "{over_some}");
        let failed = untested_message(UntestedReason::Failed, 3);
        assert!(failed.contains("3 回目の依頼が失敗"), "{failed}");
        assert!(failed.contains("残っています"), "{failed}");
        let first = untested_message(UntestedReason::Failed, 1);
        assert!(first.contains("最初の依頼が失敗"), "{first}");
        assert!(!first.contains("残っています"), "{first}");
    }

    /// **利用者が読む文に内輪の言葉を使わない**（面・段・漏れ）。全部の種類の文を作って見る。
    #[test]
    fn finding_messages_avoid_internal_words() {
        let record = TrialRecord::new(
            1,
            super::super::record::TrialFacts {
                main_model: "main".to_owned(),
                sub_model: "sub".to_owned(),
                written_effort: None,
                response_tokens: 2048,
                window: Some(16_384),
                extraction_response_tokens: 320,
            },
            true,
        );
        let mut messages = Vec::new();
        for blocked in [
            None,
            Some(RoomBlock::NoTokenCounts),
            Some(RoomBlock::NoWindow),
            Some(RoomBlock::OverHalfWindow),
        ] {
            for cut in [false, true] {
                messages.push(finding_message(
                    &Finding::ResponseRoom {
                        cut,
                        candidate: blocked.map_or(Some(4096), |_| None),
                        blocked,
                    },
                    &record,
                ));
            }
        }
        for finding in [
            Finding::BodyFailed,
            Finding::OverBudget { turn: 2 },
            Finding::ReasoningEffort {
                troubled: ReasoningEffort::Low,
                candidate: ReasoningEffort::Off,
            },
            Finding::EffortKept {
                troubled: ReasoningEffort::Low,
                kept: ReasoningEffort::Off,
            },
            Finding::BothEffortsTroubled,
            Finding::MemoryAtRisk { cut: 1, runs: 6 },
            Finding::MemoryMissed { missed: 1, runs: 6 },
            Finding::NothingFound,
        ] {
            messages.push(finding_message(&finding, &record));
        }
        for reason in UntestedReason::ALL {
            for tried in [0, 1, 3] {
                messages.push(untested_message(reason, tried));
            }
        }
        for message in &messages {
            for word in ["面", "段", "漏れ"] {
                assert!(!message.contains(word), "「{word}」: {message}");
            }
        }
    }
}
