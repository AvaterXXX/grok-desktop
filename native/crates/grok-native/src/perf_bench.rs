//! Run manually with the optimized test harness and `--ignored --nocapture`.
use super::*;
use serde_json::json;
use std::{fs, time::Instant};

fn percentiles(mut samples: Vec<f64>) -> [f64; 2] {
    samples.sort_by(f64::total_cmp);
    [samples[samples.len() / 2], samples[(samples.len() * 95).div_ceil(100) - 1]]
}

#[cfg(windows)]
fn private_bytes() -> usize {
    #[repr(C)]
    struct Counters { size: u32, faults: u32, counters: [usize; 9] }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, size: u32) -> i32;
    }
    let size = std::mem::size_of::<Counters>() as u32;
    let mut counters = Counters { size, faults: 0, counters: [0; 9] };
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } == 0 { return 0; }
    counters.counters[8]
}

#[cfg(not(windows))]
fn private_bytes() -> usize { 0 }

#[gpui::test]
#[ignore = "explicit performance measurement"]
fn native_performance_workload(cx: &mut gpui::TestAppContext) {
    let root = std::env::temp_dir().join(format!("grok-native-perf-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let workspace = root.join("project");
    fs::create_dir(&workspace).unwrap();
    let mut paths = Vec::new();
    for group in 0..60 {
        let dir = workspace.join(format!("module-{group:02}"));
        fs::create_dir(&dir).unwrap();
        for file in 0..60 {
            fs::write(dir.join(format!("build-report-{file:02}.txt")), b"fixture\n").unwrap();
        }
        if group % 10 == 0 {
            let name = format!("result-{group:02}.md");
            fs::write(dir.join(&name), b"# Fixture\n").unwrap();
            paths.push(name);
        }
    }
    let mut file_open = Vec::new();
    for _ in 0..6 {
        for path in &paths {
            let before = Instant::now();
            let preview = crate::file_preview::read(path, std::slice::from_ref(&workspace), &[], true, false).unwrap();
            file_open.push(before.elapsed().as_secs_f64() * 1000.);
            assert!(matches!(preview.content, crate::file_preview::Content::Text { .. }));
        }
    }
    let file_first = file_open[0..paths.len()].to_vec();
    let file_warm = file_open[paths.len()..].to_vec();
    let scroll_id = "stream-fixture";
    let (shell, cx) = cx.add_window_view(|_, cx| {
        let mut shell = Shell::new_view(DesktopSettings::default(), Default::default(), Vec::new(), cx);
        shell.active_id = Some(scroll_id.into());
        let mut run = SessionRun::new();
        run.prompt_in_flight = true;
        shell.runs.insert(scroll_id.into(), run);
        for turn in 0..280 {
            shell.append_stream(Role::User, format!("Question {turn}, review the build reports and summarize."));
            shell.append_stream(Role::Assistant, format!("Answer {turn}\n\n{}", "A report entry with **important details**, `src/build.rs` and a note about the change.\n\n".repeat(7)));
        }
        shell.append_stream(Role::User, "Current prompt".into());
        shell.append_stream(Role::Assistant, "# Active reply\n\n".to_string() +
            &"A streamed report with **findings**, a link to `src/build.rs` and a note about its output.\n\n".repeat(360));
        shell
    });
    cx.simulate_resize(gpui::size(px(1280.), px(800.)));
    cx.update(|window, app| { window.draw(app).clear(); window.draw(app).clear(); });
    let center = cx.debug_bounds("view-chat").unwrap().center();
    let mut scroll_times = Vec::new();
    for frame in 0..64 {
        let before = Instant::now();
        cx.update(|_, app| shell.update(app, |shell, cx| {
            shell.append_stream(Role::Assistant, format!("Updated item {frame} with a new line.\n\n"));
            cx.notify();
        }));
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: center, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(if frame % 8 == 7 { -240. } else { 320. }))),
            modifiers: Default::default(), touch_phase: Default::default(),
        });
        cx.update(|window, app| window.draw(app).clear());
        scroll_times.push(before.elapsed().as_secs_f64() * 1000.);
    }
    let memory_before = private_bytes();
    let mut raw_history_bytes = 0;
    cx.update(|_, app| shell.update(app, |shell, _| {
        for index in 0..8 {
            let id = format!("long-session-{index}");
            let dir = root.join(&id);
            fs::create_dir(&dir).unwrap();
            let mut run = SessionRun::new();
            let mut lines = Vec::new();
            for turn in 0..120 {
                Shell::append_stream_line(&mut lines, Role::User, format!("Build question {index}.{turn}"));
                let mut reply = format!("Build report {index}.{turn}\n\n");
                for item in 0..180 {
                    use std::fmt::Write;
                    writeln!(reply, "Log {item}: validated a fixture record against a reproduction of the long reply. The result is {}", item ^ turn).unwrap();
                }
                raw_history_bytes += reply.len();
                Shell::append_stream_line(&mut lines, Role::Assistant, reply);
            }
            run.lines = Some(lines);
            run.history_page = 15;
            run.mark_history_touched();
            shell.sessions.push(SessionRow {
                id: id.clone(), title: id.clone(), summary: String::new(), created_at: String::new(),
                updated_at: String::new(), cwd: workspace.to_string_lossy().into(), model: String::new(),
                effort: String::new(), context_cap: 0, messages: 240, dir,
            });
            shell.runs.insert(id, run);
        }
        shell.evict_background_history(BACKGROUND_HISTORY_BUDGET);
    }));
    cx.run_until_parked();
    let start_settling = Instant::now();
    while !cx.update(|_, app| {
        shell.read(app).runs.values().filter_map(|run| run.parked_history.as_ref())
            .all(|snapshot| snapshot.retained_bytes() > 0)
    }) {
        assert!(start_settling.elapsed() < std::time::Duration::from_secs(5), "history workers did not settle");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let (plain_body_bytes, dormant_sessions) = cx.update(|_, app| {
        let shell = shell.read(app);
        let runs = shell.runs.iter().filter(|(id, _)| id.starts_with("long-session-"));
        (runs.clone().filter_map(|(_, run)| run.lines.as_ref()).flatten().map(|line| line.body.capacity()).sum::<usize>(),
            runs.filter(|(_, run)| run.lines.is_none()).count())
    });
    let memory_after = private_bytes();
    let snapshot_bytes = cx.update(|_, app| shell.read(app).runs.values().filter_map(|run| run.parked_history.as_ref())
        .map(|snapshot| snapshot.retained_bytes()).sum::<usize>());
    println!("GROK_PERF {}", json!({
        "scroll_ms_p50_p95": percentiles(scroll_times),
        "file_first_ms_p50_p95": percentiles(file_first),
        "file_warm_ms_p50_p95": percentiles(file_warm),
        "background_input_bytes": raw_history_bytes,
        "background_plain_body_bytes": plain_body_bytes,
        "background_parked_sessions": dormant_sessions,
        "background_snapshot_bytes": snapshot_bytes,
        "private_commit_delta_bytes": memory_after.saturating_sub(memory_before),
    }));
    cx.update(|_, app| {
        let mut selection = shell.read(app).text_selection.borrow_mut();
        selection.select_all();
        let copied = selection.text();
        assert!(copied.starts_with("Question 0"));
        assert!(copied.contains("Updated item 63 with a new line."));
    });
    fs::remove_dir_all(root).unwrap();
}
