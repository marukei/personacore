//! **分かったことと、値の候補**（ADR-0074 §決定3 / 作業単位 A-19a = marukei/personacore#110）。**純粋関数。**
//!
//! 結果の数と、測ったときの設定（返答の上限・窓・書いた思考の量）だけを読む。**候補は書かない**（画面が文字で示し、
//! 利用者がプロファイルの編集で書く）。**時間は読まない**（目安でしかない / ADR-0035）。
//!
//! # 表（§決定3）と、ここでの決め方
//!
//! | 分かったこと | 示すもの | ここでの決め方（[`Finding`]） |
//! |---|---|---|
//! | 上限で切れた、または生成トークンの最大の3倍が今の上限を超える | `response_tokens` の候補 | 下の「返答の上限」（`ResponseRoom`） |
//! | 思考なしと `low` の片方だけが、空・切れ・漏れを起こした | 起こさなかったほうの `reasoning_effort`。いま書いてある値がそれなら候補は出さず「いまの値のままがよい」 | **両方の思考の量を最後まで送れたときだけ**比べる（`ReasoningEffort` / `EffortKept`。書いていなければ `none` と比べる） |
//! | 思考なしと `low` の両方が、空か漏れを起こした | 起きたことだけ | `BothEffortsTroubled`。**起きたのが切れだけなら言わない**（1行目が上限として言う） |
//! | 記憶の抽出が1回でも上限で切れた | 「記憶が残りにくい見込み」 | `MemoryAtRisk`（分母は答えた回） |
//! | 上限では切れなかったが、話した事実を拾えなかった抽出がある | 何回のうち何回拾えなかったか | `MemoryMissed`（**切れた回は数えない** —— 上の行と同じ回を2重に言わない） |
//! | 本文の依頼を組めなかった（予算に収まらない） | 起きたことだけ。上流のせいとは言わない | `OverBudget` |
//! | 本文の上流への依頼が失敗した | 会話の段を途中でやめたこと | `BodyFailed` |
//! | 記憶の段を最後まで試せなかった | 始めから試せなかったのか、途中でやめたのか | `MemoryUntested`（理由は [`UntestedReason`]） |
//! | どれも起きなかった | 「この試験では問題は見つからなかった」 | 他の分かったことが1つも無い（`NothingFound`） |
//!
//! # 返答の上限
//!
//! * **見る会話は、利用者がこの後に使う思考の量のもの** —— 思考の量の候補を出したならその量、出さなければいま書いた量
//!   （書いていなければ `none`）。使わない量の会話の数で上限を勧めない（`low` だけが長く考えるモデルで、`none` のまま使う
//!   利用者に大きな上限を勧めることになる）。
//! * 候補 = 最大の3倍を 1024 の倍数へ切り上げる。**今の上限以下なら出さない**（下げる候補・同じ値は出さない）。
//! * **窓の半分を超える候補は出さない。窓が分からなければ出さない**（半分を超えないと言えない）。
//! * **上流がトークン数を返さなかった往復が1つでもあれば、候補は出さない**（最大が分からない / §守れないもの）。
//!   上限で切れたことは言う。
//! * 出せなかった理由は、分かったことに載せる（[`RoomBlock`]）。

use crate::llm::ReasoningEffort;

use super::record::{ArmRecord, ExtractionRun, TrialRecord, TrialState, UntestedReason};

/// **返答の上限の候補の倍率**（§決定3 —— 普段のモデルの2つの測定から取った目安。外れても影響は画面の候補に留まる）。
pub(super) const RESPONSE_MULTIPLIER: u64 = 3;

/// **候補を切り上げる単位**（§決定3）。
pub(super) const RESPONSE_STEP: u64 = 1024;

/// **返答の上限の候補を出せなかった理由。**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoomBlock {
    /// 上流が生成トークン数を返さなかった往復がある。
    NoTokenCounts,
    /// 上流が窓を申告していない（半分を超えないと言えない）。
    NoWindow,
    /// 候補が窓の半分を超える。
    OverHalfWindow,
}

/// **分かったこと**（§決定3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Finding {
    /// 本文の上流への依頼が失敗し、会話の段を途中でやめた。
    BodyFailed,
    /// **本文の依頼を組めなかった**（予算に収まらない）ので、会話の段を `turn` 往復目（1 から）でやめた。上流には送っていない。
    OverBudget { turn: usize },
    /// 返答の上限が足りない見込み（`cut` は上限で切れた往復があったか）。
    ResponseRoom {
        cut: bool,
        candidate: Option<u32>,
        blocked: Option<RoomBlock>,
    },
    /// 思考の量の片方だけが、空・切れ・漏れを起こした。いま書いてある値は `troubled` 側（`candidate` を勧める）。
    ReasoningEffort {
        troubled: ReasoningEffort,
        candidate: ReasoningEffort,
    },
    /// 思考の量の片方だけが、空・切れ・漏れを起こし、**いま書いてある値（`kept`）は起こさなかった側**
    /// （候補は出さず「いまの値のままがよい」 / 表の2行目の後半）。
    EffortKept {
        troubled: ReasoningEffort,
        kept: ReasoningEffort,
    },
    /// **両方の思考の量が**、空か漏れを起こした（思考の量を替えても避けられない見込み）。
    BothEffortsTroubled,
    /// 記憶の抽出が上限で切れた（答えた `runs` 回のうち `cut` 回）。
    MemoryAtRisk { cut: usize, runs: usize },
    /// 上限で切れずに答えたのに、話した事実を拾えなかった（答えた `runs` 回のうち `missed` 回）。
    MemoryMissed { missed: usize, runs: usize },
    /// 記憶の段を最後まで試せなかった（`tried` は、それまでに上流へ送った回の数）。
    MemoryUntested {
        reason: UntestedReason,
        tried: usize,
    },
    /// この試験では問題は見つからなかった。
    NothingFound,
}

/// **分かったことと候補。**
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Suggestions {
    pub(super) findings: Vec<Finding>,
    /// `response_tokens` の候補。
    pub(super) response_tokens: Option<u32>,
    /// `reasoning_effort` の候補。
    pub(super) reasoning_effort: Option<ReasoningEffort>,
}

/// **最後まで走った試験から、分かったことと候補を決める。** 走っている・止めた試験は `None`
/// （途中までの数で候補を出さない —— 止めた試験は、そこまでの結果だけを残す / §決定5）。
pub(super) fn suggest(record: &TrialRecord) -> Option<Suggestions> {
    if record.state != TrialState::Finished {
        return None;
    }
    let mut findings = Vec::new();
    let turns = || record.arms.iter().flat_map(|arm| arm.turns.iter());

    // 本文の上流への依頼が失敗した。
    if turns().any(|turn| turn.failed) {
        findings.push(Finding::BodyFailed);
    }
    // 本文の依頼を組めなかった（上流のせいではない）。何往復目か（思考の量ごとに数える）。
    if let Some(turn) = record.arms.iter().find_map(|arm| {
        arm.turns
            .iter()
            .position(|turn| turn.over_budget)
            .map(|at| at + 1)
    }) {
        findings.push(Finding::OverBudget { turn });
    }

    // 表の2行目（先に決める —— 返答の上限は、この後に使う思考の量の会話で決める）。
    let written = record.facts.written_effort.unwrap_or(ReasoningEffort::Off);
    let compared = compare_efforts(&record.arms);
    let (effort, kept) = match compared {
        Compared::One {
            troubled,
            candidate,
        } if candidate == written => (None, Some((troubled, candidate))),
        Compared::One {
            troubled,
            candidate,
        } => (Some((troubled, candidate)), None),
        Compared::Both | Compared::Neither => (None, None),
    };
    let used = effort.map_or(written, |(_, candidate)| candidate);

    // 表の1行目。
    let room = record
        .arms
        .iter()
        .find(|arm| arm.effort == used)
        .and_then(|arm| room_finding(arm, record));
    let response_tokens = match &room {
        Some(Finding::ResponseRoom { candidate, .. }) => *candidate,
        _ => None,
    };
    findings.extend(room);
    if let Some((troubled, candidate)) = effort {
        findings.push(Finding::ReasoningEffort {
            troubled,
            candidate,
        });
    }
    if let Some((troubled, kept)) = kept {
        findings.push(Finding::EffortKept { troubled, kept });
    }
    // **切れだけなら言わない**（表の1行目が上限として言う。思考の量の話ではない）。
    if compared == Compared::Both
        && turns().any(|turn| turn.answered() && (turn.empty || turn.leaked))
    {
        findings.push(Finding::BothEffortsTroubled);
    }

    // 記憶の抽出（分母は答えた回。失敗した回は数えない）。
    let answered: Vec<&ExtractionRun> = record.runs.iter().filter(|run| !run.failed).collect();
    let cut = answered.iter().filter(|run| run.cut).count();
    if cut > 0 {
        findings.push(Finding::MemoryAtRisk {
            cut,
            runs: answered.len(),
        });
    }
    // **切れた回は数えない**（上の行と同じ回を2重に言わない / `ExtractionRun::missed`）。
    let missed = answered.iter().filter(|run| run.missed()).count();
    if missed > 0 {
        findings.push(Finding::MemoryMissed {
            missed,
            runs: answered.len(),
        });
    }
    if let Some(reason) = record.extraction.untested_because() {
        findings.push(Finding::MemoryUntested {
            reason,
            tried: record.runs.len(),
        });
    }

    // 表の最後の行。
    if findings.is_empty() {
        findings.push(Finding::NothingFound);
    }
    Some(Suggestions {
        findings,
        response_tokens,
        reasoning_effort: effort.map(|(_, candidate)| candidate),
    })
}

/// **2つの思考の量を比べた結果**（表の2行目）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compared {
    /// 片方だけが困った。
    One {
        troubled: ReasoningEffort,
        candidate: ReasoningEffort,
    },
    /// 両方が困った。
    Both,
    /// どちらも困らなかったか、比べられない（片方を最後まで送れなかった）。
    Neither,
}

/// **表の2行目**: 両方の思考の量を最後まで送れたときだけ比べる。
fn compare_efforts(arms: &[ArmRecord]) -> Compared {
    let [first, second] = arms else {
        return Compared::Neither;
    };
    if !first.complete() || !second.complete() {
        return Compared::Neither;
    }
    match (first.troubled(), second.troubled()) {
        (true, false) => Compared::One {
            troubled: first.effort,
            candidate: second.effort,
        },
        (false, true) => Compared::One {
            troubled: second.effort,
            candidate: first.effort,
        },
        (true, true) => Compared::Both,
        (false, false) => Compared::Neither,
    }
}

/// **表の1行目**（モジュールの doc の「返答の上限」）。当たらなければ `None`。
fn room_finding(arm: &ArmRecord, record: &TrialRecord) -> Option<Finding> {
    // **上流が答えた回だけ**（失敗した回・組めなかった回は数を持たない —— 混ぜると「数が無い」になる）。
    let answered = || arm.turns.iter().filter(|turn| turn.answered());
    let cut = answered().any(|turn| turn.cut);
    // **1つでも数が無ければ、最大は分からない。**
    let max = answered()
        .map(|turn| turn.completion_tokens)
        .try_fold(0_u32, |max, tokens| tokens.map(|tokens| max.max(tokens)));
    let current = u64::from(record.facts.response_tokens);
    let over = max.is_some_and(|max| u64::from(max) * RESPONSE_MULTIPLIER > current);
    if !cut && !over {
        return None;
    }
    let (candidate, blocked) = match max {
        None => (None, Some(RoomBlock::NoTokenCounts)),
        Some(max) => {
            let wanted =
                (u64::from(max) * RESPONSE_MULTIPLIER).div_ceil(RESPONSE_STEP) * RESPONSE_STEP;
            if wanted <= current {
                // **下げる候補・同じ値は出さない。**
                (None, None)
            } else {
                match record.facts.window {
                    None => (None, Some(RoomBlock::NoWindow)),
                    Some(window) if wanted * 2 > u64::from(window) => {
                        (None, Some(RoomBlock::OverHalfWindow))
                    }
                    // **窓の半分以下なので u32 に収まる**（収まらない形は来ないが、来たら出さない）。
                    Some(_) => match u32::try_from(wanted) {
                        Ok(wanted) => (Some(wanted), None),
                        Err(_) => (None, Some(RoomBlock::OverHalfWindow)),
                    },
                }
            }
        }
    };
    Some(Finding::ResponseRoom {
        cut,
        candidate,
        blocked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::trial::record::{
        ARMS, ExtractionState, Stage, TURNS_PER_ARM, TrialFacts, TurnRecord,
    };

    /// 問題の無い1往復（生成トークン数は `tokens`）。
    fn turn(tokens: Option<u32>) -> TurnRecord {
        TurnRecord {
            user: "発言",
            reply: "「こんばんは」".to_owned(),
            failed: false,
            over_budget: false,
            empty: false,
            cut: false,
            leaked: false,
            completion_tokens: tokens,
            first_char_ms: Some(10),
            turn_ms: 20,
        }
    }

    fn arm(effort: ReasoningEffort, turns: Vec<TurnRecord>) -> ArmRecord {
        ArmRecord { effort, turns }
    }

    /// 4往復とも同じ生成トークン数の会話。
    fn even_arm(effort: ReasoningEffort, tokens: u32) -> ArmRecord {
        arm(effort, vec![turn(Some(tokens)); TURNS_PER_ARM])
    }

    fn run(cut: bool) -> ExtractionRun {
        ExtractionRun {
            exchange: 1,
            reply: "- 利用者: パン屋で働いている".to_owned(),
            failed: false,
            cut,
            found: true,
        }
    }

    /// **最後まで走った記録。** 返答の上限 2048・窓 16384・思考の量は書いていない（`none`）。
    fn finished(arms: Vec<ArmRecord>, runs: Vec<ExtractionRun>) -> TrialRecord {
        TrialRecord {
            id: 1,
            state: TrialState::Finished,
            stage: Stage::Done,
            facts: TrialFacts {
                main_model: "main".to_owned(),
                sub_model: "sub".to_owned(),
                written_effort: None,
                response_tokens: 2048,
                window: Some(16_384),
                extraction_response_tokens: 320,
            },
            arms,
            extraction: ExtractionState::Tested,
            runs,
        }
    }

    fn calm() -> TrialRecord {
        finished(
            vec![
                even_arm(ReasoningEffort::Off, 300),
                even_arm(ReasoningEffort::Low, 400),
            ],
            vec![run(false); 6],
        )
    }

    fn findings(record: &TrialRecord) -> Vec<Finding> {
        suggest(record)
            .expect("最後まで走った試験は候補を出すこと")
            .findings
    }

    /// **表の最後の行 —— どれも起きなければ「問題は見つからなかった」だけ。候補は出さない。**
    #[test]
    fn a_calm_trial_finds_nothing_and_suggests_nothing() {
        let suggestions = suggest(&calm()).expect("最後まで走った試験");
        assert_eq!(suggestions.findings, vec![Finding::NothingFound]);
        assert_eq!(suggestions.response_tokens, None);
        assert_eq!(suggestions.reasoning_effort, None);
    }

    /// **走っている・止めた試験には候補を出さない**（途中までの数で勧めない）。
    #[test]
    fn an_unfinished_trial_suggests_nothing() {
        for state in [
            TrialState::Running,
            TrialState::Stopped(crate::server::trial::record::StopReason::Reply),
        ] {
            let mut record = calm();
            record.state = state;
            assert_eq!(suggest(&record), None, "{state:?}");
        }
    }

    /// **表の1行目の境界: ちょうど3倍は超えない。1つ上で候補が出る**（関数の外の値で押さえる）。
    ///
    /// 上限 3072 に対し、最大 1024（3倍 = 3072 = 上限）は何も言わない。最大 1025（3倍 = 3075）は
    /// 1024 の倍数へ切り上げて 4096。
    #[test]
    fn exactly_three_times_the_limit_is_not_over_it() {
        let mut at_limit = finished(
            vec![
                even_arm(ReasoningEffort::Off, 1024),
                even_arm(ReasoningEffort::Low, 1024),
            ],
            vec![run(false); 6],
        );
        at_limit.facts.response_tokens = 3072;
        assert_eq!(findings(&at_limit), vec![Finding::NothingFound]);

        let mut over = at_limit.clone();
        over.arms[0].turns[2].completion_tokens = Some(1025);
        let suggestions = suggest(&over).expect("最後まで走った試験");
        assert_eq!(suggestions.response_tokens, Some(4096));
        assert_eq!(
            suggestions.findings,
            vec![Finding::ResponseRoom {
                cut: false,
                candidate: Some(4096),
                blocked: None,
            }]
        );
    }

    /// **窓の半分の両側**: 候補 4096 は窓 8192（半分 4096）なら出し、窓 8190（半分 4095）なら出さない。
    #[test]
    fn a_candidate_over_half_the_window_is_not_shown() {
        let mut record = calm();
        record.arms[0].turns[1].completion_tokens = Some(1100);
        record.facts.window = Some(8192);
        assert_eq!(
            suggest(&record).map(|s| s.response_tokens),
            Some(Some(4096))
        );

        record.facts.window = Some(8190);
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.response_tokens, None);
        assert_eq!(
            suggestions.findings,
            vec![Finding::ResponseRoom {
                cut: false,
                candidate: None,
                blocked: Some(RoomBlock::OverHalfWindow),
            }]
        );
    }

    /// **下げる候補は出さない**: 上限で切れても、3倍を切り上げた値が今の上限以下なら候補は出さない（切れたことは言う）。
    ///
    /// 上流が上限より小さい数を申告する（思考を数えない等）と、ここに来る。
    ///
    /// **切れは両方の思考の量に置く**（片方だけだと表の2行目に当たり、もう一方の会話で上限を決めることになる ——
    /// [`a_cut_in_one_effort_only_is_answered_by_the_other_effort`]）。
    #[test]
    fn a_candidate_never_lowers_the_limit() {
        let mut record = calm();
        record.facts.response_tokens = 4096;
        for arm in &mut record.arms {
            arm.turns[3].cut = true;
            arm.turns[3].completion_tokens = Some(1000);
        }
        // **同じ値も出さない**: 上限 3072 で切れ、最大 1024（3倍 = 3072 = 上限）。
        let mut same = record.clone();
        same.facts.response_tokens = 3072;
        for arm in &mut same.arms {
            arm.turns[3].completion_tokens = Some(1024);
        }
        assert_eq!(
            suggest(&same).map(|s| s.response_tokens),
            Some(None),
            "いまの上限と同じ候補を出した"
        );

        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(
            suggestions.response_tokens, None,
            "3000 → 3072 は 4096 より下"
        );
        assert_eq!(
            suggestions.findings,
            vec![Finding::ResponseRoom {
                cut: true,
                candidate: None,
                blocked: None,
            }]
        );
    }

    /// **上限で切れた**だけでも1行目に当たる（最大の3倍が上限を超えなくても）。候補は今の上限より上。
    ///
    /// 切れは両方の思考の量に置く（[`a_candidate_never_lowers_the_limit`] と同じ理由）。`low` 側は短く切れたことにして、
    /// 最大を取るのが「いま使う `none` の会話」だと分かるようにする。
    #[test]
    fn a_cut_reply_suggests_a_larger_limit() {
        let mut record = calm();
        record.arms[0].turns[0].cut = true;
        record.arms[0].turns[0].completion_tokens = Some(2048);
        record.arms[1].turns[2].cut = true;
        record.arms[1].turns[2].completion_tokens = Some(500);
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.response_tokens, Some(6144));
        assert!(matches!(
            suggestions.findings.as_slice(),
            [Finding::ResponseRoom {
                cut: true,
                candidate: Some(6144),
                blocked: None
            }]
        ));
    }

    /// **片方の思考の量だけが切れたら、もう一方を勧め、上限はその量の会話で決める**（表の2行目が先 / モジュールの doc）。
    ///
    /// `none` だけが切れ、`low` は短い。いまは `none` → `low` を勧め、`low` の会話は3倍でも上限を超えないので、
    /// 上限は勧めない。
    #[test]
    fn a_cut_in_one_effort_only_is_answered_by_the_other_effort() {
        let mut record = calm();
        record.arms[0].turns[1].cut = true;
        record.arms[0].turns[1].completion_tokens = Some(2048);
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.reasoning_effort, Some(ReasoningEffort::Low));
        assert_eq!(suggestions.response_tokens, None);
        assert_eq!(
            suggestions.findings,
            vec![Finding::ReasoningEffort {
                troubled: ReasoningEffort::Off,
                candidate: ReasoningEffort::Low,
            }]
        );
    }

    /// **窓が分からない・トークン数が無い**: 候補は出さず、理由を言う。上限で切れたことは言う。
    #[test]
    fn without_a_window_or_token_counts_no_candidate_is_shown() {
        let mut no_window = calm();
        no_window.arms[0].turns[0].completion_tokens = Some(1500);
        no_window.facts.window = None;
        assert_eq!(
            findings(&no_window),
            vec![Finding::ResponseRoom {
                cut: false,
                candidate: None,
                blocked: Some(RoomBlock::NoWindow),
            }]
        );

        let mut no_counts = calm();
        for arm in &mut no_counts.arms {
            arm.turns[0].cut = true;
            arm.turns[0].completion_tokens = None;
        }
        assert_eq!(
            findings(&no_counts),
            vec![Finding::ResponseRoom {
                cut: true,
                candidate: None,
                blocked: Some(RoomBlock::NoTokenCounts),
            }]
        );
        // **数が無くて切れてもいない**なら、何も分からない（最大の3倍を言えない）。
        let mut silent = calm();
        for turn in &mut silent.arms[0].turns {
            turn.completion_tokens = None;
        }
        assert_eq!(findings(&silent), vec![Finding::NothingFound]);
    }

    /// **表の2行目**: 片方だけが空・切れ・漏れを起こしたら、起こさなかったほうを勧める（いま書いた値と違うときだけ）。
    ///
    /// 3つの起こし方を1つずつ見る。**真ん中の往復**に置く（端だけを見る実装を赤にする）。
    #[test]
    fn only_one_effort_in_trouble_suggests_the_other() {
        for trouble in ["empty", "cut", "leaked"] {
            let mut record = calm();
            let low = &mut record.arms[1].turns[1];
            match trouble {
                "empty" => low.empty = true,
                "cut" => low.cut = true,
                _ => low.leaked = true,
            }
            // `low` が困った。いまは `none`（書いていない）なので、勧めるものは無い。
            // **「いまの値のままがよい」と言う**（表の2行目の後半 —— 何も言わないと「見つからなかった」に落ちる）。
            let suggestions = suggest(&record).expect("最後まで走った試験");
            assert_eq!(suggestions.reasoning_effort, None, "{trouble}");
            assert_eq!(
                suggestions.findings,
                vec![Finding::EffortKept {
                    troubled: ReasoningEffort::Low,
                    kept: ReasoningEffort::Off,
                }],
                "{trouble}"
            );

            // いま `low` を書いているなら、`none` を勧める。
            record.facts.written_effort = Some(ReasoningEffort::Low);
            let suggestions = suggest(&record).expect("最後まで走った試験");
            assert_eq!(
                suggestions.reasoning_effort,
                Some(ReasoningEffort::Off),
                "{trouble}"
            );
            assert!(
                suggestions.findings.contains(&Finding::ReasoningEffort {
                    troubled: ReasoningEffort::Low,
                    candidate: ReasoningEffort::Off,
                }),
                "{trouble}: {:?}",
                suggestions.findings
            );
        }

        // `none` だけが困り、書いていない（= `none`）なら `low` を勧める。
        let mut record = calm();
        record.arms[0].turns[2].empty = true;
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.reasoning_effort, Some(ReasoningEffort::Low));
        assert!(
            !suggestions
                .findings
                .iter()
                .any(|finding| matches!(finding, Finding::EffortKept { .. })),
            "書き換えるべきなのに「いまのままがよい」と言った"
        );

        // `none` だけが困り、いま `low` を書いているなら、いまのままがよい。
        record.facts.written_effort = Some(ReasoningEffort::Low);
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.reasoning_effort, None);
        assert_eq!(
            suggestions.findings,
            vec![Finding::EffortKept {
                troubled: ReasoningEffort::Off,
                kept: ReasoningEffort::Low,
            }]
        );
    }

    /// **両方が困ったら、思考の量は勧めない**（どちらを書いても起きる）。片方を送り切れなかったときも比べない。
    #[test]
    fn both_in_trouble_or_one_incomplete_suggests_no_effort() {
        let mut both = calm();
        both.arms[0].turns[1].empty = true;
        both.arms[1].turns[1].leaked = true;
        assert_eq!(suggest(&both).map(|s| s.reasoning_effort), Some(None));
        // **「問題は見つからなかった」とは言わない**（表の外の3つ目 —— 両方で起きたことを言う）。
        assert_eq!(findings(&both), vec![Finding::BothEffortsTroubled]);

        let mut broken = calm();
        broken.arms[0].turns[2].empty = true;
        broken.arms[1].turns.truncate(2);
        broken.arms[1].turns[1].failed = true;
        let suggestions = suggest(&broken).expect("最後まで走った試験");
        assert_eq!(suggestions.reasoning_effort, None);
        assert!(suggestions.findings.contains(&Finding::BodyFailed));
    }

    /// **返答の上限は、この後に使う思考の量の会話で決める**（使わない量の長さで勧めない）。
    #[test]
    fn the_response_room_follows_the_effort_that_will_be_used() {
        // `low` だけが長い（3倍で 2048 を超える）。いまは `none` で、思考の量の候補も無い → 上限は勧めない。
        let mut record = calm();
        for turn in &mut record.arms[1].turns {
            turn.completion_tokens = Some(1500);
        }
        assert_eq!(suggest(&record).map(|s| s.response_tokens), Some(None));

        // いま `low` を書いているなら、`low` の長さで勧める（1500 × 3 = 4500 → 5120）。
        record.facts.written_effort = Some(ReasoningEffort::Low);
        assert_eq!(
            suggest(&record).map(|s| s.response_tokens),
            Some(Some(5120))
        );

        // `none` が空を起こし `low` を勧めるなら、勧めた `low` の長さで決める（いまは書いていない）。
        record.facts.written_effort = None;
        record.arms[0].turns[0].empty = true;
        let suggestions = suggest(&record).expect("最後まで走った試験");
        assert_eq!(suggestions.reasoning_effort, Some(ReasoningEffort::Low));
        assert_eq!(suggestions.response_tokens, Some(5120));
    }

    /// **表の記憶の行**: 抽出が1回でも切れたら「記憶が残りにくい見込み」。切れずに拾えなかった回は、何回のうち何回かを言う。
    /// **切れて拾えなかった回は、切れた側だけで言う**（同じ回を2重に言わない）。
    #[test]
    fn a_cut_or_a_missed_extraction_is_reported_once_each() {
        let mut record = calm();
        record.runs[3].cut = true;
        record.runs[3].found = false;
        assert_eq!(
            findings(&record),
            vec![Finding::MemoryAtRisk { cut: 1, runs: 6 }],
            "切れた回を「拾えなかった」にも数えた"
        );

        // 切れずに拾えなかった回（真ん中の2つ）。
        let mut missed = calm();
        missed.runs[2].found = false;
        missed.runs[4].found = false;
        assert_eq!(
            findings(&missed),
            vec![Finding::MemoryMissed { missed: 2, runs: 6 }]
        );

        // 両方: 切れた1回と、切れずに拾えなかった1回。分母は答えた回（失敗した回は数えない）。
        let mut both = calm();
        both.runs[1].cut = true;
        both.runs[1].found = false;
        both.runs[3].found = false;
        both.runs.truncate(5);
        both.runs[4].failed = true;
        both.runs[4].found = false;
        both.extraction = ExtractionState::Untested(UntestedReason::Failed);
        assert_eq!(
            findings(&both),
            vec![
                Finding::MemoryAtRisk { cut: 1, runs: 4 },
                Finding::MemoryMissed { missed: 1, runs: 4 },
                Finding::MemoryUntested {
                    reason: UntestedReason::Failed,
                    tried: 5,
                },
            ]
        );
    }

    /// **最後まで試せなかった理由を分ける**（始めから・窓に収まらない・途中の失敗）。それまでに送った回の数も言う。
    #[test]
    fn an_untested_extraction_names_its_reason() {
        for (reason, kept) in [
            (UntestedReason::Unavailable, 0),
            (UntestedReason::OverWindow, 2),
            (UntestedReason::Failed, 3),
        ] {
            let mut untested = calm();
            untested.extraction = ExtractionState::Untested(reason);
            untested.runs.truncate(kept);
            if reason == UntestedReason::Failed {
                untested.runs[2].failed = true;
                untested.runs[2].found = false;
            }
            assert_eq!(
                findings(&untested),
                vec![Finding::MemoryUntested {
                    reason,
                    tried: kept
                }],
                "{reason:?}"
            );
        }
    }

    /// **本文の依頼を組めなかった回は、上流の失敗と言わない**（表の「本文の依頼を組めなかった」）。
    /// 組めなかった回は数を持たないが、「上流がトークン数を返さない」とも言わない。
    #[test]
    fn a_request_over_the_budget_is_not_blamed_on_the_upstream() {
        let mut over = turn(None);
        over.over_budget = true;
        let mut record = finished(
            vec![arm(
                ReasoningEffort::Off,
                vec![turn(Some(300)), turn(Some(300)), over],
            )],
            vec![run(false); 6],
        );
        assert_eq!(findings(&record), vec![Finding::OverBudget { turn: 3 }]);

        // **組めなかった回の「数が無い」を、上流が数を返さなかったことにしない**: 切れた回があれば、答えた回の数で
        // 候補を決める（1000 × 3 = 3000 → 3072）。
        let mut with_cut = record.clone();
        with_cut.arms[0].turns[1].cut = true;
        with_cut.arms[0].turns[1].completion_tokens = Some(1000);
        assert_eq!(
            findings(&with_cut),
            vec![
                Finding::OverBudget { turn: 3 },
                Finding::ResponseRoom {
                    cut: true,
                    candidate: Some(3072),
                    blocked: None,
                },
            ]
        );

        // 上流の失敗とは分ける（同じ形で、失敗した回なら `BodyFailed`）。
        record.arms[0].turns[2].over_budget = false;
        record.arms[0].turns[2].failed = true;
        assert_eq!(findings(&record), vec![Finding::BodyFailed]);
    }

    /// **全部の行が同じ試験に重なる**: 並びは 本文 → 上限 → 思考の量 → 記憶。「見つからなかった」は出ない。
    #[test]
    fn findings_line_up_in_a_fixed_order() {
        let mut record = finished(
            vec![
                even_arm(ReasoningEffort::Off, 300),
                arm(ReasoningEffort::Low, vec![turn(Some(900)), turn(Some(900))]),
            ],
            vec![run(true), run(false)],
        );
        record.arms[0].turns[1].leaked = true;
        record.arms[1].turns[1].failed = true;
        record.arms[0].turns[2].completion_tokens = Some(800);
        let kinds: Vec<&str> = findings(&record)
            .iter()
            .map(|finding| match finding {
                Finding::BodyFailed => "body",
                Finding::OverBudget { .. } => "over_budget",
                Finding::ResponseRoom { .. } => "room",
                Finding::ReasoningEffort { .. } => "effort",
                Finding::EffortKept { .. } => "kept",
                Finding::BothEffortsTroubled => "both",
                // **表の名前と同じ綴りの文字列を置かない**（`store` の走査が、文字列の中の表の名前を拾う）。
                Finding::MemoryAtRisk { .. } => "at_risk",
                Finding::MemoryMissed { .. } => "missed",
                Finding::MemoryUntested { .. } => "untested",
                Finding::NothingFound => "nothing",
            })
            .collect();
        assert_eq!(kinds, vec!["body", "room", "at_risk"]);
        // 比べる両側は [`ARMS`] の順（`none` → `low`）。
        assert_eq!(record.arms[0].effort, ARMS[0]);
    }
}
