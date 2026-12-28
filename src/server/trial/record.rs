//! **試験の途中経過と結果**（ADR-0074 §決定5・6 / 作業単位 A-19a = marukei/personacore#110）。
//!
//! **プロセスの中にだけ持つ**（DB に書かない / §決定6）。書くのは試験のタスク（`super::run`）だけで、
//! 書く口は `super::gate::Recorder`（止められた試験は書けない）。読むのは `GET` / `POST` / `DELETE` の応答
//! （`super::view`）と、候補の関数（`super::suggest`）。

use crate::llm::ReasoningEffort;

/// **会話の段で比べる思考の量**（§決定2 —— 面に書ける2つだけ。選んだ値が何であっても2つとも測る）。
pub(super) const ARMS: [ReasoningEffort; 2] = [ReasoningEffort::Off, ReasoningEffort::Low];

/// **1つの思考の量で送る発言の数**（§決定2）。
pub(super) const TURNS_PER_ARM: usize = 4;

/// **抽出の段の、1つの往復を試す回数**（§決定2 —— 決まった3つの往復から2回ずつ）。
pub(super) const RUNS_PER_EXCHANGE: usize = 2;

/// 試験がいまどうなっているか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TrialState {
    /// 走っている。
    Running,
    /// 最後まで走った（失敗した回があっても、段を打ち切って終わったものもここ）。
    Finished,
    /// 止めた（そこまでの結果は残る / §決定5）。
    Stopped(StopReason),
}

impl TrialState {
    /// **全部の綴り**（仕様書の `enum` / `super::view`）。
    pub(super) const LABELS: [&'static str; 3] = ["running", "finished", "stopped"];

    /// 線の綴り。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Stopped(_) => "stopped",
        }
    }
}

/// **止めた理由**（§決定4・5 —— 止めたことと理由は結果に残す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopReason {
    /// 会話の発言が届いた（会話を優先する / §決定4）。
    Reply,
    /// 上流の差し替えが、面に触り始めた（§決定4。差し替えが済んだら結果ごと捨てる / §決定6）。
    Switch,
    /// 利用者が止めた（`DELETE /admin/upstream/trial` / §決定5）。
    Requested,
    /// サーバが止まった。
    Shutdown,
    /// **試験のタスクが、終わりを書かないまま終わった**（起こらないはずの経路。panic しない作りだが、
    /// 起きたときに「走っている」を言い続けないために在る）。
    Interrupted,
}

impl StopReason {
    /// **全部の値**（仕様書の `enum` は [`Self::label`] をこれに通して作る）。
    pub(super) const ALL: [Self; 5] = [
        Self::Reply,
        Self::Switch,
        Self::Requested,
        Self::Shutdown,
        Self::Interrupted,
    ];

    /// 線の綴り。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::Switch => "switch",
            Self::Requested => "requested",
            Self::Shutdown => "shutdown",
            Self::Interrupted => "interrupted",
        }
    }
}

/// **いまの段**（§決定5 —— 画面に、いまの段と終わった数を出す）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// 会話の段（本文の面）。
    Conversation,
    /// 抽出の段（裏方の面）。
    ///
    /// **綴りは `extraction`。** 記憶の表の名前と同じ1語を文字列に書くと、`store` の走査
    /// （表の名前を `src` の文字列リテラルから拾う）に当たる。
    Extraction,
    /// 全部の段を終えた（止めた試験は、止めたときの段のまま）。
    Done,
}

impl Stage {
    /// **全部の値。**
    pub(super) const ALL: [Self; 3] = [Self::Conversation, Self::Extraction, Self::Done];

    /// 線の綴り。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Extraction => "extraction",
            Self::Done => "done",
        }
    }
}

/// **何で測ったか**（§決定6 —— どの面の、どのモデル名と思考の量で測ったかを付ける / ADR-0033）。
///
/// **宛先・鍵・パスは持たない**（モデル名は `super::super::upstream::shown_name` を通した綴り）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrialFacts {
    /// 本文の面のモデル名（画面に出す綴り）。
    pub(super) main_model: String,
    /// 裏方の面のモデル名（画面に出す綴り）。
    pub(super) sub_model: String,
    /// **本文の面に書いた思考の量**（書いていなければ `None` —— 線は既定の `none`）。
    pub(super) written_effort: Option<ReasoningEffort>,
    /// **会話の段で送った返答の上限**（本文の予算の余白 —— 本番の本文と同じ値）。
    pub(super) response_tokens: u32,
    /// **本文の窓**（上流が申告したか、明示した値）。**分からなければ `None`**（落とし所の窓で組んでいる）。
    pub(super) window: Option<u32>,
    /// **抽出の段で送った応答の上限**（本番の抽出と同じ値）。
    pub(super) extraction_response_tokens: u32,
}

/// 会話の段の1往復。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TurnRecord {
    /// 送った発言（作り物 / `super::script`）。
    pub(super) user: &'static str,
    /// **上流が返した本文そのもの**（画面で読む / §決定6）。**ログには出さない。**
    pub(super) reply: String,
    /// **上流への依頼が失敗した**（開けなかった・途中で壊れた）。失敗した回の他の欄は、そこまでに読めた分。
    pub(super) failed: bool,
    /// **依頼を組めなかった**（作り物の会話が本文の予算に収まらない —— `PromptError::BudgetExhausted`）。
    /// **上流には送っていない**ので [`Self::failed`] とは分ける（上流のせいではない / ADR-0074 §決定3）。
    pub(super) over_budget: bool,
    /// 思考を剥がした後の本文が空（引き直さない / §決定2）。
    pub(super) empty: bool,
    /// 上限で切れた（`finish_reason` が `length`）。
    pub(super) cut: bool,
    /// 本文に思考が漏れた（既存の剥がす部品が何かを剥がした）。
    pub(super) leaked: bool,
    /// 上流が数えた生成トークン数（思考を含みうる）。**返さなければ `None`。**
    pub(super) completion_tokens: Option<u32>,
    /// 依頼を送ってから最初の文字が届くまで（ミリ秒）。**1文字も届かなければ `None`。**
    pub(super) first_char_ms: Option<u64>,
    /// 1往復にかかった時間（ミリ秒）。**目安。値の候補にも合否にも使わない**（§決定3 / ADR-0035）。
    pub(super) turn_ms: u64,
}

impl TurnRecord {
    /// **空・切れ・漏れのどれかを起こしたか**（§決定3 の表の2行目）。失敗した回・組めなかった回は数えない
    /// （別の分かったこと）。
    pub(super) const fn troubled(&self) -> bool {
        self.answered() && (self.empty || self.cut || self.leaked)
    }

    /// **上流が答えた回か**（送れて、失敗しなかった）。
    pub(super) const fn answered(&self) -> bool {
        !self.failed && !self.over_budget
    }
}

/// 1つの思考の量で送った会話。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ArmRecord {
    /// 送った思考の量。
    pub(super) effort: ReasoningEffort,
    /// 終わった往復（送った順）。
    pub(super) turns: Vec<TurnRecord>,
}

impl ArmRecord {
    /// **全部の往復を、失敗せずに終えたか**（比べる材料が揃ったか）。
    pub(super) fn complete(&self) -> bool {
        self.turns.len() == TURNS_PER_ARM && self.turns.iter().all(TurnRecord::answered)
    }

    /// **空・切れ・漏れを起こした往復が1つでもあるか。**
    pub(super) fn troubled(&self) -> bool {
        self.turns.iter().any(TurnRecord::troubled)
    }
}

/// 抽出の段の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtractionState {
    /// まだ始めていない（会話の段の最中か、その前に止めた）。
    Pending,
    /// 走っている。
    Running,
    /// 試した（全部の回を送った）。
    Tested,
    /// **最後まで試せなかった**（§決定1・§決定3 の表の「記憶の段を最後まで試せなかった」）。
    /// 会話の段の結果も、それまでに試せた抽出の回の結果も残る。
    Untested(UntestedReason),
}

/// **抽出の段を最後まで試せなかった理由**（始めから試せなかったのか、途中でやめたのかを分ける / §決定3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UntestedReason {
    /// 始めたときに、裏方の面が答えられる状態ではなかった（1回も送っていない / §決定1）。
    Unavailable,
    /// 抽出の依頼が、裏方の窓に収まらなかった（その回は送っていない）。
    OverWindow,
    /// 裏方の上流への依頼が失敗した（§決定2 —— そこで記憶の段を終える）。
    Failed,
}

impl UntestedReason {
    /// **全部の値。**
    pub(super) const ALL: [Self; 3] = [Self::Unavailable, Self::OverWindow, Self::Failed];

    /// 線の綴り。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::OverWindow => "over_window",
            Self::Failed => "failed",
        }
    }
}

impl ExtractionState {
    /// **全部の綴り**（`Untested` は理由によらず1つ。理由は別の欄 / `super::view`）。
    pub(super) const LABELS: [&'static str; 4] = ["pending", "running", "tested", "untested"];

    /// 線の綴り。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Tested => "tested",
            Self::Untested(_) => "untested",
        }
    }

    /// 最後まで試せなかった理由（試せなかったのでなければ `None`）。
    pub(super) const fn untested_because(self) -> Option<UntestedReason> {
        match self {
            Self::Untested(reason) => Some(reason),
            Self::Pending | Self::Running | Self::Tested => None,
        }
    }
}

/// 抽出の段の1回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExtractionRun {
    /// どの往復か（1 から）。
    pub(super) exchange: usize,
    /// **上流が返した本文そのもの**（画面で読む）。**ログには出さない。**
    pub(super) reply: String,
    /// 上流への依頼が失敗した。
    pub(super) failed: bool,
    /// 上限で切れた（`finish_reason` が `length`）。
    pub(super) cut: bool,
    /// **話した事実を拾えたか**（本番のパーサで分解し、利用者の記憶にその往復の語が入ったか）。
    pub(super) found: bool,
}

impl ExtractionRun {
    /// **上限で切れずに答えたのに、話した事実を拾えなかった回か**（§決定3 の表の「拾えなかった抽出」。
    /// 切れた回は「記憶が残りにくい見込み」の側で言うので、ここでは数えない）。
    pub(super) const fn missed(&self) -> bool {
        !self.failed && !self.cut && !self.found
    }
}

/// **1回の試験の全部**（最後の1回だけをプロセスの中に持つ / §決定6）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::server) struct TrialRecord {
    /// 試験の番号（プロセスの中で1つずつ進む）。**止めた試験のタスクが、次の試験の記録へ書かないための印。**
    pub(super) id: u64,
    pub(super) state: TrialState,
    pub(super) stage: Stage,
    pub(super) facts: TrialFacts,
    /// 思考の量ごとの会話（[`ARMS`] の順。始めた分だけ）。
    pub(super) arms: Vec<ArmRecord>,
    pub(super) extraction: ExtractionState,
    /// 抽出の段の回（送った順）。
    pub(super) runs: Vec<ExtractionRun>,
}

impl TrialRecord {
    /// 始めたばかりの記録。**裏方の面が答えないと分かっていれば、抽出の段は最初から「試せなかった」。**
    pub(super) const fn new(id: u64, facts: TrialFacts, sub_answers: bool) -> Self {
        Self {
            id,
            state: TrialState::Running,
            stage: Stage::Conversation,
            facts,
            arms: Vec::new(),
            extraction: if sub_answers {
                ExtractionState::Pending
            } else {
                ExtractionState::Untested(UntestedReason::Unavailable)
            },
            runs: Vec::new(),
        }
    }

    /// **終わった数**（§決定5）。会話の往復と抽出の回の和。
    pub(super) fn done(&self) -> usize {
        self.arms
            .iter()
            .map(|arm| arm.turns.len())
            .sum::<usize>()
            .saturating_add(self.runs.len())
    }

    /// **全部の数**（§決定5）。
    pub(super) const fn total() -> usize {
        ARMS.len() * TURNS_PER_ARM + super::script::EXCHANGES.len() * RUNS_PER_EXCHANGE
    }

    /// その思考の量の会話（無ければ足す）。
    pub(super) fn arm_mut(&mut self, effort: ReasoningEffort) -> &mut ArmRecord {
        let at = match self.arms.iter().position(|arm| arm.effort == effort) {
            Some(at) => at,
            None => {
                self.arms.push(ArmRecord {
                    effort,
                    turns: Vec::new(),
                });
                self.arms.len() - 1
            }
        };
        &mut self.arms[at]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **綴りの一覧に数え漏れが無い**（網羅の `match` —— ワイルドカードの腕を足さないこと）。
    #[test]
    fn every_value_is_listed_with_a_distinct_spelling() {
        let reason = |value: StopReason| match value {
            StopReason::Reply
            | StopReason::Switch
            | StopReason::Requested
            | StopReason::Shutdown
            | StopReason::Interrupted => StopReason::ALL.contains(&value),
        };
        for value in StopReason::ALL {
            assert!(reason(value));
        }
        let stage = |value: Stage| match value {
            Stage::Conversation | Stage::Extraction | Stage::Done => Stage::ALL.contains(&value),
        };
        for value in Stage::ALL {
            assert!(stage(value));
        }
        let extraction = |value: ExtractionState| match value {
            ExtractionState::Pending
            | ExtractionState::Running
            | ExtractionState::Tested
            | ExtractionState::Untested(_) => ExtractionState::LABELS.contains(&value.label()),
        };
        for value in [
            ExtractionState::Pending,
            ExtractionState::Running,
            ExtractionState::Tested,
            ExtractionState::Untested(UntestedReason::Failed),
        ] {
            assert!(extraction(value));
        }
        let reason = |value: UntestedReason| match value {
            UntestedReason::Unavailable | UntestedReason::OverWindow | UntestedReason::Failed => {
                UntestedReason::ALL.contains(&value)
            }
        };
        for value in UntestedReason::ALL {
            assert!(reason(value));
        }

        // **並べ替えてから重なりを除く**（`dedup` は隣り合う重なりしか除かない）。
        for labels in [
            StopReason::ALL.map(StopReason::label).to_vec(),
            UntestedReason::ALL.map(UntestedReason::label).to_vec(),
            ExtractionState::LABELS.to_vec(),
            Stage::ALL.map(Stage::label).to_vec(),
        ] {
            let mut spelled = labels.clone();
            spelled.sort_unstable();
            spelled.dedup();
            assert_eq!(spelled.len(), labels.len(), "綴りが重なる: {labels:?}");
        }
        assert_eq!(
            [
                TrialState::Running.label(),
                TrialState::Finished.label(),
                TrialState::Stopped(StopReason::Reply).label(),
            ],
            TrialState::LABELS
        );
    }

    /// **全部の数は 8 往復と 6 回**（§決定2。関数の外の値で押さえる）。
    #[test]
    fn the_total_is_eight_turns_and_six_extractions() {
        assert_eq!(TrialRecord::total(), 14);
    }
}
