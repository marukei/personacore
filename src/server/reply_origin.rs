//! **返答ごとに、何で作ったかを残す**（[ADR-0070](../../docs/adr/0070-each-reply-remembers-what-made-it.md) /
//! 作業単位 A-28 = marukei/personacore#98）。
//!
//! ```text
//! 送る相手を決める（chat） ── 差し替え口の1回の読み（context::FaceClient::pinned_turn）
//!   │                            クライアント・プロファイルの名前・起こした面の記述・版が揃う
//!   ▼
//! ReplyOrigin::for_turn ── 送った要求（ChatRequest）と、その写しが送るサンプラから組む
//!   ▼
//! TurnOrigin ── TurnSink が持ち回り、返答の行の `origin` に書く（store::append_turn_with_origin）
//!   ▼
//! GET .../messages ── 見せる口だけが読む（decode）。読めなければ null と warn 1行
//! ```
//!
//! # 出どころは、送る相手を決めた時点のもの（§決定4）
//!
//! **プロファイルの名前・gguf・adapters は、クライアントと同じ錠・同じ値から読む**（[`FaceOrigin`] は
//! `context::FaceClient` の中でクライアントと一緒に入れ替わる）。保存するときの「いま選ばれている名前」
//! （`switch::Switcher::selected_profile`）は読まない —— あちらは差し替えを終えた後に書かれ、
//! クライアントは面ごとに差し替わるので、別々に読むと食い違いうる。
//!
//! **名乗った名前（`answered_name`）は観測の側**（`context::SharedUpstream`）にあり、モデルが載った後に書かれる。
//! 世代（`context::FaceGeneration`）を写しより先に読み、**写しの版と世代の版が同じときだけ**採る。違えば `null`
//! （差し替えを跨いだターンで、前の上流の名前を新しい上流の返答に付けない）。
//!
//! # 残さないもの（§決定3）
//!
//! **宛先（`endpoint`）と鍵は、どの形でも残さない**（この型に欄が無い）。`args` は
//! [`crate::domain::adapter_args`] が拾う5つだけで、ファイルはファイル名だけ。
//! `model` と `answered_name` は**パスに見えるときだけ**ファイル名にする（`upstream::shown_name` —— `GET /admin/upstream`
//! と同じ規則 / §決定2）。`answered_name` は外から来る値なので、512 バイトを超えたら `null`。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::upstreams::FaceLaunch;
use crate::domain::{AdapterArg, Role, adapter_args, file_name_of};
use crate::llm::{ChatRequest, ReasoningEffort, SentSamplers};
use crate::store::StoredOrigin;

/// **この形の版**（§決定1）。形を変えたら上げる。**読む口はこの版だけを読む**（違えば `null` と `warn`）。
pub(in crate::server) const ORIGIN_VERSION: u32 = 1;

/// **見せる口が、読めない出どころを `null` にしたと言う行**（§決定5）。テストがこの綴りで数える。
pub(in crate::server) const UNREADABLE_ORIGIN_LINE: &str =
    "返答の出どころを読めなかったので、null として返します";

/// **名乗った名前の上限（バイト）**（§決定2）。超えたら `null`（切り詰めた名前は別のモデルの名前と見分けられない）。
const ANSWERED_NAME_LIMIT_BYTES: usize = 512;

// ----------------------------------------------------------------------
// 差し替え口が持つもの
// ----------------------------------------------------------------------

/// **起こした面の記述のうち、出どころに残すもの**（gguf のファイル名と、拾った引数 / §決定2・3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::server) struct LaunchOrigin {
    gguf: String,
    adapters: Vec<AdapterArg>,
}

impl LaunchOrigin {
    /// 起こす面の記述から作る。**gguf はファイル名だけ、`args` は5つの引数だけ。**
    pub(in crate::server) fn of(launch: &FaceLaunch) -> Self {
        Self {
            gguf: file_name_of(&launch.gguf().to_string_lossy()).to_owned(),
            adapters: adapter_args(launch.extra_args()),
        }
    }

    /// **テスト専用。** gguf の綴りと `args` から直に作る（[`Self::of`] と同じく、ファイル名と5つの引数だけ）。
    #[cfg(test)]
    pub(in crate::server) fn for_tests(gguf: &str, args: &[&str]) -> Self {
        Self {
            gguf: file_name_of(gguf).to_owned(),
            adapters: adapter_args(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>()),
        }
    }
}

/// **差し替え口が、クライアントと同じ錠の中で持つ出どころの材料**（§決定4）。
///
/// | 欄 | 書く人 |
/// |---|---|
/// | `epoch` | 差し替え（`context::install_face`）。観測の版（`context::SharedUpstream`）と同じ値 |
/// | `profile` | 起動（`App::serve`）と差し替え。**触らない面は名前だけを替える**（クライアントは同じ） |
/// | `launch` | 起動（計画の面を待ち受けの直後に起こす起動だけ）と差し替え（起こす面だけ） |
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::server) struct FaceOrigin {
    epoch: u64,
    profile: Option<Arc<str>>,
    launch: Option<LaunchOrigin>,
}

impl FaceOrigin {
    /// 差し替えた面の材料。
    pub(in crate::server) fn new(
        epoch: u64,
        profile: Option<Arc<str>>,
        launch: Option<LaunchOrigin>,
    ) -> Self {
        Self {
            epoch,
            profile,
            launch,
        }
    }

    /// クライアントと一緒に入れた版。
    pub(in crate::server) const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// **名前だけを替えた写し**（クライアントも版も起こした面の記述も変えない）。
    #[must_use]
    pub(in crate::server) fn renamed(&self, profile: Option<&str>) -> Self {
        Self {
            profile: profile.map(Arc::from),
            ..self.clone()
        }
    }

    /// **起こした面の記述だけを替えた写し**（起動時に計画の面を起こしたとき）。
    #[must_use]
    pub(in crate::server) fn launched(&self, launch: Option<LaunchOrigin>) -> Self {
        Self {
            launch,
            ..self.clone()
        }
    }

    /// プロファイルの名前。
    pub(in crate::server) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }
}

/// **1ターンの写しと一緒に読んだもの**（`context::FaceClient::pinned_turn`）。
///
/// **同じ錠の1回の読み**から作るので、クライアント・依頼するモデル・サンプラ・材料が食い違わない。
#[derive(Debug, Clone)]
pub(in crate::server) struct TurnFace {
    origin: Arc<FaceOrigin>,
    model: String,
    samplers: SentSamplers,
}

impl TurnFace {
    pub(in crate::server) const fn new(
        origin: Arc<FaceOrigin>,
        model: String,
        samplers: SentSamplers,
    ) -> Self {
        Self {
            origin,
            model,
            samplers,
        }
    }

    /// 写しと一緒に読んだ材料（版を世代と突き合わせる / `context::FaceGeneration::name_for`）。
    pub(in crate::server) fn origin(&self) -> &FaceOrigin {
        &self.origin
    }
}

// ----------------------------------------------------------------------
// 残す形（DB の JSON と、見せる口の応答で同じ形）
// ----------------------------------------------------------------------

/// **返答の出どころ**（ADR-0070 §決定2）。DB の `message.origin` に JSON で入り、会話を見せる口がそのまま返す。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub(in crate::server) struct ReplyOrigin {
    /// この形の版（いまは 1）。
    version: u32,
    /// personacore の版（`--version` が言うものと同じ）。
    personacore: String,
    /// 選ばれていたプロファイルの名前。選んでいなければ `null`（環境変数の既定で起きた起動）。
    #[schema(required = true)]
    profile: Option<String>,
    /// 依頼したモデルの綴り。パスに見えるときはファイル名だけ（`vendor/model` の形は切らない）。
    model: String,
    /// 上流が名乗った名前。パスに見えるときはファイル名だけ。分からないときと、512 バイトを超えるときは `null`。
    #[schema(required = true)]
    answered_name: Option<String>,
    /// personacore が起こした面なら、gguf のファイル名。起こしていなければ `null`。
    #[schema(required = true)]
    gguf: Option<String>,
    /// 起こした面の `args` のうち、重みや内部の値を変える引数だけ（起こしていなければ空）。
    adapters: Vec<ReplyOriginAdapter>,
    /// その回に実際に送った値。
    sent: ReplyOriginSent,
    /// **空の本文を自動で引き直した回数**（0〜2 / [ADR-0073](../../docs/adr/0073-when-a-reply-stays-empty.md) §決定2 /
    /// 作業単位 A-30 = marukei/personacore#107）。開けなかった引き直しも数える。引き直さなかった回は 0。
    /// **この欄より前の行は `null`**（`version` は 1 のまま —— 欄を足しただけで、古い読み手は知らない欄を読み飛ばす）。
    ///
    /// **書くのは保存の時点**（[`TurnOrigin::stored`]）。回数は送った後でしか分からない。
    #[serde(default)]
    #[schema(required = true, minimum = 0, maximum = 2)]
    empty_retries: Option<u8>,
}

/// 拾った引数1つ（ADR-0070 §決定3）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub(in crate::server) struct ReplyOriginAdapter {
    /// 引数の綴り（`--lora` / `--lora-scaled` / `--control-vector` / `--control-vector-scaled` /
    /// `--control-vector-layer-range`）。
    #[schema(schema_with = adapter_arg_schema)]
    arg: String,
    /// 値。ファイルはファイル名だけ、強さの数はそのまま。値の無い引数は空。
    values: Vec<String>,
}

/// その回に実際に送った値（ADR-0070 §決定2）。**プロファイルに書いた値ではない。**
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub(in crate::server) struct ReplyOriginSent {
    /// 温度。送らなかった回は `null`（上流の既定に任せた）。
    #[schema(required = true)]
    temperature: Option<f32>,
    /// 繰り返しの罰。
    repeat_penalty: f32,
    /// 出現の罰。
    presence_penalty: f32,
    /// 思考の量（`"none"` / `"low"`）。
    #[schema(schema_with = reasoning_effort_schema)]
    reasoning_effort: String,
    /// 返答の上限。送らなかった回は `null`。
    #[schema(required = true)]
    max_tokens: Option<u32>,
    /// 終わりのトークンの調整。送らなかった回は `null`（条件が揃った回にだけ送る / ADR-0066 §決定2）。
    #[schema(required = true)]
    end_token_bias: Option<ReplyOriginEndTokenBias>,
}

/// 拾う引数の綴り（仕様書の `enum`。拾う側の一覧そのもの）。
fn adapter_arg_schema() -> utoipa::openapi::Object {
    super::openapi::closed_string(crate::domain::ADAPTER_ARGS)
}

/// 送る思考の量の綴り（仕様書の `enum`。線に載る綴りの一覧そのもの）。
fn reasoning_effort_schema() -> utoipa::openapi::Object {
    super::openapi::closed_string(ReasoningEffort::ALL.map(ReasoningEffort::as_str))
}

/// 送った終わりのトークンの調整。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub(in crate::server) struct ReplyOriginEndTokenBias {
    /// トークンの番号。
    token: u32,
    /// 足した値。
    bias: f32,
}

impl ReplyOrigin {
    /// **そのターンの出どころを組む。純粋関数。**
    ///
    /// * `face` —— 送る相手の写しと同じ1回の読みで得たもの。
    /// * `answered_name` —— 世代の名乗った名前を、**版が同じと確かめられたときだけ**（`context::FaceGeneration::name_for`）。
    /// * `request` —— 実際に送った要求（空の本文の引き直しも同じ要求を送る / §決定4）。
    pub(in crate::server) fn for_turn(
        face: &TurnFace,
        answered_name: Option<&str>,
        request: &ChatRequest,
    ) -> Self {
        let origin = &face.origin;
        let (gguf, adapters) = origin.launch.as_ref().map_or_else(
            || (None, Vec::new()),
            |launch| {
                (
                    Some(launch.gguf.clone()),
                    launch
                        .adapters
                        .iter()
                        .map(|adapter| ReplyOriginAdapter {
                            arg: adapter.arg.to_owned(),
                            values: adapter.values.clone(),
                        })
                        .collect(),
                )
            },
        );
        Self {
            version: ORIGIN_VERSION,
            personacore: super::fresh::VERSION_LINE.to_owned(),
            profile: origin.profile().map(str::to_owned),
            // **パスに見えるときだけファイル名**（`GET /admin/upstream` と同じ規則 / §決定2）。
            model: super::upstream::shown_name(&face.model).to_owned(),
            // **外から来る値なので上限を持つ。** 上限はファイル名にした後の、残す綴りで見る。切り詰めない。
            // 区切りで終わる綴りは空になるので、名乗っていないのと同じ `null`。
            answered_name: answered_name
                .map(super::upstream::shown_name)
                .filter(|name| !name.is_empty() && name.len() <= ANSWERED_NAME_LIMIT_BYTES)
                .map(str::to_owned),
            gguf,
            adapters,
            sent: ReplyOriginSent {
                temperature: request.temperature,
                repeat_penalty: face.samplers.repeat_penalty(),
                presence_penalty: face.samplers.presence_penalty(),
                reasoning_effort: request.sent_reasoning_effort().to_owned(),
                max_tokens: request.max_tokens,
                end_token_bias: request.end_token_bias.map(|bias| ReplyOriginEndTokenBias {
                    token: bias.token(),
                    bias: bias.bias(),
                }),
            },
            // **送る前には分からない**（保存の時点で [`TurnOrigin::stored`] が入れる）。
            empty_retries: None,
        }
    }

    /// **保存の行に添えるもの**にする。JSON にするのは保存の時点（[`TurnOrigin::stored`]）。
    pub(in crate::server) fn into_turn_origin(self) -> TurnOrigin {
        TurnOrigin {
            profile: self.profile.clone(),
            adapters: self.adapters.len(),
            origin: Some(self),
        }
    }

    /// **引き直しの回数を入れた写し**（保存の時点 / ADR-0073 §決定2）。
    fn after_retries(self, empty_retries: u8) -> Self {
        Self {
            empty_retries: Some(empty_retries),
            ..self
        }
    }

    /// **保存された出どころを読む**（会話を見せる口だけが呼ぶ / §決定5）。
    ///
    /// | 保存されていたもの | 返すもの |
    /// |---|---|
    /// | `NULL` | `None`（`warn` は出さない —— 利用者の発言と、残っていない返答） |
    /// | 返答の行の、この版の形 | `Some` |
    /// | **それ以外**（JSON でない・版が違う・形が違う・文字列でない・**利用者の行に値がある**・決まった綴りの欄（`arg` / `reasoning_effort`）に別の綴りがある・**有限でない数**がある・**引き直しの回数が 0〜2 の外**（ADR-0073 §決定2）） | `None` と **`warn` 1行** |
    ///
    /// `warn` に中身は載せない（利用者の環境の綴りを含みうる）。どの行かは `message_id` で引ける。
    pub(in crate::server) fn decode(
        message_id: i64,
        role: Role,
        stored: &StoredOrigin,
    ) -> Option<Self> {
        let failure = match (role, stored) {
            (_, StoredOrigin::Absent) => return None,
            (Role::User, _) => "利用者の発言の行に値があります",
            (Role::Assistant, StoredOrigin::Unreadable) => "文字列ではありません",
            (Role::Assistant, StoredOrigin::Text(text)) => match Self::parse(text) {
                Ok(origin) => return Some(origin),
                Err(reason) => reason,
            },
        };
        tracing::warn!(message_id, reason = %failure, "{UNREADABLE_ORIGIN_LINE}");
        None
    }

    /// JSON を読み、版を確かめる。**理由は定数文字列**（中身を載せない）。
    fn parse(text: &str) -> Result<Self, &'static str> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "JSON として読めません")?;
        if value.get("version").and_then(serde_json::Value::as_u64)
            != Some(u64::from(ORIGIN_VERSION))
        {
            return Err("版が違います");
        }
        let origin: Self = serde_json::from_value(value).map_err(|_| "形が違います")?;
        origin.within_the_closed_shape()?;
        Ok(origin)
    }

    /// **型では断れない値を断る**（§決定5）。`arg` と `reasoning_effort` は文字列として読めてしまい、
    /// `f32` は範囲の外の数（`1e39`）を無限大として読んでしまう。**理由は定数文字列。**
    fn within_the_closed_shape(&self) -> Result<(), &'static str> {
        if !self
            .adapters
            .iter()
            .all(|adapter| crate::domain::ADAPTER_ARGS.contains(&adapter.arg.as_str()))
        {
            return Err("拾う引数でない綴りがあります");
        }
        if !ReasoningEffort::ALL
            .iter()
            .any(|effort| effort.as_str() == self.sent.reasoning_effort)
        {
            return Err("思考の量の綴りが違います");
        }
        let sent = &self.sent;
        let numbers = [
            sent.temperature,
            Some(sent.repeat_penalty),
            Some(sent.presence_penalty),
            sent.end_token_bias.map(|bias| bias.bias),
        ];
        if numbers
            .into_iter()
            .flatten()
            .any(|number| !number.is_finite())
        {
            return Err("有限でない数があります");
        }
        // **引き直しの回数は 0〜2**（ADR-0073 §決定2）。`u8` は 3〜255 を読めてしまう。範囲の外は、ほかの閉じた欄と同じく
        // 出どころごと読めない値にする（会話は止めない / ADR-0070 §決定5）。上限は引き直しの側の定数そのもの。
        if self
            .empty_retries
            .is_some_and(|retries| retries > super::empty_retry::MAX_RETRIES)
        {
            return Err("引き直しの回数が範囲の外です");
        }
        Ok(())
    }
}

/// **保存の行に添えるもの**（`TurnSink` が持ち回る）。
///
/// `origin` を保存の時点で JSON にして、返答の行の `origin` に入れる（[`Self::stored`]）。
/// `profile` と `adapters` は「応答を分解しました」の行の欄（§決定6）。
#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::server) struct TurnOrigin {
    /// 組めなかった回（差し替え口を持たない起動）は `None`。
    origin: Option<ReplyOrigin>,
    profile: Option<String>,
    adapters: usize,
}

impl TurnOrigin {
    /// **返答の行に書く JSON**（無ければ `NULL`）。**引き直しの回数をここで入れる**（ADR-0073 §決定2 ——
    /// 回数は送った後、保存の時点でしか分からない / `turn::TurnSink::persist`）。
    ///
    /// JSON にできなければ `None` と `warn` 1行（往復は保存する / ADR-0070 §決定5）。
    pub(in crate::server) fn stored(&self, empty_retries: u8) -> Option<String> {
        let origin = self.origin.clone()?.after_retries(empty_retries);
        match serde_json::to_string(&origin) {
            Ok(json) => Some(json),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "返答の出どころを JSON にできませんでした（出どころなしで保存します）"
                );
                None
            }
        }
    }

    /// プロファイルの名前（ログの欄）。
    pub(in crate::server) fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// 拾った引数の数（ログの欄）。
    pub(in crate::server) const fn adapters(&self) -> usize {
        self.adapters
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{EndTokenBias, Sampling};

    fn launch_origin(args: &[&str]) -> LaunchOrigin {
        LaunchOrigin::for_tests("model.gguf", args)
    }

    /// 書かれる JSON の文字列を読み直した値。
    fn as_written(origin: &ReplyOrigin) -> serde_json::Value {
        serde_json::from_str(&serde_json::to_string(origin).expect("JSON にできること"))
            .expect("JSON として読めること")
    }

    fn face(origin: FaceOrigin) -> TurnFace {
        face_asking_for("the-model", origin)
    }

    fn face_asking_for(model: &str, origin: FaceOrigin) -> TurnFace {
        TurnFace::new(
            Arc::new(origin),
            model.to_owned(),
            Sampling::default().sent_samplers(),
        )
    }

    /// `model` と `answered_name` の2欄だけを、書かれる JSON から読む。
    fn names_of(
        model: &str,
        answered_name: Option<&str>,
    ) -> (serde_json::Value, serde_json::Value) {
        let json = as_written(&ReplyOrigin::for_turn(
            &face_asking_for(model, FaceOrigin::default()),
            answered_name,
            &ChatRequest::new(vec![]),
        ));
        (json["model"].clone(), json["answered_name"].clone())
    }

    /// **`model` と `answered_name` は、パスに見えるときだけファイル名にする**（ADR-0070 §決定2）。
    /// 判定は `GET /admin/upstream` が名乗った名前を短くするときと同じ規則（`upstream::looks_like_a_path`）。
    /// **`発行元/モデル` の形は切らない**（短くすると、上流が名乗っていない綴りになる）。
    #[test]
    fn only_a_name_that_looks_like_a_path_is_cut_to_its_file_name() {
        for (written, kept) in [
            (r"C:\Users\taro\models\x.gguf", "x.gguf"),
            ("C:/Users/taro/models/x.gguf", "x.gguf"),
            ("/home/taro/models/y.gguf", "y.gguf"),
            (r"models\deep", "deep"),
            ("taro/models/z.gguf", "z.gguf"),
            ("mistralai/devstral-small", "mistralai/devstral-small"),
            ("plain-model", "plain-model"),
        ] {
            assert_eq!(
                names_of(written, Some(written)),
                (serde_json::json!(kept), serde_json::json!(kept)),
                "{written}"
            );
        }
    }

    /// **名乗った名前は 512 バイトを超えたら `null`**（ADR-0070 §決定2。外から来る値なので上限を持つ）。
    /// **切り詰めない**（切った名前は別のモデルの名前と見分けられない）。数えるのは文字ではなくバイト。
    /// 依頼した `model` は利用者が書いた値で、こちらは切らない。
    #[test]
    fn an_answered_name_over_512_bytes_is_null() {
        let at_the_limit = "a".repeat(512);
        let over_the_limit = "a".repeat(513);
        // 171 文字・513 バイト（文字で数えると上限の内に見える）。
        let wide_over = "\u{3042}".repeat(171);
        assert_eq!(wide_over.len(), 513, "前提");
        assert_eq!(
            names_of("m", Some(&at_the_limit)).1,
            serde_json::json!(at_the_limit),
            "512 バイトちょうどは残す"
        );
        assert_eq!(
            names_of("m", Some(&over_the_limit)).1,
            serde_json::Value::Null
        );
        assert_eq!(names_of("m", Some(&wide_over)).1, serde_json::Value::Null);
        // 上限は、ファイル名にした後の綴りで見る（残すのはそちら）。
        let long_dir = format!("/{}/x.gguf", "d".repeat(600));
        assert_eq!(
            names_of("m", Some(&long_dir)).1,
            serde_json::json!("x.gguf")
        );
        // 区切りで終わる綴りは空になるので、名乗っていないのと同じ（`null`）。
        assert_eq!(names_of("m", Some("/models/")).1, serde_json::Value::Null);
        assert_eq!(
            names_of(&over_the_limit, None).0,
            serde_json::json!(over_the_limit)
        );
    }

    /// **欄の形を固定する**（DB に入る JSON の形 —— 変えたら版を上げる）。
    #[test]
    fn the_stored_shape_is_fixed() {
        let request = ChatRequest {
            temperature: Some(0.7),
            max_tokens: Some(512),
            reasoning_effort: ReasoningEffort::parse("low"),
            end_token_bias: EndTokenBias::parse(2, -1.5),
            ..ChatRequest::new(vec![])
        };
        let origin = ReplyOrigin::for_turn(
            &face(FaceOrigin::new(
                3,
                Some(Arc::from("split")),
                Some(launch_origin(&["--lora", r"C:\Users\someone\a.gguf"])),
            )),
            // **起こした gguf（`model.gguf`）と違う綴りにする**（同じだと、名乗った名前の代わりに gguf を書く取り違えが緑で通る）。
            Some(r"C:\Users\someone\models\answered.gguf"),
            &request,
        );
        // **文字列を通す**（DB と応答に乗るのは文字列。`to_value` は `f32` を `f64` へ広げた値になる）。
        // **書くのは保存の時点**（引き直しの回数はそこで決まる / ADR-0073 §決定2）。1 回の腕で見る（0 と取り違えない）。
        let stored = origin.clone().into_turn_origin();
        let written = stored.stored(1).expect("JSON にできること");
        let json: serde_json::Value = serde_json::from_str(&written).expect("JSON であること");
        assert_eq!(
            json,
            serde_json::json!({
                "version": 1,
                "personacore": super::super::fresh::VERSION_LINE,
                "profile": "split",
                "model": "the-model",
                "answered_name": "answered.gguf",
                "gguf": "model.gguf",
                "adapters": [{"arg": "--lora", "values": ["a.gguf"]}],
                "sent": {
                    "temperature": 0.7,
                    "repeat_penalty": 1.1,
                    "presence_penalty": 0.0,
                    "reasoning_effort": "low",
                    "max_tokens": 512,
                    "end_token_bias": {"token": 2, "bias": -1.5},
                },
                "empty_retries": 1,
            })
        );
        // **読み戻せる**（見せる口が同じ形で返す）。
        let decoded = ReplyOrigin::decode(1, Role::Assistant, &StoredOrigin::Text(written))
            .expect("読めること");
        assert_eq!(decoded, origin.after_retries(1));
        assert_eq!(decoded.empty_retries, Some(1));
        assert_eq!(stored.profile(), Some("split"));
        assert_eq!(stored.adapters(), 1);
    }

    /// **引き直しの回数は、保存の時点で渡された値がそのまま入る**（ADR-0073 §決定2。0 の回も書く）。
    #[test]
    fn the_retry_count_is_written_as_given_including_zero() {
        let stored = ReplyOrigin::for_turn(
            &face(FaceOrigin::default()),
            None,
            &ChatRequest::new(vec![]),
        )
        .into_turn_origin();
        for (given, expected) in [
            (0, serde_json::json!(0)),
            (1, serde_json::json!(1)),
            (2, serde_json::json!(2)),
        ] {
            let json: serde_json::Value =
                serde_json::from_str(&stored.stored(given).expect("JSON にできること"))
                    .expect("JSON であること");
            assert_eq!(json["empty_retries"], expected, "{given}");
        }
        // **出どころを組めなかった回は、回数があっても `NULL`**（往復は保存する / ADR-0070 §決定5）。
        assert_eq!(TurnOrigin::default().stored(2), None);
    }

    /// **欄の無い古い行は `null` として読む**（ADR-0073 §決定2。`version` は 1 のまま）。`warn` は出さない。
    #[test]
    fn an_old_row_without_the_retry_count_reads_as_null() {
        let mut old: serde_json::Value = serde_json::from_str(
            &ReplyOrigin::for_turn(
                &face(FaceOrigin::default()),
                None,
                &ChatRequest::new(vec![]),
            )
            .into_turn_origin()
            .stored(2)
            .expect("JSON にできること"),
        )
        .expect("JSON であること");
        assert!(
            old.as_object_mut()
                .expect("オブジェクトであること")
                .remove("empty_retries")
                .is_some(),
            "前提: 新しい行には欄がある"
        );
        let output = crate::testlog::captured_under_default_filter(|| {
            let decoded =
                ReplyOrigin::decode(3, Role::Assistant, &StoredOrigin::Text(old.to_string()))
                    .expect("古い行も読めること");
            assert_eq!(decoded.empty_retries, None);
            // **応答では欄が `null` として出る**（無い欄にしない）。
            assert_eq!(
                as_written(&decoded)["empty_retries"],
                serde_json::Value::Null
            );
        });
        assert!(!output.contains(UNREADABLE_ORIGIN_LINE), "{output}");
    }

    /// **範囲の外の回数（0〜2 の外・整数でない・文字列）は読めない値**（ADR-0070 §決定5 の考え方 / ADR-0073 §決定2）。
    ///
    /// 出どころ全体を `null` にして `warn` 1行（ほかの閉じた欄と同じ扱い）。会話は止めない。
    #[test]
    fn a_retry_count_outside_zero_to_two_is_unreadable() {
        let good: serde_json::Value = serde_json::from_str(
            &ReplyOrigin::for_turn(
                &face(FaceOrigin::default()),
                None,
                &ChatRequest::new(vec![]),
            )
            .into_turn_origin()
            .stored(0)
            .expect("JSON にできること"),
        )
        .expect("JSON であること");
        let with = |raw: &str| -> String {
            let mut json = good.clone();
            json["empty_retries"] = serde_json::json!("pc-a30-placeholder");
            json.to_string().replace("\"pc-a30-placeholder\"", raw)
        };
        for raw in ["3", "255", "256", "-1", "1.5", "\"1\"", "true", "[]"] {
            let stored = with(raw);
            let output = crate::testlog::captured_under_default_filter(|| {
                assert_eq!(
                    ReplyOrigin::decode(9, Role::Assistant, &StoredOrigin::Text(stored.clone())),
                    None,
                    "{raw}: {stored}"
                );
            });
            let warned: Vec<&str> = output
                .lines()
                .filter(|line| line.contains(UNREADABLE_ORIGIN_LINE))
                .collect();
            assert_eq!(warned.len(), 1, "{raw}: warn は1行: {output}");
            assert!(warned[0].contains("message_id=9"), "{raw}: {}", warned[0]);
        }
        // 対照: 境目の内側（0 / 2）と `null` は読める。
        for raw in ["0", "2", "null"] {
            assert!(
                ReplyOrigin::decode(9, Role::Assistant, &StoredOrigin::Text(with(raw))).is_some(),
                "{raw}"
            );
        }
    }

    /// **知らない欄は読み飛ばす**（ADR-0073 §決定2 —— 古い版の personacore が新しい行を読んでも止まらない）。
    ///
    /// 古い版の読み手は、この型から `empty_retries` を除いたもので、どちらも `deny_unknown_fields` を持たない
    /// （A-28 の `ReplyOrigin` の derive を読んで確かめた）。ここではいまの読み手に、知らない欄を植えて通す。
    #[test]
    fn an_unknown_field_is_skipped() {
        let mut json: serde_json::Value = serde_json::from_str(
            &ReplyOrigin::for_turn(
                &face(FaceOrigin::default()),
                None,
                &ChatRequest::new(vec![]),
            )
            .into_turn_origin()
            .stored(1)
            .expect("JSON にできること"),
        )
        .expect("JSON であること");
        json["pc_a30_field_from_a_later_version"] = serde_json::json!({"x": 1});
        json["sent"]["pc_a30_nested_field"] = serde_json::json!(true);
        let decoded =
            ReplyOrigin::decode(1, Role::Assistant, &StoredOrigin::Text(json.to_string()))
                .expect("知らない欄があっても読めること");
        assert_eq!(decoded.empty_retries, Some(1));
    }

    /// **プロファイルに書いた鍵・個人のパス・宛先の利用者名とパスワードは、残す形のどこにも出ない**（§決定3）。
    ///
    /// 本物のプロファイルの読み手（`parse_profiles`）から起こす面の記述を作り、[`LaunchOrigin::of`] を通す。
    /// 引数の綴りは、起こす llama.cpp の版（b13681）の `--help` が受ける形
    /// （`--lora FNAME`・`--lora-scaled FNAME:SCALE,...`・`--control-vector FNAME`・
    /// `--control-vector-scaled FNAME:SCALE,...`・`--control-vector-layer-range START END`）。
    #[test]
    fn secrets_in_the_profile_never_reach_the_stored_origin() {
        const SECRETS: [&str; 8] = [
            "pc-a28-api-key",
            "pc-a28-hf-token",
            "pc-a28-user",
            "pc-a28-password",
            "someone",
            "private-dir",
            "home-of",
            "127.0.0.1",
        ];
        let source = serde_json::json!({
            "picked": {
                "main": {
                    "endpoint": "http://pc-a28-user:pc-a28-password@127.0.0.1:18080/v1",
                    "model": "the-model",
                    // **`api_key` は書かない**（宛先のユーザー情報と同居させると、読み手が断る）。鍵は `args` 側に置く。
                    "gguf": r"C:\Users\someone\private-dir\base.gguf",
                    "args": [
                        "--api-key", "pc-a28-api-key",
                        "--hf-token=pc-a28-hf-token",
                        r"--lora=C:\Users\someone\private-dir\x.gguf",
                        "--lora", r"C:\Users\someone\a.gguf,/home/home-of/b.gguf",
                        "--lora-scaled", r"C:\Users\someone\private-dir\c.gguf:0.5,/home/home-of/d.gguf:1.25",
                        "--control-vector-scaled", "/home/home-of/cv.gguf:-0.8",
                        "--control-vector-layer-range", "10", "20",
                        "--control-vector",
                    ],
                },
            },
        });
        let profiles = crate::server::parse_profiles(&source.to_string(), None)
            .expect("植えたプロファイルが読めること");
        let profile = profiles.select("picked").expect("在ること");
        let [launch] = profile.launches() else {
            panic!("前提: 起こす子は1つ: {:?}", profile.launches());
        };
        let origin = ReplyOrigin::for_turn(
            &face(FaceOrigin::new(
                1,
                Some(Arc::from("picked")),
                Some(LaunchOrigin::of(launch.launch())),
            )),
            Some(r"C:\Users\someone\private-dir\base.gguf"),
            &ChatRequest::new(vec![]),
        );
        let stored = origin
            .into_turn_origin()
            .stored(0)
            .expect("JSON にできること");
        for secret in SECRETS {
            assert!(!stored.contains(secret), "{secret} が残った: {stored}");
        }
        let json: serde_json::Value = serde_json::from_str(&stored).expect("JSON であること");
        assert_eq!(json["gguf"], "base.gguf");
        assert_eq!(json["answered_name"], "base.gguf");
        assert_eq!(
            json["adapters"],
            serde_json::json!([
                {"arg": "--lora", "values": ["x.gguf"]},
                {"arg": "--lora", "values": ["a.gguf", "b.gguf"]},
                {"arg": "--lora-scaled", "values": ["c.gguf:0.5", "d.gguf:1.25"]},
                {"arg": "--control-vector-scaled", "values": ["cv.gguf:-0.8"]},
                {"arg": "--control-vector-layer-range", "values": ["10", "20"]},
                {"arg": "--control-vector", "values": []},
            ]),
            "拾う引数・ファイル名・強さ・値の無い末尾の引数"
        );
    }

    /// **起こしていない面・選んでいない起動・名前の分からない回**は `null`、adapters は空。
    #[test]
    fn an_external_face_has_no_gguf_and_no_adapters() {
        let origin = ReplyOrigin::for_turn(
            &face(FaceOrigin::default()),
            None,
            &ChatRequest::new(vec![]),
        );
        let json = as_written(&origin);
        assert_eq!(json["profile"], serde_json::Value::Null);
        assert_eq!(json["answered_name"], serde_json::Value::Null);
        assert_eq!(json["gguf"], serde_json::Value::Null);
        assert_eq!(json["adapters"], serde_json::json!([]));
        assert_eq!(json["sent"]["temperature"], serde_json::Value::Null);
        assert_eq!(json["sent"]["max_tokens"], serde_json::Value::Null);
        assert_eq!(json["sent"]["end_token_bias"], serde_json::Value::Null);
        assert_eq!(json["sent"]["reasoning_effort"], "none");
        assert_eq!(origin.into_turn_origin().adapters(), 0);
    }

    /// **名前だけを替えても、版と起こした面の記述は残る**（触らない面 / §決定4）。
    #[test]
    fn renaming_keeps_the_epoch_and_the_launch() {
        let before = FaceOrigin::new(
            5,
            Some(Arc::from("a")),
            Some(launch_origin(&["--lora", "x"])),
        );
        let after = before.renamed(Some("b"));
        assert_eq!(after.epoch(), 5);
        assert_eq!(after.profile(), Some("b"));
        assert_eq!(after.launch, before.launch);
        assert_eq!(before.renamed(None).profile(), None);
    }

    /// **読めない値は `null`**（JSON でない・版が違う・形が違う・文字列でない・利用者の行に値がある）。
    /// **`NULL` は `null`**（どちらの役割でも）。
    #[test]
    fn what_cannot_be_read_is_none() {
        let good = serde_json::to_string(&ReplyOrigin::for_turn(
            &face(FaceOrigin::default()),
            None,
            &ChatRequest::new(vec![]),
        ))
        .expect("JSON にできること");
        let mut other_version: serde_json::Value =
            serde_json::from_str(&good).expect("JSON であること");
        other_version["version"] = serde_json::json!(2);
        let mut missing: serde_json::Value = serde_json::from_str(&good).expect("JSON であること");
        missing
            .as_object_mut()
            .expect("オブジェクトであること")
            .remove("sent");
        for (role, stored) in [
            (Role::Assistant, StoredOrigin::Text("壊れた {".to_owned())),
            (
                Role::Assistant,
                StoredOrigin::Text(other_version.to_string()),
            ),
            (Role::Assistant, StoredOrigin::Text(missing.to_string())),
            (Role::Assistant, StoredOrigin::Text("null".to_owned())),
            (Role::Assistant, StoredOrigin::Text("[1]".to_owned())),
            (Role::Assistant, StoredOrigin::Unreadable),
            (Role::User, StoredOrigin::Text(good.clone())),
            (Role::User, StoredOrigin::Absent),
            (Role::Assistant, StoredOrigin::Absent),
        ] {
            assert_eq!(
                ReplyOrigin::decode(1, role, &stored),
                None,
                "{role:?} {stored:?}"
            );
        }
        assert!(
            ReplyOrigin::decode(1, Role::Assistant, &StoredOrigin::Text(good)).is_some(),
            "対照: 正しい値は読める"
        );
    }

    /// **決まった綴りしか入らない欄に別の綴りがあるときと、有限でない数があるときも、読めない値**（ADR-0070 §決定5）。
    ///
    /// 型の上では読めてしまう（`arg` と `reasoning_effort` は文字列、`1e39` は `f32` で無限大になる）ので、
    /// 読んだ後に確かめる。どれも `null` と `warn` 1行。
    #[test]
    fn a_value_outside_the_closed_spellings_or_not_finite_is_none() {
        let request = ChatRequest {
            temperature: Some(0.7),
            reasoning_effort: ReasoningEffort::parse("low"),
            end_token_bias: EndTokenBias::parse(2, -1.5),
            ..ChatRequest::new(vec![])
        };
        let good: serde_json::Value = as_written(&ReplyOrigin::for_turn(
            &face(FaceOrigin::new(
                1,
                None,
                Some(launch_origin(&["--lora", "a.gguf"])),
            )),
            None,
            &request,
        ));
        // 数は JSON の綴りのまま入れる（`1e39` を `f64` にしてから書くと無限大になり、JSON にできない）。
        const PLACEHOLDER: &str = "pc-a28-placeholder";
        let broken = |path: &[&str], value: &str| -> String {
            let mut json = good.clone();
            let slot = path
                .iter()
                .fold(&mut json, |at, key| match key.parse::<usize>() {
                    Ok(index) => &mut at[index],
                    Err(_) => &mut at[*key],
                });
            assert!(!slot.is_null(), "前提: {path:?} が良い値に在る");
            *slot = serde_json::json!(PLACEHOLDER);
            json.to_string()
                .replace(&format!("\"{PLACEHOLDER}\""), value)
        };
        let cases = [
            ("arg", broken(&["adapters", "0", "arg"], "\"--api-key\"")),
            (
                "reasoning_effort",
                broken(&["sent", "reasoning_effort"], "\"extreme\""),
            ),
            ("temperature", broken(&["sent", "temperature"], "1e39")),
            (
                "repeat_penalty",
                broken(&["sent", "repeat_penalty"], "1e39"),
            ),
            (
                "presence_penalty",
                broken(&["sent", "presence_penalty"], "-1e39"),
            ),
            ("bias", broken(&["sent", "end_token_bias", "bias"], "1e39")),
        ];
        for (field, stored) in cases {
            let output = crate::testlog::captured_under_default_filter(|| {
                assert_eq!(
                    ReplyOrigin::decode(7, Role::Assistant, &StoredOrigin::Text(stored.clone())),
                    None,
                    "{field}: {stored}"
                );
            });
            let warned: Vec<&str> = output
                .lines()
                .filter(|line| line.contains(UNREADABLE_ORIGIN_LINE))
                .collect();
            assert_eq!(warned.len(), 1, "{field}: warn は1行: {output}");
            assert!(warned[0].contains("WARN"), "{field}: {}", warned[0]);
            assert!(warned[0].contains("message_id=7"), "{field}: {}", warned[0]);
        }
        // 対照: 良い値は同じ道を通って読め、warn を出さない。
        let output = crate::testlog::captured_under_default_filter(|| {
            assert!(
                ReplyOrigin::decode(7, Role::Assistant, &StoredOrigin::Text(good.to_string()))
                    .is_some()
            );
        });
        assert!(!output.contains(UNREADABLE_ORIGIN_LINE), "{output}");
    }
}
