//! Text tokens, Standard list price snapshot. No assumption of a pay-as-you-go account.
//! https://developers.openai.com/api/docs/models/gpt-6.1-terra
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub fn price(usage: &Value) -> Option<f64> {
    let input = usage["input_tokens"].as_u64()?;
    let output = usage["output_tokens"].as_u64()?;
    let cache = usage["cached_input_tokens"].as_u64().unwrap_or(0);
    if cache > input
        || usage["cache_write_tokens"].as_u64().unwrap_or(0) > 0
        || usage["cache_write_12h_tokens"].as_u64().unwrap_or(0) > 0
        || usage["cache_write_30m_tokens"].as_u64().unwrap_or(0) > 0
    {
        return None;
    }
    let (a, b) = if input > 272_000 {
        (2.0, 1.5)
    } else {
        (1.0, 1.0)
    };
    Some(
        (a * ((input - cache) as f64 + cache as f64 * 0.05) + b * output as f64 * 5.0)
            / 1_000_000.0,
    )
}

pub fn attempts(path: &Path) -> Result<Vec<Value>> {
    let mut calls = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let ev: Value = serde_json::from_str(line)?;
        match ev["event"].as_str() {
            Some("model_request") => {
                ensure!(ev["model"] == crate::sky::MODEL, "unexpected request model");
                calls.push(json!({"start_ms":ev["ts_ms"],"request_bytes":ev["request_bytes"],"effort":ev["effort"]}));
            }
            Some("model_response") => {
                if let Some(call) = calls.last_mut() {
                    ensure!(call["end_ms"].is_null(), "response without request");
                    call["end_ms"] = ev["ts_ms"].clone();
                    call["elapsed_ms"] = ev["elapsed_ms"].clone();
                    call["status"] = ev["status"].clone();
                    call["usage"] = ev["usage"].clone();
                    call["api_usd_est"] = json!(price(&ev["usage"]));
                }
            }
            _ => {}
        }
    }
    Ok(calls)
}

pub fn aggregate(new: &[&Value]) -> Value {
    let mut events = vec![];
    let (mut input, mut cached, mut cost, mut missing, mut gaps, mut count) =
        (0u64, 0u64, 0.0, 0usize, 0usize, 0usize);
    let mut missing_input = 0u64;
    let mut valid = true;
    for row in new {
        let Some(calls) = row["attempts"].as_array() else {
            gaps += 1;
            valid = false;
            continue;
        };
        if row["usage"]["observed_attempts"].as_u64() != Some(calls.len() as u64)
            || row["usage"]["state"] != "complete"
        {
            gaps += 1;
            valid = false;
        }
        for r in calls {
            count += 1;
            if let (Some(a), Some(b)) = (r["start_ms"].as_u64(), r["end_ms"].as_u64())
                && a < b
            {
                events.push((a, 1i32));
                events.push((b, -1));
            }
            let call_input = r["usage"]["input_tokens"].as_u64();
            if call_input.is_none() {
                valid = false;
            }
            input += call_input.unwrap_or(0);
            let cache_value = &r["usage"]["cached_input_tokens"];
            if cache_value.is_null() {
                missing += 1;
                missing_input += call_input.unwrap_or(0);
            } else if let Some(call_cache) = cache_value.as_u64() {
                cached += call_cache;
                if call_input.is_some_and(|tokens| call_cache > tokens) {
                    valid = false;
                }
            } else {
                valid = false;
            }
            if let Some(value) = r["api_usd_est"].as_f64() {
                cost += value
            } else {
                gaps += 1
            }
        }
    }
    events.sort_unstable();
    let (mut peak, mut live) = (0, 0);
    for (_, delta) in events {
        live += delta;
        peak = peak.max(live);
    }
    let fraction = |tokens: u64| (valid && input > 0).then_some(tokens as f64 / input as f64);
    json!({
        "price_basis":"GPT-6.1 Terra Standard USD/1M 1.00/0.05/5.00; missing cache read assumed zero; excludes unreported writes and parent",
        "api_usd_est":(gaps==0).then_some(cost),"priced_subtotal_usd":cost,"coverage_gaps":gaps,
        "provider_cached_input_fraction_min":fraction(cached),
        "provider_cached_input_fraction_max":fraction(cached + missing_input),
        "cache_counter_missing_calls":missing,"cache_counter_missing_input_tokens":missing_input,
        "attempts":count,"peak_in_flight_sky_requests":peak
    })
}
#[test]
fn no_double_charge() {
    let u = json!({"input_tokens":1000,"cached_input_tokens":800,"output_tokens":100,"reasoning_tokens":90});
    assert_eq!(price(&u), Some(0.00074));
    assert_eq!(price(&json!({"input_tokens":10})), None);
    assert_eq!(
        price(&json!({"input_tokens":1,"output_tokens":1,"cached_input_tokens":2})),
        None
    );
    assert_eq!(
        price(&json!({"input_tokens":300000,"output_tokens":100})),
        Some(0.60075)
    );
}
#[test]
fn no_unearned_zeros() {
    assert!(aggregate(&[&json!({})])["api_usd_est"].is_null());
    assert_eq!(aggregate(&[])["api_usd_est"], 0.0);
    let r = json!({"usage":{"observed_attempts":2,"state":"complete"},"attempts":[{"start_ms":1,"end_ms":4,"api_usd_est":0.1},{"start_ms":4,"end_ms":8,"api_usd_est":0.2}]});
    assert_eq!(aggregate(&[&r])["peak_in_flight_sky_requests"], 1);
}
#[test]
fn cached_fraction_full_partial_and_unknown_usage() {
    let full = json!({"usage":{"observed_attempts":2,"state":"complete"},"attempts":[
        {"start_ms":1,"end_ms":2,"api_usd_est":0.1,"usage":{"input_tokens":100,"cached_input_tokens":40}},
        {"start_ms":2,"end_ms":3,"api_usd_est":0.1,"usage":{"input_tokens":100,"cached_input_tokens":60}}
    ]});
    let a = aggregate(&[&full]);
    assert_eq!(a["provider_cached_input_fraction_min"], 0.5);
    assert_eq!(a["provider_cached_input_fraction_max"], 0.5);
    assert_eq!(a["cache_counter_missing_input_tokens"], 0);

    let partial = json!({"usage":{"observed_attempts":2,"state":"complete"},"attempts":[
        {"start_ms":1,"end_ms":2,"api_usd_est":0.1,"usage":{"input_tokens":100,"cached_input_tokens":40}},
        {"start_ms":2,"end_ms":3,"api_usd_est":0.1,"usage":{"input_tokens":100}}
    ]});
    let b = aggregate(&[&partial]);
    assert_eq!(b["provider_cached_input_fraction_min"], 0.2);
    assert_eq!(b["provider_cached_input_fraction_max"], 0.7);
    assert_eq!(b["cache_counter_missing_calls"], 1);
    assert_eq!(b["cache_counter_missing_input_tokens"], 100);

    assert!(aggregate(&[])["provider_cached_input_fraction_max"].is_null());
    let missing_input = json!({"usage":{"observed_attempts":1,"state":"complete"},"attempts":[
        {"start_ms":1,"end_ms":2,"api_usd_est":0.1,"usage":{"cached_input_tokens":0}}
    ]});
    assert!(aggregate(&[&missing_input])["provider_cached_input_fraction_max"].is_null());
    let inconsistent = json!({"usage":{"observed_attempts":1,"state":"complete"},"attempts":[
        {"start_ms":1,"end_ms":2,"api_usd_est":0.1,"usage":{"input_tokens":10,"cached_input_tokens":11}}
    ]});
    assert!(aggregate(&[&inconsistent])["provider_cached_input_fraction_max"].is_null());
    assert!(aggregate(&[&inconsistent])["provider_cached_input_fraction_min"].is_null());
    let incomplete = json!({"usage":{"observed_attempts":1,"state":"partial"},"attempts":[
        {"start_ms":1,"end_ms":2,"api_usd_est":0.1,"usage":{"input_tokens":10,"cached_input_tokens":5}}
    ]});
    assert!(aggregate(&[&incomplete])["provider_cached_input_fraction_max"].is_null());
}
