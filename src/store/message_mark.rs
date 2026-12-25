//! `message_mark`（**返答に利用者が付ける印**）の読み書き
//! （[ADR-0071](../../docs/adr/0071-marks-the-user-puts-on-replies.md) §決定2・3・4 /
//! 作業単位 A-29a = marukei/personacore#100）。
//!
//! # `message` を書かない・`session.updated_at` を押し上げない
//!
//! 印は会話とは別の表に置く（§決定2）。**この層の文は `message` も `session` も書かない** ——
//! 押し上げると、印を付けただけで「素の `aoi` が続ける会話」（ADR-0004）が入れ替わる。
//! メッセージの追加と `updated_at` の更新を1操作で行う決まり（`session.rs` のモジュールの doc）は、印には当てない
//! （印はメッセージではない）。
//!
//! # 会話の組み立ては読まない
//!
//! 読むのは会話を見せる口（`Store::message_page`）と、印を付け外しする口（[`Store::mark_reply`]）だけ。
//! 本文のプロンプト・記憶の抽出・要約・性格の変化の経路は、この表を読まない（§決定5）。
//!
//! # 知らない綴りは、その印だけ飛ばす
//!
//! 綴りは表の `CHECK` で縛っていない（§決定2）。後の版が種類を足した DB を前の版で開くと、知らない綴りの行がある。
//! **エラーにしない**（壊れた1行が会話を見せる口ごと止めないように）。`warn` には message_id と定数の文言だけを載せ、
//! **保存されていた綴りは載せない**（DB の値をログへ流さない）。

use std::collections::BTreeMap;

use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use super::session::role_from_db;
use super::{Store, StoreError};
use crate::domain::{ReplyMarkKind, Role, SessionId};

/// **確認から書き込みまでを1つの書きロックの中で**（[`Store::mark_reply`]）。
///
/// 最初の文が読みなので、既定の `BEGIN DEFERRED` だと後の書きで `SQLITE_BUSY_SNAPSHOT` を即座に返す
/// （`session.rs` の同名の定数の doc）。
const BEGIN_IMMEDIATE: &str = "BEGIN IMMEDIATE";

/// **その会話の、その番号のメッセージの発話者**（無ければ行が無い）。
///
/// **会話の条件を同じ文に入れる** —— 番号だけで引くと、ほかの会話の返答に印が付く
/// （複合外部キーが止めるが、止まり方が「DB の偶然」の 500 になる / `StoreError::MemoryBelongsToAnotherCharacter` の doc と同じ理由）。
const SELECT_ROLE_IN_SESSION: &str = "SELECT role FROM message WHERE id = ?1 AND session_id = ?2";

/// 印を付ける。**付いていれば何もしない**（最初に付けた時刻を変えない / §決定3）。
const INSERT_MARK: &str = "INSERT INTO message_mark (message_id, session_id, kind) VALUES (?1, ?2, ?3) \
     ON CONFLICT (message_id, kind) DO NOTHING";

/// 印を外す。**付いていなくても成功**（0行を消すだけ / §決定3）。
const DELETE_MARK: &str =
    "DELETE FROM message_mark WHERE message_id = ?1 AND session_id = ?2 AND kind = ?3";

/// 1件の返答の印（[`Store::mark_reply`] の応答）。
///
/// **文字列でない値は `NULL` に落としてから読む**（`kind_text`）—— `String` として読もうとすると、
/// 直接書いた数値・BLOB の1行で読みごと `Err` になる（`message.origin` の `origin_text` と同じ形）。
const SELECT_MARKS_OF_MESSAGE: &str = "SELECT message_id, \
         CASE WHEN typeof(kind) = 'text' THEN kind END AS kind_text \
     FROM message_mark WHERE message_id = ?1 AND session_id = ?2";

/// **ページの返答の印を1回で**（`Store::message_page` / §決定4）。
///
/// ページは「その会話の、`id` が連続した範囲」なので、`session_id` と番号の両端で絞れば、
/// ページの全部の返答の印が1つの文で揃う（返答ごとに引かない）。
const SELECT_MARKS_IN_RANGE: &str = "SELECT message_id, \
         CASE WHEN typeof(kind) = 'text' THEN kind END AS kind_text \
     FROM message_mark WHERE session_id = ?1 AND message_id BETWEEN ?2 AND ?3";

impl Store {
    /// **返答に印を付ける／外す**（ADR-0071 §決定3 / 作業単位 A-29a）。返すのは**その返答にいま付いている印**（表の順）。
    ///
    /// * `marked` が `true` なら付け、`false` なら外す。**どちらも繰り返して同じ結果**（冪等）。
    ///   付け直しても `created_at` は最初のまま。
    /// * `raw_message_id` は**信頼できない番号**（依頼の本文から来る）。その会話のメッセージでなければ
    ///   [`StoreError::UnknownMessage`]（ほかの会話・ほかのキャラクターの会話・存在しない番号を分けない）。
    ///   利用者の発言なら [`StoreError::MessageNotAReply`]。どちらも**何も書かない。**
    /// * **確認と書き込みと読み直しは1つの書きロックの中**（`BEGIN IMMEDIATE`）。確かめた後に書く相手が変わる窓を作らない。
    /// * **`message` も `session.updated_at` も変えない**（モジュールの doc）。
    ///
    /// `session_id` は `Store::find_session` の所有確認を通った値（`SessionId` はそこからしか作れない）。
    pub async fn mark_reply(
        &self,
        session_id: SessionId,
        raw_message_id: i64,
        kind: ReplyMarkKind,
        marked: bool,
    ) -> Result<Vec<ReplyMarkKind>, StoreError> {
        let mut tx = self
            .pool
            .begin_with(BEGIN_IMMEDIATE)
            .await
            .map_err(StoreError::Query)?;

        let role: Option<String> = sqlx::query_scalar(SELECT_ROLE_IN_SESSION)
            .bind(raw_message_id)
            .bind(session_id.get())
            .fetch_optional(&mut *tx)
            .await
            .map_err(StoreError::Query)?;
        let Some(role) = role else {
            tracing::debug!(
                session_id = session_id.get(),
                message_id = raw_message_id,
                "その会話に無いメッセージに印を付けようとしました"
            );
            return Err(StoreError::UnknownMessage);
        };
        match role_from_db(&role) {
            Some(Role::Assistant) => {}
            Some(Role::User) => return Err(StoreError::MessageNotAReply),
            None => {
                // スキーマの CHECK があるので通常は起こらない。**panic せずエラーに落とす。**
                tracing::warn!(
                    message_id = raw_message_id,
                    "想定外の role が格納されているメッセージに印を付けようとしました"
                );
                return Err(StoreError::InvalidStoredValue);
            }
        }

        let statement = if marked { INSERT_MARK } else { DELETE_MARK };
        sqlx::query(statement)
            .bind(raw_message_id)
            .bind(session_id.get())
            .bind(kind.label())
            .execute(&mut *tx)
            .await
            .map_err(StoreError::Query)?;

        let rows = sqlx::query(SELECT_MARKS_OF_MESSAGE)
            .bind(raw_message_id)
            .bind(session_id.get())
            .fetch_all(&mut *tx)
            .await
            .map_err(StoreError::Query)?;

        tx.commit().await.map_err(StoreError::Query)?;

        Ok(marks_by_message(&rows)
            .remove(&raw_message_id)
            .unwrap_or_default())
    }
}

/// **ページの返答の印**（`message_id` → 表の順の印）を1つの文で読む（`Store::message_page` が呼ぶ）。
///
/// `lowest..=highest` はページの最初と最後のメッセージの番号。**印の無い返答はこの写像に現れない**（呼び出し側が空にする）。
pub(super) async fn marks_in_range<'e, E>(
    executor: E,
    session_id: SessionId,
    lowest: i64,
    highest: i64,
) -> Result<BTreeMap<i64, Vec<ReplyMarkKind>>, StoreError>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let rows = sqlx::query(SELECT_MARKS_IN_RANGE)
        .bind(session_id.get())
        .bind(lowest)
        .bind(highest)
        .fetch_all(executor)
        .await
        .map_err(StoreError::Query)?;
    Ok(marks_by_message(&rows))
}

/// 行を返答ごとに束ね、**表の順に並べる**（付けた順ではない / §決定1）。**知らない綴りの行は飛ばす**（モジュールの doc）。
fn marks_by_message(rows: &[SqliteRow]) -> BTreeMap<i64, Vec<ReplyMarkKind>> {
    let mut marks: BTreeMap<i64, Vec<ReplyMarkKind>> = BTreeMap::new();
    for row in rows {
        let message_id: i64 = match row.try_get("message_id") {
            Ok(message_id) => message_id,
            Err(err) => {
                tracing::warn!(error = %err, "返答の印の行の番号を読めなかったので飛ばしました");
                continue;
            }
        };
        let stored: Option<String> = row.try_get("kind_text").unwrap_or(None);
        match stored.as_deref().and_then(ReplyMarkKind::from_label) {
            Some(kind) => marks.entry(message_id).or_default().push(kind),
            // **保存されていた綴りは載せない**（DB の値をログへ流さない）。
            None => tracing::warn!(message_id, "知らない種類の返答の印を飛ばしました"),
        }
    }
    for kinds in marks.values_mut() {
        kinds.sort_unstable();
    }
    marks
}
