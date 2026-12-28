//! **会話の返答・上流の差し替え・試験の順番の決まり**（ADR-0074 §決定4 / 作業単位 A-19a = marukei/personacore#110）。
//!
//! **3つを1つの同期の錠（[`TrialGate::state`]）の中で判定する。** 別々に見ると、同時に始まる隙が残る（§決定4）。
//!
//! | 起きたこと | 錠の中ですること |
//! |---|---|
//! | 会話の返答が始まる（入力の検証を通った後 / `super::super::chat`） | 返答の数を1つ増やす。**試験が走っていれば止め**、止まったことを待つ口を返す |
//! | 返答が終わる（[`ReplyGuard`] が落ちる） | 返答の数を1つ減らす |
//! | 差し替えが錠を取る（`super::super::switch`） | 差し替えの数を1つ増やす（[`SwitchGuard`] が落ちたら減らす）。**試験はまだ止めない** |
//! | 差し替えが面に触り始める | 試験を止める（[`SwitchGuard::stop_trial`]）。済んだら結果を捨てる（[`SwitchGuard::discard_result`]） |
//! | 試験を頼まれる（`POST`） | 終了処理・走っている試験・返答・差し替え・裏方・本文の面の順に見て、どれかなら断る。**通れば、試験に要るものを錠の中で読み、錠の中で走らせる** |
//!
//! # 返答の印は、裏方を起こすまで外れない
//!
//! [`ReplyGuard`] は `super::super::turn::TurnSink` が持つ。**`TurnSink` は往復を保存して裏方
//! （`Extraction::start`）を起こした後に落ちる**ので、「返答が終わったのに裏方がまだ始まっていない」隙が無い。
//! だから試験を頼まれたとき、返答が 0 件なら裏方の枠を見れば足りる（§決定4 の3つ目）。
//! **中継では、中継のストリームの状態が `TurnSink` を持つ** —— 接続が切れてストリームが落ちたときも外れる。
//!
//! # 止めるのは `abort`。待つのは、試験のタスクの future が落ちること
//!
//! 試験のタスクは、走っている間だけ [`watch::Sender`] を持つ（`super::run` へ渡す future の中）。**タスクが
//! 終わる・`abort` で落ちると送り手も落ち**、待つ側の `changed()` が `Err` を返す。待ちに上限は要らない ——
//! `abort` は次の `await` の点で効き、上流への依頼（`reqwest` の future）もそこで落ちる。
//!
//! # 止める側が重なったとき（**後から来た側も待つ**）
//!
//! 待つ口は何人でも持てる。**止めた後、落ち切るまでの間は、待つ口を [`GateState::stopping`] に控える。**
//! その間に来た会話・差し替え・`DELETE`・終了処理も、同じ口を受け取って待つ（止める試験はもう無いが、
//! まだ上流へ依頼を開いているかもしれない）。落ち切っていたら片づけて、待つ口を返さない。
//!
//! **控えている間は、新しい試験を始めない**（[`Refusal::TrialRunning`]）—— 前の試験と重ならないように。
//! 止めた側（会話・差し替え）が印を持っている間は、もともと別の理由で断る。`DELETE` で止めた直後だけがここに当たる。
//!
//! # 錠の順
//!
//! **この錠 → 裏方の枠の錠**（`POST` が裏方の枠を見るとき）の1方向だけ。裏方の枠の錠を持ったままこの錠を取る経路は無い
//! （`Extraction::start` はこの錠に触れない。[`ReplyGuard`] を落とすのは `TurnSink` が落ちるときで、裏方の枠の錠の外）。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;
use tokio::task::AbortHandle;

use super::record::{StopReason, TrialRecord, TrialState};

/// **試験を始められない理由**（`POST /admin/upstream/trial` の 409 / §決定4・§決定1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::server) enum Refusal {
    /// ほかの試験が走っている。
    TrialRunning,
    /// 会話の返答を作っている。
    ReplyRunning,
    /// 上流を差し替えている。
    SwitchRunning,
    /// 裏方（記憶の抽出など）が走っている。
    BackgroundBusy,
    /// 本文の面が答えられる状態ではない。
    BodyUnavailable,
    /// サーバの終了処理に入った（以後は始めない）。
    ShuttingDown,
}

/// **錠の中身。**
#[derive(Debug, Default)]
struct GateState {
    /// 作っている最中の会話の返答の数。
    replies: usize,
    /// 錠を取った差し替えの数（同時に1つだけだが、数で持つ —— 落ちた順に関わらず正しく戻る）。
    switching: usize,
    /// サーバの終了処理に入った（以後は始めない）。
    closed: bool,
    /// 次の試験の番号（1 から）。
    last_id: u64,
    /// **最後の1回の記録**（走っているか、終わったもの / ADR-0074 §決定6）。
    record: Option<TrialRecord>,
    /// 走っている試験を止める口と、止まったことを待つ口。
    running: Option<Running>,
    /// **止めたが、まだ落ち切っていない試験の、待つ口**（モジュールの doc の「止める側が重なったとき」）。
    /// 落ち切ったと分かったら片づける（[`still_stopping`]）。
    stopping: Option<watch::Receiver<()>>,
}

#[derive(Debug)]
struct Running {
    id: u64,
    abort: AbortHandle,
    done: watch::Receiver<()>,
}

/// **順番の決まりの持ち主。** `AppState` が1つだけ持ち、会話・差し替え・試験の口が共有する。
#[derive(Debug, Default)]
pub(in crate::server) struct TrialGate {
    state: Mutex<GateState>,
}

/// **試験が止まったことを待つ口**（[`TrialStopped::wait`]）。
#[derive(Debug)]
pub(in crate::server) struct TrialStopped(watch::Receiver<()>);

impl TrialStopped {
    /// 試験のタスクの future が落ちるまで待つ（モジュールの doc の「止めるのは `abort`」）。
    pub(in crate::server) async fn wait(mut self) {
        // **送り手は値を送らない。** `changed()` が返るのは送り手が落ちたときだけ（`Err`）。
        while self.0.changed().await.is_ok() {}
    }
}

/// **会話の返答の印。落ちたら外れる**（モジュールの doc の「返答の印は、裏方を起こすまで外れない」）。
#[derive(Debug)]
pub(in crate::server) struct ReplyGuard {
    gate: Arc<TrialGate>,
}

impl Drop for ReplyGuard {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        state.replies = state.replies.saturating_sub(1);
    }
}

/// **差し替えの印。落ちたら外れる。**
#[derive(Debug)]
pub(in crate::server) struct SwitchGuard {
    gate: Arc<TrialGate>,
}

impl Drop for SwitchGuard {
    fn drop(&mut self) {
        let mut state = self.gate.lock();
        state.switching = state.switching.saturating_sub(1);
    }
}

impl SwitchGuard {
    /// **面に触り始めるので、試験を止める**（ADR-0074 §決定4）。走っていなければ `None`。
    pub(in crate::server) fn stop_trial(&self) -> Option<TrialStopped> {
        stop_locked(&mut self.gate.lock(), StopReason::Switch)
    }

    /// **差し替えが済んだので、最後の結果を捨てる**（ADR-0074 §決定6）。差し替えの間は新しい試験を始めないので、
    /// 捨てるのは差し替えの前の試験のものだけ。
    pub(in crate::server) fn discard_result(&self) {
        let mut state = self.gate.lock();
        if state.running.is_none() {
            state.record = None;
        }
    }
}

/// **試験のタスクが記録を書く口。** 止められた試験（番号が違う・もう走っていない）は書けない。
#[derive(Debug)]
pub(in crate::server) struct Recorder {
    gate: Arc<TrialGate>,
    id: u64,
}

impl Recorder {
    /// **まだ走っていれば** 記録を書き換えて `true`。止められていれば何も書かずに `false`。
    pub(in crate::server) fn update(&self, change: impl FnOnce(&mut TrialRecord)) -> bool {
        let mut state = self.gate.lock();
        match state.record.as_mut() {
            Some(record) if record.id == self.id && record.state == TrialState::Running => {
                change(record);
                true
            }
            _ => false,
        }
    }

    /// **最後まで走った**（記録を「終わった」にし、走っている印を外す）。
    pub(in crate::server) fn finish(&self) {
        let mut state = self.gate.lock();
        if let Some(record) = state.record.as_mut()
            && record.id == self.id
            && record.state == TrialState::Running
        {
            record.state = TrialState::Finished;
        }
        if state
            .running
            .as_ref()
            .is_some_and(|running| running.id == self.id)
        {
            state.running = None;
        }
    }
}

/// **試験のタスクへ渡すもの**（[`TrialGate::try_start`] が錠の中で作る）。
pub(in crate::server) struct Started {
    /// 記録を書く口。
    pub(in crate::server) recorder: Recorder,
    /// **タスクが終わるまで持つ送り手**（落ちたら止まったことになる / モジュールの doc）。
    pub(in crate::server) alive: watch::Sender<()>,
}

/// 走っている試験を止める（錠の中）。止まったことを待つ口を返す。
///
/// **走っていなくても、止めた試験がまだ落ち切っていなければ、その待つ口を返す**（モジュールの doc の
/// 「止める側が重なったとき」）。理由は最初に止めた側のまま書き換えない。
fn stop_locked(state: &mut GateState, reason: StopReason) -> Option<TrialStopped> {
    reap_locked(state);
    let Some(running) = state.running.take() else {
        return still_stopping(state);
    };
    running.abort.abort();
    if let Some(record) = state.record.as_mut()
        && record.id == running.id
        && record.state == TrialState::Running
    {
        record.state = TrialState::Stopped(reason);
    }
    tracing::info!(stopped_by = reason.label(), "上流の短い試験を止めました");
    state.stopping = Some(running.done.clone());
    Some(TrialStopped(running.done))
}

/// **止めた試験が、まだ落ち切っていなければ、その待つ口**（錠の中）。落ち切っていたら控えを片づけて `None`。
///
/// 送り手（試験の future が持つ）が落ちていれば `has_changed` が `Err` を返す（送り手は値を送らないので、
/// `Ok` は「まだ生きている」）。
fn still_stopping(state: &mut GateState) -> Option<TrialStopped> {
    let alive = state
        .stopping
        .as_ref()
        .is_some_and(|done| done.has_changed().is_ok());
    if alive {
        state.stopping.clone().map(TrialStopped)
    } else {
        state.stopping = None;
        None
    }
}

/// **終わりを書かずに終わったタスクを片づける**（[`StopReason::Interrupted`] の doc）。
fn reap_locked(state: &mut GateState) {
    let Some(running) = state.running.as_ref() else {
        return;
    };
    if !running.abort.is_finished() {
        return;
    }
    let id = running.id;
    state.running = None;
    if let Some(record) = state.record.as_mut()
        && record.id == id
        && record.state == TrialState::Running
    {
        record.state = TrialState::Stopped(StopReason::Interrupted);
        tracing::warn!("上流の短い試験が、終わりを書かないまま終わりました");
    }
}

impl TrialGate {
    /// 錠を取る。**毒でも進む**（中身は数と記録だけで、壊れた不変条件が無い。ここで panic すると会話が全滅する）。
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **会話の返答が始まる**（入力の検証を通った後に呼ぶ / §決定4）。
    ///
    /// 返答の印と、**試験が走っていたら止まったことを待つ口**を返す。呼んだ側は、上流へ送る前にその口を待つこと。
    pub(in crate::server) fn begin_reply(self: &Arc<Self>) -> (ReplyGuard, Option<TrialStopped>) {
        let mut state = self.lock();
        state.replies = state.replies.saturating_add(1);
        let stopped = stop_locked(&mut state, StopReason::Reply);
        drop(state);
        (
            ReplyGuard {
                gate: Arc::clone(self),
            },
            stopped,
        )
    }

    /// **差し替えが錠を取った**（`super::super::switch`）。試験はまだ止めない（断られる差し替えでは止めない）。
    pub(in crate::server) fn begin_switch(self: &Arc<Self>) -> SwitchGuard {
        let mut state = self.lock();
        state.switching = state.switching.saturating_add(1);
        drop(state);
        SwitchGuard {
            gate: Arc::clone(self),
        }
    }

    /// **試験を頼まれた**（`POST /admin/upstream/trial`）。
    ///
    /// 錠の中で、終了処理 → 走っている（か、止めてまだ落ち切っていない）試験 → 返答 → 差し替え → `prepare` の順に見る。
    /// `prepare` は残りの検査（裏方の枠と本文の面）をして、**試験に要るもの（面の写し・モデル名・予算）をこの錠の中で読む** ——
    /// 錠の外で読むと、読んだ後・錠を取る前に済んだ差し替えの、前の上流で試すことになる。
    /// 通れば `record` を最後の結果にし、`spawn` で試験のタスクを走らせる（**錠を持ったまま**。
    /// 走らせた直後に来た会話が、確実にそのタスクを止められるように）。
    ///
    /// `record` は番号と `prepare` の結果を受け取って記録を作る関数（番号はこの錠の中で振る）。
    pub(in crate::server) fn try_start<P>(
        self: &Arc<Self>,
        prepare: impl FnOnce() -> Result<P, Refusal>,
        record: impl FnOnce(u64, &P) -> TrialRecord,
        spawn: impl FnOnce(P, Started) -> AbortHandle,
    ) -> Result<(), Refusal> {
        let mut state = self.lock();
        reap_locked(&mut state);
        if state.closed {
            return Err(Refusal::ShuttingDown);
        }
        if state.running.is_some() || still_stopping(&mut state).is_some() {
            return Err(Refusal::TrialRunning);
        }
        if state.replies > 0 {
            return Err(Refusal::ReplyRunning);
        }
        if state.switching > 0 {
            return Err(Refusal::SwitchRunning);
        }
        let prepared = prepare()?;

        let id = state.last_id.saturating_add(1);
        state.last_id = id;
        state.record = Some(record(id, &prepared));
        let (alive, done) = watch::channel(());
        let abort = spawn(
            prepared,
            Started {
                recorder: Recorder {
                    gate: Arc::clone(self),
                    id,
                },
                alive,
            },
        );
        state.running = Some(Running { id, abort, done });
        Ok(())
    }

    /// **利用者が止める**（`DELETE` / §決定5）。走っていなければ `None`（成功扱い）。
    pub(in crate::server) fn stop_requested(&self) -> Option<TrialStopped> {
        stop_locked(&mut self.lock(), StopReason::Requested)
    }

    /// **最後の1回の記録の写し**（`GET` の応答 / §決定6）。
    pub(in crate::server) fn snapshot(&self) -> Option<TrialRecord> {
        let mut state = self.lock();
        reap_locked(&mut state);
        state.record.clone()
    }

    /// **サーバの終了処理**: 以後は始めず、走っている試験を止めて、止まるまで待つ（タスクを残さない）。
    pub(in crate::server) async fn shutdown(&self) {
        let stopped = {
            let mut state = self.lock();
            state.closed = true;
            stop_locked(&mut state, StopReason::Shutdown)
        };
        if let Some(stopped) = stopped {
            stopped.wait().await;
        }
    }

    /// **作っている最中の返答の数。テスト専用。**
    #[cfg(test)]
    pub(in crate::server) fn replies_for_tests(&self) -> usize {
        self.lock().replies
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;
    use crate::server::trial::record::{Stage, TrialFacts};

    fn facts() -> TrialFacts {
        TrialFacts {
            main_model: "main".to_owned(),
            sub_model: "sub".to_owned(),
            written_effort: None,
            response_tokens: 1024,
            window: None,
            extraction_response_tokens: 320,
        }
    }

    /// **止まるまで終わらない試験**を走らせる。落ちたら `dropped` が立つ。
    fn start_pending(gate: &Arc<TrialGate>, dropped: &Arc<AtomicBool>) -> Result<(), Refusal> {
        let dropped = Arc::clone(dropped);
        gate.try_start(
            || Ok(()),
            |id, ()| TrialRecord::new(id, facts(), true),
            move |(), started| {
                // **旗と送り手を1つにまとめて future の外で作る** —— 一度も poll されないうちに止められても落ちたら
                // 立ち、**旗が立ってから送り手が落ちる**（`Drop::drop` の後に欄が落ちる）。別々に持つと、落ちる順が
                // 決まらず、待ちが返った後に旗が立つ回がありうる。
                let flag = SetOnDrop(dropped, Some(started.alive));
                tokio::spawn(async move {
                    let _flag = flag;
                    std::future::pending::<()>().await;
                })
                .abort_handle()
            },
        )
    }

    struct SetOnDrop(Arc<AtomicBool>, Option<watch::Sender<()>>);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
            drop(self.1.take());
        }
    }

    fn state_of(gate: &TrialGate) -> Option<TrialState> {
        gate.snapshot().map(|record| record.state)
    }

    /// **返答が始まると、走っている試験は止まり、待つ口は試験の future が落ちてから返る。** 理由は「返答」。
    #[tokio::test]
    async fn a_reply_stops_the_trial_and_waits_until_it_is_dropped() {
        let gate = Arc::new(TrialGate::default());
        let dropped = Arc::new(AtomicBool::new(false));
        start_pending(&gate, &dropped).expect("始められること");
        assert_eq!(state_of(&gate), Some(TrialState::Running));

        let (guard, stopped) = gate.begin_reply();
        let stopped = stopped.expect("走っていた試験を止める口があること");
        tokio::time::timeout(Duration::from_secs(10), stopped.wait())
            .await
            .expect("止まったことを待てること");
        assert!(
            dropped.load(Ordering::SeqCst),
            "待ちが返ったのに試験がまだ生きている"
        );
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Stopped(StopReason::Reply))
        );

        // **返答の間は始めない。印が落ちたら始められる。**
        assert_eq!(start_pending(&gate, &dropped), Err(Refusal::ReplyRunning));
        drop(guard);
        start_pending(&gate, &dropped).expect("返答が終われば始められること");
    }

    /// **同時に来た2つの返答は、どちらも止まったことを待つ**（モジュールの doc の「止める側が重なったとき」）。
    ///
    /// 2つ目の返答のとき、試験はもう止めてあるが、まだ落ちていない（このランタイムは1本のスレッドで、
    /// `abort` した試験のタスクはまだ poll されていない）。**2つ目も待つ口を受け取り、その待ちは試験が落ちてから返る。**
    /// 落ち切った後に来た3つ目は、待つ口を受け取らない（控えを片づけた）。理由は最初に止めた側のまま。
    #[tokio::test]
    async fn two_replies_both_wait_for_the_trial_to_be_gone() {
        let gate = Arc::new(TrialGate::default());
        let dropped = Arc::new(AtomicBool::new(false));
        start_pending(&gate, &dropped).expect("始められること");
        let (first, stopped) = gate.begin_reply();
        let (second, also) = gate.begin_reply();
        assert!(
            !dropped.load(Ordering::SeqCst),
            "前提: 2つ目の返答のとき、試験はまだ落ちていない"
        );
        let also = also.expect("2つ目の返答も、止まり切っていない試験を待つ口を受け取ること");
        tokio::time::timeout(Duration::from_secs(10), also.wait())
            .await
            .expect("2つ目も待てること");
        assert!(
            dropped.load(Ordering::SeqCst),
            "2つ目の待ちが、試験が落ちる前に返った"
        );
        tokio::time::timeout(Duration::from_secs(10), stopped.expect("止める口").wait())
            .await
            .expect("1つ目も待てること");
        let (third, none) = gate.begin_reply();
        assert!(none.is_none(), "落ち切った後は、待つ口を渡さない");
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Stopped(StopReason::Reply))
        );
        assert_eq!(gate.replies_for_tests(), 3);
        drop(first);
        drop(third);
        assert_eq!(
            start_pending(&gate, &dropped),
            Err(Refusal::ReplyRunning),
            "返答が1つでも残っていれば始めない"
        );
        drop(second);
        assert_eq!(gate.replies_for_tests(), 0);
    }

    /// **止めてまだ落ち切っていない間は、新しい試験を始めない**（前の試験と重ならない）。`DELETE` の後に重ねて
    /// 止める側も待つ。落ち切ったら始められる。
    #[tokio::test]
    async fn a_trial_still_being_stopped_blocks_a_new_one_and_is_awaited_by_everyone() {
        let gate = Arc::new(TrialGate::default());
        let dropped = Arc::new(AtomicBool::new(false));
        start_pending(&gate, &dropped).expect("始められること");
        let requested = gate.stop_requested().expect("止める口");
        assert!(!dropped.load(Ordering::SeqCst), "前提: まだ落ちていない");
        assert_eq!(
            start_pending(&gate, &dropped),
            Err(Refusal::TrialRunning),
            "止め切っていない試験と重なる試験を始めた"
        );
        let again = gate
            .stop_requested()
            .expect("重ねて止める側も待つ口を受け取ること");
        let switch = gate.begin_switch();
        let by_switch = switch.stop_trial().expect("差し替えも待つ口を受け取ること");
        again.wait().await;
        assert!(dropped.load(Ordering::SeqCst), "待ちが、落ちる前に返った");
        by_switch.wait().await;
        requested.wait().await;
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Stopped(StopReason::Requested)),
            "後から止めた側が理由を書き換えた"
        );
        drop(switch);
        assert!(
            gate.stop_requested().is_none(),
            "落ち切った後は待つ口を渡さない"
        );
        start_pending(&gate, &dropped).expect("落ち切った後は始められること");
        gate.shutdown().await;
    }

    /// **断る順**: 走っている試験 → 返答 → 差し替え → ほかの検査。どれかで断ったら、何も走らせない。
    #[tokio::test]
    async fn refusals_come_in_order_and_start_nothing() {
        let gate = Arc::new(TrialGate::default());
        let spawned = Arc::new(AtomicBool::new(false));
        let attempt = |other: Result<(), Refusal>| {
            let spawned = Arc::clone(&spawned);
            gate.try_start(
                move || other,
                |id, ()| TrialRecord::new(id, facts(), true),
                move |(), started| {
                    spawned.store(true, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let _alive = started.alive;
                        std::future::pending::<()>().await;
                    })
                    .abort_handle()
                },
            )
        };

        let switch = gate.begin_switch();
        let reply = gate.begin_reply();
        assert_eq!(attempt(Ok(())), Err(Refusal::ReplyRunning));
        drop(reply);
        assert_eq!(attempt(Ok(())), Err(Refusal::SwitchRunning));
        drop(switch);
        assert_eq!(
            attempt(Err(Refusal::BackgroundBusy)),
            Err(Refusal::BackgroundBusy)
        );
        assert_eq!(
            attempt(Err(Refusal::BodyUnavailable)),
            Err(Refusal::BodyUnavailable)
        );
        assert!(!spawned.load(Ordering::SeqCst), "断ったのに走らせた");
        assert_eq!(gate.snapshot(), None, "断ったのに記録を作った");

        assert_eq!(attempt(Ok(())), Ok(()));
        assert!(spawned.load(Ordering::SeqCst));
        assert_eq!(attempt(Ok(())), Err(Refusal::TrialRunning));
        gate.shutdown().await;
        // **終了処理に入った後は「もう走っている」とは言わない**（走っていない）。
        assert_eq!(attempt(Ok(())), Err(Refusal::ShuttingDown));
    }

    /// **差し替えの印だけでは止めない。面に触り始めたら止め、済んだら結果を捨てる。**
    #[tokio::test]
    async fn a_switch_stops_only_when_it_touches_and_then_discards() {
        let gate = Arc::new(TrialGate::default());
        let dropped = Arc::new(AtomicBool::new(false));
        start_pending(&gate, &dropped).expect("始められること");

        let switch = gate.begin_switch();
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Running),
            "錠を取っただけで止めた"
        );
        switch.stop_trial().expect("止める口").wait().await;
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Stopped(StopReason::Switch))
        );
        switch.discard_result();
        assert_eq!(gate.snapshot(), None, "差し替えの後に古い結果が残っている");
        drop(switch);

        // **触らない差し替え**（止めも捨てもしない）では、結果が残る。
        start_pending(&gate, &dropped).expect("始められること");
        drop(gate.begin_switch());
        assert_eq!(state_of(&gate), Some(TrialState::Running));
        gate.shutdown().await;
    }

    /// **止められた試験は書けない。** 次の試験の記録へも書かない（番号が違う）。
    #[tokio::test]
    async fn a_stopped_trial_cannot_write() {
        let gate = Arc::new(TrialGate::default());
        let (tx, rx) = tokio::sync::oneshot::channel();
        gate.try_start(
            || Ok(()),
            |id, ()| TrialRecord::new(id, facts(), true),
            move |(), started| {
                let _ = tx.send(started.recorder);
                tokio::spawn(async move {
                    let _alive = started.alive;
                    std::future::pending::<()>().await;
                })
                .abort_handle()
            },
        )
        .expect("始められること");
        let recorder = rx.await.expect("書く口を受け取れること");
        assert!(recorder.update(|record| record.stage = Stage::Extraction));

        gate.stop_requested().expect("止める口").wait().await;
        assert!(!recorder.update(|record| record.stage = Stage::Done));
        recorder.finish();
        let record = gate.snapshot().expect("記録が残ること");
        assert_eq!(record.stage, Stage::Extraction);
        assert_eq!(record.state, TrialState::Stopped(StopReason::Requested));
    }

    /// **終わりを書かずに終わったタスクは「走っている」を言い続けない**（次の試験を始められる）。
    #[tokio::test]
    async fn a_task_that_ends_without_finishing_is_reaped() {
        let gate = Arc::new(TrialGate::default());
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        gate.try_start(
            || Ok(()),
            |id, ()| TrialRecord::new(id, facts(), true),
            move |(), started| {
                tokio::spawn(async move {
                    let _alive = started.alive;
                    let _ = tx.send(());
                })
                .abort_handle()
            },
        )
        .expect("始められること");
        rx.await.expect("タスクが走ること");
        for _ in 0..1000 {
            if state_of(&gate) != Some(TrialState::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            state_of(&gate),
            Some(TrialState::Stopped(StopReason::Interrupted))
        );
        let dropped = Arc::new(AtomicBool::new(false));
        start_pending(&gate, &dropped).expect("片づけた後は始められること");
        gate.shutdown().await;
        assert!(dropped.load(Ordering::SeqCst), "終了処理がタスクを残した");
        assert_eq!(start_pending(&gate, &dropped), Err(Refusal::ShuttingDown));
    }
}
