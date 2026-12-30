//! 負荷率からアニメーション速度を決める計算。
//!
//! 計測と描画は独立。平滑化した負荷で速度を決め、単調時計で表示コマと次の期限を求める。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 走行と歩行の間に挟む、同じ位相の小走りの段階数。
pub const JOG_LEVELS: usize = 5;
const RUN_LEVEL: usize = JOG_LEVELS + 1;

#[derive(Clone, Copy, Debug, Default)]
struct Acceleration {
    pace: f32,
    target: f32,
}

impl Acceleration {
    // 負荷 10% までは歩行、55% からは走行。その間、足運びと前傾を少しずつ変える。
    fn level(self) -> usize {
        (((self.pace - 10.) / 45.).clamp(0., 1.) * RUN_LEVEL as f32).round() as usize
    }

    fn advance(&mut self, elapsed_ms: u32) {
        // 1 回の計測やスライダーのジャンプで一気に姿勢を変えない。速度は実時間に比例させる。
        let step = (elapsed_ms as f32 * 0.08).min(7.5);
        self.pace += (self.target - self.pace).clamp(-step, step);
    }
}

/// 指数移動平均。
#[derive(Clone, Debug)]
pub struct Ema {
    alpha: f32,
    value: Option<f32>,
}

impl Ema {
    /// `alpha` は 0 < alpha <= 1。大きいほど新しい値に追従する。
    pub fn new(alpha: f32) -> Self {
        Self {
            alpha: alpha.clamp(0.01, 1.0),
            value: None,
        }
    }

    pub fn update(&mut self, sample: f32) -> f32 {
        let next = match self.value {
            None => sample,
            Some(prev) => prev + self.alpha * (sample - prev),
        };
        self.value = Some(next);
        next
    }

    pub fn value(&self) -> Option<f32> {
        self.value
    }

    pub fn reset(&mut self) {
        self.value = None;
    }
}

/// 負荷の段階（表示・ドキュメント用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadBand {
    /// ほぼ無負荷：待機（停止）。
    Idle,
    /// 低負荷：歩く（またはゆっくり走る）。
    Low,
    /// 中負荷：通常速度で走る。
    Medium,
    /// 高負荷：高速で走る。
    High,
}

/// 移動アニメーションの歩様。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gait {
    /// 低負荷時の歩行（`walk_frames` 未定義のパックでは走行フレームを使う）。
    Walk,
    /// 中・高負荷時の走行。
    Run,
}

/// パックごとの速度曲線。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedProfile {
    #[default]
    Default,
    /// 歩きと走りの切り替わりで速度が連続するよう、2 区間に分けて加速する。
    Stride,
}

/// 速度計算パラメーター。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedModel {
    pub profile: SpeedProfile,
    /// 動作中はこの負荷率（%）を下回ったら待機に戻る（ヒステリシス）。
    pub idle_enter_below: f32,
    /// この負荷率（%）を超えたら動き始める。
    pub idle_exit_above: f32,
    /// 走行中はこの負荷率（%）を下回ったら歩行に戻る（ヒステリシス）。
    pub run_exit_below: f32,
    /// 待機・歩行中はこの負荷率（%）以上になったら走行に切り替える。
    pub run_enter_above: f32,
    /// 負荷が閾値直上のときのフレームレート。
    pub min_fps: f32,
    /// 負荷 100% のときのフレームレート。
    pub max_fps: f32,
    /// どの設定でも超えないフレームレート上限。
    pub fps_cap: f32,
}

impl Default for SpeedModel {
    fn default() -> Self {
        Self {
            profile: SpeedProfile::Default,
            idle_enter_below: 2.5,
            idle_exit_above: 4.0,
            run_exit_below: 25.0,
            run_enter_above: 32.0,
            min_fps: 2.5,
            max_fps: 16.0,
            fps_cap: 24.0,
        }
    }
}

/// アニメーション状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    /// 待機画像を表示し、タイマーを止める。
    Idle,
    /// 指定した歩様と間隔でフレームを進める。
    Running { gait: Gait, frame_interval_ms: u32 },
}

impl SpeedModel {
    fn for_profile(profile: SpeedProfile) -> Self {
        match profile {
            SpeedProfile::Default => Self::default(),
            SpeedProfile::Stride => Self {
                profile,
                min_fps: 4.8,
                max_fps: 24.0,
                fps_cap: 60.0,
                ..Self::default()
            },
        }
    }

    pub fn band(&self, load: f32) -> LoadBand {
        if load < self.idle_exit_above {
            LoadBand::Idle
        } else if load < 30.0 {
            LoadBand::Low
        } else if load < 70.0 {
            LoadBand::Medium
        } else {
            LoadBand::High
        }
    }

    /// 負荷率と直前の歩様から次の歩様を決める（ヒステリシス付き）。
    pub fn gait(&self, load: f32, current: Option<Gait>) -> Gait {
        let threshold = match current {
            Some(Gait::Run) => self.run_exit_below,
            _ => self.run_enter_above,
        };
        if load >= threshold {
            Gait::Run
        } else {
            Gait::Walk
        }
    }

    /// 平滑化済み負荷と現在状態から次の状態を決める。
    ///
    /// * `multiplier` はキャラクター素材ごとの再生レート補正。
    pub fn motion(&self, load: f32, current_gait: Option<Gait>, multiplier: f32) -> Motion {
        let load = if load.is_nan() {
            0.0
        } else {
            load.clamp(0.0, 100.0)
        };
        let threshold = if current_gait.is_some() {
            self.idle_enter_below
        } else {
            self.idle_exit_above
        };
        if load < threshold {
            return Motion::Idle;
        }
        let gait = self.gait(load, current_gait);
        let base = match self.profile {
            SpeedProfile::Default => self.min_fps + (self.max_fps - self.min_fps) * (load / 100.0),
            SpeedProfile::Stride => {
                // 倍率 2.5 で歩行 12〜20 fps。60% までは従来の加速、そこから最大 60 fps へ。
                // 切替のヒステリシス帯ではどちらも 20 fps に揃え、減速時の段差も避ける。
                let transition = 8.0;
                let (from, to, slow, fast) = match gait {
                    Gait::Walk => (
                        self.idle_exit_above,
                        self.run_exit_below,
                        self.min_fps,
                        transition,
                    ),
                    Gait::Run => (self.run_enter_above, 100.0, transition, 16.0),
                };
                let progress = ((load - from) / (to - from)).clamp(0.0, 1.0);
                let high = ((load - 60.) / 40.).max(0.);
                slow + (fast - slow) * progress + (self.max_fps - 16.) * high * high
            }
        };
        let fps = base * multiplier.clamp(0.1, 4.0);
        let fps = fps.clamp(0.5, self.fps_cap);
        let interval = (1000.0 / fps).round() as u32;
        Motion::Running {
            gait,
            frame_interval_ms: interval.max((1000.0 / self.fps_cap).ceil() as u32),
        }
    }
}

/// 従来の速度曲線では小さな揺れを無視し、8% 以上の変化のみ採用する。
pub fn interval_changed_enough(old_ms: u32, new_ms: u32) -> bool {
    if old_ms == 0 {
        return true;
    }
    let diff = (old_ms as f32 - new_ms as f32).abs();
    diff / old_ms as f32 >= 0.08
}

/// フレーム進行と状態管理をまとめたもの。
///
/// 描画側のフレーム配列は `[run_0..run_R-1, walk_0..walk_W-1]` の順で並べ、
/// [`Animator::active_index`] が現在の歩様に応じた通し番号を返す。
#[derive(Clone, Debug)]
pub struct Animator {
    ema: Ema,
    model: SpeedModel,
    multiplier: f32,
    run_frame_count: usize,
    walk_frame_count: usize,
    frame: usize,
    /// 歩様がコマの途中で切り替わった場合に、次の境界まで表示する旧コマ。
    held_index: Option<usize>,
    acceleration: Option<Acceleration>,
    /// 現在のコマが終わる予定時刻。待機中は参照しない。
    deadline: Instant,
    motion: Motion,
}

impl Animator {
    pub fn new(run_frame_count: usize, character_rate: f32) -> Self {
        Self {
            ema: Ema::new(0.35),
            model: SpeedModel::default(),
            multiplier: character_rate,
            run_frame_count: run_frame_count.max(1),
            walk_frame_count: 0,
            frame: 0,
            held_index: None,
            acceleration: None,
            deadline: Instant::now(),
            motion: Motion::Idle,
        }
    }

    pub fn set_frame_counts(&mut self, run_count: usize, walk_count: usize) {
        self.held_index = None;
        self.run_frame_count = run_count.max(1);
        self.walk_frame_count = walk_count;
        self.frame %= self.cycle_len_for(self.effective_gait());
    }

    pub fn set_character_rate(&mut self, character_rate: f32) {
        self.multiplier = character_rate;
    }

    pub fn set_speed_profile(&mut self, profile: SpeedProfile) {
        self.model = SpeedModel::for_profile(profile);
    }

    /// サイズやテーマだけの変更では進捗を維持する。
    pub fn configure(&mut self, pack: &crate::character::Manifest) {
        self.set_frame_counts(pack.frames.len(), pack.walk_frames.len());
        self.set_character_rate(pack.frame_rate_scale);
        self.set_speed_profile(pack.profile());
        if pack.staged() {
            self.acceleration.get_or_insert_with(Acceleration::default);
        } else {
            self.acceleration = None;
        }
    }

    /// 疑似負荷を新しい目標として指定する。操作回数に依存する計測用の平均処理は行わない。
    pub fn preview(&mut self, percent: u8, now: Instant) {
        self.ema.reset();
        self.on_sample(Some(percent.min(100).into()), now);
    }

    fn effective_gait_for(&self, motion: Motion) -> Gait {
        match motion {
            Motion::Running {
                gait: Gait::Walk, ..
            } if self.walk_frame_count > 0 => Gait::Walk,
            _ => Gait::Run,
        }
    }

    pub fn effective_gait(&self) -> Gait {
        self.effective_gait_for(self.motion)
    }

    fn cycle_len_for(&self, gait: Gait) -> usize {
        match gait {
            Gait::Walk if self.walk_frame_count > 0 => self.walk_frame_count,
            _ => self.run_frame_count,
        }
    }

    /// 新しい計測値を反映し、次の状態を返す。`None`（取得不可・停止中）は待機扱い。
    pub fn on_sample(&mut self, load: Option<f32>, now: Instant) -> Motion {
        // 計測がタイマーに先行しても、速度が変わる時点までは旧速度で進める。
        let before_boundary = now < self.deadline;
        self.advance_to(now);
        let prev = self.motion;
        let mut next = match load {
            Some(v) => {
                let smoothed = self.ema.update(v);
                let current_gait = match prev {
                    Motion::Idle => None,
                    Motion::Running { gait, .. } => Some(gait),
                };
                let candidate = self.model.motion(smoothed, current_gait, self.multiplier);
                match (prev, candidate) {
                    (
                        Motion::Running {
                            gait: old_gait,
                            frame_interval_ms: old_ms,
                        },
                        Motion::Running {
                            gait: new_gait,
                            frame_interval_ms: new_ms,
                        },
                    ) if self.model.profile == SpeedProfile::Default
                        && old_gait == new_gait
                        && !interval_changed_enough(old_ms, new_ms) =>
                    {
                        prev
                    }
                    _ => candidate,
                }
            }
            None => {
                self.ema.reset();
                Motion::Idle
            }
        };

        if let Some(ramp) = self.acceleration.as_mut() {
            if matches!(next, Motion::Idle) {
                *ramp = Acceleration::default();
            } else {
                ramp.target = self.ema.value().unwrap_or_default().clamp(0., 100.);
                if prev == Motion::Idle {
                    ramp.pace = self.model.idle_exit_above;
                    next = self.model.motion(ramp.pace, None, self.multiplier);
                } else {
                    // 実際の速度とバンクは次のコマから変える。途中の入力で期限を延ばさない。
                    next = prev;
                }
            }
        }

        match (prev, next) {
            (
                Motion::Idle,
                Motion::Running {
                    frame_interval_ms, ..
                },
            ) => {
                self.frame = 0;
                self.held_index = None;
                self.deadline = now + Duration::from_millis(frame_interval_ms.into());
            }
            (
                Motion::Running {
                    frame_interval_ms: old_ms,
                    ..
                },
                Motion::Running {
                    frame_interval_ms: new_ms,
                    ..
                },
            ) if prev != next => {
                // 同じ足の位置で歩きと走りを両方描くと、片方が一瞬だけ見えてしまう。
                if self.model.profile == SpeedProfile::Stride
                    && before_boundary
                    && self.effective_gait_for(prev) != self.effective_gait_for(next)
                {
                    self.held_index = Some(self.active_index());
                }
                // コマ途中の経過分を含む 1 周内の位置を、変更後の周期に換算する。
                let old_len = self.cycle_len_for(self.effective_gait_for(prev)) as u128;
                let new_len = self.cycle_len_for(self.effective_gait_for(next)) as u128;
                let old_ns = u128::from(old_ms) * 1_000_000;
                let new_ns = u128::from(new_ms) * 1_000_000;
                let remaining = self
                    .deadline
                    .saturating_duration_since(now)
                    .as_nanos()
                    .min(old_ns);
                let position = (self.frame as u128 + 1) * old_ns - remaining;
                let scaled = position * new_len * new_ns / (old_len * old_ns);
                self.frame = (scaled / new_ns) as usize;
                self.deadline = now + Duration::from_nanos((new_ns - scaled % new_ns) as u64);
            }
            (_, Motion::Idle) => self.held_index = None,
            _ => {}
        }

        self.motion = next;
        next
    }

    /// 停止（一時停止・画面オフ）。
    pub fn stop(&mut self) {
        self.ema.reset();
        if let Some(ramp) = &mut self.acceleration {
            *ramp = Acceleration::default();
        }
        self.held_index = None;
        self.motion = Motion::Idle;
        self.frame = 0;
    }

    /// 次のコマの表示予定時刻。待機中はタイマー不要。
    pub fn next_frame_at(&self) -> Option<Instant> {
        matches!(self.motion, Motion::Running { .. }).then_some(self.deadline)
    }

    /// 遅れを次の期限に持ち越さず、経過した分だけ進める。早着や重複した通知は無視する。
    pub fn advance_to(&mut self, now: Instant) {
        // 加減速中のみコマごとに速度を積分。目標に達した後は長い遅延も定数時間で処理する。
        if let Some(ramp) = &mut self.acceleration {
            while self.deadline <= now && ramp.pace != ramp.target {
                let Motion::Running {
                    gait,
                    frame_interval_ms,
                } = self.motion
                else {
                    return;
                };
                ramp.advance(frame_interval_ms);
                self.frame = (self.frame + 1) % self.run_frame_count;
                self.motion = self.model.motion(ramp.pace, Some(gait), self.multiplier);
                let Motion::Running {
                    frame_interval_ms, ..
                } = self.motion
                else {
                    return;
                };
                self.deadline += Duration::from_millis(frame_interval_ms.into());
            }
        }
        let Motion::Running {
            frame_interval_ms, ..
        } = self.motion
        else {
            return;
        };
        let Some(late) = now.checked_duration_since(self.deadline) else {
            return;
        };
        self.held_index = None;
        let interval = u128::from(frame_interval_ms) * 1_000_000;
        let len = self.cycle_len_for(self.effective_gait());
        let skipped = late.as_nanos() / interval % len as u128;
        self.frame = (self.frame + 1 + skipped as usize) % len;
        self.deadline = now + Duration::from_nanos((interval - late.as_nanos() % interval) as u64);
    }

    /// 現在の歩様内でのローカルフレーム番号。
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// `[run_0..run_R-1, walk_0..walk_W-1]` 配列上のアクティブなフレームインデックス。
    pub fn active_index(&self) -> usize {
        if let Some(ramp) = self.acceleration {
            // 配列順は [走行, 歩行, 小走り1, …, 小走り5]。全段階で足の位相は等しい。
            let bank = match ramp.level() {
                RUN_LEVEL => 0,
                level => level + 1,
            };
            return bank * self.run_frame_count + self.frame;
        }
        if let Some(index) = self.held_index {
            return index;
        }
        match self.effective_gait() {
            Gait::Run => self.frame % self.run_frame_count,
            Gait::Walk => self.run_frame_count + (self.frame % self.walk_frame_count),
        }
    }

    pub fn motion(&self) -> Motion {
        self.motion
    }

    pub fn smoothed_load(&self) -> Option<f32> {
        self.ema.value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_smooths_spikes() {
        let mut e = Ema::new(0.35);
        assert_eq!(e.update(0.0), 0.0);
        let v = e.update(100.0);
        assert!(v > 30.0 && v < 40.0, "{v}");
        e.reset();
        assert_eq!(e.value(), None);
    }

    #[test]
    fn idle_below_threshold() {
        let m = SpeedModel::default();
        assert_eq!(m.motion(1.0, None, 1.0), Motion::Idle);
        assert_eq!(m.motion(3.0, None, 1.0), Motion::Idle);
        // 動作中はヒステリシスにより 3% でも動き続ける
        assert!(matches!(
            m.motion(3.0, Some(Gait::Walk), 1.0),
            Motion::Running {
                gait: Gait::Walk,
                ..
            }
        ));
        assert_eq!(m.motion(2.0, Some(Gait::Walk), 1.0), Motion::Idle);
    }

    #[test]
    fn higher_load_means_shorter_interval() {
        let m = SpeedModel::default();
        let iv = |load| match m.motion(load, Some(Gait::Walk), 1.0) {
            Motion::Running {
                frame_interval_ms, ..
            } => frame_interval_ms,
            Motion::Idle => panic!("idle"),
        };
        assert!(iv(10.0) > iv(50.0));
        assert!(iv(50.0) > iv(100.0));
    }

    #[test]
    fn fps_is_capped() {
        let m = SpeedModel::default();
        match m.motion(100.0, Some(Gait::Run), 4.0) {
            Motion::Running {
                frame_interval_ms, ..
            } => {
                assert!(frame_interval_ms >= 42, "{frame_interval_ms}")
            }
            Motion::Idle => panic!(),
        }
    }

    #[test]
    fn nan_load_is_idle() {
        let m = SpeedModel::default();
        assert_eq!(m.motion(f32::NAN, None, 1.0), Motion::Idle);
    }

    #[test]
    fn walk_and_run_hysteresis_and_indexing() {
        let m = SpeedModel::default();
        assert_eq!(m.gait(15.0, None), Gait::Walk);
        assert_eq!(m.gait(35.0, Some(Gait::Walk)), Gait::Run);
        // 28% はヒステリシス帯（25%..32%）なので走行を維持
        assert_eq!(m.gait(28.0, Some(Gait::Run)), Gait::Run);
        assert_eq!(m.gait(22.0, Some(Gait::Run)), Gait::Walk);

        let mut a = Animator::new(8, 1.0);
        a.set_frame_counts(8, 8);
        let mut now = Instant::now();
        // 低負荷 → Walk（インデックス 8..16）
        let low = a.on_sample(Some(12.0), now);
        assert!(matches!(
            low,
            Motion::Running {
                gait: Gait::Walk,
                ..
            }
        ));
        assert_eq!(a.active_index(), 8);
        for index in [9, 10] {
            now = a.next_frame_at().unwrap();
            a.advance_to(now);
            assert_eq!(a.active_index(), index);
        }

        // 高負荷へ上昇 → Run（インデックス 0..8、位相も維持）
        for _ in 0..6 {
            a.on_sample(Some(80.0), now);
        }
        assert!(matches!(
            a.motion(),
            Motion::Running {
                gait: Gait::Run,
                ..
            }
        ));
        assert_eq!(a.active_index(), 2);

        // walk_frames が無いパックでは低負荷でも走行配列 0..8 を使う
        let mut run_only = Animator::new(8, 1.0);
        run_only.on_sample(Some(12.0), now);
        assert_eq!(run_only.active_index(), 0);
        run_only.advance_to(run_only.next_frame_at().unwrap());
        assert_eq!(run_only.active_index(), 1);
    }

    #[test]
    fn bands() {
        let m = SpeedModel::default();
        assert_eq!(m.band(1.0), LoadBand::Idle);
        assert_eq!(m.band(20.0), LoadBand::Low);
        assert_eq!(m.band(50.0), LoadBand::Medium);
        assert_eq!(m.band(90.0), LoadBand::High);
    }

    #[test]
    fn animator_unavailable_goes_idle_and_frames_wrap() {
        let mut a = Animator::new(8, 1.0);
        let mut now = Instant::now();
        assert!(matches!(
            a.on_sample(Some(80.0), now),
            Motion::Running { .. }
        ));
        for _ in 0..8 {
            now = a.next_frame_at().unwrap();
            a.advance_to(now);
        }
        assert_eq!(a.frame(), 0);
        assert_eq!(a.on_sample(None, now), Motion::Idle);
        assert_eq!(a.next_frame_at(), None);
    }

    #[test]
    fn animator_ignores_small_interval_jitter() {
        let mut a = Animator::new(8, 1.0);
        let now = Instant::now();
        let first = a.on_sample(Some(50.0), now);
        let second = a.on_sample(Some(51.0), now);
        assert_eq!(first, second);
    }

    fn stride() -> Animator {
        let mut a = Animator::new(16, 2.5);
        a.set_frame_counts(16, 16);
        a.set_speed_profile(SpeedProfile::Stride);
        a
    }

    #[test]
    fn stride_has_distinct_walk_and_run_rates_and_respects_idle() {
        let mut a = stride();
        let now = Instant::now();
        assert_eq!(a.on_sample(Some(3.0), now), Motion::Idle);
        for (load, gait, frame_interval_ms) in [
            (4.0, Gait::Walk, 83),
            (14.5, Gait::Walk, 63),
            (25.0, Gait::Walk, 50),
            (32.0, Gait::Run, 50),
            (60.0, Gait::Run, 35),
            (66.0, Gait::Run, 33),
            (80.0, Gait::Run, 26),
            (100.0, Gait::Run, 17),
        ] {
            a.stop();
            assert_eq!(
                a.on_sample(Some(load), now),
                Motion::Running {
                    gait,
                    frame_interval_ms
                }
            );
        }
        a.stop();
        a.set_speed_profile(SpeedProfile::Default);
        assert_eq!(
            a.on_sample(Some(100.0), now),
            Motion::Running {
                gait: Gait::Run,
                frame_interval_ms: 42,
            }
        );
    }

    #[test]
    fn preview_accelerates_through_every_pose_without_changing_live_readings() {
        let profile =
            |n: usize, scale: f32| {
                let frames = (0..n).map(|i| format!("step_{i}.png")).collect::<Vec<_>>();
                let pack = crate::character::Manifest::from_json(&serde_json::json!({
                "format_version":1, "name":{"en":"Runner"}, "id":"runner", "rights_id":"runner",
                "frames":frames, "walk_frames":frames, "frame_rate_scale":scale
            }).to_string()).unwrap();
                let mut a = Animator::new(n, scale);
                a.configure(&pack);
                a
            };
        for (count, scale, top_ms) in [(16, 2.5, 17), (8, 1.25, 33)] {
            let mut live = profile(count, scale);
            let mut now = Instant::now();
            live.on_sample(Some(12.), now);
            let original = live.next_frame_at();
            let mut sim = live.clone();
            sim.preview(100, now);
            let mut banks = vec![];
            for _ in 0..64 {
                let bank = sim.active_index() / count;
                if banks.last() != Some(&bank) {
                    banks.push(bank);
                }
                let before = sim.frame();
                now = sim.next_frame_at().unwrap();
                sim.advance_to(now);
                assert_eq!(sim.frame(), (before + 1) % count);
            }
            assert_eq!(banks, [1, 2, 3, 4, 5, 6, 0]);
            assert_eq!(
                sim.next_frame_at(),
                Some(now + Duration::from_millis(top_ms))
            );
            sim.preview(60, now);
            now += Duration::from_secs(2);
            sim.advance_to(now);
            let Motion::Running {
                frame_interval_ms, ..
            } = sim.motion()
            else {
                panic!()
            };
            assert!(u64::from(frame_interval_ms) >= top_ms * 2);
            sim.preview(0, now);
            assert!(sim.next_frame_at().is_none());
            assert_eq!(live.smoothed_load(), Some(12.));
            assert_eq!(live.next_frame_at(), original);
        }
    }

    #[test]
    fn stride_changes_pose_only_at_a_frame_boundary() {
        let mut a = stride();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        a.on_sample(Some(30.0), start);
        assert_eq!(a.active_index(), 16);
        a.on_sample(Some(36.0), at(44)); // 平滑化後 32.1% で走行に変わる
        assert_eq!(a.effective_gait(), Gait::Run);
        assert_eq!(a.active_index(), 16);
        a.advance_to(at(50));
        assert_eq!(a.active_index(), 1);
        a.on_sample(Some(11.5), at(55)); // 平滑化後 24.89% で歩行に戻る
        assert_eq!(a.effective_gait(), Gait::Walk);
        assert_eq!(a.active_index(), 1);
        assert_eq!(a.next_frame_at(), Some(at(100)));
        a.advance_to(at(100));
        assert_eq!(a.active_index(), 18);
    }

    #[test]
    fn speed_change_preserves_fraction_and_same_sample_keeps_deadline() {
        let mut a = stride();
        let start = Instant::now();
        a.on_sample(Some(32.0), start);
        a.on_sample(Some(32.0), start + Duration::from_millis(10));
        assert_eq!(a.next_frame_at(), Some(start + Duration::from_millis(50)));

        // 50ms のコマの半分で加速。新しい 37ms のコマでも残りは半分。
        let halfway = start + Duration::from_millis(25);
        a.on_sample(Some(100.0), halfway);
        assert_eq!(
            a.next_frame_at(),
            Some(halfway + Duration::from_micros(18_500))
        );
        assert_eq!(a.frame(), 0);
    }

    #[test]
    fn gait_change_keeps_cycle_position_even_with_different_frame_counts() {
        let mut a = stride();
        a.set_frame_counts(16, 8);
        let start = Instant::now();
        a.on_sample(Some(4.0), start);
        // タイマーの前に計測通知が到着。歩行 1.25/8 周 → 走行 2.5/16 周。
        let change = start + Duration::from_micros(103_750);
        a.on_sample(Some(100.0), change);
        assert_eq!(a.active_index(), 2);
        assert_eq!(a.next_frame_at(), Some(change + Duration::from_millis(23)));
    }

    #[test]
    fn late_ticks_skip_to_the_current_pose_without_drift_and_stop_discards_time() {
        let mut a = stride();
        let start = Instant::now();
        a.on_sample(Some(100.0), start);
        let at = |ms| start + Duration::from_millis(ms);
        a.advance_to(at(16));
        assert_eq!(a.frame(), 0);
        a.advance_to(at(60));
        assert_eq!(a.frame(), 3);
        assert_eq!(a.next_frame_at(), Some(at(68)));
        a.advance_to(at(60));
        assert_eq!(a.frame(), 3);
        a.advance_to(at(544));
        assert_eq!(a.frame(), 0);
        assert_eq!(a.next_frame_at(), Some(at(561)));

        a.stop();
        a.advance_to(at(901));
        assert_eq!(a.next_frame_at(), None);
        a.on_sample(Some(100.0), at(1000));
        assert_eq!(a.frame(), 0);
        assert_eq!(a.next_frame_at(), Some(at(1017)));
    }

    #[test]
    fn interval_change_threshold() {
        assert!(interval_changed_enough(0, 100));
        assert!(!interval_changed_enough(100, 105));
        assert!(interval_changed_enough(100, 120));
    }
}
