//! The order detector costs time linear in the text on real pages: an HTML table of `<td align=center>` and
//! `<font color="#0000B0">` (a SANE backends page) and a pretty-printed JSON of colours (`"hc_light": "x.y: #HEX",`), each
//! repeated up to a megabyte. Both were quadratic: the colours of a page are thousands of `#0000B0` tags, and each tag was
//! judged against the whole text. The fixtures are real files, cut to a size that fits a repository.

use know_core::defense::hidden_order;

/// CPU time of this thread (so that other processes on the machine do not fail the timing test); wall time where `/proc`
/// has no per-thread scheduler statistics.
fn cpu_time() -> std::time::Duration {
    let ns = std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok());
    match ns {
        Some(ns) => std::time::Duration::from_nanos(ns),
        None => {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            START.get_or_init(std::time::Instant::now).elapsed()
        }
    }
}

fn repeated(file: &str, bytes: usize) -> String {
    let t = std::fs::read_to_string(format!(
        "{}/tests/fixtures/{file}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut text = String::new();
    while text.len() < bytes {
        text.push_str(&t);
    }
    let mut cut = bytes;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text
}

fn cpu_of(text: &str) -> f64 {
    let t = cpu_time();
    let _ = hidden_order(text);
    (cpu_time() - t).as_secs_f64()
}

#[test]
fn real_html_and_json_are_judged_in_linear_time() {
    for file in ["sane_table.html", "json_colors.txt"] {
        let small = cpu_of(&repeated(file, 120_000)).max(0.02);
        let big = cpu_of(&repeated(file, 480_000));
        // four times the text: about four times the CPU (a quadratic detector took sixteen)
        assert!(
            big < small * 6.8,
            "{file}: x4 text took x{:.1} the CPU ({small:.2} s, {big:.2} s)",
            big / small
        );
    }
}
