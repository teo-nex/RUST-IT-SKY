//! Refill idle lanes immediately on dependency completion. One owner per module.
use crate::check::Files;
use crate::plan::Loaded;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::mpsc, thread, time::Instant};

pub struct Report {
    pub modules: Files,
    pub records: BTreeMap<String, Value>,
    pub peak: usize,
}
pub fn execute<S: Default + Send>(
    plan: &Loaded,
    limit: usize,
    pack: usize,
    work: impl Fn(&mut S, &[String], Files, &mut Value) -> anyhow::Result<Files> + Sync,
) -> Report {
    let mut result = Report {
        modules: Files::new(),
        records: BTreeMap::new(),
        peak: 0,
    };
    let mut pending = plan.batches(pack);
    let mut inflight = 0;
    thread::scope(|scope| {
        let (done, events) = mpsc::channel();
        let mut idle = Vec::new();
        let mut started = 0;
        loop {
            while inflight < limit {
                let Some(i) = pending.iter().position(|batch| {
                    batch.iter().all(|k| {
                        plan.jobs[k]
                            .deps
                            .iter()
                            .all(|d| batch.contains(d) || result.modules.contains_key(d))
                    })
                }) else {
                    break;
                };
                let id = pending.swap_remove(i);
                let deps = id
                    .iter()
                    .flat_map(|k| plan.ancestors[k].iter())
                    .filter(|d| !id.contains(*d))
                    .map(|d| (d.clone(), result.modules[d].clone()))
                    .collect();
                let lane = idle.pop().unwrap_or_else(|| {
                    let (send, recv) = mpsc::channel::<(Vec<String>, Files)>();
                    let done = done.clone();
                    let work = &work;
                    let back = send.clone();
                    started += 1;
                    let lane_num = started;
                    scope.spawn(move || {
                        let mut session = S::default();
                        while let Ok((id, deps)) = recv.recv() {
                            if id.is_empty() {
                                break;
                            }
                            let t = Instant::now();
                            let mut row = json!({"lane":lane_num,"ids":id});
                            let code =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    work(&mut session, &id, deps, &mut row)
                                }))
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("worker panic")));
                            row["ms"] = json!(t.elapsed().as_millis());
                            if let Err(e) = &code {
                                row["error"] = json!(format!("{e:#}"));
                            }
                            row["state"] = json!(if code.is_ok() { "passed" } else { "failed" });
                            if done.send((id, code.ok(), row, back.clone())).is_err() {
                                break;
                            }
                        }
                    });
                    send
                });
                lane.send((id, deps)).unwrap();
                inflight += 1;
                result.peak = result.peak.max(inflight);
            }
            if inflight == 0 {
                break;
            }
            let (id, code, row, sender) = events.recv().unwrap();
            inflight -= 1;
            idle.push(sender);
            if let Some(src) = code {
                result.modules.extend(src);
            }
            let id = id.join("+");
            eprintln!("{id} {} {}ms", row["state"], row["ms"]);
            result.records.insert(id, row);
        }
        for lane in idle {
            let _ = lane.send((Vec::new(), Files::new()));
        }
    });
    for id in pending {
        result
            .records
            .insert(id.join("+"), json!({"state":"blocked","ids":id}));
    }
    result
}
