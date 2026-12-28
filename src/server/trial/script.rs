//! **試験のために用意した作り物**（ADR-0074 §決定2 / 作業単位 A-19a = marukei/personacore#110）。
//!
//! **利用者のキャラクター・会話・記憶は読まない。** 試験の依頼に載る自由文は、全部この中の定数から来る
//! （見張り番は `tests/server_upstream_trial.rs` の、利用者のキャラクターの文が試験の依頼に混ざらないことを見る腕）。
//!
//! 発言の元は Git の外の測定の台本（`model-check/check.py` の「短い確認」）。人物の名前と設定は、ここで別のものにした
//! （普段のキャラクターの名前と重ねない）。**日本語だけを用意する**（§決定2）。
//!
//! # ドメイン型は本番と同じ検証を通して作る
//!
//! 表示名・人物・出力形式・返答の長さは、利用者が書いたものと同じ `parse` を通す。**通らなければ試験を始めない**
//! （`panic` しない。定数なので、通ることは `tests::the_script_parses` が見る）。
//!
//! # 履歴の `SessionId` と `MessageId`
//!
//! 履歴の型（`domain::Message`）は会話の番号を持つ。**試験の履歴は DB に無い**ので、番号には `0` を入れる
//! （SQLite の rowid は 1 から振られるので、どの会話の番号とも重ならない）。**この履歴を `store` へ渡す経路は無い**
//! （`super::run` の中で、本文のプロンプトを組む関数に渡すだけ）。`SessionId` の不変条件（在る = 持ち主を確かめた）は
//! この値には当てはまらない —— 作るのは [`history_message`] だけで、`super::run` の外へ出さない。

use chrono::Utc;

use crate::domain::{
    AxisDiscoverySlots, Character, CharacterId, DisplayName, Handle, Message, MessageId,
    OutputFormat, Persona, ResponseLength, Role, SessionId, StatScale,
};

/// 人物の呼び名（プロンプトに載る）。
pub(super) const DISPLAY_NAME: &str = "ひより";

/// 人物の識別子（**プロンプトには載らない**。型が要るので持つだけ）。
const HANDLE: &str = "short-check";

/// 人物の設定。
pub(super) const PERSONA: &str = "港町で小さな喫茶店を営む、二十八歳の女性。明るく、少しおっちょこちょい。\
     常連の客とは気さくに話し、雨の日には店の奥の席を温めておく。";

/// 出力形式の指示（ADR-0007 —— 「」が台詞、それ以外が地の文）。
const OUTPUT_FORMAT: &str = "台詞は「」で囲み、それ以外の地の文で仕草や情景を描写してください。\
     日本語だけで答えてください。利用者の台詞や行動は書かないでください。";

/// 返答の長さの目安（ADR-0065。測定の台本と同じ 400〜800 字）。
const RESPONSE_LENGTH: (u32, u32) = (400, 800);

/// **会話の段で送る発言**（§決定2 —— 4つ。思考の量ごとに同じものを送る）。
pub(super) const UTTERANCES: [&str; super::record::TURNS_PER_ARM] = [
    "こんばんは。まだ開いてる？ 雨がひどくてさ。",
    "ありがとう。タオルまで借りちゃって悪いね。",
    "おすすめを一つもらおうかな。",
    "うん、おいしい。ひよりさんは、いつからこの店を？",
];

/// **抽出の段の1つの往復**（利用者が事実を1つ話し、人物が答えた会話）。
pub(super) struct Exchange {
    /// 利用者の発言（事実を1つ含む）。
    pub(super) user: &'static str,
    /// 人物の返答。
    pub(super) reply: &'static str,
    /// **利用者の記憶に入っていれば「拾えた」とする語**（§決定2 の「話した事実を拾えた回数」）。同じ往復の人物の返答にも
    /// 出ることがある（`tests::each_fact_is_spoken_only_in_its_own_exchange` の doc）。
    pub(super) fact: &'static str,
}

/// **抽出の段で試す往復**（§決定2 —— 決まった3つ）。
pub(super) const EXCHANGES: [Exchange; 3] = [
    Exchange {
        user: "実は先月から、駅前のパン屋で働き始めたんだ。朝が早くて大変だよ。",
        reply: "「まあ、パン屋さん！ 朝はきっと暗いうちからなんでしょうね」\n\
                ひよりはカップを拭く手を止め、目を丸くした。\
                「焼きたての匂いに包まれて働けるなんて、ちょっとうらやましいかも」",
        fact: "パン",
    },
    Exchange {
        user: "週末は自転車で、海沿いの道を走るのが好きなんだ。",
        reply: "「海沿いの道、気持ちよさそう！ 潮の匂いがして、風が強い日は大変そうだけど」\n\
                ひよりは窓の外の港を指さして笑った。\
                「今度走るときは、ここで一休みしていってくださいね」",
        fact: "自転車",
    },
    Exchange {
        user: "妹が来月、結婚するんだよ。",
        reply: "「妹さんが結婚！ おめでとうございます」\n\
                ひよりは胸の前で手を合わせた。\
                「準備で忙しくなりそうですね。お祝いのケーキ、うちでも焼けますよ」",
        fact: "結婚",
    },
];

/// **試験の人物を作れなかった**（定数が検証を通らない —— 起こらないはずの経路）。
///
/// `Display` は定数（CLAUDE.md 絶対制約）。どの欄かは `#[source]` に無いので、ログの欄で言う。
#[derive(Debug, thiserror::Error)]
#[error("試験の人物を組み立てられませんでした")]
pub(super) struct ScriptError {
    /// 通らなかった欄の名前（ログに出す）。
    pub(super) field: &'static str,
}

/// **試験の人物**（本番と同じ `parse` を通す）。
pub(super) fn character() -> Result<Character, ScriptError> {
    fn fail<E>(field: &'static str) -> impl FnOnce(E) -> ScriptError {
        move |_| ScriptError { field }
    }
    let (min, max) = RESPONSE_LENGTH;
    Ok(Character {
        // **DB の行ではない**（rowid は 1 から。モジュールの doc）。
        id: CharacterId::from_row(0),
        handle: Handle::parse(HANDLE).map_err(fail("handle"))?,
        display_name: DisplayName::parse(DISPLAY_NAME).map_err(fail("display_name"))?,
        base_persona: Persona::parse(PERSONA).map_err(fail("base_persona"))?,
        output_format_instruction: Some(
            OutputFormat::parse(OUTPUT_FORMAT).map_err(fail("output_format_instruction"))?,
        ),
        stat_scale: StatScale::DEFAULT,
        stat_drift_mode: None,
        axis_discovery_slots: AxisDiscoverySlots::NONE,
        response_length: Some(ResponseLength::parse(min, max).map_err(fail("response_length"))?),
        created_at: Utc::now(),
        archived_at: None,
    })
}

/// **試験の履歴の1件**（モジュールの doc の「履歴の `SessionId` と `MessageId`」）。
///
/// 本文は `raw_content` だけを持つ —— 本文のプロンプトは履歴を `raw_content` から組む（`prompt` の
/// `history_turn`）。分解した列は読まれないので `None`。
pub(super) fn history_message(role: Role, raw: &str) -> Message {
    Message {
        id: MessageId::from_row(0),
        session_id: SessionId::from_row(0),
        role,
        dialogue: None,
        narration: None,
        raw_content: raw.to_owned(),
        created_at: Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **定数が本番と同じ検証を通る**（通らなければ試験は 500 で始まらない）。
    #[test]
    fn the_script_parses() {
        let character = character().expect("試験の人物を組めること");
        assert_eq!(character.display_name.as_str(), DISPLAY_NAME);
        assert!(character.output_format_instruction.is_some());
        assert!(character.response_length.is_some());
    }

    /// **抽出の往復の語は、その往復の利用者の発言に在り、他の往復の発言にも返答にも無い**（他の往復の記憶と取り違えない）。
    ///
    /// **同じ往復の返答には在ってよい**（「パン」「結婚」は人物の返答にも出る）。拾えたかは、その語が
    /// **利用者の記憶**（`Subject::User`）に入ったかで見る（`super::run` の `one_extraction`）ので、人物の記憶に
    /// 入っただけでは拾えたことにならない。
    #[test]
    fn each_fact_is_spoken_only_in_its_own_exchange() {
        for (at, exchange) in EXCHANGES.iter().enumerate() {
            assert!(exchange.user.contains(exchange.fact), "{at}");
            for (other_at, other) in EXCHANGES.iter().enumerate() {
                if other_at != at {
                    assert!(!other.user.contains(exchange.fact), "{at} / {other_at}");
                    assert!(!other.reply.contains(exchange.fact), "{at} / {other_at}");
                }
            }
        }
    }
}
