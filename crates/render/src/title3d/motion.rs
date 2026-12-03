//! Where each letter is at one time of a letter animation: every letter goes from its own start
//! (moved, turned, resized, faded) to rest, after the others by as much as the stagger says.

use filmcraft_project::graphic::three_d::LetterMotion;

/// How one letter stands: turned and sized about its own middle, then moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    /// Layer pixels: right, down, away from the viewer.
    pub offset: [f64; 3],
    /// Tilt, swivel and spin, radians.
    pub turn: [f64; 3],
    pub scale: f64,
    pub opacity: f32,
}

impl Pose {
    /// A direction turned as the letter is: spin in the screen plane, then tilt, then swivel.
    pub fn rotate(&self, v: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = v;
        let (s, c) = self.turn[2].sin_cos();
        let (x, y) = (x * c - y * s, x * s + y * c);
        let (s, c) = self.turn[0].sin_cos();
        let (y, z) = (y * c + z * s, -y * s + z * c);
        let (s, c) = self.turn[1].sin_cos();
        let (x, z) = (x * c - z * s, x * s + z * c);
        [x, y, z]
    }

    /// A point of a letter whose middle is `middle`.
    pub fn point(&self, v: [f64; 3], middle: [f64; 3]) -> [f64; 3] {
        let r = self.rotate(std::array::from_fn(|i| (v[i] - middle[i]) * self.scale));
        std::array::from_fn(|i| r[i] + middle[i] + self.offset[i])
    }
}

/// The share of the way done at share `u` of the time (overshooting goes past 1 and returns).
fn ease(kind: u32, u: f64) -> f64 {
    match kind {
        1 => 1.0 - (1.0 - u).powi(3),
        2 => u.powi(3),
        3 if u < 0.5 => 4.0 * u.powi(3),
        3 => 1.0 - (2.0 - 2.0 * u).powi(3) / 2.0,
        4 => {
            const BACK: f64 = 1.701_58;
            let v = u - 1.0;
            1.0 + (BACK + 1.0) * v.powi(3) + BACK * v.powi(2)
        }
        _ => u,
    }
}

/// A fixed number in 0 … 1 for letter `i` and purpose `k`: the same every time it is drawn.
fn chance(i: usize, k: u64) -> f64 {
    let mut z = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(k.wrapping_mul(0xD1B5_4A32_D192_ED03)).wrapping_add(0x632B_E59B_D9B4_E019);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// When letter `i` of `n` sets out: 0 first … 1 last.
fn turn_of(order: u32, i: usize, n: usize) -> f64 {
    if n <= 1 {
        return 0.0;
    }
    let last = (n - 1) as f64;
    let i_f = i.min(n - 1) as f64;
    let from_middle = (i_f - last / 2.0).abs() / (last / 2.0);
    match order {
        1 => (last - i_f) / last,
        2 => from_middle,
        3 => 1.0 - from_middle,
        4 => chance(i, 0),
        _ => i_f / last,
    }
}

/// The pose of letter `i` of `n`, or `None` when it is at rest.
pub(super) fn pose(m: &LetterMotion, i: usize, n: usize) -> Option<Pose> {
    let stagger = f64::from(m.stagger).clamp(0.0, 0.95);
    let u = ((f64::from(m.progress) - stagger * turn_of(m.order, i, n)) / (1.0 - stagger)).clamp(0.0, 1.0);
    // how much of the start is left in it
    let left = 1.0 - ease(m.ease, u);
    if !left.is_finite() || left.abs() < 1e-6 {
        return None;
    }
    let own = |k: u64| chance(i, k) * 2.0 - 1.0;
    let offset = [0, 1, 2].map(|a| (f64::from(m.from[a]) + f64::from(m.scatter) * own(1 + a as u64)) * left);
    let turn = [0, 1, 2].map(|a| ((f64::from(m.turn[a]) + f64::from(m.scatter_turn) * own(4 + a as u64)) * left).to_radians());
    let pose = Pose {
        offset,
        turn,
        scale: (1.0 + (f64::from(m.scale) - 1.0) * left).max(0.0),
        opacity: (1.0 + (f64::from(m.opacity) - 1.0) * left).clamp(0.0, 1.0) as f32,
    };
    let rest = pose.offset == [0.0; 3] && pose.turn == [0.0; 3] && pose.scale == 1.0 && pose.opacity >= 1.0;
    (!rest).then_some(pose)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn motion() -> LetterMotion {
        LetterMotion {
            progress: 0.0,
            from: [0.0, 100.0, 0.0],
            turn: [0.0, 0.0, 90.0],
            scale: 2.0,
            opacity: 0.0,
            stagger: 0.5,
            order: 0,
            ease: 0,
            scatter: 0.0,
            scatter_turn: 0.0,
        }
    }

    #[test]
    fn letters_start_away_set_out_in_turn_and_end_at_rest() {
        let mut m = motion();
        let first = pose(&m, 0, 3).unwrap();
        assert_eq!((first.offset[1], first.scale, first.opacity), (100.0, 2.0, 0.0));
        m.progress = 0.5;
        // the first of three has arrived, the last has not set out
        assert_eq!(pose(&m, 0, 3), None);
        assert_eq!(pose(&m, 2, 3).unwrap().offset[1], 100.0);
        assert!((pose(&m, 1, 3).unwrap().offset[1] - 50.0).abs() < 1e-9);
        m.progress = 1.0;
        for (order, ease) in (0..5).flat_map(|o| (0..5).map(move |e| (o, e))) {
            m.order = order;
            m.ease = ease;
            assert!((0..7).all(|i| pose(&m, i, 7).is_none()), "{order} {ease}");
        }
    }

    #[test]
    fn scatter_is_each_letters_own_and_the_same_every_time() {
        let m = LetterMotion { scatter: 50.0, scatter_turn: 45.0, ..motion() };
        let (a, b) = (pose(&m, 0, 4).unwrap(), pose(&m, 1, 4).unwrap());
        assert_ne!(a.offset, b.offset);
        assert_eq!(pose(&m, 1, 4), Some(b));
        assert!((a.offset[0]).abs() <= 50.0);
    }

    #[test]
    fn turning_keeps_lengths() {
        let p = Pose { offset: [1.0, 2.0, 3.0], turn: [0.4, 1.2, -0.7], scale: 1.0, opacity: 1.0 };
        let v = p.rotate([3.0, 4.0, 12.0]);
        assert!(((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 13.0).abs() < 1e-9);
        assert_eq!(p.point([5.0, 5.0, 5.0], [5.0, 5.0, 5.0]), [6.0, 7.0, 8.0]);
    }
}
