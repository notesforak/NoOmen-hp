// SPDX-License-Identifier: GPL-3.0-or-later
// The three share-card layouts (include!d at the end of card.rs): BenchUi.cs Card.Summary / Card.Graphs / Card.Square.

// ---------- Summary: the numbers, one graph of your choosing, six more numbers (1080 x 1350, margin 72) ----------
fn summary(c: &mut Canvas, r: &BenchRun, prev: Option<&BenchRun>, graph: usize) {
    let (x, w) = (72.0f32, 936.0f32);
    let acc = theme::mode_color(r.mode_index);
    let mut y = 72.0f32;
    y += header(c, r, prev, x, y, w, 72.0, 26.0, true);
    // the three big numbers, bottom-aligned on one line (margin top 40)
    y += 40.0;
    let bottom = y + big_h(232.0).max(big_h(108.0));
    let mut bx = x;
    bx += big(c, bx, bottom, &ink::f0(r.avg_fps), 232.0, TEXT, "AVERAGE FPS");
    bx += big(c, bx, bottom, &dash_or(r.low1), 108.0, acc, "1% LOW");
    big(c, bx, bottom, &dash_or(r.low01), 108.0, DIM, "0.1% LOW");
    y = bottom;
    // the graph on a panel, 196 high (margin top 40)
    y += 40.0;
    let ph = 26.0 + line_h(Face::Sans, 22.0) + 16.0 + 196.0 + 26.0;
    chart_panel(c, r, &run_graph(r, graph), x, y, w, ph);
    y += ph;
    // six numbers, three to a row (margin top 40)
    y += 40.0;
    let fans = run_graph(r, 7);
    let peak = |v: f64| if v.is_nan() { String::new() } else { format!("peak {}\u{b0}", ink::f0(v)) };
    let cells: Vec<(String, &str, String, &str)> = vec![
        (ink::f0(r.cpu_t_avg), "\u{b0}", peak(r.cpu_t_max), "CPU temperature"),
        (ink::f0(r.gpu_t_avg), "\u{b0}", peak(r.gpu_t_max), "GPU temperature"),
        (ink::f0(r.total_w()), " W", String::new(), "CPU + GPU power"),
        (ink::f2(r.fps_per_watt()), "", String::new(), "Frames per watt"),
        (ink::f1(r.stutter_pct), "%", String::new(), "Time in stutters"),
        (fans.big.clone(), if fans.unit == "%" { "%" } else { " rpm" }, String::new(), "Fans, average"),
    ];
    for (i, (v, unit, extra, label)) in cells.iter().enumerate() {
        pair(c, x + (i % 3) as f32 * (w / 3.0), y + (i / 3) as f32 * pair_h(), v, unit, extra, label);
    }
    footer(c, r, x, 1350.0 - 72.0, w, false);
}

// ---------- Graphs: FPS large with its numbers in it, then CPU down the left, GPU down the right, the fans across (1080 x 1350, margin 64) ----------
fn graphs(c: &mut Canvas, r: &BenchRun, prev: Option<&BenchRun>) {
    let (x, w) = (64.0f32, 952.0f32);
    let mut y = 64.0f32;
    y += header(c, r, prev, x, y, w, 60.0, 24.0, true);
    let fb = 1350.0 - 64.0;
    footer(c, r, x, fb, w, true);
    // the grid: margin (0, 30, 0, 24), five rows (2.4 star, then four of 1 star) with 14 px gaps, two columns with a 14 px gap
    let top = y + 30.0;
    let bottom = fb - footer_h() - 24.0;
    let u = ((bottom - top) - 56.0) / 6.4;
    let row_y = |k: usize| if k == 0 { top } else { top + 2.4 * u + 14.0 + (k - 1) as f32 * (u + 14.0) };
    let cw = (w - 14.0) / 2.0;
    let sub = format!("1% low {} \u{b7} 0.1% low {} \u{b7} stutter {}%", dash_or(r.low1), dash_or(r.low01), ink::f1(r.stutter_pct));
    mini(c, x, top, w, 2.4 * u, &run_graph(r, 0), &sub, true);
    for g in 1..8usize {
        let gr = run_graph(r, g);
        let (gx, gw) = if g == 7 { (x, w) } else if g % 2 == 1 { (x, cw) } else { (x + cw + 14.0, cw) };
        mini(c, gx, row_y((g + 1) / 2), gw, u, &gr, &gr.peak, false);
    }
}

// ---------- Square: the two numbers people compare, one graph, made for a feed (1080 x 1080, margin 72) ----------
fn square(c: &mut Canvas, r: &BenchRun, prev: Option<&BenchRun>, graph: usize) {
    let (x, w) = (72.0f32, 936.0f32);
    let acc = theme::mode_color(r.mode_index);
    let mut y = 72.0f32;
    y += header(c, r, prev, x, y, w, 64.0, 24.0, false);
    y += 36.0;
    let bottom = y + big_h(220.0).max(big_h(120.0));
    let mut bx = x;
    bx += big(c, bx, bottom, &ink::f0(r.avg_fps), 220.0, TEXT, "AVERAGE FPS");
    big(c, bx, bottom, &dash_or(r.low1), 120.0, acc, "1% LOW");
    y = bottom;
    let fb = 1080.0 - 72.0;
    footer(c, r, x, fb, w, false);
    // the panel takes what is left: margin (0, 36, 0, 28)
    let top = y + 36.0;
    let bot = fb - footer_h() - 28.0;
    chart_panel(c, r, &run_graph(r, graph), x, top, w, (bot - top).max(0.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_run() -> BenchRun {
        let mut r = BenchRun::new();
        r.game = "Test Game".into();
        r.mode = "Balanced".into();
        r.avg_fps = 86.4;
        r.low1 = 71.0;
        r.low01 = 60.0;
        r.measured_sec = 60.0;
        r.warm_sec = 30.0;
        r.frames = 5184;
        r.model = "Victus".into();
        for i in 0..60 {
            let mut s = crate::bench::BenchSample::new();
            s.t = i as f64;
            s.fps = 80.0 + (i % 7) as f64;
            s.cpu_t = 70.0 + (i % 5) as f64;
            r.samples.push(s);
        }
        r
    }

    #[test]
    fn sizes() {
        assert_eq!(size_of(0), (1080, 1350));
        assert_eq!(size_of(2), (1080, 1080));
    }

    #[test]
    fn all_layouts_render_a_png() {
        let r = sample_run();
        for layout in 0..3 {
            let c = render(&r, None, layout, 0).expect("canvas");
            let png = c.png().expect("png");
            assert!(png.len() > 1000);
            assert_eq!(&png[1..4], b"PNG");
        }
    }
}
