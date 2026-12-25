-- 返答に利用者が付ける印の表を足す
-- （ADR-0071 §決定2 / 作業単位 A-29a = marukei/personacore#100）。
--
-- ============================================================================
-- 設計はここに書かない
-- ============================================================================
--
-- 「何の印を、どう読むか」は ADR-0071 と docs/03-data-model.md が正。
-- 適用済みのマイグレーションは二度と編集できない（sqlx のチェックサム）ので、
-- ここには「この SQL を読むときにだけ要る注意」だけを残す。
--
-- ============================================================================
-- message は書き換えない。印は別の表
-- ============================================================================
--
-- 会話の行を書き換える口を、印のために作らない（ADR-0071 §決定2）。
-- 1行が「どの返答に、どの種類の印が、いつ付いたか」。同じ返答に同じ種類は1つだけ（主キー）。
-- 外したら行を消す（印は「いまどう思っているか」。記憶・取り決めの「行を消さない」は当てない）。
--
-- ============================================================================
-- 複合外部キーと ON DELETE CASCADE
-- ============================================================================
--
-- (message_id, session_id) で message(id, session_id) を指す（summary / generated_image と同じ縛り。
-- 0001 / 0003 の message の UNIQUE (id, session_id) が親キー）。ほかの会話の返答を指す行は入らない。
-- ON DELETE CASCADE で返答と一緒に消える。キャラクターの完全な削除は
-- character → session → message → message_mark とカスケードする。
-- **CASCADE を外すと、印の付いた返答を持つ会話は消せなくなる**（外部キー違反で削除ごと止まる）。
-- session への外部キーを別に持たないのは、消える道を1本にするため（message を経由する）。
--
-- ============================================================================
-- kind の綴りを CHECK で縛らない
-- ============================================================================
--
-- SQLite は CHECK を後から変えられず、種類を足すたびに表を作り直すことになる（ADR-0071 §決定2）。
-- 綴りは書く側（domain の ReplyMarkKind）が確かめ、読む側は知らない綴りの行を飛ばして warn にする（§決定4）。
-- WITHOUT ROWID にしない（tests/store_character_copy.rs の写し取りが rowid を読む）。

CREATE TABLE message_mark (
    message_id INTEGER NOT NULL,
    session_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (message_id, kind),
    FOREIGN KEY (message_id, session_id) REFERENCES message(id, session_id) ON DELETE CASCADE
);

-- 会話のページの印を1回で引く（session_id と、ページの返答の番号の範囲で絞る / ADR-0071 §決定4）。
CREATE INDEX message_mark_session_idx ON message_mark (session_id, message_id);
