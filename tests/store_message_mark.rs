//! **返答の印の読み書き**（ADR-0071 §決定1・2・4 / 作業単位 A-29a = marukei/personacore#100）。
//!
//! | 見るもの | テスト |
//! |---|---|
//! | 8種類すべて（ADR-0073 で `empty_reply` を足した）を付け・外し・読み戻せる。並びは付けた順ではなく §決定1 の表の順 | `every_kind_can_be_put_on_and_taken_off_and_reads_back_in_the_table_order` |
//! | 同じ会話の返答どうしで印を取り違えない（真ん中の返答で見る） | `marks_stay_with_the_reply_they_were_put_on` |
//! | 付け直しは最初の時刻のまま。外すのも冪等。外してから付け直せる | `putting_a_mark_twice_keeps_the_first_time_and_taking_it_off_twice_is_fine` |
//! | ほかの会話・ほかのキャラクター・利用者の発言・無い番号は断り、何も書かない | `a_message_that_is_not_a_reply_of_this_conversation_is_refused` |
//! | 印の操作は `message` の行と `session.updated_at` と「最新の会話」を変えない | `marking_changes_no_message_row_and_no_session_time` |
//! | 会話が消えると印も消える（`session` からのカスケード） | `deleting_a_session_takes_its_marks_with_it` |
//! | 知らない綴りの行は、その印だけ飛ばす（ページは読める・ほかの印は残る） | `a_mark_spelled_unknown_is_skipped_and_the_others_stay` |
//! | 利用者の発言に直接入れた印の行は、ページに載らない | `a_mark_row_on_a_user_message_is_not_shown` |
//! | 表の複合外部キーが、ほかの会話の返答を指す行を止める | `the_table_refuses_a_row_whose_session_is_not_the_message_s` |

use personacore::domain::{
    CharacterId, DisplayName, Handle, NewMessage, Persona, ReplyMarkKind, Role, SessionId,
};
use personacore::store::{Store, StoreError};
use tempfile::TempDir;

mod common;

use common::fixture_scale;

/// 往復の2つの id（生の値。印の口は信頼できない番号として受ける）。
struct AppendedTurnIds {
    user: i64,
    reply: i64,
}

async fn setup() -> (TempDir, Store) {
    let dir = tempfile::tempdir().expect("一時ディレクトリを作成できること");
    let store = Store::connect(dir.path().join("personacore.sqlite"))
        .await
        .expect("接続とマイグレーション適用が成功すること");
    (dir, store)
}

async fn character(store: &Store, raw: &str) -> CharacterId {
    store
        .create_character(
            &Handle::parse(raw).expect("正当な名前であること"),
            &DisplayName::parse(raw).expect("正当な表示名であること"),
            &Persona::parse("ペルソナ本文").expect("正当なペルソナであること"),
            None,
            fixture_scale(),
        )
        .await
        .expect("キャラクターを作成できること")
}

fn message(role: Role, raw: &str) -> NewMessage {
    NewMessage {
        role,
        dialogue: None,
        narration: None,
        raw_content: raw.to_owned(),
    }
}

/// 往復を1つ書き、`(利用者の発言, 返答)` の id を返す。
async fn turn(store: &Store, session: SessionId, user: &str, reply: &str) -> AppendedTurnIds {
    let appended = store
        .append_turn(
            session,
            &message(Role::User, user),
            &message(Role::Assistant, reply),
        )
        .await
        .expect("往復を追加できること");
    AppendedTurnIds {
        user: appended.user.get(),
        reply: appended.reply.get(),
    }
}

/// 印の綴り（**関数の外の値で突き合わせる**ため、`label` を通した文字列にする）。
fn labels(marks: &[ReplyMarkKind]) -> Vec<&'static str> {
    marks.iter().map(|kind| kind.label()).collect()
}

/// ページの1件ごとの `(id, 印の綴り)`。
async fn page_marks(store: &Store, session: SessionId) -> Vec<(i64, Vec<&'static str>)> {
    store
        .message_page(session, None, 50)
        .await
        .expect("ページを読めること")
        .messages
        .iter()
        .map(|paged| (paged.message.id.get(), labels(&paged.marks)))
        .collect()
}

/// 表の全部の行（`quote()` で綴る）。**`message` と `session` の写しに使う。**
async fn dump(store: &Store, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql)
        .fetch_all(store.pool())
        .await
        .expect("表を写せること")
}

const MESSAGE_ROWS: &str = "SELECT quote(rowid) || '|' || quote(id) || '|' || quote(session_id) || '|' || \
     quote(role) || '|' || quote(dialogue) || '|' || quote(narration) || '|' || quote(raw_content) || '|' || \
     quote(created_at) || '|' || quote(origin) FROM message ORDER BY rowid";

const SESSION_ROWS: &str = "SELECT quote(rowid) || '|' || quote(id) || '|' || quote(character_id) || '|' || \
     quote(label) || '|' || quote(created_at) || '|' || quote(updated_at) FROM session ORDER BY rowid";

const MARK_ROWS: &str = "SELECT quote(message_id) || '|' || quote(session_id) || '|' || quote(kind) || '|' || \
     quote(created_at) FROM message_mark ORDER BY rowid";

async fn mark_count(store: &Store) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM message_mark")
        .fetch_one(store.pool())
        .await
        .expect("数えられること")
}

async fn created_at_of(store: &Store, message_id: i64, kind: &str) -> String {
    sqlx::query_scalar("SELECT created_at FROM message_mark WHERE message_id = ? AND kind = ?")
        .bind(message_id)
        .bind(kind)
        .fetch_one(store.pool())
        .await
        .expect("印の行があること")
}

/// **8種類すべて**を、表の順と**逆の順**で付け、表の順で読み戻す。外すと1つずつ消える。
///
/// 期待値は**直書きの綴り**（`ReplyMarkKind::ALL` から作らない —— 綴りや並びを変える変異が両側で動く）。
#[tokio::test]
async fn every_kind_can_be_put_on_and_taken_off_and_reads_back_in_the_table_order() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let ids = turn(&store, session, "こんにちは", "「やあ」").await;

    let mut reversed = ReplyMarkKind::ALL.to_vec();
    reversed.reverse();
    // **付ける順をさらに崩す**（逆順だけだと「付けた順の逆」で並べる実装を通す）。
    reversed.swap(0, 3);
    let mut last = Vec::new();
    for kind in &reversed {
        last = store
            .mark_reply(session, ids.reply, *kind, true)
            .await
            .expect("付けられること");
    }
    let table_order = vec![
        "refused",
        "too_long",
        "too_short",
        "out_of_voice",
        "unnatural_wording",
        "confused_identity",
        "good",
        // ADR-0073 §決定1（作業単位 A-30）。
        "empty_reply",
    ];
    assert_eq!(labels(&last), table_order, "付けた口が返す並び");
    assert_eq!(
        page_marks(&store, session).await,
        vec![(ids.user, vec![]), (ids.reply, table_order.clone())],
        "読む口の並び"
    );

    // **1つずつ外す**（真ん中から）。外したものだけが消える。
    let mut remaining = table_order.clone();
    for raw in ["too_short", "refused", "good", "unnatural_wording"] {
        let kind = ReplyMarkKind::from_label(raw).expect("知っている綴り");
        let after = store
            .mark_reply(session, ids.reply, kind, false)
            .await
            .expect("外せること");
        remaining.retain(|label| *label != raw);
        assert_eq!(labels(&after), remaining, "{raw} を外した後");
    }
    assert_eq!(
        page_marks(&store, session).await,
        vec![
            (ids.user, vec![]),
            (
                ids.reply,
                vec![
                    "too_long",
                    "out_of_voice",
                    "confused_identity",
                    "empty_reply"
                ]
            )
        ]
    );
}

/// **印は付けた返答にだけ載る。** 3往復の真ん中の返答に2つ、最後の返答に1つ。
#[tokio::test]
async fn marks_stay_with_the_reply_they_were_put_on() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let first = turn(&store, session, "一つ目", "「いち」").await;
    let middle = turn(&store, session, "二つ目", "「に」").await;
    let last = turn(&store, session, "三つ目", "「さん」").await;

    store
        .mark_reply(session, middle.reply, ReplyMarkKind::Good, true)
        .await
        .expect("付けられること");
    store
        .mark_reply(session, middle.reply, ReplyMarkKind::Refused, true)
        .await
        .expect("付けられること");
    let on_last = store
        .mark_reply(session, last.reply, ReplyMarkKind::TooLong, true)
        .await
        .expect("付けられること");
    assert_eq!(
        labels(&on_last),
        vec!["too_long"],
        "返すのはその返答の印だけ"
    );

    assert_eq!(
        page_marks(&store, session).await,
        vec![
            (first.user, vec![]),
            (first.reply, vec![]),
            (middle.user, vec![]),
            (middle.reply, vec!["refused", "good"]),
            (last.user, vec![]),
            (last.reply, vec!["too_long"]),
        ]
    );

    // **ページの切れ目でも取り違えない**（真ん中の往復だけを読むページ）。
    let page = store
        .message_page(
            session,
            Some(personacore::domain::MessageId::from_raw_for_tests(
                last.user,
            )),
            2,
        )
        .await
        .expect("読めること");
    let shown: Vec<(i64, Vec<&'static str>)> = page
        .messages
        .iter()
        .map(|paged| (paged.message.id.get(), labels(&paged.marks)))
        .collect();
    assert_eq!(
        shown,
        vec![
            (middle.user, vec![]),
            (middle.reply, vec!["refused", "good"])
        ]
    );

    // **返答から始まるページでも、先頭の印が欠けない**（範囲の下端が開いていると、ここだけ消える）。
    let page = store
        .message_page(
            session,
            Some(personacore::domain::MessageId::from_raw_for_tests(
                last.user,
            )),
            1,
        )
        .await
        .expect("読めること");
    let shown: Vec<(i64, Vec<&'static str>)> = page
        .messages
        .iter()
        .map(|paged| (paged.message.id.get(), labels(&paged.marks)))
        .collect();
    assert_eq!(shown, vec![(middle.reply, vec!["refused", "good"])]);
}

/// **付け直しても最初の時刻のまま。外すのも何度でも成功。外してから付け直せる。**
#[tokio::test]
async fn putting_a_mark_twice_keeps_the_first_time_and_taking_it_off_twice_is_fine() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let ids = turn(&store, session, "こんにちは", "「やあ」").await;

    let first = store
        .mark_reply(session, ids.reply, ReplyMarkKind::OutOfVoice, true)
        .await
        .expect("付けられること");
    let stamped = created_at_of(&store, ids.reply, "out_of_voice").await;
    // **時刻の分解能（ミリ秒）より長く待つ**（付け直しで時刻を書き換える実装を見分けるため）。
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let again = store
        .mark_reply(session, ids.reply, ReplyMarkKind::OutOfVoice, true)
        .await
        .expect("付け直しも成功すること");
    assert_eq!(labels(&first), vec!["out_of_voice"]);
    assert_eq!(labels(&again), vec!["out_of_voice"]);
    assert_eq!(mark_count(&store).await, 1, "行は1つのまま");
    assert_eq!(
        created_at_of(&store, ids.reply, "out_of_voice").await,
        stamped,
        "最初に付けた時刻を変えないこと"
    );

    for _ in 0..2 {
        let after = store
            .mark_reply(session, ids.reply, ReplyMarkKind::OutOfVoice, false)
            .await
            .expect("外すのも、付いていない印を外すのも成功すること");
        assert_eq!(labels(&after), Vec::<&str>::new());
    }
    assert_eq!(mark_count(&store).await, 0, "外すと行が消えること");

    let back = store
        .mark_reply(session, ids.reply, ReplyMarkKind::OutOfVoice, true)
        .await
        .expect("外してから付け直せること");
    assert_eq!(labels(&back), vec!["out_of_voice"]);
    assert_eq!(mark_count(&store).await, 1);
}

/// **その会話の返答でなければ断る。何も書かない。**
///
/// | 指したもの | 理由 |
/// |---|---|
/// | 同じキャラクターのほかの会話の返答 | `UnknownMessage` |
/// | ほかのキャラクターの会話の返答 | `UnknownMessage` |
/// | 存在しない番号・負の番号 | `UnknownMessage` |
/// | この会話の利用者の発言 | `MessageNotAReply` |
///
/// 付ける依頼でも外す依頼でも同じ。
#[tokio::test]
async fn a_message_that_is_not_a_reply_of_this_conversation_is_refused() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let rin = character(&store, "rin").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let other = store.create_session(aoi).await.expect("作成できること");
    let rins = store.create_session(rin).await.expect("作成できること");
    let ours = turn(&store, session, "こんにちは", "「やあ」").await;
    let elsewhere = turn(&store, other, "別の話", "「なに」").await;
    let foreign = turn(&store, rins, "凛の話", "「内緒」").await;

    // **先に、持ち主の会話から印を付けておく**（0行だと「外す依頼が何も消さない」が空振りする）。
    // 同じ番号が持ち主からなら通ることの対照も兼ねる。
    for (owner, reply) in [(other, elsewhere.reply), (rins, foreign.reply)] {
        store
            .mark_reply(owner, reply, ReplyMarkKind::Good, true)
            .await
            .expect("持ち主の会話からなら付けられること");
    }
    let marks_before = dump(&store, MARK_ROWS).await;
    assert_eq!(marks_before.len(), 2, "前提");

    for marked in [true, false] {
        // 付ける向きは、まだ付いていない種類で見る（付いている種類だと、書いても行が増えない）。
        let kind = if marked {
            ReplyMarkKind::Refused
        } else {
            ReplyMarkKind::Good
        };
        for raw in [elsewhere.reply, foreign.reply, 999_999, -1, 0] {
            let err = store
                .mark_reply(session, raw, kind, marked)
                .await
                .expect_err("その会話に無い番号は断ること");
            assert!(
                matches!(err, StoreError::UnknownMessage),
                "{raw} / {marked}: {err:?}"
            );
        }
        let err = store
            .mark_reply(session, ours.user, kind, marked)
            .await
            .expect_err("利用者の発言は断ること");
        assert!(matches!(err, StoreError::MessageNotAReply), "{err:?}");
        assert_eq!(
            dump(&store, MARK_ROWS).await,
            marks_before,
            "断ったら印の表を変えないこと（marked = {marked}）"
        );
    }
}

/// **印の操作は会話の行を1つも変えない。** `message` の全部の列・`session` の全部の列・「最新の会話」。
///
/// 古い方の会話に付ける（`session.updated_at` を押し上げる実装は、そこで「最新の会話」を入れ替える）。
#[tokio::test]
async fn marking_changes_no_message_row_and_no_session_time() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let older = store.create_session(aoi).await.expect("作成できること");
    let older_turn = turn(&store, older, "昔の話", "「懐かしい」").await;
    let newer = store.create_session(aoi).await.expect("作成できること");
    turn(&store, newer, "いまの話", "「そうだね」").await;
    let latest_before = store
        .latest_session(aoi)
        .await
        .expect("読めること")
        .expect("あること");
    assert_eq!(latest_before.id, newer, "前提: 最新は新しい方");

    let messages_before = dump(&store, MESSAGE_ROWS).await;
    let sessions_before = dump(&store, SESSION_ROWS).await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;

    for kind in ReplyMarkKind::ALL {
        store
            .mark_reply(older, older_turn.reply, kind, true)
            .await
            .expect("付けられること");
    }
    store
        .mark_reply(older, older_turn.reply, ReplyMarkKind::Good, false)
        .await
        .expect("外せること");

    assert_eq!(dump(&store, MESSAGE_ROWS).await, messages_before, "message");
    assert_eq!(dump(&store, SESSION_ROWS).await, sessions_before, "session");
    assert_eq!(
        store
            .latest_session(aoi)
            .await
            .expect("読めること")
            .expect("あること")
            .id,
        newer,
        "最新の会話が入れ替わらないこと"
    );
}

/// **会話が消えると印も消える**（`session` → `message` → `message_mark` のカスケード）。隣の会話の印は残る。
#[tokio::test]
async fn deleting_a_session_takes_its_marks_with_it() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let gone = store.create_session(aoi).await.expect("作成できること");
    let kept = store.create_session(aoi).await.expect("作成できること");
    let gone_turn = turn(&store, gone, "消える話", "「さよなら」").await;
    let kept_turn = turn(&store, kept, "残る話", "「またね」").await;
    store
        .mark_reply(gone, gone_turn.reply, ReplyMarkKind::Refused, true)
        .await
        .expect("付けられること");
    store
        .mark_reply(kept, kept_turn.reply, ReplyMarkKind::Good, true)
        .await
        .expect("付けられること");
    assert_eq!(mark_count(&store).await, 2, "前提");

    sqlx::query("DELETE FROM session WHERE id = ?")
        .bind(gone.get())
        .execute(store.pool())
        .await
        .expect("会話を消せること（印が止めないこと）");

    let left: Vec<(i64, String)> = sqlx::query_as("SELECT message_id, kind FROM message_mark")
        .fetch_all(store.pool())
        .await
        .expect("読めること");
    assert_eq!(left, vec![(kept_turn.reply, "good".to_owned())]);
}

/// **知らない綴りの行（と文字列でない行）は、その印だけ飛ばす。** ページは読め、ほかの印は残る。
///
/// 後の版が種類を足した DB を、前の版で開いた形（ADR-0071 §決定4）。
#[tokio::test]
async fn a_mark_spelled_unknown_is_skipped_and_the_others_stay() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let first = turn(&store, session, "一つ目", "「いち」").await;
    let second = turn(&store, session, "二つ目", "「に」").await;
    store
        .mark_reply(session, first.reply, ReplyMarkKind::TooShort, true)
        .await
        .expect("付けられること");
    store
        .mark_reply(session, second.reply, ReplyMarkKind::Good, true)
        .await
        .expect("付けられること");
    for value in ["'praised'", "42", "X'FF00'", "'Good'"] {
        let sql = format!(
            "INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, {value})"
        );
        // 値はこのテストが書いたリテラルだけ（外からの入力は無い）。
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(first.reply)
            .bind(session.get())
            .execute(store.pool())
            .await
            .unwrap_or_else(|err| panic!("{value} を直接入れられること: {err}"));
    }

    assert_eq!(
        page_marks(&store, session).await,
        vec![
            (first.user, vec![]),
            (first.reply, vec!["too_short"]),
            (second.user, vec![]),
            (second.reply, vec!["good"]),
        ]
    );
    // **付ける口が返す一覧も同じく飛ばす。** 知らない行は消さない。
    let after = store
        .mark_reply(session, first.reply, ReplyMarkKind::Refused, true)
        .await
        .expect("知らない行があっても付けられること");
    assert_eq!(labels(&after), vec!["refused", "too_short"]);
    assert_eq!(mark_count(&store).await, 7, "知らない行も残っていること");
}

/// **利用者の発言に印の行が在っても（DB を直接触った形）、ページはその発言に印を載せない**（ADR-0071 §決定4 ——
/// 利用者の発言の `marks` は空の配列）。隣の返答の印は残る。
#[tokio::test]
async fn a_mark_row_on_a_user_message_is_not_shown() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let first = turn(&store, session, "一つ目", "「いち」").await;
    let second = turn(&store, session, "二つ目", "「に」").await;
    store
        .mark_reply(session, first.reply, ReplyMarkKind::Good, true)
        .await
        .expect("付けられること");
    // **真ん中の利用者の発言**に直接入れる（付ける口は断るので、この形は DB を直接触ったときだけ）。
    sqlx::query("INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, 'refused')")
        .bind(second.user)
        .bind(session.get())
        .execute(store.pool())
        .await
        .expect("直接入れられること");

    assert_eq!(
        page_marks(&store, session).await,
        vec![
            (first.user, vec![]),
            (first.reply, vec!["good"]),
            (second.user, vec![]),
            (second.reply, vec![]),
        ]
    );
}

/// **表の複合外部キーが、ほかの会話の返答を指す行を止める**（`summary` / `generated_image` と同じ縛り）。
#[tokio::test]
async fn the_table_refuses_a_row_whose_session_is_not_the_message_s() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    let other = store.create_session(aoi).await.expect("作成できること");
    let ids = turn(&store, session, "こんにちは", "「やあ」").await;

    let refused = sqlx::query(
        "INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, 'good')",
    )
    .bind(ids.reply)
    .bind(other.get())
    .execute(store.pool())
    .await
    .expect_err("ほかの会話を名乗る行は入らないこと");
    // 別の理由（列の綴り違いなど）で落ちたのではないこと。
    assert!(
        refused.to_string().contains("FOREIGN KEY"),
        "外部キーが止めること: {refused}"
    );

    // 対照: 正しい組は入る。
    sqlx::query("INSERT INTO message_mark (message_id, session_id, kind) VALUES (?, ?, 'good')")
        .bind(ids.reply)
        .bind(session.get())
        .execute(store.pool())
        .await
        .expect("正しい組は入ること");
}
