//! What is written at the end: the measuring run as phase 2 wrote it, and the move modes' own numbers.

use crate::{driver, layer, probe, server};
use serde_json::json;
use std::collections::HashMap;
use std::time::Instant;

/// Everything measured, as one JSON object at `C3_OUT`, and the frame dumped from the quality page beside it.
pub fn write_measure(out: &str, run: &driver::Driver, reports: &server::Reports, started: std::time::Instant, extra: serde_json::Value) {
    let out = out.to_string();
    let log = probe::LOG.with_borrow(|log| log.clone());
    let ms = |a: std::time::Instant, b: std::time::Instant| a.duration_since(b).as_secs_f64() * 1000.0;
    let differs = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b.iter()).any(|(x, y)| (*x as i32 - *y as i32).abs() > 48);
    // From each input sent to the first frame after it whose probe differs from the last frame before it.
    let latency = |kind: &str| -> Vec<f64> {
        run.sends
            .iter()
            .filter(|(k, _)| *k == kind)
            .filter_map(|(_, at)| {
                let before = log.iter().rev().find(|(t, _, _)| t < at)?.1;
                let hit = log.iter().find(|(t, rgb, _)| t >= at && differs(*rgb, before))?;
                Some(ms(hit.0, *at))
            })
            .collect()
    };
    // The first frame showing the react page's green, from its load.
    let load = run.marks.iter().find(|(m, _)| *m == "load-react").map(|(_, t)| *t);
    let first_green = load.and_then(|l| log.iter().find(|(t, rgb, _)| *t >= l && rgb[1] > 150 && rgb[0] < 80 && rgb[2] < 80).map(|(t, _, _)| ms(*t, l)));
    // Frames whose probe changed during the 60 Hz wheel, and the gaps between them.
    let span = |a: &str, b: &str| {
        let s = run.marks.iter().find(|(m, _)| *m == a)?.1;
        let e = run.marks.iter().find(|(m, _)| *m == b)?.1;
        Some((s, e))
    };
    let mut wheel60 = json!(null);
    if let Some((s, e)) = span("wheel60-start", "wheel60-end") {
        let frames: Vec<_> = log.iter().filter(|(t, _, _)| *t >= s && *t <= e).collect();
        let changed: Vec<f64> = frames.windows(2).filter(|w| differs(w[0].1, w[1].1)).map(|w| ms(w[1].0, s)).collect();
        let gaps: Vec<f64> = changed.windows(2).map(|w| w[1] - w[0]).collect();
        let secs = ms(e, s) / 1000.0;
        wheel60 = json!({
            "seconds": secs,
            "framesPerSecond": frames.len() as f64 / secs,
            "changedPerSecond": changed.len() as f64 / secs,
            "worstGapMs": gaps.iter().cloned().fold(0.0, f64::max),
        });
    }
    let cores = |a: &str, b: &str| {
        let x = run.cpu.iter().find(|(n, _, _)| *n == a)?;
        let y = run.cpu.iter().find(|(n, _, _)| *n == b)?;
        let secs = ms(y.1, x.1) / 1000.0;
        let mut by = serde_json::Map::new();
        let mut total = 0.0;
        for (kind, v) in &y.2 {
            let d = (v - x.2.get(kind).copied().unwrap_or(0.0)) / secs;
            total += d;
            by.insert(kind.clone(), json!(d));
        }
        Some(json!({ "total": total, "byKind": by }))
    };
    let shared = log.iter().filter(|(_, _, s)| *s).count();
    let reports: serde_json::Map<String, serde_json::Value> = reports
        .lock()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::from_str(v).unwrap_or(json!(v))))
        .collect();
    let mut dumped = json!(null);
    probe::DUMPED.with_borrow(|d| {
        if let Some((w, h, bytes)) = d {
            let raw = format!("{out}.bgra");
            let _ = std::fs::write(&raw, bytes);
            dumped = json!({ "width": w, "height": h, "file": raw });
        }
    });
    let result = json!({
        "scale": probe::SCALE.get(),
        "seconds": started.elapsed().as_secs_f64(),
        "frames": log.len(),
        "sharedTextureFrames": shared,
        "frameSize": [probe::SIZE.get().0, probe::SIZE.get().1],
        "firstGreenMs": first_green,
        "clickMs": latency("click"),
        "keyMs": latency("key"),
        "wheelMs": latency("wheel"),
        "wheel60": wheel60,
        "coresWheel60": cores("wheel60-start", "wheel60-end"),
        "coresStill": cores("still-start", "still-end"),
        "page": reports,
        "dump": dumped,
    });
    let mut result = result;
    if let (Some(r), Some(e)) = (result.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            r.insert(k.clone(), v.clone());
        }
        r.insert("layerPresented".into(), json!(crate::layer::PRESENTED.lock().unwrap().len()));
    }
    let text = serde_json::to_string_pretty(&result).unwrap();
    let _ = std::fs::write(&out, &text);
    println!("{text}");
}

/// The move modes: frames presented and hole messages while moving, the processor by kind between the marks, the
/// snapshot's cost, the page's own numbers and the captures (analysed after the run by `analyse.py`).
pub fn write_move(out: &str, started: Instant, extra: serde_json::Value, cpu: &[(&'static str, Instant, HashMap<String, f64>)]) {
    let ms = |a: Instant| a.duration_since(started).as_secs_f64() * 1000.0;
    let marks: serde_json::Map<String, serde_json::Value> = layer::all_marks().into_iter().map(|(k, t)| (k, json!(ms(t)))).collect();
    let span = |a: &str, b: &str| -> Option<(Instant, Instant)> {
        let s = cpu.iter().find(|(n, _, _)| *n == a)?;
        let e = cpu.iter().find(|(n, _, _)| *n == b)?;
        Some((s.1, e.1))
    };
    let cores = |a: &str, b: &str| -> serde_json::Value {
        let (Some(x), Some(y)) = (cpu.iter().find(|(n, _, _)| *n == a), cpu.iter().find(|(n, _, _)| *n == b)) else { return json!(null) };
        let secs = y.1.duration_since(x.1).as_secs_f64();
        let mut by = serde_json::Map::new();
        let mut total = 0.0;
        for (kind, v) in &y.2 {
            let d = (v - x.2.get(kind).copied().unwrap_or(0.0)) / secs;
            total += d;
            by.insert(kind.clone(), json!(d));
        }
        json!({ "total": total, "byKind": by })
    };
    let rate = |list: &[Instant], a: &str, b: &str| -> serde_json::Value {
        let Some((s, e)) = span(a, b) else { return json!(null) };
        let n = list.iter().filter(|t| **t >= s && **t <= e).count();
        json!(n as f64 / e.duration_since(s).as_secs_f64())
    };
    let presented = layer::PRESENTED.lock().unwrap().clone();
    let holes = layer::HOLES.lock().unwrap().clone();
    let mut result = json!({
        "scale": probe::SCALE.get(),
        "seconds": started.elapsed().as_secs_f64(),
        "marksMs": marks,
        "framesPresented": presented.len(),
        "framesPerSecondMoving": rate(&presented, "move-start", "move-end"),
        "holeMessagesPerSecondMoving": rate(&holes, "move-start", "move-end"),
        "coresStill": cores("still", "move-start"),
        "coresMoving": cores("move-start", "move-end"),
        "coresSettled": cores("settled", "fold"),
        "snapshotMs": *layer::SNAP_MS.lock().unwrap(),
        "page": layer::STATS.lock().unwrap().clone(),
        "captures": *layer::CAPTURES.lock().unwrap(),
    });
    if let (Some(r), Some(e)) = (result.as_object_mut(), extra.as_object()) {
        for (k, v) in e {
            r.insert(k.clone(), v.clone());
        }
    }
    let text = serde_json::to_string_pretty(&result).unwrap();
    let _ = std::fs::write(out, &text);
    println!("{text}");
}
