//! Refill idle lanes immediately. A speculative proposal is never a dependency.
use crate::check::Files;
use crate::plan::Loaded;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
    thread,
    time::Instant,
};

pub struct Report {
    pub modules: Files,
    pub records: BTreeMap<String, Value>,
    pub peak: usize,
}

pub enum Step {
    Normal(Files),
    Generate,
    Verify(Files, Files),
}

struct Batch {
    ids: Vec<String>,
    draft: Option<Files>,
    row: Value,
    split: bool,
}
impl Batch {
    fn new(plan: &Loaded, ids: Vec<String>, parallel: bool) -> Self {
        let split = parallel
            && ids
                .iter()
                .any(|id| plan.jobs[id].deps.iter().any(|dep| !ids.contains(dep)));
        Self {
            row: json!({"ids":ids}),
            ids,
            split,
            draft: None,
        }
    }

    fn generating(&self) -> bool {
        self.split && self.draft.is_none()
    }

    fn ready(&self, plan: &Loaded, accepted: &Files, failed: &BTreeSet<String>) -> bool {
        if self.generating() {
            return self
                .ids
                .iter()
                .all(|id| plan.ancestors[id].is_disjoint(failed));
        }
        self.ids.iter().all(|k| {
            plan.jobs[k]
                .deps
                .iter()
                .all(|d| self.ids.contains(d) || accepted.contains_key(d))
        })
    }
    fn step(&mut self, plan: &Loaded, accepted: &Files) -> Step {
        if self.generating() {
            return Step::Generate;
        }
        let deps = self
            .ids
            .iter()
            .flat_map(|k| plan.ancestors[k].iter())
            .filter(|d| !self.ids.contains(*d))
            .map(|d| (d.clone(), accepted[d].clone()))
            .collect();
        match self.draft.take() {
            Some(files) => Step::Verify(deps, files),
            None => Step::Normal(deps),
        }
    }
}

pub fn execute<S: Default + Send>(
    plan: &Loaded,
    limit: usize,
    batches: Vec<Vec<String>>,
    parallel: bool,
    work: impl Fn(&mut S, &[String], Step, &mut Value) -> anyhow::Result<Files> + Sync,
) -> Report {
    let mut result = Report {
        modules: Files::new(),
        records: BTreeMap::new(),
        peak: 0,
    };
    let mut failed = BTreeSet::new();
    let mut pending = batches
        .into_iter()
        .map(|ids| Batch::new(plan, ids, parallel))
        .collect::<Vec<_>>();
    let mut inflight = 0;
    thread::scope(|scope| {
        let (done, events) = mpsc::channel();
        let mut idle = Vec::new();
        let mut started = 0;
        loop {
            while inflight < limit {
                let Some(i) = pending
                    .iter()
                    .position(|batch| batch.ready(plan, &result.modules, &failed))
                else {
                    break;
                };
                let mut batch = pending.remove(i);
                let step = batch.step(plan, &result.modules);
                let lane = idle.pop().unwrap_or_else(|| {
                    let (send, recv) = mpsc::channel::<Option<(Batch, Step)>>();
                    let done = done.clone();
                    let work = &work;
                    let back = send.clone();
                    started += 1;
                    let lane_num = started;
                    scope.spawn(move || {
                        let mut session = S::default();
                        while let Ok(Some((mut batch, step))) = recv.recv() {
                            let t = Instant::now();
                            let row = &mut batch.row;
                            let generate = matches!(step, Step::Generate);
                            let verify = matches!(step, Step::Verify(..));
                            row[if verify { "verification_lane" } else { "lane" }] =
                                json!(lane_num);
                            let code =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    work(&mut session, &batch.ids, step, row)
                                }))
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("worker panic")));
                            let ms = t.elapsed().as_millis() as u64;
                            if generate {
                                row["generation_ms"] = json!(ms)
                            }
                            if verify {
                                row["verification_ms"] = json!(ms)
                            }
                            row["ms"] = json!(ms + row["ms"].as_u64().unwrap_or_default());
                            if let Err(e) = &code {
                                row["error"] = json!(format!("{e:#}"));
                            }
                            row["state"] = json!(if code.is_err() {
                                "failed"
                            } else if generate {
                                "generated"
                            } else {
                                "passed"
                            });
                            if done
                                .send((batch, code.ok(), generate, back.clone()))
                                .is_err()
                            {
                                break;
                            }
                        }
                    });
                    send
                });
                lane.send(Some((batch, step))).unwrap();
                inflight += 1;
                result.peak = result.peak.max(inflight);
            }
            if inflight == 0 {
                break;
            }
            let (mut batch, code, generate, sender) = events.recv().unwrap();
            inflight -= 1;
            idle.push(sender);
            if let Some(src) = code {
                if generate {
                    batch.draft = Some(src);
                    pending.push(batch);
                    continue;
                }
                result.modules.extend(src);
            } else {
                failed.extend(batch.ids.iter().cloned());
            }
            let key = batch.ids.join("+");
            eprintln!("{key} {} {}ms", batch.row["state"], batch.row["ms"]);
            result.records.insert(key, batch.row);
        }
        for lane in idle {
            let _ = lane.send(None);
        }
    });
    for mut batch in pending {
        // Even a blocked consumer may have a priced receipt. Keep it intact.
        batch.row["state"] = json!("blocked");
        result.records.insert(batch.ids.join("+"), batch.row);
    }
    result
}
