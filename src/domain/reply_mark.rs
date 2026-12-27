//! **返答に利用者が付ける印の種類**（[ADR-0071](../../docs/adr/0071-marks-the-user-puts-on-replies.md) §決定1 /
//! 作業単位 A-29a = marukei/personacore#100）。
//!
//! **綴りの出どころはここだけ**（[`ReplyMarkKind::label`]）。保存（`store` の `message_mark.kind`）・
//! 依頼と応答（`server::admin`）・仕様書の `enum` は、どれもこの関数を通す。
//! **表の `CHECK` にはしない**（SQLite は `CHECK` を後から変えられず、種類を足すたびに表を作り直すことになる /
//! ADR-0071 §決定2）。保存されていた綴りは [`ReplyMarkKind::from_label`] で確かめ、知らない綴りは読む側が飛ばす。
//!
//! # 並び
//!
//! **[`ReplyMarkKind::ALL`] の並びが、応答に印を並べる順**（ADR-0071 §決定1 の表の順）。付けた順ではない。
//! `Ord` も宣言の順なので、`sort` すると同じ並びになる（`the_order_is_the_table_order` が両方を見る）。
//!
//! # 意味を変えない
//!
//! **使い始めた種類の意味は変えない**（§決定1）。変えると前に付けた印と比べられなくなる。
//! 種類は後から足してよい（足したら仕様書の `enum` に値が増える —— API の版の小さい側）。

/// **印の種類**（ADR-0071 §決定1 の7種類に、ADR-0073 §決定1 の `empty_reply` を足した8種類の閉じた一覧）。
///
/// **宣言の順 = 表の順 = 応答の並び。** 並べ替えないこと（`Ord` を derive している）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ReplyMarkKind {
    /// 断った（拒否を弱める設定の効き方を調べる）。
    Refused,
    /// 長すぎる。
    TooLong,
    /// 短すぎる。
    TooShort,
    /// 口調が違う。
    OutOfVoice,
    /// 日本語が不自然。
    UnnaturalWording,
    /// 自分と相手を取り違えた。
    ConfusedIdentity,
    /// 良い（残したい返答の見本）。
    Good,
    /// 空だった（[ADR-0073](../../docs/adr/0073-when-a-reply-stays-empty.md) §決定1 / 作業単位 A-30 で足した。一覧の最後）。
    ///
    /// 機械の判定では空にならない返答（`「」` だけ・一言だけで中身が無い）も、読んだ人が空と思えば付けられる。
    /// 空でない返答に付けることも止めない。
    EmptyReply,
}

impl ReplyMarkKind {
    /// すべての値（**表の順**）。綴りの照合・網羅の走査・仕様書の `enum` に使う。
    pub const ALL: [Self; 8] = [
        Self::Refused,
        Self::TooLong,
        Self::TooShort,
        Self::OutOfVoice,
        Self::UnnaturalWording,
        Self::ConfusedIdentity,
        Self::Good,
        Self::EmptyReply,
    ];

    /// **保存と依頼・応答の綴り。** 綴りの正はここ。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::TooLong => "too_long",
            Self::TooShort => "too_short",
            Self::OutOfVoice => "out_of_voice",
            Self::UnnaturalWording => "unnatural_wording",
            Self::ConfusedIdentity => "confused_identity",
            Self::Good => "good",
            Self::EmptyReply => "empty_reply",
        }
    }

    /// 綴りから戻す。**知らない綴りは `None`**（trim も小文字化もしない —— 受理を広げると綴りが2つに増える）。
    #[must_use]
    pub fn from_label(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.label() == raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **綴りと並びを、関数の外の値（直書き）で押さえる**（ADR-0071 §決定1 の表）。
    #[test]
    fn the_spellings_are_fixed_in_the_table_order() {
        assert_eq!(
            ReplyMarkKind::ALL.map(ReplyMarkKind::label),
            [
                "refused",
                "too_long",
                "too_short",
                "out_of_voice",
                "unnatural_wording",
                "confused_identity",
                "good",
                "empty_reply",
            ]
        );
    }

    /// **`sort` の並び（`Ord`）が [`ReplyMarkKind::ALL`] の並びと同じ。** 逆順と崩した順の両方から並べ直す。
    #[test]
    fn the_order_is_the_table_order() {
        let mut reversed = ReplyMarkKind::ALL.to_vec();
        reversed.reverse();
        reversed.sort();
        assert_eq!(reversed, ReplyMarkKind::ALL.to_vec());

        let mut shuffled = vec![
            ReplyMarkKind::Good,
            ReplyMarkKind::EmptyReply,
            ReplyMarkKind::TooShort,
            ReplyMarkKind::Refused,
            ReplyMarkKind::ConfusedIdentity,
            ReplyMarkKind::OutOfVoice,
            ReplyMarkKind::UnnaturalWording,
            ReplyMarkKind::TooLong,
        ];
        shuffled.sort();
        assert_eq!(shuffled, ReplyMarkKind::ALL.to_vec());
    }

    /// **綴りから戻すと元に戻る。知らない綴り（大文字・空白・ハイフン・空）は `None`。**
    #[test]
    fn labels_round_trip_and_unknown_spellings_are_refused() {
        for kind in ReplyMarkKind::ALL {
            assert_eq!(ReplyMarkKind::from_label(kind.label()), Some(kind));
        }
        for raw in [
            "",
            "Good",
            " good",
            "good ",
            "too-long",
            "TOO_LONG",
            "praised",
            "assistant",
            "empty",
            "Empty_Reply",
            "empty-reply",
        ] {
            assert_eq!(ReplyMarkKind::from_label(raw), None, "{raw:?}");
        }
    }

    /// **綴りが互いに違う**（同じ綴りが2つあると、`from_label` が後ろの種類を返せない）。
    #[test]
    fn every_spelling_is_distinct() {
        let mut labels = ReplyMarkKind::ALL.map(ReplyMarkKind::label).to_vec();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), ReplyMarkKind::ALL.len());
    }
}
