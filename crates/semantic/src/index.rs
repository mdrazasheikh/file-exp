//! In-memory vector index: brute-force cosine (dot product of unit vectors) over f16 rows.

use crate::Result;
use half::f16;
use oe_store::Store;
use std::collections::HashMap;

#[derive(Default)]
struct Matrix {
    file_ids: Vec<i64>,
    data: Vec<f16>,
}

impl Matrix {
    fn push(&mut self, file_id: i64, v: &[f16]) {
        self.file_ids.push(file_id);
        self.data.extend_from_slice(v);
    }

    /// Best score per file (max over that file's rows).
    fn scores(&self, q: &[f32], dims: usize, out: &mut HashMap<i64, f32>, skip: i64) {
        for (row, id) in self.data.chunks_exact(dims).zip(&self.file_ids) {
            if *id == skip {
                continue;
            }
            let s: f32 = row.iter().zip(q).map(|(a, b)| a.to_f32() * b).sum();
            let e = out.entry(*id).or_insert(f32::MIN);
            if s > *e {
                *e = s;
            }
        }
    }

    fn rows_of(&self, file_id: i64, dims: usize) -> Vec<&[f16]> {
        self.data
            .chunks_exact(dims)
            .zip(&self.file_ids)
            .filter(|(_, id)| **id == file_id)
            .map(|(r, _)| r)
            .collect()
    }
}

pub struct VectorIndex {
    dims: usize,
    names: Matrix,
    content: Matrix,
}

pub fn to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter()
        .flat_map(|x| f16::from_f32(*x).to_le_bytes())
        .collect()
}

fn from_bytes(b: &[u8]) -> Vec<f16> {
    b.as_chunks::<2>()
        .0
        .iter()
        .map(|c| f16::from_le_bytes(*c))
        .collect()
}

fn top_k(scores: HashMap<i64, f32>, k: usize) -> Vec<(i64, f32)> {
    let mut v: Vec<_> = scores.into_iter().collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(k);
    v
}

impl VectorIndex {
    pub fn empty(dims: usize) -> VectorIndex {
        VectorIndex {
            dims,
            names: Matrix::default(),
            content: Matrix::default(),
        }
    }

    pub fn load(store: &Store, model: &str, dims: usize) -> Result<VectorIndex> {
        let mut idx = VectorIndex::empty(dims);
        store.for_each_embedding(model, |kind, file_id, vec| {
            let v = from_bytes(vec);
            if v.len() != dims {
                return;
            }
            match kind {
                "name" => idx.names.push(file_id, &v),
                _ => idx.content.push(file_id, &v),
            }
        })?;
        Ok(idx)
    }

    pub fn name_count(&self) -> usize {
        self.names.file_ids.len()
    }

    /// Number of content chunks.
    pub fn content_count(&self) -> usize {
        self.content.file_ids.len()
    }

    /// Rank files by the best of name and content similarity.
    pub fn search(&self, q: &[f32], k: usize) -> Vec<(i64, f32)> {
        if q.len() != self.dims {
            return vec![];
        }
        let mut scores = HashMap::new();
        self.names.scores(q, self.dims, &mut scores, i64::MIN);
        self.content.scores(q, self.dims, &mut scores, i64::MIN);
        top_k(scores, k)
    }

    /// Nearest files to `file_id`: by its content (mean of chunks) against other files'
    /// content if it has any, otherwise by its name against other names.
    pub fn similar(&self, file_id: i64, k: usize) -> Vec<(i64, f32)> {
        let (rows, target) = match self.content.rows_of(file_id, self.dims) {
            r if !r.is_empty() => (r, &self.content),
            _ => (self.names.rows_of(file_id, self.dims), &self.names),
        };
        if rows.is_empty() {
            return vec![];
        }
        let mut q = vec![0f32; self.dims];
        for r in &rows {
            for (a, b) in q.iter_mut().zip(r.iter()) {
                *a += b.to_f32();
            }
        }
        let n = q.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
        q.iter_mut().for_each(|x| *x /= n);
        let mut scores = HashMap::new();
        target.scores(&q, self.dims, &mut scores, file_id);
        top_k(scores, k)
    }

    #[cfg(test)]
    pub(crate) fn push_raw(&mut self, kind: &str, file_id: i64, v: &[f32]) {
        let v: Vec<f16> = v.iter().map(|x| f16::from_f32(*x)).collect();
        match kind {
            "name" => self.names.push(file_id, &v),
            _ => self.content.push(file_id, &v),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: [f32; 3]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    #[test]
    fn search_and_similar() {
        let mut idx = VectorIndex::empty(3);
        idx.push_raw("name", 1, &unit([1.0, 0.0, 0.0]));
        idx.push_raw("name", 2, &unit([0.9, 0.1, 0.0]));
        idx.push_raw("name", 3, &unit([0.0, 1.0, 0.0]));
        idx.push_raw("content", 3, &unit([1.0, 0.05, 0.0])); // content beats its name
        idx.push_raw("content", 4, &unit([0.0, 0.0, 1.0]));
        idx.push_raw("content", 4, &unit([0.0, 1.0, 0.0]));

        let r = idx.search(&unit([1.0, 0.0, 0.0]), 3);
        let ids: Vec<i64> = r.iter().map(|x| x.0).collect();
        assert_eq!(ids, [1, 3, 2]);
        assert!((r[0].1 - 1.0).abs() < 1e-3);

        // File 3 has content -> compared against content rows only, self excluded.
        let s = idx.similar(3, 5);
        assert_eq!(s[0].0, 4);
        // File 1 has no content -> name neighbours.
        assert_eq!(idx.similar(1, 1)[0].0, 2);
        assert!(idx.similar(99, 5).is_empty());
        assert!(idx.search(&[1.0], 5).is_empty(), "wrong dims");
    }

    #[test]
    fn f16_roundtrip() {
        let v = unit([0.3, -0.5, 0.8]);
        let back = from_bytes(&to_bytes(&v));
        for (a, b) in v.iter().zip(back) {
            assert!((a - b.to_f32()).abs() < 1e-3);
        }
    }
}
