//! Small dependency-free SVG charts.

use std::fs;
use std::path::Path;

pub struct Series<'a> {
    pub name: &'a str,
    pub xy: &'a [(f64, f64)],
}

pub fn line_chart(
    path: &Path,
    title: &str,
    xlabel: &str,
    ylabel: &str,
    series: &[Series<'_>],
    log_x: bool,
) {
    let width = 960.0;
    let height = 520.0;
    let left = 70.0;
    let top = 40.0;
    let right = 20.0;
    let bottom = 50.0;
    let plot_w = width - left - right;
    let plot_h = height - top - bottom;
    let (mut xmin, mut xmax, mut ymin, mut ymax) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for series in series {
        for &(x, y) in series.xy {
            if !x.is_finite() || !y.is_finite() || (log_x && x <= 0.0) {
                continue;
            }
            xmin = xmin.min(x);
            xmax = xmax.max(x);
            ymin = ymin.min(y);
            ymax = ymax.max(y);
        }
    }
    if !xmin.is_finite() || xmin == xmax {
        xmin = 0.0;
        xmax = 1.0;
    }
    if !ymin.is_finite() || (ymax - ymin).abs() < 1e-9 {
        ymin -= 1.0;
        ymax += 1.0;
    }
    let pad = (ymax - ymin) * 0.08;
    ymin -= pad;
    ymax += pad;
    let map_x = |x: f64| {
        let t = if log_x {
            (x.max(xmin).ln() - xmin.ln()) / (xmax.ln() - xmin.ln())
        } else {
            (x - xmin) / (xmax - xmin)
        };
        left + t * plot_w
    };
    let map_y = |y: f64| top + (1.0 - (y - ymin) / (ymax - ymin)) * plot_h;
    let colors = [
        "#9b2335", "#1f4e79", "#2e7d32", "#e07a3d", "#5c4d7a", "#444444",
    ];
    let mut body = String::new();
    for (index, series) in series.iter().enumerate() {
        let mut d = String::new();
        let mut started = false;
        for &(x, y) in series.xy {
            if !x.is_finite() || !y.is_finite() || (log_x && x <= 0.0) {
                started = false;
                continue;
            }
            let cmd = if started { "L" } else { "M" };
            started = true;
            d.push_str(&format!("{cmd}{:.2},{:.2}", map_x(x), map_y(y)));
        }
        let color = colors[index % colors.len()];
        body.push_str(&format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"{color}\" stroke-width=\"1.6\"/>"
        ));
        let lx = width - 210.0;
        let ly = 24.0 + index as f64 * 18.0;
        body.push_str(&format!(
            "<line x1=\"{lx}\" y1=\"{ly}\" x2=\"{lx2}\" y2=\"{ly}\" stroke=\"{color}\" stroke-width=\"2\"/>\
             <text x=\"{tx}\" y=\"{ty}\" font-size=\"12\" font-family=\"sans-serif\">{name}</text>",
            lx2 = lx + 28.0,
            tx = lx + 34.0,
            ty = ly + 4.0,
            name = escape(series.name),
        ));
    }
    for tick in 0..6 {
        let frac = tick as f64 / 5.0;
        let yv = ymin + (ymax - ymin) * (1.0 - frac);
        let y = top + frac * plot_h;
        body.push_str(&format!(
            "<line x1=\"{left}\" y1=\"{y:.1}\" x2=\"{x2:.1}\" y2=\"{y:.1}\" stroke=\"#eee\"/>\
             <text x=\"8\" y=\"{ty:.1}\" font-size=\"11\" font-family=\"sans-serif\" fill=\"#333\">{label:.3}</text>",
            x2 = left + plot_w,
            ty = y + 4.0,
            label = yv,
        ));
    }
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
         <rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>\
         <text x=\"{left}\" y=\"22\" font-size=\"16\" font-family=\"sans-serif\" font-weight=\"600\">{title}</text>\
         {body}\
         <text x=\"{cx}\" y=\"{by}\" font-size=\"12\" font-family=\"sans-serif\" text-anchor=\"middle\">{xlabel}</text>\
         <text x=\"16\" y=\"{cy}\" font-size=\"12\" font-family=\"sans-serif\" transform=\"rotate(-90 16 {cy})\">{ylabel}</text>\
         </svg>",
        title = escape(title),
        xlabel = escape(xlabel),
        ylabel = escape(ylabel),
        cx = left + plot_w * 0.5,
        by = height - 12.0,
        cy = top + plot_h * 0.5,
    );
    fs::write(path, svg).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
}

pub fn bar_chart(path: &Path, title: &str, bars: &[(String, f64)]) {
    let width = 960.0;
    let row = 28.0;
    let height = 50.0 + row * bars.len() as f64 + 20.0;
    let max = bars.iter().map(|(_, v)| *v).fold(0.0, f64::max).max(1e-9);
    let mut body = String::new();
    for (i, (name, value)) in bars.iter().enumerate() {
        let y = 46.0 + i as f64 * row;
        let w = (value / max) * 560.0;
        body.push_str(&format!(
            "<rect x=\"280\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"16\" fill=\"#9b2335\"/>\
             <text x=\"8\" y=\"{ty:.1}\" font-size=\"13\" font-family=\"sans-serif\">{name}</text>\
             <text x=\"{tx:.1}\" y=\"{ty:.1}\" font-size=\"13\" font-family=\"sans-serif\">{value:.2}</text>",
            ty = y + 13.0,
            name = escape(name),
            tx = 290.0 + w,
        ));
    }
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\
         <rect width=\"100%\" height=\"100%\" fill=\"#fff\"/>\
         <text x=\"8\" y=\"24\" font-size=\"16\" font-family=\"sans-serif\" font-weight=\"600\">{title}</text>\
         {body}</svg>",
        title = escape(title),
    );
    fs::write(path, svg).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
