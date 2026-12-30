use std::sync::atomic::{
    AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Release},
};
#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    fn CACurrentMediaTime() -> f64;
}
pub fn now() -> f64 {
    // SAFETY: The linked QuartzCore clock takes no arguments or pointers.
    unsafe { CACurrentMediaTime() }
}

const N: usize = 4096;
// The UI writes a scene's selection, coverage, input and draw times. Each
// submission gets its own scene index, submit time and two timestamp pairs.
struct Slot([AtomicU64; 6]);
impl Slot {
    const fn empty() -> Self {
        Self([const { AtomicU64::new(0) }; 6])
    }
    fn set(&self, k: usize, v: u64) {
        self.0[k].store(v, Release);
    }
    fn get(&self, k: usize) -> u64 {
        self.0[k].load(Acquire)
    }
    fn time(&self, k: usize) -> f64 {
        f64::from_bits(self.get(k))
    }
}
static SCENES: [Slot; N] = [const { Slot::empty() }; N];
static FRAMES: [Slot; N] = [const { Slot::empty() }; N];
static DRAW: AtomicUsize = AtomicUsize::new(0);
static SUBMIT: AtomicUsize = AtomicUsize::new(0);
pub fn stamp(
    window: &mut gpui::Window,
    selection: usize,
    level: u8,
    input: f64,
    view: u8,
    visit: usize,
) {
    let key = DRAW.fetch_add(1, AcqRel);
    let Some(row) = SCENES.get(key) else { return };
    row.set(0, selection as u64);
    row.set(1, u64::from(level));
    row.set(2, input.to_bits());
    row.set(3, now().to_bits());
    row.set(4, u64::from(view));
    row.set(5, visit as u64);
    window.oxy_stamp(key, record);
}
fn record(key: usize, stage: u8, host: f64) -> usize {
    let receipt = now().to_bits();
    if stage == 0 {
        let serial = SUBMIT.fetch_add(1, AcqRel);
        if let Some(row) = FRAMES.get(serial) {
            row.set(0, key as u64);
            row.set(1, receipt);
        }
        return serial;
    }
    if let Some(row) = FRAMES.get(key) {
        let index = 2 * usize::from(stage);
        row.set(index, host.to_bits());
        row.set(index + 1, receipt);
    }
    key
}

fn sample(row: &Slot, slot: usize, cutoff: f64) -> Option<f64> {
    // A callback publishes its host timestamp before its receipt time.
    let received = row.time(slot + 1);
    (received > 0. && received <= cutoff).then(|| row.time(slot))
}

// Expose a snapshot in the same sample as the GPUI proxies. A missing callback
// (null) is distinct from a callback reporting a skipped drawable (zero).
pub fn snapshot(late: bool) -> bool {
    let cutoff = now();
    let draws = DRAW.load(Acquire);
    if draws == 0 {
        return false;
    }
    let submitted = SUBMIT.load(Acquire);
    assert!(draws <= N && submitted <= N, "Metal timing buffer overflow");
    let scenes: Vec<_> = SCENES[..draws]
        .iter()
        .map(|r| (r.get(0), r.get(1), r.time(2), r.time(3), r.get(4), r.get(5)))
        .collect();
    let frames: Vec<_> = FRAMES[..submitted]
        .iter()
        .map(|r| {
            (
                r.get(0),
                r.time(1),
                sample(r, 2, cutoff),
                sample(r, 4, cutoff),
            )
        })
        .collect();
    let pending = frames.iter().any(|r| r.2.is_none() || r.3.is_none());
    let data =
        serde_json::json!({"late": late, "cutoff": cutoff, "scenes": scenes, "frames": frames});
    println!("metal_zoom={data}");
    pending
}
