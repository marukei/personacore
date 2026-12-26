//! **起こした上流を、ジョブオブジェクトに入れる**（Windows だけ /
//! [ADR-0072](../../docs/adr/0072-the-upstream-dies-with-personacore.md) /
//! 作業単位 B-90 = marukei/personacore#105）。
//!
//! ```text
//! launch::spawn_one
//!   1. 子を起こす（Command::spawn）
//!   2. contain_or_warn                       ← ここ
//!        初回だけ: 名前の無いジョブを作り、
//!                  KILL_ON_JOB_CLOSE | SILENT_BREAKAWAY_OK を付ける（プロセスが終わるまで持つ）
//!        子をジョブに入れる
//!        入れられなければ warn を1本出して、そのまま続ける（§決定4）
//! ```
//!
//! # 何の備えか（§決定1）
//!
//! **personacore がどう終わっても**（タスクマネージャー・`taskkill /F`・異常終了）、
//! プロセスが終わればジョブのハンドルは OS が閉じる。**最後のハンドルが閉じたジョブの中のプロセスは、
//! OS が止める**（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`）。**ジョブは [`windows::JOB`] に
//! `static` で持ち、落とさない**——ふつうの停止で先に閉じると、止めて待つ処理（下）の前に子が死に、
//! 順序が変わる。
//!
//! # いまの止め方の代わりではない（§決定3）
//!
//! **止めて終了を待つのは、今までどおり `launch::Supervisor::stop` / `stop_except`。**
//! ジョブは終了を待たないので、VRAM が空くのを待つ役を代われない。
//! **ジョブは、その処理が走らなかったときの備えである。**
//!
//! # ハンドルを子に継がせない（§決定1）
//!
//! **`CreateJobObjectW` に null のセキュリティ属性を渡す**ので、ハンドルは継承できない形で作られる。
//! 継がせると、personacore が終わっても子がハンドルを持ち続け、**ジョブが閉じない**
//! （見張り番は `tests::on_windows::the_job_handle_is_not_inherited` と、2つの子を起こす
//! `tests/upstream_cli.rs::upstream_job::killing_the_executable_takes_the_upstreams_it_started_with_it`）。
//!
//! # 子が起こしたプロセスは外に出す（§決定2）
//!
//! **`JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`** —— `llama serve` が起こす常駐サービスを、
//! personacore の終了と一緒に止めない（ADR-0069 §決定4）。
//!
//! # 入れる相手（§決定1）
//!
//! **上流として起こした子だけ。** personacore 自身と、画面を開くために起こすブラウザ
//! （`super::browser`）は入れない。**呼ぶのは `launch::spawn_one` だけ。**
//!
//! # Windows 以外（§決定5）
//!
//! **何もしない**（[`contain`] は常に `Ok`）。強制終了すれば上流は残る。
//!
//! # 見張り番
//!
//! | 見張り番 | 見ているもの |
//! |---|---|
//! | `tests/upstream_cli.rs::upstream_job::killing_the_executable_takes_the_upstreams_it_started_with_it` | **本物の実行ファイルを強制終了すると、起こした2つの子が終わる**（本番の経路） |
//! | `tests/upstream_cli.rs::upstream_job::a_process_the_upstream_started_outlives_the_executable` | **子が起こした孫は残る** |
//! | `tests/upstream_cli.rs::upstream_job::killing_the_executable_inside_another_job_still_takes_the_upstream_with_it` | **personacore が別のジョブの中に居ても、子は終わる** |
//! | `tests/upstream_cli.rs::upstream_job::an_upstream_that_cannot_be_put_in_the_job_still_starts_and_says_so` | **入れられなくても上流は起き、`warn` が出る**（失敗は [`windows::ENV_TEST_FAIL_UPSTREAM_JOB`] で差し込む） |
//! | `tests::on_windows::the_job_kills_on_close_and_lets_grandchildren_go` | ジョブに付けた設定（OS に問い直す） |
//! | `tests::on_windows::the_job_handle_is_not_inherited` | ハンドルの継承の印（OS に問い直す） |
//! | `tests::a_child_that_could_not_be_put_in_the_job_is_warned_about_once` | 入れられなければ `warn` を1本 |
//! | `tests::a_job_that_could_not_be_created_is_warned_about_even_if_the_child_had_exited` | ジョブを作れなかったら、子が先に終わっていても `warn` |
//! | `tests::a_child_that_had_already_exited_is_not_warned_about` | 入れる処理が、子が先に終わっていたせいで失敗したら `debug` |
//! | `tests::on_windows::contain_or_warn_stays_quiet_about_a_child_that_has_already_exited` | 同じことを本物の子で、呼ぶ側の判定まで通す |
//!
//! # 守れないもの（ADR-0072 §結果）
//!
//! * **起こしてからジョブに入れるまでの短い間に personacore が落ちると、その子は残る。**
//! * **`command` がラッパー（`.bat` など）で本体をさらに起こす形なら、本体は外に出る**（§決定2 の帰結）。
//! * **入れる前に子が起こしたプロセスは、ジョブの外に居る**（§決定2 でどのみち外に出すので同じ）。

use tokio::process::Child;

/// **ジョブに入れられなかったときの `warn` の本文**（§決定4）。
///
/// **失うのは強制終了のときの備えだけ**なので、それを言う。
/// `tests/upstream_cli.rs` に**写しがある**（文面を変えたら、写しも直す）。
pub(in crate::server) const UNJOBBED_WARNING: &str =
    "起こした上流をジョブに入れられませんでした。personacore を強制終了すると、この上流は残ります";

/// **子がジョブに入れる前に自分で終わっていたときの `debug` の本文。**
///
/// **`warn` にしない**——その子は番人が「失敗」と言う（`launch::FaceWatcher`）。
/// 「強制終了すると残る」と言うと、もう居ない子について紛らわしいことを言う。
const EXITED_BEFORE_JOB: &str = "起こした上流は、ジョブに入れる前に終わっていました";

/// ジョブに入れられなかった理由。
///
/// `Display` は**定数文字列**。OS の文は `#[source]` 側に残る（置き場所・引数は持たない）。
#[derive(Debug, thiserror::Error)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::server) enum JobError {
    /// ジョブを作れない・設定できない。
    #[error("上流を入れるジョブを作れませんでした")]
    Create(#[source] std::io::Error),
    /// 子をジョブに入れられない。
    #[error("起こした上流をジョブに入れられませんでした")]
    Assign(#[source] std::io::Error),
}

/// **起こした子をジョブに入れる。入れられなければ `warn` を1本出して、そのまま続ける**（§決定4）。
///
/// **起動を失敗にしない**——失うのは強制終了のときの備えだけで、会話は壊れない。
/// **ログに載せるのは面と PID と OS の文だけ**（パス・引数・鍵を載せない）。
pub(in crate::server) fn contain_or_warn(child: &mut Child, face: &str, pid: Option<u32>) {
    if let Err(err) = contain(child) {
        // **子が先に終わっていたなら、それが入れられなかった理由でありうる。** 紛らわしい `warn` を出さない。
        let exited = matches!(child.try_wait(), Ok(Some(_)));
        report_unjobbed(&err, exited, face, pid);
    }
}

/// **入れられなかったことを言う。** 入れる処理が、子が先に終わっていたせいで失敗したときだけ `debug` に落とす。
///
/// **ジョブを作れなかった（`Create`）なら、子が終わっていても `warn`**——以後に起こす子も全部入らない。
fn report_unjobbed(err: &JobError, exited: bool, face: &str, pid: Option<u32>) {
    let cause = std::error::Error::source(err);
    if exited && matches!(err, JobError::Assign(_)) {
        tracing::debug!(
            upstream_face = %face,
            upstream_pid = ?pid,
            error = %err,
            cause = ?cause,
            "{EXITED_BEFORE_JOB}"
        );
    } else {
        tracing::warn!(
            upstream_face = %face,
            upstream_pid = ?pid,
            error = %err,
            cause = ?cause,
            "{UNJOBBED_WARNING}"
        );
    }
}

/// **起こした子をジョブに入れる**（Windows だけ。初回はジョブを作る）。
///
/// # Errors
///
/// ジョブを作れない・子を入れられないとき。
#[cfg(windows)]
pub(in crate::server) fn contain(child: &Child) -> Result<(), JobError> {
    windows::contain(child)
}

/// **Windows 以外では何もしない**（§決定5）。
///
/// # Errors
///
/// 返さない（Windows の腕と同じ形にしてある）。
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
pub(in crate::server) const fn contain(_child: &Child) -> Result<(), JobError> {
    Ok(())
}

/// **Windows の腕。** unsafe はここに閉じ込める。
#[cfg(windows)]
mod windows {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::sync::OnceLock;

    use tokio::process::Child;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    use super::JobError;

    /// **ジョブに付ける設定**（§決定1・2）。
    pub(super) const LIMITS: JOB_OBJECT_LIMIT =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;

    /// **プロセスに1つのジョブ。** 最初に上流を起こすときに作り、**落とさない**（モジュールの doc）。
    ///
    /// **作れなかったら、その理由を持ち続ける**（毎回作り直さない。起こすたびに同じ `warn` が出る）。
    pub(super) static JOB: OnceLock<Result<OwnedHandle, std::io::Error>> = OnceLock::new();

    /// **ジョブに入れる処理を失敗させる、テスト用のビルドだけが読む環境変数**（§決定4 の見張り番が使う）。
    ///
    /// **本番のビルドは読まない**（`super::super::browser::ENV_TEST_BROWSER` と同じ作法）。
    /// **`PERSONACORE_` で始める**——統合テストは親から `PERSONACORE_*` を継がせない。
    #[cfg_attr(not(any(test, feature = "testing")), allow(dead_code))]
    pub(super) const ENV_TEST_FAIL_UPSTREAM_JOB: &str = "PERSONACORE_TEST_FAIL_UPSTREAM_JOB";

    /// 差し込んだ失敗の OS の文の代わり。
    const INJECTED_FAILURE: &str = "テスト用のビルドで、ジョブに入れる処理を失敗させました";

    /// **失敗を差し込むか。** 本番のビルドでは常に `false`。
    #[cfg(not(any(test, feature = "testing")))]
    const fn injected_failure() -> bool {
        false
    }

    /// **失敗を差し込むか**（[`ENV_TEST_FAIL_UPSTREAM_JOB`] が空でなく立っていれば）。
    #[cfg(any(test, feature = "testing"))]
    fn injected_failure() -> bool {
        std::env::var_os(ENV_TEST_FAIL_UPSTREAM_JOB).is_some_and(|value| !value.is_empty())
    }

    pub(super) fn contain(child: &Child) -> Result<(), JobError> {
        let job = match JOB.get_or_init(create_job) {
            Ok(job) => job,
            // **持ち続けている理由を写して返す**（`io::Error` は複製できない）。
            Err(err) => {
                return Err(JobError::Create(std::io::Error::new(
                    err.kind(),
                    err.to_string(),
                )));
            }
        };
        if injected_failure() {
            return Err(JobError::Assign(std::io::Error::other(INJECTED_FAILURE)));
        }
        // **`None` は、子の handle がもう無い**（tokio が終わりを刈り取った後）。
        let Some(process) = child.raw_handle() else {
            return Err(JobError::Assign(std::io::Error::other(
                "起こした上流の handle がありません",
            )));
        };
        assign(job, process).map_err(JobError::Assign)
    }

    /// **名前の無いジョブを作り、[`LIMITS`] を付ける。**
    pub(super) fn create_job() -> std::io::Result<OwnedHandle> {
        // SAFETY: どちらの引数も null（既定のセキュリティ属性 = 継承できない handle・名前なし）で、
        // ポインタの先を読ませない。戻り値は失敗なら null で、下で確かめてから所有する。
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `raw` は直前の `CreateJobObjectW` が返した null でない handle で、
        // ほかの誰も持っていない。所有権を `OwnedHandle` へ移す（閉じるのは `OwnedHandle` だけ）。
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = LIMITS;
        let length = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
            .map_err(std::io::Error::other)?;
        // SAFETY: `job` は上で所有した生きている handle。`info` はこの関数の中で生きている、
        // 情報の種類（`JobObjectExtendedLimitInformation`）に対応する型そのもので、
        // `length` はその大きさ。API は読むだけで、呼び出しの後にポインタを持ち続けない。
        let ok = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                length,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }

    /// **子をジョブに入れる。**
    fn assign(job: &OwnedHandle, process: RawHandle) -> std::io::Result<()> {
        // SAFETY: `job` は `JOB` が持ち続けている生きている handle。`process` は呼び出し側の
        // `Child` が持っている handle（`Child` を借りている間は閉じられない）。この handle は、
        // 子を起こした `CreateProcessW` が返したもの（std が受け取り、tokio が預かっている）で、
        // 作ったプロセスへの全権限（`PROCESS_SET_QUOTA` と `PROCESS_TERMINATE` を含む）を持つ。
        let ok = unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **入れられず、子がまだ生きていれば、`warn` を1本。** 面・PID・OS の文を同じ行で言う。
    #[test]
    fn a_child_that_could_not_be_put_in_the_job_is_warned_about_once() {
        let err = JobError::Assign(std::io::Error::other("植えた OS の文"));
        let output = crate::testlog::captured_under_default_filter(|| {
            report_unjobbed(&err, false, "main+sub", Some(4242));
        });
        let lines: Vec<&str> = output
            .lines()
            .filter(|line| line.contains(UNJOBBED_WARNING))
            .collect();
        assert_eq!(lines.len(), 1, "warn が1本ではない\n{output}");
        let line = lines[0];
        assert!(line.contains(" WARN "), "warn で言っていない: {line}");
        assert!(
            crate::testlog::has_field(line, "upstream_face=main+sub"),
            "{line}"
        );
        assert!(
            crate::testlog::has_field(line, "upstream_pid=Some(4242)"),
            "{line}"
        );
        assert!(
            line.contains("植えた OS の文"),
            "OS の文が落ちている: {line}"
        );
    }

    /// **ジョブを作れなかったときは、子が先に終わっていても `warn` を1本出す。**
    ///
    /// 作れなかったのは子のせいではない——**以後に起こす子も全部入らない**ので、黙ると備えが無いことが見えない。
    /// `debug` に落とすのは、入れる処理（`Assign`）が子が先に終わっていたせいで失敗したときだけ。
    #[test]
    fn a_job_that_could_not_be_created_is_warned_about_even_if_the_child_had_exited() {
        let err = JobError::Create(std::io::Error::other("植えた OS の文"));
        let output = crate::testlog::captured_under_default_filter(|| {
            report_unjobbed(&err, true, "main", Some(4242));
        });
        let lines: Vec<&str> = output
            .lines()
            .filter(|line| line.contains(UNJOBBED_WARNING))
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "ジョブを作れなかったことを warn で言っていない\n{output}"
        );
        assert!(
            lines[0].contains(" WARN "),
            "warn で言っていない: {}",
            lines[0]
        );
        assert!(!output.contains(EXITED_BEFORE_JOB), "{output}");
    }

    /// **子が先に終わっていたら `warn` を出さない**（既定のフィルタで何も出ない）。
    ///
    /// **先に、何もかも通すフィルタで行そのものは出ることを見る**——出なくて緑、を作らない。
    #[test]
    fn a_child_that_had_already_exited_is_not_warned_about() {
        let err = JobError::Assign(std::io::Error::other("植えた OS の文"));
        let verbose = crate::testlog::captured_with_filter(crate::testlog::VERBOSE_FILTER, || {
            report_unjobbed(&err, true, "main", Some(4242));
        });
        assert!(
            verbose.contains(EXITED_BEFORE_JOB) && verbose.contains("DEBUG"),
            "先に終わっていたことを debug で言っていない\n{verbose}"
        );
        assert!(!verbose.contains(UNJOBBED_WARNING), "{verbose}");

        let default = crate::testlog::captured_under_default_filter(|| {
            report_unjobbed(&err, true, "main", Some(4242));
        });
        assert!(
            !default.contains("WARN"),
            "もう居ない子について warn を出している\n{default}"
        );
    }

    /// **`Display` は定数**（OS の文は `#[source]` 側）。
    #[test]
    fn the_error_display_is_a_constant() {
        let create = JobError::Create(std::io::Error::other("植えた文"));
        let assign = JobError::Assign(std::io::Error::other("植えた文"));
        assert_eq!(create.to_string(), "上流を入れるジョブを作れませんでした");
        assert_eq!(
            assign.to_string(),
            "起こした上流をジョブに入れられませんでした"
        );
    }

    /// **Windows 以外では何もしない**（§決定5）。
    #[cfg(not(windows))]
    #[tokio::test]
    async fn other_systems_do_nothing() {
        let mut child = tokio::process::Command::new("true")
            .spawn()
            .expect("true を起こせること");
        assert!(contain(&child).is_ok());
        let _ = child.wait().await;
    }

    #[cfg(windows)]
    mod on_windows {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE_FLAG_INHERIT};
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            QueryInformationJobObject,
        };

        use super::super::windows::{LIMITS, create_job};
        use super::super::{EXITED_BEFORE_JOB, UNJOBBED_WARNING, contain_or_warn};

        /// **本物の子が先に終わっていたら、[`contain_or_warn`] は `warn` を出さない。**
        ///
        /// **刈り取った後の子を渡す**（tokio は刈り取った子の handle を返さないので、入れられない）。
        /// **`report_unjobbed` の単体の腕だけでは、呼ぶ側の「終わっていたか」の判定を見ていない**
        /// （判定を常に「生きている」にする変異が、この1本の無い形では全緑だった）。
        #[tokio::test]
        async fn contain_or_warn_stays_quiet_about_a_child_that_has_already_exited() {
            let mut child = tokio::process::Command::new("cmd")
                .args(["/C", "exit", "0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("cmd を起こせること");
            let status = child.wait().await.expect("終わりを待てること");
            assert!(status.success(), "前提: 子が 0 で終わること（{status:?}）");

            let output =
                crate::testlog::captured_with_filter(crate::testlog::VERBOSE_FILTER, || {
                    contain_or_warn(&mut child, "main", Some(4242));
                });
            assert!(
                output.contains(EXITED_BEFORE_JOB),
                "先に終わっていた子について、入れられなかったことを言っていない\n{output}"
            );
            assert!(
                !output.contains(UNJOBBED_WARNING) && !output.contains("WARN"),
                "もう居ない子について warn を出している\n{output}"
            );
        }

        /// **`KILL_ON_JOB_CLOSE`（0x2000）と `SILENT_BREAKAWAY_OK`（0x1000）**。値は Windows の
        /// ヘッダ（`winnt.h`）のもの。**定数から作らない**（取り違えたら、ここで割れる）。
        const EXPECTED_LIMITS: u32 = 0x2000 | 0x1000;

        /// **作ったジョブの設定を OS に問い直す**（§決定1・2）。
        #[test]
        fn the_job_kills_on_close_and_lets_grandchildren_go() {
            assert_eq!(LIMITS, EXPECTED_LIMITS, "付ける設定の値が違う");
            let job = create_job().expect("ジョブを作れること");
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            let length = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .expect("大きさが u32 に収まること");
            let mut returned = 0_u32;
            // SAFETY: `job` は生きている handle。`info` はこの関数の中で生きている、情報の種類に
            // 対応する型そのもので、`length` はその大きさ。`returned` もこの関数の中で生きている。
            let ok = unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw mut info).cast(),
                    length,
                    &raw mut returned,
                )
            };
            assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
            assert_eq!(
                info.BasicLimitInformation.LimitFlags, EXPECTED_LIMITS,
                "ジョブに付いた設定が違う"
            );
        }

        /// **ジョブの handle は継承できない**（§決定1）。
        #[test]
        fn the_job_handle_is_not_inherited() {
            let job = create_job().expect("ジョブを作れること");
            let mut flags = 0_u32;
            // SAFETY: `job` は生きている handle。`flags` はこの関数の中で生きている。
            let ok = unsafe { GetHandleInformation(job.as_raw_handle(), &raw mut flags) };
            assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
            assert_eq!(
                flags & HANDLE_FLAG_INHERIT,
                0,
                "ジョブの handle が子に継がれる"
            );
        }
    }
}
