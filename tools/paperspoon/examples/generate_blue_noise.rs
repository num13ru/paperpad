//! Generate a tileable 8-bit threshold mask using void-and-cluster ranking.
//!
//! Compile this example directly with `rustc -O` to regenerate the bundled
//! masks. Pass 512 or 1024 and redirect stdout to the corresponding raw asset.

use std::collections::BTreeSet;
use std::io::{self, Write};

const RADIUS: isize = 6;

struct ClusterMask {
    size: usize,
    occupied: Vec<bool>,
    density: Vec<i32>,
    neighbors: Vec<(isize, isize, i32)>,
    points: BTreeSet<(i32, usize)>,
    voids: BTreeSet<(i32, usize)>,
}

impl ClusterMask {
    fn new(size: usize) -> Self {
        let area = size * size;
        let mut neighbors = Vec::new();
        for dy in -RADIUS..=RADIUS {
            for dx in -RADIUS..=RADIUS {
                let squared_distance = (dx * dx + dy * dy) as f64;
                let weight = (4096.0 * (-squared_distance / 4.5).exp()).round() as i32;
                if weight > 0 {
                    neighbors.push((dx, dy, weight));
                }
            }
        }
        Self {
            size,
            occupied: vec![false; area],
            density: vec![0; area],
            neighbors,
            points: BTreeSet::new(),
            voids: (0..area).map(|index| (0, index)).collect(),
        }
    }

    fn set(&mut self, index: usize, occupied: bool) {
        assert_ne!(self.occupied[index], occupied);
        let key = (self.density[index], index);
        if occupied {
            self.voids.remove(&key);
            self.points.insert(key);
        } else {
            self.points.remove(&key);
            self.voids.insert(key);
        }
        self.occupied[index] = occupied;
        let x = (index % self.size) as isize;
        let y = (index / self.size) as isize;
        let mask = (self.size - 1) as isize;
        let sign = if occupied { 1 } else { -1 };
        for &(dx, dy, weight) in &self.neighbors {
            let neighbor = ((y + dy) & mask) as usize * self.size + ((x + dx) & mask) as usize;
            let ranking = if self.occupied[neighbor] {
                &mut self.points
            } else {
                &mut self.voids
            };
            ranking.remove(&(self.density[neighbor], neighbor));
            self.density[neighbor] += sign * weight;
            ranking.insert((self.density[neighbor], neighbor));
        }
    }

    fn tightest_cluster(&self) -> usize {
        self.points.last().unwrap().1
    }

    fn largest_void(&self) -> usize {
        self.voids.first().unwrap().1
    }

    fn relax(&mut self) {
        loop {
            let cluster = self.tightest_cluster();
            self.set(cluster, false);
            let void = self.largest_void();
            if self.density[void] >= self.density[cluster] {
                self.set(cluster, true);
                break;
            }
            self.set(void, true);
        }
    }

    fn into_thresholds(mut self) -> Vec<u8> {
        let area = self.size * self.size;
        for index in initial_points(area) {
            self.set(index, true);
        }

        self.relax();
        let initial: Vec<_> = self.points.iter().map(|&(_, index)| index).collect();
        let mut thresholds = vec![0; area];
        // Keep both pure black and pure white exact when applying a strict cutoff.
        let quantize = |rank| (1 + rank * 255 / area) as u8;

        for rank in (0..initial.len()).rev() {
            let index = self.tightest_cluster();
            thresholds[index] = quantize(rank);
            self.set(index, false);
        }
        for &index in &initial {
            self.set(index, true);
        }
        for rank in initial.len()..area / 2 {
            let index = self.largest_void();
            thresholds[index] = quantize(rank);
            self.set(index, true);
        }
        // Rank the upper half by removing clustered pixels in the complement.
        for index in 0..area {
            self.set(index, !self.occupied[index]);
        }
        for rank in area / 2..area {
            let index = self.tightest_cluster();
            thresholds[index] = quantize(rank);
            self.set(index, false);
        }
        thresholds
    }
}

fn initial_points(area: usize) -> Vec<usize> {
    let mut indices: Vec<_> = (0..area).collect();
    let mut seed = 0x9186_553e_3dba_c23b_u64;
    for upper in (1..area).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        indices.swap(upper, (seed % (upper as u64 + 1)) as usize);
    }
    indices.truncate(area / 10);
    indices
}

fn main() -> io::Result<()> {
    let size = std::env::args()
        .nth(1)
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|&size| matches!(size, 512 | 1024))
        .ok_or_else(|| io::Error::other("expected a mask size of 512 or 1024"))?;
    io::stdout()
        .lock()
        .write_all(&ClusterMask::new(size).into_thresholds())
}
