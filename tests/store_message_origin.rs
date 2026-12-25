//! **`message.origin` の読み書き**（ADR-0070 §決定1・5 / 作業単位 A-28 = marukei/personacore#98）。
//!
//! | 見るもの | テスト |
//! |---|---|
//! | 往復を書く口は、返答の行にだけ出どころを書く（利用者の行は `NULL`） | `the_origin_lands_on_the_reply_row_only` |
//! | 出どころを渡さない口（今までの `append_turn` / `append_message`）は `NULL` | `the_existing_writers_leave_the_origin_null` |
//! | 会話を見せる口は、無い・文字列・読めないを分ける（エラーにしない） | `the_page_tells_absent_text_and_unreadable_apart` |
//! | **会話を組み立てる経路は、壊れた列があっても読める** | `the_history_reads_rows_whose_origin_is_broken` |

use personacore::domain::{CharacterId, DisplayName, Handle, NewMessage, Persona, Role, SessionId};
use personacore::store::{Store, StoredOrigin};
use tempfile::TempDir;

mod common;

use common::fixture_scale;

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

/// 列の生の値（`typeof` と文字列）。
async fn raw_origins(store: &Store, session: SessionId) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as(
        "SELECT role, typeof(origin), CASE WHEN typeof(origin) = 'text' THEN origin END \
         FROM message WHERE session_id = ? ORDER BY id",
    )
    .bind(session.get())
    .fetch_all(store.pool())
    .await
    .expect("列を読めること")
}

/// **返答の行にだけ書く。** 利用者の行は `NULL`。
#[tokio::test]
async fn the_origin_lands_on_the_reply_row_only() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");

    store
        .append_turn_with_origin(
            session,
            &message(Role::User, "こんにちは"),
            &message(Role::Assistant, "「やあ」"),
            Some(r#"{"version":1}"#),
        )
        .await
        .expect("往復を追加できること");

    assert_eq!(
        raw_origins(&store, session).await,
        vec![
            ("user".to_owned(), "null".to_owned(), None),
            (
                "assistant".to_owned(),
                "text".to_owned(),
                Some(r#"{"version":1}"#.to_owned())
            ),
        ]
    );
}

/// **出どころを渡さない口は `NULL` を書く**（今までの書き手が出どころを作らない）。
#[tokio::test]
async fn the_existing_writers_leave_the_origin_null() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");

    store
        .append_turn(
            session,
            &message(Role::User, "一"),
            &message(Role::Assistant, "二"),
        )
        .await
        .expect("往復を追加できること");
    store
        .append_turn_with_origin(
            session,
            &message(Role::User, "三"),
            &message(Role::Assistant, "四"),
            None,
        )
        .await
        .expect("往復を追加できること");
    store
        .append_message(session, &message(Role::Assistant, "五"))
        .await
        .expect("1件を追加できること");

    let kinds: Vec<String> = raw_origins(&store, session)
        .await
        .into_iter()
        .map(|(_, kind, _)| kind)
        .collect();
    assert_eq!(kinds, vec!["null"; 5]);
}

/// **無い・文字列・読めないを分ける。どれでもページはエラーにならない**（ADR-0070 §決定5）。
#[tokio::test]
async fn the_page_tells_absent_text_and_unreadable_apart() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");

    for (user, reply, origin) in [
        ("一", "二", Some("壊れた JSON {")),
        ("三", "四", Some(r#"{"version":1}"#)),
        ("五", "六", None),
    ] {
        store
            .append_turn_with_origin(
                session,
                &message(Role::User, user),
                &message(Role::Assistant, reply),
                origin,
            )
            .await
            .expect("往復を追加できること");
    }
    // **文字列でない値と、UTF-8 でない文字列を直接書く**（この層の外から壊された行）。
    let replies: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM message WHERE role = 'assistant' ORDER BY id")
            .fetch_all(store.pool())
            .await
            .expect("id を読めること");
    sqlx::query("UPDATE message SET origin = X'FF00FE' WHERE id = ?")
        .bind(replies[2])
        .execute(store.pool())
        .await
        .expect("直接書けること");
    let users: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM message WHERE role = 'user' ORDER BY id")
            .fetch_all(store.pool())
            .await
            .expect("id を読めること");
    sqlx::query("UPDATE message SET origin = CAST(X'FF' AS TEXT) WHERE id = ?")
        .bind(users[0])
        .execute(store.pool())
        .await
        .expect("直接書けること");
    sqlx::query("UPDATE message SET origin = 42 WHERE id = ?")
        .bind(users[1])
        .execute(store.pool())
        .await
        .expect("直接書けること");

    let page = store
        .message_page(session, None, 10)
        .await
        .expect("壊れた列があってもページを読めること");
    let origins: Vec<(String, StoredOrigin)> = page
        .messages
        .iter()
        .map(|paged| (paged.message.raw_content.clone(), paged.origin.clone()))
        .collect();
    assert_eq!(
        origins,
        vec![
            ("一".to_owned(), StoredOrigin::Unreadable),
            (
                "二".to_owned(),
                StoredOrigin::Text("壊れた JSON {".to_owned())
            ),
            // **整数は文字列として入る**（列の型が `TEXT` なので、SQLite の型の寄せ方で `'42'` になる）。
            // 見せる口は JSON の形でないので `null` と `warn` にする（`server::reply_origin` の単体テスト）。
            ("三".to_owned(), StoredOrigin::Text("42".to_owned())),
            (
                "四".to_owned(),
                StoredOrigin::Text(r#"{"version":1}"#.to_owned())
            ),
            ("五".to_owned(), StoredOrigin::Absent),
            ("六".to_owned(), StoredOrigin::Unreadable),
        ]
    );
}

/// **会話を組み立てる経路はこの列を読まない**（ADR-0070 §決定5）。壊れた値の行があっても読める。
#[tokio::test]
async fn the_history_reads_rows_whose_origin_is_broken() {
    let (_dir, store) = setup().await;
    let aoi = character(&store, "aoi").await;
    let session = store.create_session(aoi).await.expect("作成できること");
    store
        .append_turn(
            session,
            &message(Role::User, "一"),
            &message(Role::Assistant, "二"),
        )
        .await
        .expect("往復を追加できること");
    sqlx::query("UPDATE message SET origin = X'FF00FE' WHERE session_id = ?")
        .bind(session.get())
        .execute(store.pool())
        .await
        .expect("直接書けること");

    let recent = store
        .recent_messages(session, 10)
        .await
        .expect("壊れた列があっても直近を読めること");
    assert_eq!(recent.len(), 2);
    let history = store
        .recent_history(session)
        .await
        .expect("壊れた列があっても履歴の窓を読めること");
    assert_eq!(history.messages.len(), 2);
}
